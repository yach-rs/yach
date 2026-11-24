//! Runtime-owned messaging credentials in the operating-system keyring.

use std::{collections::HashMap, fmt, io::Error as IoError, path::Path, sync::Arc};

use keyring::{Error as KeyringError, v1::Entry as KeyringEntry};
use keyring_core::{Entry, api::CredentialStore};
use serde::{Deserialize, Serialize};
use serde_json::Error as JsonError;
use thiserror::Error;
use tokio::{sync::Mutex, task::JoinError};
use tyto::{
    ConnectionOutput, ConnectionRecord, ConnectionTransport, ConnectionsOutput, CreateConnectionInput,
    DeleteConnectionInput, EditConnection, ListConnectionsInput, MessagingCredentials as TytoCredentials,
    MessagingError, MessagingRuntimeService, NewConnection, RemoveCredentialInput, SupplyCredentialInput,
    TestConnectionInput, UpdateConnectionInput, dispatch_create_connection, dispatch_delete_connection,
    dispatch_list_connections, dispatch_test_connection, dispatch_update_connection,
};
use uuid::Uuid;
use zeroize::{Zeroize, Zeroizing};

use aves::{bus::BusRpcContext, utils::uuid::SpectaUuid};

/// A safe credential operation failure. Platform diagnostics and secret values are omitted.
#[derive(Error)]
pub enum MessagingCredentialsError {
    /// The operating-system secure store failed.
    #[error("Secure credential storage is unavailable on this device.")]
    Storage(#[source] KeyringError),
    /// The configuration directory could not be canonicalized.
    #[error("Secure credential storage is unavailable on this device.")]
    Canonicalize(#[source] IoError),
    /// Secret serialization failed.
    #[error("Secure credential storage is unavailable on this device.")]
    Encode(#[source] JsonError),
    /// Stored secret decoding failed.
    #[error("Secure credential storage is unavailable on this device.")]
    Decode(#[source] JsonError),
    /// The blocking keyring task failed to join.
    #[error("Secure credential storage is unavailable on this device.")]
    Blocking(#[source] JoinError),
    /// A privileged Tyto service or operation was unavailable.
    #[error("Messaging credentials could not be supplied securely.")]
    ServiceUnavailable(#[source] MessagingError),
    /// A local invariant prevented a credential operation.
    #[error("Messaging credentials could not be supplied securely.")]
    OperationUnavailable,
    /// Saving changed Tyto state but safe cleanup could not be established.
    #[error("The account may have been saved, but credential cleanup could not be verified.")]
    SavePartial(#[source] MessagingError),
    /// Storage succeeded but connection persistence failed; safe cleanup was verified.
    #[error("The account could not be saved.")]
    SaveFailed(#[source] MessagingError),
    /// A connection probe failed with a typed Tyto error.
    #[error("The account connection could not be verified.")]
    TestFailed(#[source] MessagingError),
}

impl fmt::Debug for MessagingCredentialsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let variant = match self {
            Self::Storage(_) => "Storage",
            Self::Canonicalize(_) => "Canonicalize",
            Self::Encode(_) => "Encode",
            Self::Decode(_) => "Decode",
            Self::Blocking(_) => "Blocking",
            Self::ServiceUnavailable(_) => "ServiceUnavailable",
            Self::OperationUnavailable => "OperationUnavailable",
            Self::SavePartial(_) => "SavePartial",
            Self::SaveFailed(_) => "SaveFailed",
            Self::TestFailed(_) => "TestFailed",
        };
        formatter.write_str(variant)
    }
}

/// Startup result keeps per-connection restore failures visible to account consumers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CredentialSupplyState {
    /// The authoritative connection list was empty or every secret was supplied.
    Supplied { count: usize },
    /// Listing or acquiring the privileged service failed.
    Unavailable,
    /// Individual references could not be restored.
    Partial { failures: Vec<CredentialSupplyFailure> },
}

/// Per-credential startup restore failure suitable for an account warning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CredentialSupplyFailure {
    pub credential_id: Uuid,
    pub kind: CredentialSupplyFailureKind,
}

/// Why one persisted credential could not be restored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialSupplyFailureKind {
    Missing,
    Invalid,
    Rejected,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "provider", deny_unknown_fields)]
enum StoredSecret {
    Email { username: String, password: String },
    Slack { app_token: String, bot_token: String },
    Telegram { token: String },
}

impl StoredSecret {
    fn encode(credentials: &TytoCredentials) -> Result<Zeroizing<Vec<u8>>, MessagingCredentialsError> {
        let mut value = match credentials {
            TytoCredentials::Email { username, password } => Self::Email {
                username: username.to_string(),
                password: password.to_string(),
            },
            TytoCredentials::Slack { app_token, bot_token } => Self::Slack {
                app_token: app_token.to_string(),
                bot_token: bot_token.to_string(),
            },
            TytoCredentials::Telegram { token } => Self::Telegram {
                token: token.to_string(),
            },
        };
        let mut bytes = Zeroizing::new(Vec::new());
        let result = serde_json::to_writer(&mut *bytes, &value);
        match &mut value {
            Self::Email { username, password } => {
                username.zeroize();
                password.zeroize();
            }
            Self::Slack { app_token, bot_token } => {
                app_token.zeroize();
                bot_token.zeroize();
            }
            Self::Telegram { token } => token.zeroize(),
        }
        result
            .map(|()| bytes)
            .map_err(MessagingCredentialsError::Encode)
    }

    fn decode(bytes: &[u8]) -> Result<TytoCredentials, MessagingCredentialsError> {
        let mut secret: Self = serde_json::from_slice(bytes).map_err(MessagingCredentialsError::Decode)?;
        Ok(match &mut secret {
            Self::Email { username, password } => TytoCredentials::Email {
                username: Zeroizing::new(std::mem::take(username)),
                password: Zeroizing::new(std::mem::take(password)),
            },
            Self::Slack { app_token, bot_token } => TytoCredentials::Slack {
                app_token: Zeroizing::new(std::mem::take(app_token)),
                bot_token: Zeroizing::new(std::mem::take(bot_token)),
            },
            Self::Telegram { token } => TytoCredentials::Telegram {
                token: Zeroizing::new(std::mem::take(token)),
            },
        })
    }
}

/// A draft generation token; contains no credential material.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CredentialDraft {
    id: Uuid,
    revision: u64,
    credential_id: Uuid,
}

impl CredentialDraft {
    /// Returns the generated credential identity without exposing credential material.
    pub const fn credential_id(self) -> Uuid {
        self.credential_id
    }
}

struct DraftState {
    token: CredentialDraft,
    credentials: TytoCredentials,
}

/// Yach's credential namespace and SDK-store injection seam.
#[derive(Clone)]
struct KeyringStore {
    service: String,
    store: Option<Arc<CredentialStore>>,
}

impl KeyringStore {
    fn new(config_dir: &Path, store: Option<Arc<CredentialStore>>) -> Result<Self, MessagingCredentialsError> {
        let canonical = config_dir
            .canonicalize()
            .map_err(MessagingCredentialsError::Canonicalize)?;
        let digest = blake3::hash(canonical.to_string_lossy().as_bytes()).to_hex();
        #[expect(clippy::disallowed_macros, reason = "stable machine identity, not display text")]
        let service = format!("yach.messaging.{}", &digest[..16]);
        Ok(Self { service, store })
    }

    fn entry(&self, id: Uuid) -> Result<Entry, MessagingCredentialsError> {
        let user = id.to_string();
        match &self.store {
            Some(store) => store
                .build(&self.service, &user, None)
                .map_err(MessagingCredentialsError::Storage),
            None => KeyringEntry::new(&self.service, &user)
                .map(|entry| entry.inner)
                .map_err(MessagingCredentialsError::Storage),
        }
    }
    fn write(&self, id: Uuid, payload: &[u8]) -> Result<(), MessagingCredentialsError> {
        self.entry(id)?
            .set_secret(payload)
            .map_err(MessagingCredentialsError::Storage)
    }
    fn read(&self, id: Uuid) -> Result<Option<Zeroizing<Vec<u8>>>, MessagingCredentialsError> {
        match self.entry(id)?.get_secret() {
            Ok(secret) => Ok(Some(Zeroizing::new(secret))),
            Err(KeyringError::NoEntry) => Ok(None),
            Err(error) => Err(MessagingCredentialsError::Storage(error)),
        }
    }
    fn delete(&self, id: Uuid) -> Result<bool, MessagingCredentialsError> {
        match self.entry(id)?.delete_credential() {
            Ok(()) => Ok(true),
            Err(KeyringError::NoEntry) => Ok(false),
            Err(error) => Err(MessagingCredentialsError::Storage(error)),
        }
    }
}

/// Process-lifetime owner; callers retain it rather than tying drafts to views.
pub struct CredentialOwner {
    store: KeyringStore,
    state: Mutex<OwnerState>,
    operations: Mutex<()>,
}

#[derive(Default)]
struct OwnerState {
    drafts: HashMap<Uuid, DraftState>,
    next_revision: u64,
}

impl CredentialOwner {
    /// Uses the native keyring lazily; construction makes no credential-store calls.
    pub fn new(config_dir: &Path) -> Result<Self, MessagingCredentialsError> {
        Self::with_store(config_dir, None)
    }

    /// Uses a keyring-core SDK store for isolated tests or embedding.
    pub(crate) fn with_store(
        config_dir: &Path,
        store: Option<Arc<CredentialStore>>,
    ) -> Result<Self, MessagingCredentialsError> {
        Ok(Self {
            store: KeyringStore::new(config_dir, store)?,
            state: Mutex::new(OwnerState::default()),
            operations: Mutex::new(()),
        })
    }

    /// Restores all records; individual failures retain their connection UUIDs.
    pub async fn supply_startup(
        &self,
        context: &BusRpcContext,
        service: Option<Arc<dyn MessagingRuntimeService>>,
    ) -> CredentialSupplyState {
        let Some(service) = service else {
            return CredentialSupplyState::Unavailable;
        };
        let connections = match dispatch_list_connections(context, ListConnectionsInput {}).await {
            Ok(ConnectionsOutput { connections }) => connections,
            Err(error) => {
                tracing::warn!(%error, "Unable to list messaging connections for credential restoration");
                return CredentialSupplyState::Unavailable;
            }
        };
        let mut failures = Vec::new();
        for connection in &connections {
            let credential_id = connection.credential_id.0;
            let stored = match self.read_secret(credential_id).await {
                Ok(Some(secret)) => StoredSecret::decode(&secret).map_err(|_| CredentialSupplyFailureKind::Invalid),
                Ok(None) => Err(CredentialSupplyFailureKind::Missing),
                Err(_) => Err(CredentialSupplyFailureKind::Invalid),
            };
            match stored {
                Ok(credentials) => {
                    if service
                        .supply_credential(SupplyCredentialInput {
                            credential_id: connection.credential_id,
                            credentials,
                        })
                        .await
                        .is_err()
                    {
                        failures.push(CredentialSupplyFailure {
                            credential_id,
                            kind: CredentialSupplyFailureKind::Rejected,
                        });
                    }
                }
                Err(kind) => {
                    failures.push(CredentialSupplyFailure { credential_id, kind });
                    tracing::warn!(credential_id = %credential_id, "Unable to restore messaging credential");
                }
            }
        }
        if failures.is_empty() {
            CredentialSupplyState::Supplied {
                count: connections.len(),
            }
        } else {
            CredentialSupplyState::Partial { failures }
        }
    }

    /// Starts/replaces a draft generation and supplies its secret only to Tyto memory.
    pub async fn begin_draft(
        &self,
        id: Uuid,
        credentials: TytoCredentials,
        service: &dyn MessagingRuntimeService,
    ) -> Result<CredentialDraft, MessagingCredentialsError> {
        let _operation = self.operations.lock().await;
        let (token, old) = {
            let mut state = self.state.lock().await;
            state.next_revision = state
                .next_revision
                .checked_add(1)
                .ok_or(MessagingCredentialsError::OperationUnavailable)?;
            let token = CredentialDraft {
                id,
                revision: state.next_revision,
                credential_id: Uuid::new_v4(),
            };
            let old = state.drafts.remove(&id);
            state.drafts.insert(
                id,
                DraftState {
                    token,
                    credentials: credentials.clone(),
                },
            );
            (token, old)
        };
        if let Some(old) = old
            && let Err(error) = self
                .remove_transient(old.token.credential_id, service)
                .await
        {
            self.remove_draft_if_current(token).await;
            return Err(error);
        }
        if let Err(error) = service
            .supply_credential(SupplyCredentialInput {
                credential_id: SpectaUuid(token.credential_id),
                credentials,
            })
            .await
        {
            self.remove_draft_if_current(token).await;
            return Err(MessagingCredentialsError::ServiceUnavailable(error));
        }
        if !self.is_current(token).await {
            self.remove_transient(token.credential_id, service).await?;
            return Err(MessagingCredentialsError::OperationUnavailable);
        }
        Ok(token)
    }

    /// Cancels a matching generation. The owner performs cleanup, independent of view lifetime.
    pub async fn cancel_draft(
        &self,
        token: CredentialDraft,
        service: &dyn MessagingRuntimeService,
    ) -> Result<bool, MessagingCredentialsError> {
        let _operation = self.operations.lock().await;
        if !self.remove_draft_if_current(token).await {
            return Ok(false);
        }
        self.remove_transient(token.credential_id, service).await?;
        Ok(true)
    }

    /// Probes a draft and discards completion if its generation was cancelled or superseded.
    pub async fn test_draft(
        &self,
        context: &BusRpcContext,
        token: CredentialDraft,
        transport: ConnectionTransport,
    ) -> Result<bool, MessagingCredentialsError> {
        if !self.is_current(token).await {
            return Ok(false);
        }
        let result = dispatch_test_connection(
            context,
            TestConnectionInput {
                transport,
                credential_id: SpectaUuid(token.credential_id),
            },
        )
        .await;
        if !self.is_current(token).await {
            return Ok(false);
        }
        result
            .map(|_| true)
            .map_err(MessagingCredentialsError::TestFailed)
    }

    /// Saves a new connection: keyring write precedes Tyto's row commit.
    pub async fn save_new(
        &self,
        context: &BusRpcContext,
        _service: &dyn MessagingRuntimeService,
        token: CredentialDraft,
        mut input: NewConnection,
    ) -> Result<ConnectionRecord, MessagingCredentialsError> {
        let _operation = self.operations.lock().await;
        let credentials = self.take_current(token).await?;
        input.credential_id = SpectaUuid(token.credential_id);
        self.write_secret(token.credential_id, StoredSecret::encode(&credentials)?)
            .await?;
        match dispatch_create_connection(context, CreateConnectionInput { input }).await {
            Ok(ConnectionOutput { connection }) => {
                self.remove_draft_if_current(token).await;
                Ok(connection)
            }
            Err(error) => self.compensate_failed_save(context, token, error).await,
        }
    }

    /// Saves an edit. A missing draft means retain the existing credential unchanged.
    pub async fn save_edit(
        &self,
        context: &BusRpcContext,
        service: &dyn MessagingRuntimeService,
        previous: &ConnectionRecord,
        token: Option<CredentialDraft>,
        mut input: EditConnection,
    ) -> Result<ConnectionRecord, MessagingCredentialsError> {
        let _operation = self.operations.lock().await;
        input.id = previous.id;
        let replacement = match token {
            Some(token) => Some((token, self.take_current(token).await?)),
            None => None,
        };
        if let Some((token, credentials)) = &replacement {
            input.credential_id = SpectaUuid(token.credential_id);
            self.write_secret(token.credential_id, StoredSecret::encode(credentials)?)
                .await?;
        } else {
            input.credential_id = previous.credential_id;
        }
        match dispatch_update_connection(context, UpdateConnectionInput { id: previous.id, input }).await {
            Ok(ConnectionOutput { connection }) => {
                if let Some((token, _)) = &replacement {
                    self.remove_draft_if_current(*token).await;
                }
                if let Some((token, _)) = &replacement
                    && token.credential_id != previous.credential_id.0
                {
                    self.cleanup_if_unreferenced(context, service, previous.credential_id.0)
                        .await?;
                }
                Ok(connection)
            }
            Err(error) => match replacement {
                Some((token, _)) => self.compensate_failed_save(context, token, error).await,
                None => Err(MessagingCredentialsError::SaveFailed(error)),
            },
        }
    }

    /// Deletes a confirmed row, then removes its prior secret only after a fresh list proves unused.
    pub async fn delete_connection(
        &self,
        context: &BusRpcContext,
        service: &dyn MessagingRuntimeService,
        previous: &ConnectionRecord,
    ) -> Result<(), MessagingCredentialsError> {
        let _operation = self.operations.lock().await;
        dispatch_delete_connection(
            context,
            DeleteConnectionInput {
                connection_id: previous.id,
            },
        )
        .await
        .map_err(MessagingCredentialsError::ServiceUnavailable)?;
        self.cleanup_if_unreferenced(context, service, previous.credential_id.0)
            .await
    }

    async fn compensate_failed_save(
        &self,
        context: &BusRpcContext,
        token: CredentialDraft,
        source: MessagingError,
    ) -> Result<ConnectionRecord, MessagingCredentialsError> {
        match self.is_referenced(context, token.credential_id).await {
            Ok(false) => match self.delete_secret(token.credential_id).await {
                Ok(_) => Err(MessagingCredentialsError::SaveFailed(source)),
                Err(_) => Err(MessagingCredentialsError::SavePartial(source)),
            },
            Ok(true) => {
                self.remove_draft_if_current(token).await;
                Err(MessagingCredentialsError::SavePartial(source))
            }
            Err(_) => {
                self.remove_draft_if_current(token).await;
                Err(MessagingCredentialsError::SavePartial(source))
            }
        }
    }
    async fn cleanup_if_unreferenced(
        &self,
        context: &BusRpcContext,
        service: &dyn MessagingRuntimeService,
        id: Uuid,
    ) -> Result<(), MessagingCredentialsError> {
        if self.is_referenced(context, id).await? {
            return Ok(());
        }
        self.remove_transient(id, service).await?;
        self.delete_secret(id).await?;
        Ok(())
    }
    async fn is_referenced(&self, context: &BusRpcContext, id: Uuid) -> Result<bool, MessagingCredentialsError> {
        let ConnectionsOutput { connections } = dispatch_list_connections(context, ListConnectionsInput {})
            .await
            .map_err(MessagingCredentialsError::ServiceUnavailable)?;
        Ok(connections
            .iter()
            .any(|connection| connection.credential_id.0 == id))
    }
    async fn remove_transient(
        &self,
        id: Uuid,
        service: &dyn MessagingRuntimeService,
    ) -> Result<(), MessagingCredentialsError> {
        service
            .remove_credential(RemoveCredentialInput {
                credential_id: SpectaUuid(id),
            })
            .await
            .map_err(MessagingCredentialsError::ServiceUnavailable)?;
        Ok(())
    }
    async fn read_secret(&self, id: Uuid) -> Result<Option<Zeroizing<Vec<u8>>>, MessagingCredentialsError> {
        let store = self.store.clone();
        tokio::task::spawn_blocking(move || store.read(id))
            .await
            .map_err(MessagingCredentialsError::Blocking)?
    }
    async fn write_secret(&self, id: Uuid, payload: Zeroizing<Vec<u8>>) -> Result<(), MessagingCredentialsError> {
        let store = self.store.clone();
        tokio::task::spawn_blocking(move || store.write(id, &payload))
            .await
            .map_err(MessagingCredentialsError::Blocking)?
    }
    async fn delete_secret(&self, id: Uuid) -> Result<bool, MessagingCredentialsError> {
        let store = self.store.clone();
        tokio::task::spawn_blocking(move || store.delete(id))
            .await
            .map_err(MessagingCredentialsError::Blocking)?
    }
    async fn take_current(&self, token: CredentialDraft) -> Result<TytoCredentials, MessagingCredentialsError> {
        let state = self.state.lock().await;
        state
            .drafts
            .get(&token.id)
            .filter(|draft| draft.token == token)
            .map(|draft| draft.credentials.clone())
            .ok_or(MessagingCredentialsError::OperationUnavailable)
    }
    async fn is_current(&self, token: CredentialDraft) -> bool {
        self.state
            .lock()
            .await
            .drafts
            .get(&token.id)
            .is_some_and(|draft| draft.token == token)
    }
    async fn remove_draft_if_current(&self, token: CredentialDraft) -> bool {
        let mut state = self.state.lock().await;
        if state
            .drafts
            .get(&token.id)
            .is_some_and(|draft| draft.token == token)
        {
            state.drafts.remove(&token.id);
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{CredentialOwner, KeyringError, MessagingCredentialsError, StoredSecret};
    use tempfile::TempDir;
    use tyto::{
        MessagingCredentials, MessagingError, MessagingRuntimeService, RemoveCredentialInput, SuccessOutput,
        SupplyCredentialInput,
    };
    use uuid::Uuid;
    use zeroize::Zeroizing;

    #[derive(Default)]
    struct RuntimeService {
        supplied: tokio::sync::Mutex<Vec<Uuid>>,
        removed: tokio::sync::Mutex<Vec<Uuid>>,
        supply_fails: bool,
        remove_fails: bool,
    }

    impl MessagingRuntimeService for RuntimeService {
        fn supply_credential<'life0, 'async_trait>(
            &'life0 self,
            input: SupplyCredentialInput,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<SuccessOutput, MessagingError>> + Send + 'async_trait>,
        >
        where
            'life0: 'async_trait,
            Self: 'async_trait,
        {
            Box::pin(async move {
                self.supplied.lock().await.push(input.credential_id.0);
                if self.supply_fails {
                    Err(MessagingError::BusDispatch {
                        message: "synthetic failure".into(),
                    })
                } else {
                    Ok(SuccessOutput {})
                }
            })
        }

        fn remove_credential<'life0, 'async_trait>(
            &'life0 self,
            input: RemoveCredentialInput,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<SuccessOutput, MessagingError>> + Send + 'async_trait>,
        >
        where
            'life0: 'async_trait,
            Self: 'async_trait,
        {
            Box::pin(async move {
                self.removed.lock().await.push(input.credential_id.0);
                if self.remove_fails {
                    Err(MessagingError::BusDispatch {
                        message: "synthetic failure".into(),
                    })
                } else {
                    Ok(SuccessOutput {})
                }
            })
        }
    }

    fn owner_fixture() -> (TempDir, CredentialOwner) {
        let directory = tempfile::tempdir().expect("temporary config directory");
        let owner = CredentialOwner::with_store(directory.path(), None).expect("isolated credential owner");
        (directory, owner)
    }

    fn credentials() -> MessagingCredentials {
        MessagingCredentials::Telegram {
            token: Zeroizing::new("synthetic-token".to_owned()),
        }
    }

    #[tokio::test]
    async fn fresh_draft_credentials_have_unique_ids() {
        let (_directory, owner) = owner_fixture();
        let service = RuntimeService::default();
        let draft_id = Uuid::new_v4();
        let first = owner
            .begin_draft(draft_id, credentials(), &service)
            .await
            .expect("first draft");
        let second = owner
            .begin_draft(draft_id, credentials(), &service)
            .await
            .expect("replacement draft");

        assert_ne!(first.credential_id(), second.credential_id());
        assert_ne!(first.credential_id(), draft_id);
        assert_ne!(second.credential_id(), draft_id);
    }

    #[tokio::test]
    async fn replacing_draft_invalidates_old_token_and_removes_its_transient_credential() {
        let (_directory, owner) = owner_fixture();
        let service = RuntimeService::default();
        let id = Uuid::new_v4();
        let old = owner
            .begin_draft(id, credentials(), &service)
            .await
            .expect("old draft");
        let current = owner
            .begin_draft(id, credentials(), &service)
            .await
            .expect("new draft");

        assert!(!owner.is_current(old).await);
        assert!(owner.is_current(current).await);
        assert_eq!(*service.removed.lock().await, vec![old.credential_id()]);
    }

    #[tokio::test]
    async fn cancelling_stale_draft_leaves_current_draft_untouched() {
        let (_directory, owner) = owner_fixture();
        let service = RuntimeService::default();
        let id = Uuid::new_v4();
        let stale = owner
            .begin_draft(id, credentials(), &service)
            .await
            .expect("old draft");
        let current = owner
            .begin_draft(id, credentials(), &service)
            .await
            .expect("current draft");

        assert!(
            !owner
                .cancel_draft(stale, &service)
                .await
                .expect("stale cancellation")
        );
        assert!(owner.is_current(current).await);
        assert_eq!(*service.removed.lock().await, vec![stale.credential_id()]);
    }

    #[tokio::test]
    async fn cancelling_current_draft_removes_only_its_credential_and_is_idempotent() {
        let (_directory, owner) = owner_fixture();
        let service = RuntimeService::default();
        let current_id = Uuid::new_v4();
        let other_id = Uuid::new_v4();
        let current = owner
            .begin_draft(current_id, credentials(), &service)
            .await
            .expect("current draft");
        let other = owner
            .begin_draft(other_id, credentials(), &service)
            .await
            .expect("other draft");

        assert!(
            owner
                .cancel_draft(current, &service)
                .await
                .expect("cancellation")
        );
        assert!(
            !owner
                .cancel_draft(current, &service)
                .await
                .expect("idempotent cancellation")
        );
        assert!(!owner.is_current(current).await);
        assert!(owner.is_current(other).await);
        assert_eq!(*service.removed.lock().await, vec![current.credential_id()]);
    }

    #[tokio::test]
    async fn supply_failure_does_not_leave_a_current_draft() {
        let (_directory, owner) = owner_fixture();
        let service = RuntimeService {
            supply_fails: true,
            ..RuntimeService::default()
        };
        let id = Uuid::new_v4();

        assert!(
            owner
                .begin_draft(id, credentials(), &service)
                .await
                .is_err()
        );
        assert!(owner.state.lock().await.drafts.is_empty());
    }

    #[test]
    fn stored_secret_round_trips_each_supported_provider() {
        let cases = [
            (
                MessagingCredentials::Email {
                    username: Zeroizing::new("fixture@example.invalid".to_owned()),
                    password: Zeroizing::new("synthetic-email-secret".to_owned()),
                },
                0,
            ),
            (
                MessagingCredentials::Slack {
                    app_token: Zeroizing::new("synthetic-app-token".to_owned()),
                    bot_token: Zeroizing::new("synthetic-bot-token".to_owned()),
                },
                1,
            ),
            (
                MessagingCredentials::Telegram {
                    token: Zeroizing::new("synthetic-telegram-token".to_owned()),
                },
                2,
            ),
        ];

        for (credentials, provider) in cases {
            let encoded = StoredSecret::encode(&credentials).expect("encoding fixture credentials");
            let json = std::str::from_utf8(&encoded).expect("JSON encoding is UTF-8");
            assert!(json.contains(match provider {
                0 => "Email",
                1 => "Slack",
                _ => "Telegram",
            }));
            let decoded = StoredSecret::decode(&encoded).expect("decoding fixture credentials");
            match (credentials, decoded) {
                (
                    MessagingCredentials::Email {
                        username: a,
                        password: b,
                    },
                    MessagingCredentials::Email {
                        username: x,
                        password: y,
                    },
                ) => assert_eq!((&*a, &*b), (&*x, &*y)),
                (
                    MessagingCredentials::Slack {
                        app_token: a,
                        bot_token: b,
                    },
                    MessagingCredentials::Slack {
                        app_token: x,
                        bot_token: y,
                    },
                ) => assert_eq!((&*a, &*b), (&*x, &*y)),
                (MessagingCredentials::Telegram { token: a }, MessagingCredentials::Telegram { token: x }) => {
                    assert_eq!(&*a, &*x)
                }
                _ => panic!("provider variant changed during round trip"),
            }
        }
    }

    #[test]
    fn malformed_or_unknown_secret_payloads_fail_closed() {
        assert!(StoredSecret::decode(br#"{"provider":"Unknown","token":"fixture"}"#).is_err());
        assert!(StoredSecret::decode(br#"{"provider":"Telegram","token":"fixture","extra":true}"#).is_err());
    }

    #[test]
    fn credential_error_debug_never_includes_source_details() {
        let error = MessagingCredentialsError::Storage(KeyringError::NoEntry);
        let mut debug = String::new();
        std::fmt::write(&mut debug, format_args!("{error:?}")).unwrap();
        assert_eq!(debug, "Storage");
        assert!(!debug.contains("synthetic"));
    }

    #[test]
    fn credential_error_display_and_debug_redact_typed_source_details() {
        let error = MessagingCredentialsError::Canonicalize(std::io::Error::other("synthetic-path-detail"));
        let mut debug = String::new();
        std::fmt::write(&mut debug, format_args!("{error:?}")).unwrap();
        assert_eq!(
            error.to_string(),
            "Secure credential storage is unavailable on this device."
        );
        assert_eq!(debug, "Canonicalize");
        assert!(!error.to_string().contains("synthetic-path-detail"));
        assert!(!debug.contains("synthetic-path-detail"));
    }
}
