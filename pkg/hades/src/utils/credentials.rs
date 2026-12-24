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
    DeleteConnectionInput, EditConnection, EditHookSource, HookSource, HooksCreateSourceInput, HooksDeleteSourceInput,
    HooksEditSourceInput, HooksError, HooksListSourcesInput, HooksManagementService, HooksRemoveSecretInput,
    HooksSecretService, HooksSupplySecretInput, ListConnectionsInput, MessagingCredentials as TytoCredentials,
    MessagingError, MessagingRuntimeService, NewConnection, NewHookSource, RemoveCredentialInput,
    SupplyCredentialInput, TestConnectionInput, UpdateConnectionInput, dispatch_create_connection,
    dispatch_delete_connection, dispatch_list_connections, dispatch_test_connection, dispatch_update_connection,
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
    /// A webhook operation failed before a source commit was confirmed.
    #[error("The webhook source could not be saved.")]
    HookFailed(#[source] HooksError),
    /// The source commit or cleanup could not be established.
    #[error("The webhook source may have been saved; cleanup could not be verified.")]
    HookPartial(#[source] HooksError),
    /// The source was saved but its old secret could not be cleaned up.
    #[error("Webhook credential cleanup could not be verified.")]
    HookCleanup(#[source] HooksError),
    /// Secret supply failed before source persistence and transient cleanup also failed.
    #[error("The webhook source was not saved, and credential cleanup could not be verified.")]
    HookSupplyCleanup(#[source] HooksError),
    /// The source could not be confirmed deleted.
    #[error("The webhook source deletion could not be confirmed.")]
    HookDelete(#[source] HooksError),
    /// The source was deleted but secret cleanup failed.
    #[error("The webhook source was deleted, but credential cleanup failed.")]
    HookDeleteCleanup(#[source] Box<MessagingCredentialsError>),
    /// Secure storage cleanup failed after a webhook operation.
    #[error("Webhook credential cleanup could not be verified.")]
    HookStorageCleanup(#[source] Box<MessagingCredentialsError>),
    /// The source was saved but secure storage cleanup failed.
    #[error("The webhook source was saved, but old credential cleanup failed.")]
    HookSavedCleanup(#[source] Box<MessagingCredentialsError>),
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
            Self::HookFailed(_) => "HookFailed",
            Self::HookPartial(_) => "HookPartial",
            Self::HookCleanup(_) => "HookCleanup",
            Self::HookSupplyCleanup(_) => "HookSupplyCleanup",
            Self::HookDelete(_) => "HookDelete",
            Self::HookDeleteCleanup(_) => "HookDeleteCleanup",
            Self::HookStorageCleanup(_) => "HookStorageCleanup",
            Self::HookSavedCleanup(_) => "HookSavedCleanup",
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

/// Startup restoration result, identifying each source that failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookSupplyState {
    Supplied {
        sources: Vec<Uuid>,
    },
    Unavailable,
    Partial {
        supplied: Vec<Uuid>,
        failures: Vec<HookSupplyFailure>,
    },
}

/// One source whose secret could not be restored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HookSupplyFailure {
    pub source_id: Uuid,
    pub kind: CredentialSupplyFailureKind,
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
    hook_drafts: HashMap<Uuid, CredentialDraft>,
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
    /// Stages a webhook secret without exposing it to Hooks.
    pub async fn begin_hook_draft(
        &self,
        id: Uuid,
        secret: Zeroizing<String>,
    ) -> Result<CredentialDraft, MessagingCredentialsError> {
        let _operation = self.operations.lock().await;
        if secret.is_empty() {
            return Err(MessagingCredentialsError::OperationUnavailable);
        }
        let token = {
            let mut state = self.state.lock().await;
            state.next_revision = state
                .next_revision
                .checked_add(1)
                .ok_or(MessagingCredentialsError::OperationUnavailable)?;
            CredentialDraft {
                id,
                revision: state.next_revision,
                credential_id: Uuid::new_v4(),
            }
        };
        if let Err(error) = self
            .write_secret(token.credential_id, Zeroizing::new(secret.as_bytes().to_vec()))
            .await
        {
            return match self.delete_secret(token.credential_id).await {
                Ok(_) => Err(error),
                Err(cleanup) => Err(MessagingCredentialsError::HookStorageCleanup(Box::new(cleanup))),
            };
        }
        let old = self.state.lock().await.hook_drafts.get(&id).copied();
        if let Some(old) = old
            && let Err(error) = self.delete_secret(old.credential_id).await
        {
            let _ = self.delete_secret(token.credential_id).await;
            return Err(MessagingCredentialsError::HookStorageCleanup(Box::new(error)));
        }
        self.state.lock().await.hook_drafts.insert(id, token);
        Ok(token)
    }

    /// Cancels only the matching staged generation.
    pub async fn cancel_hook_draft(&self, token: CredentialDraft) -> Result<bool, MessagingCredentialsError> {
        let _operation = self.operations.lock().await;
        if self.state.lock().await.hook_drafts.get(&token.id) != Some(&token) {
            return Ok(false);
        }
        self.delete_secret(token.credential_id).await?;
        self.state.lock().await.hook_drafts.remove(&token.id);
        Ok(true)
    }

    /// Restores source secrets and reports success and failure by source identity.
    pub async fn supply_hooks_startup(
        &self,
        management: Option<Arc<dyn HooksManagementService>>,
        secrets: Option<Arc<dyn HooksSecretService>>,
    ) -> HookSupplyState {
        let _operation = self.operations.lock().await;
        let (Some(management), Some(secrets)) = (management, secrets) else {
            return HookSupplyState::Unavailable;
        };
        let Ok(output) = management.list_sources(HooksListSourcesInput {}).await else {
            return HookSupplyState::Unavailable;
        };
        let mut supplied = Vec::new();
        let mut failures = Vec::new();
        for source in output.sources {
            let result = match Uuid::parse_str(&source.secret_ref) {
                Ok(id) => match self.hook_secret(id).await {
                    Ok(Some(secret)) => secrets
                        .supply_secret(HooksSupplySecretInput {
                            secret_ref: source.secret_ref,
                            secret,
                        })
                        .await
                        .map(|_| ())
                        .map_err(|_| CredentialSupplyFailureKind::Rejected),
                    Ok(None) => Err(CredentialSupplyFailureKind::Missing),
                    Err(_) => Err(CredentialSupplyFailureKind::Invalid),
                },
                Err(_) => Err(CredentialSupplyFailureKind::Invalid),
            };
            match result {
                Ok(()) => supplied.push(source.id.0),
                Err(kind) => failures.push(HookSupplyFailure {
                    source_id: source.id.0,
                    kind,
                }),
            }
        }
        if failures.is_empty() {
            HookSupplyState::Supplied { sources: supplied }
        } else {
            HookSupplyState::Partial { supplied, failures }
        }
    }

    /// Commits a new source after supplying its staged secret.
    pub async fn save_hook_new(
        &self,
        management: &dyn HooksManagementService,
        secrets: &dyn HooksSecretService,
        token: CredentialDraft,
        mut input: NewHookSource,
    ) -> Result<HookSource, MessagingCredentialsError> {
        let _operation = self.operations.lock().await;
        self.prepare_hook(token, secrets).await?;
        input.secret_ref = token.credential_id.to_string();
        match management
            .create_source(HooksCreateSourceInput { input })
            .await
        {
            Ok(output) => {
                self.state.lock().await.hook_drafts.remove(&token.id);
                Ok(output.source)
            }
            Err(error) => {
                self.compensate_hook(token, management, secrets, error)
                    .await
            }
        }
    }

    /// Commits source edits, retaining the old secret when no draft is supplied.
    pub async fn save_hook_edit(
        &self,
        management: &dyn HooksManagementService,
        secrets: &dyn HooksSecretService,
        previous: &HookSource,
        token: Option<CredentialDraft>,
        mut input: EditHookSource,
    ) -> Result<HookSource, MessagingCredentialsError> {
        let _operation = self.operations.lock().await;
        if let Some(token) = token {
            self.prepare_hook(token, secrets).await?;
            input.secret_ref = token.credential_id.to_string();
        } else {
            input.secret_ref = previous.secret_ref.clone();
        }
        match management
            .edit_source(HooksEditSourceInput { id: previous.id, input })
            .await
        {
            Ok(output) => {
                if let Some(token) = token {
                    self.state.lock().await.hook_drafts.remove(&token.id);
                    self.cleanup_hook(&previous.secret_ref, management, secrets)
                        .await
                        .map_err(|error| MessagingCredentialsError::HookSavedCleanup(Box::new(error)))?;
                }
                Ok(output.source)
            }
            Err(error) => match token {
                Some(token) => {
                    self.compensate_hook(token, management, secrets, error)
                        .await
                }
                None => Err(MessagingCredentialsError::HookPartial(error)),
            },
        }
    }

    /// Deletes a source before cleaning up its unreferenced secret.
    pub async fn delete_hook_source(
        &self,
        management: &dyn HooksManagementService,
        secrets: &dyn HooksSecretService,
        source: &HookSource,
    ) -> Result<(), MessagingCredentialsError> {
        let _operation = self.operations.lock().await;
        management
            .delete_source(HooksDeleteSourceInput { id: source.id })
            .await
            .map_err(MessagingCredentialsError::HookDelete)?;
        self.cleanup_hook(&source.secret_ref, management, secrets)
            .await
            .map(|_| ())
            .map_err(|error| MessagingCredentialsError::HookDeleteCleanup(Box::new(error)))
    }

    async fn hook_secret(&self, id: Uuid) -> Result<Option<Zeroizing<String>>, MessagingCredentialsError> {
        self.read_secret(id)
            .await?
            .map(|bytes| {
                let value = std::str::from_utf8(&bytes).map_err(|_| MessagingCredentialsError::OperationUnavailable)?;
                if value.is_empty() {
                    return Err(MessagingCredentialsError::OperationUnavailable);
                }
                Ok(Zeroizing::new(value.to_owned()))
            })
            .transpose()
    }

    async fn prepare_hook(
        &self,
        token: CredentialDraft,
        secrets: &dyn HooksSecretService,
    ) -> Result<(), MessagingCredentialsError> {
        if self.state.lock().await.hook_drafts.get(&token.id) != Some(&token) {
            return Err(MessagingCredentialsError::OperationUnavailable);
        }
        let secret = match self.hook_secret(token.credential_id).await {
            Ok(Some(secret)) => secret,
            result => {
                self.delete_secret(token.credential_id).await?;
                self.state.lock().await.hook_drafts.remove(&token.id);
                return Err(result
                    .err()
                    .unwrap_or(MessagingCredentialsError::OperationUnavailable));
            }
        };
        if let Err(error) = secrets
            .supply_secret(HooksSupplySecretInput {
                secret_ref: token.credential_id.to_string(),
                secret,
            })
            .await
        {
            let removed = secrets
                .remove_secret(HooksRemoveSecretInput {
                    secret_ref: token.credential_id.to_string(),
                })
                .await;
            let deleted = self.delete_secret(token.credential_id).await;
            if deleted.is_ok() {
                self.state.lock().await.hook_drafts.remove(&token.id);
            }
            return match (removed, deleted) {
                (Ok(_), Ok(_)) => Err(MessagingCredentialsError::HookFailed(error)),
                (Err(cleanup), _) => Err(MessagingCredentialsError::HookSupplyCleanup(cleanup)),
                (_, Err(cleanup)) => Err(MessagingCredentialsError::HookStorageCleanup(Box::new(cleanup))),
            };
        }
        Ok(())
    }

    async fn compensate_hook(
        &self,
        token: CredentialDraft,
        management: &dyn HooksManagementService,
        secrets: &dyn HooksSecretService,
        source: HooksError,
    ) -> Result<HookSource, MessagingCredentialsError> {
        let reference = token.credential_id.to_string();
        let result = self.cleanup_hook(&reference, management, secrets).await;
        self.state.lock().await.hook_drafts.remove(&token.id);
        match result {
            Ok(true) => Err(MessagingCredentialsError::HookFailed(source)),
            _ => Err(MessagingCredentialsError::HookPartial(source)),
        }
    }

    /// Returns false if another source still uses the reference.
    async fn cleanup_hook(
        &self,
        reference: &str,
        management: &dyn HooksManagementService,
        secrets: &dyn HooksSecretService,
    ) -> Result<bool, MessagingCredentialsError> {
        let sources = management
            .list_sources(HooksListSourcesInput {})
            .await
            .map_err(MessagingCredentialsError::HookCleanup)?;
        if sources
            .sources
            .iter()
            .any(|source| source.secret_ref == reference)
        {
            return Ok(false);
        }
        let id = Uuid::parse_str(reference).map_err(|_| MessagingCredentialsError::OperationUnavailable)?;
        secrets
            .remove_secret(HooksRemoveSecretInput {
                secret_ref: reference.to_owned(),
            })
            .await
            .map_err(MessagingCredentialsError::HookCleanup)?;
        self.delete_secret(id).await?;
        Ok(true)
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
    struct HookSecrets {
        supplied: tokio::sync::Mutex<Vec<String>>,
        removed: tokio::sync::Mutex<Vec<String>>,
        supply_fails: bool,
        remove_fails: bool,
        reject_ref: Option<String>,
    }

    impl tyto::HooksSecretService for HookSecrets {
        fn supply_secret<'life0, 'async_trait>(
            &'life0 self,
            input: tyto::HooksSupplySecretInput,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<Output = Result<tyto::HooksSuccessOutput, tyto::HooksError>>
                    + Send
                    + 'async_trait,
            >,
        >
        where
            'life0: 'async_trait,
            Self: 'async_trait,
        {
            Box::pin(async move {
                let rejected = self.reject_ref.as_ref() == Some(&input.secret_ref);
                self.supplied.lock().await.push(input.secret_ref);
                if self.supply_fails || rejected {
                    Err(tyto::HooksError::Store)
                } else {
                    Ok(tyto::HooksSuccessOutput {})
                }
            })
        }

        fn remove_secret<'life0, 'async_trait>(
            &'life0 self,
            input: tyto::HooksRemoveSecretInput,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<Output = Result<tyto::HooksSuccessOutput, tyto::HooksError>>
                    + Send
                    + 'async_trait,
            >,
        >
        where
            'life0: 'async_trait,
            Self: 'async_trait,
        {
            Box::pin(async move {
                self.removed.lock().await.push(input.secret_ref);
                if self.remove_fails {
                    Err(tyto::HooksError::Store)
                } else {
                    Ok(tyto::HooksSuccessOutput {})
                }
            })
        }
    }

    #[derive(Default)]
    struct HookManagement {
        sources: tokio::sync::Mutex<Vec<tyto::HookSource>>,
        fail_commit: bool,
        commit_then_fail: bool,
        fail_list: bool,
        check_old_at_commit: Option<super::KeyringStore>,
    }

    macro_rules! unused_hook_method {
        ($name:ident, $input:ty, $output:ty) => {
            fn $name<'life0, 'async_trait>(
                &'life0 self,
                _input: $input,
            ) -> std::pin::Pin<
                Box<dyn std::future::Future<Output = Result<$output, tyto::HooksError>> + Send + 'async_trait>,
            >
            where
                'life0: 'async_trait,
                Self: 'async_trait,
            {
                Box::pin(async move { panic!("unexpected management operation") })
            }
        };
    }

    impl tyto::HooksManagementService for HookManagement {
        fn list_sources<'life0, 'async_trait>(
            &'life0 self,
            _: tyto::HooksListSourcesInput,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<Output = Result<tyto::HooksSourcesOutput, tyto::HooksError>>
                    + Send
                    + 'async_trait,
            >,
        >
        where
            'life0: 'async_trait,
            Self: 'async_trait,
        {
            Box::pin(async move {
                if self.fail_list {
                    return Err(tyto::HooksError::Store);
                }
                Ok(tyto::HooksSourcesOutput {
                    sources: self.sources.lock().await.clone(),
                })
            })
        }
        fn create_source<'life0, 'async_trait>(
            &'life0 self,
            input: tyto::HooksCreateSourceInput,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<Output = Result<tyto::HooksSourceOutput, tyto::HooksError>>
                    + Send
                    + 'async_trait,
            >,
        >
        where
            'life0: 'async_trait,
            Self: 'async_trait,
        {
            Box::pin(async move {
                if self.fail_commit {
                    return Err(tyto::HooksError::Store);
                }
                let i = input.input;
                let source = tyto::HookSource {
                    id: aves::utils::uuid::SpectaUuid(Uuid::new_v4()),
                    display_name: i.display_name,
                    provider: i.provider,
                    repository: i.repository,
                    event_filter: i.event_filter,
                    enabled: i.enabled,
                    secret_ref: i.secret_ref,
                    version: 1,
                };
                self.sources.lock().await.push(source.clone());
                if self.commit_then_fail {
                    Err(tyto::HooksError::Store)
                } else {
                    Ok(tyto::HooksSourceOutput { source })
                }
            })
        }
        fn edit_source<'life0, 'async_trait>(
            &'life0 self,
            input: tyto::HooksEditSourceInput,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<Output = Result<tyto::HooksSourceOutput, tyto::HooksError>>
                    + Send
                    + 'async_trait,
            >,
        >
        where
            'life0: 'async_trait,
            Self: 'async_trait,
        {
            Box::pin(async move {
                if self.fail_commit {
                    return Err(tyto::HooksError::Store);
                }
                let mut sources = self.sources.lock().await;
                let source = sources.iter_mut().find(|s| s.id == input.id).unwrap();
                if let Some(store) = &self.check_old_at_commit {
                    assert!(
                        store
                            .read(Uuid::parse_str(&source.secret_ref).unwrap())
                            .unwrap()
                            .is_some()
                    );
                }
                let i = input.input;
                source.display_name = i.display_name;
                source.provider = i.provider;
                source.repository = i.repository;
                source.event_filter = i.event_filter;
                source.secret_ref = i.secret_ref;
                let source = source.clone();
                if self.commit_then_fail {
                    Err(tyto::HooksError::Store)
                } else {
                    Ok(tyto::HooksSourceOutput { source })
                }
            })
        }
        fn delete_source<'life0, 'async_trait>(
            &'life0 self,
            input: tyto::HooksDeleteSourceInput,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<Output = Result<tyto::HooksSuccessOutput, tyto::HooksError>>
                    + Send
                    + 'async_trait,
            >,
        >
        where
            'life0: 'async_trait,
            Self: 'async_trait,
        {
            Box::pin(async move {
                self.sources.lock().await.retain(|s| s.id != input.id);
                Ok(tyto::HooksSuccessOutput {})
            })
        }
        unused_hook_method!(enable_source, tyto::HooksEnableSourceInput, tyto::HooksSuccessOutput);
        unused_hook_method!(disable_source, tyto::HooksDisableSourceInput, tyto::HooksSuccessOutput);
        unused_hook_method!(read_endpoint, tyto::HooksReadEndpointInput, tyto::HooksEndpointOutput);
        unused_hook_method!(set_endpoint, tyto::HooksSetEndpointInput, tyto::HooksSuccessOutput);
        unused_hook_method!(clear_endpoint, tyto::HooksClearEndpointInput, tyto::HooksSuccessOutput);
        unused_hook_method!(
            discover_sources,
            tyto::HooksDiscoverSourcesInput,
            tyto::HooksDiscoveryOutput
        );
        unused_hook_method!(lookup_source, tyto::HooksLookupSourceInput, tyto::HooksLookupOutput);
        unused_hook_method!(take_receipts, tyto::HooksTakeReceiptsInput, tyto::HooksReceiptsOutput);
    }

    fn hook_input() -> tyto::NewHookSource {
        tyto::NewHookSource {
            display_name: "example".into(),
            provider: tyto::HookProvider::GitHub,
            repository: "owner/repo".into(),
            event_filter: tyto::HookEventFilter {
                kinds: vec![tyto::HookEventKind::PullRequestOpened],
            },
            enabled: true,
            secret_ref: String::new(),
        }
    }

    fn hook_edit(source: &tyto::HookSource) -> tyto::EditHookSource {
        tyto::EditHookSource {
            display_name: source.display_name.clone(),
            provider: source.provider,
            repository: source.repository.clone(),
            event_filter: source.event_filter.clone(),
            secret_ref: String::new(),
        }
    }

    fn hook_owner() -> (TempDir, CredentialOwner) {
        let directory = tempfile::tempdir().unwrap();
        let owner =
            CredentialOwner::with_store(directory.path(), Some(keyring_core::mock::Store::new().unwrap())).unwrap();
        (directory, owner)
    }

    async fn create_hook(
        owner: &CredentialOwner,
        management: &HookManagement,
        secrets: &HookSecrets,
    ) -> tyto::HookSource {
        let draft = owner
            .begin_hook_draft(Uuid::new_v4(), Zeroizing::new("secret".into()))
            .await
            .unwrap();
        owner
            .save_hook_new(management, secrets, draft, hook_input())
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn hook_draft_and_supply_failure_do_not_commit() {
        let (_dir, owner) = hook_owner();
        let management = HookManagement::default();
        let secrets = HookSecrets {
            supply_fails: true,
            ..Default::default()
        };
        let draft = owner
            .begin_hook_draft(Uuid::new_v4(), Zeroizing::new("secret".into()))
            .await
            .unwrap();
        assert!(secrets.supplied.lock().await.is_empty());
        assert!(matches!(
            owner
                .save_hook_new(&management, &secrets, draft, hook_input())
                .await,
            Err(MessagingCredentialsError::HookFailed(_))
        ));
        assert!(management.sources.lock().await.is_empty());
        assert_eq!(*secrets.removed.lock().await, vec![draft.credential_id().to_string()]);
        assert!(
            owner
                .read_secret(draft.credential_id())
                .await
                .unwrap()
                .is_none()
        );
        let setup_secrets = HookSecrets::default();
        let previous = create_hook(&owner, &management, &setup_secrets).await;
        let draft = owner
            .begin_hook_draft(Uuid::new_v4(), Zeroizing::new("new".into()))
            .await
            .unwrap();
        assert!(matches!(
            owner
                .save_hook_edit(&management, &secrets, &previous, Some(draft), hook_edit(&previous))
                .await,
            Err(MessagingCredentialsError::HookFailed(_))
        ));
        assert_eq!(*management.sources.lock().await, vec![previous.clone()]);
        assert!(
            owner
                .read_secret(draft.credential_id())
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            owner
                .read_secret(Uuid::parse_str(&previous.secret_ref).unwrap())
                .await
                .unwrap()
                .is_some()
        );
        assert!(
            secrets
                .removed
                .lock()
                .await
                .contains(&draft.credential_id().to_string())
        );
    }

    #[tokio::test]
    async fn hook_commit_failure_preserves_previous_and_cleans_new() {
        let (_dir, owner) = hook_owner();
        let secrets = HookSecrets::default();
        let management = HookManagement::default();
        let previous = create_hook(&owner, &management, &secrets).await;
        let failed = HookManagement {
            sources: tokio::sync::Mutex::new(vec![previous.clone()]),
            fail_commit: true,
            ..Default::default()
        };
        let draft = owner
            .begin_hook_draft(Uuid::new_v4(), Zeroizing::new("new".into()))
            .await
            .unwrap();
        assert!(matches!(
            owner
                .save_hook_edit(&failed, &secrets, &previous, Some(draft), hook_edit(&previous))
                .await,
            Err(MessagingCredentialsError::HookFailed(_))
        ));
        assert_eq!(*failed.sources.lock().await, vec![previous.clone()]);
        assert!(
            owner
                .read_secret(draft.credential_id())
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            owner
                .read_secret(Uuid::parse_str(&previous.secret_ref).unwrap())
                .await
                .unwrap()
                .is_some()
        );
        assert!(
            secrets
                .removed
                .lock()
                .await
                .contains(&draft.credential_id().to_string())
        );
        assert!(!secrets.removed.lock().await.contains(&previous.secret_ref));
    }

    #[tokio::test]
    async fn hook_lost_reply_and_failed_listing_keep_new_secret() {
        for lost_reply in [true, false] {
            let (_dir, owner) = hook_owner();
            let secrets = HookSecrets::default();
            let management = HookManagement {
                commit_then_fail: lost_reply,
                fail_commit: !lost_reply,
                fail_list: !lost_reply,
                ..Default::default()
            };
            let draft = owner
                .begin_hook_draft(Uuid::new_v4(), Zeroizing::new("new".into()))
                .await
                .unwrap();
            assert!(matches!(
                owner
                    .save_hook_new(&management, &secrets, draft, hook_input())
                    .await,
                Err(MessagingCredentialsError::HookPartial(_))
            ));
            assert!(
                owner
                    .read_secret(draft.credential_id())
                    .await
                    .unwrap()
                    .is_some()
            );
            assert!(secrets.removed.lock().await.is_empty());
            assert_eq!(management.sources.lock().await.len(), usize::from(lost_reply));
        }
    }

    #[tokio::test]
    async fn hook_replacement_cleanup_respects_sharing_and_failures() {
        for (shared, fail_cleanup) in [(false, false), (true, false), (false, true)] {
            let (_dir, owner) = hook_owner();
            let setup = HookSecrets::default();
            let management = HookManagement {
                check_old_at_commit: Some(owner.store.clone()),
                ..Default::default()
            };
            let previous = create_hook(&owner, &management, &setup).await;
            if shared {
                let mut other = previous.clone();
                other.id = aves::utils::uuid::SpectaUuid(Uuid::new_v4());
                management.sources.lock().await.push(other);
            }
            let secrets = HookSecrets {
                remove_fails: fail_cleanup,
                ..Default::default()
            };
            let draft = owner
                .begin_hook_draft(Uuid::new_v4(), Zeroizing::new("new".into()))
                .await
                .unwrap();
            let result = owner
                .save_hook_edit(&management, &secrets, &previous, Some(draft), hook_edit(&previous))
                .await;
            if fail_cleanup {
                assert!(matches!(result, Err(MessagingCredentialsError::HookSavedCleanup(_))));
            } else {
                assert!(result.is_ok());
            }
            let sources = management.sources.lock().await;
            assert_eq!(sources[0].secret_ref, draft.credential_id().to_string());
            assert!(
                owner
                    .read_secret(draft.credential_id())
                    .await
                    .unwrap()
                    .is_some()
            );
            assert_eq!(
                owner
                    .read_secret(Uuid::parse_str(&previous.secret_ref).unwrap())
                    .await
                    .unwrap()
                    .is_some(),
                shared || fail_cleanup
            );
            assert_eq!(secrets.removed.lock().await.contains(&previous.secret_ref), !shared);
        }
    }

    #[tokio::test]
    async fn hook_edit_without_draft_keeps_reference_without_secret_calls() {
        let (_dir, owner) = hook_owner();
        let management = HookManagement::default();
        let previous = create_hook(&owner, &management, &HookSecrets::default()).await;
        let secrets = HookSecrets::default();
        let edited = owner
            .save_hook_edit(&management, &secrets, &previous, None, hook_edit(&previous))
            .await
            .unwrap();
        assert_eq!(edited.secret_ref, previous.secret_ref);
        assert!(secrets.supplied.lock().await.is_empty());
        assert!(secrets.removed.lock().await.is_empty());
    }

    #[tokio::test]
    async fn hook_delete_removes_only_unshared_secret() {
        for shared in [false, true] {
            let (_dir, owner) = hook_owner();
            let management = HookManagement::default();
            let secrets = HookSecrets::default();
            let source = create_hook(&owner, &management, &secrets).await;
            if shared {
                let mut other = source.clone();
                other.id = aves::utils::uuid::SpectaUuid(Uuid::new_v4());
                management.sources.lock().await.push(other);
            }
            owner
                .delete_hook_source(&management, &secrets, &source)
                .await
                .unwrap();
            assert_eq!(
                owner
                    .read_secret(Uuid::parse_str(&source.secret_ref).unwrap())
                    .await
                    .unwrap()
                    .is_some(),
                shared
            );
            assert_eq!(secrets.removed.lock().await.contains(&source.secret_ref), !shared);
        }
    }

    #[tokio::test]
    async fn hook_startup_reports_restored_missing_and_rejected_by_source() {
        use super::{CredentialSupplyFailureKind, HookSupplyFailure, HookSupplyState};
        use std::sync::Arc;
        let (_dir, owner) = hook_owner();
        let management = Arc::new(HookManagement::default());
        let setup = HookSecrets::default();
        let restored = create_hook(&owner, &management, &setup).await;
        let missing = create_hook(&owner, &management, &setup).await;
        let rejected = create_hook(&owner, &management, &setup).await;
        owner
            .delete_secret(Uuid::parse_str(&missing.secret_ref).unwrap())
            .await
            .unwrap();
        let secrets = Arc::new(HookSecrets {
            reject_ref: Some(rejected.secret_ref.clone()),
            ..Default::default()
        });
        assert_eq!(
            owner
                .supply_hooks_startup(Some(management), Some(secrets))
                .await,
            HookSupplyState::Partial {
                supplied: vec![restored.id.0],
                failures: vec![
                    HookSupplyFailure {
                        source_id: missing.id.0,
                        kind: CredentialSupplyFailureKind::Missing
                    },
                    HookSupplyFailure {
                        source_id: rejected.id.0,
                        kind: CredentialSupplyFailureKind::Rejected
                    },
                ],
            }
        );
    }

    #[tokio::test]
    async fn failed_hook_supply_cleans_staged_secret_without_touching_a_source() {
        let directory = tempfile::tempdir().unwrap();
        let store = keyring_core::mock::Store::new().unwrap();
        let owner = CredentialOwner::with_store(directory.path(), Some(store)).unwrap();
        let secrets = HookSecrets {
            supply_fails: true,
            ..HookSecrets::default()
        };
        let draft = owner
            .begin_hook_draft(Uuid::new_v4(), Zeroizing::new("secret".into()))
            .await
            .unwrap();
        assert!(secrets.supplied.lock().await.is_empty());
        assert!(matches!(
            owner.prepare_hook(draft, &secrets).await,
            Err(MessagingCredentialsError::HookFailed(_))
        ));
        assert_eq!(*secrets.removed.lock().await, vec![draft.credential_id().to_string()]);
        assert!(
            owner
                .read_secret(draft.credential_id())
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn failed_hook_supply_and_removal_report_unconfirmed_cleanup() {
        let directory = tempfile::tempdir().unwrap();
        let store = keyring_core::mock::Store::new().unwrap();
        let owner = CredentialOwner::with_store(directory.path(), Some(store)).unwrap();
        let secrets = HookSecrets {
            supply_fails: true,
            remove_fails: true,
            ..HookSecrets::default()
        };
        let draft = owner
            .begin_hook_draft(Uuid::new_v4(), Zeroizing::new("secret".into()))
            .await
            .unwrap();
        let error = owner.prepare_hook(draft, &secrets).await.unwrap_err();
        assert!(matches!(error, MessagingCredentialsError::HookSupplyCleanup(_)));
        assert!(error.to_string().contains("not saved"));
        assert!(
            owner
                .read_secret(draft.credential_id())
                .await
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn mock_keyring_reuses_entries_by_service_and_user() {
        let directory = tempfile::tempdir().unwrap();
        let store = keyring_core::mock::Store::new().unwrap();
        let owner = CredentialOwner::with_store(directory.path(), Some(store)).unwrap();
        let id = Uuid::new_v4();
        owner.store.write(id, b"synthetic secret").unwrap();
        let actual = owner.store.read(id).unwrap().unwrap();
        assert_eq!(&**actual, b"synthetic secret");
        assert!(owner.store.delete(id).unwrap());
        assert!(owner.store.read(id).unwrap().is_none());
    }

    #[test]
    fn hook_errors_redact_source_details() {
        let hook_error = || tyto::HooksError::BusDispatch {
            message: "sensitive-source-detail".into(),
        };
        let errors = [
            MessagingCredentialsError::HookFailed(hook_error()),
            MessagingCredentialsError::HookPartial(hook_error()),
            MessagingCredentialsError::HookCleanup(hook_error()),
            MessagingCredentialsError::HookSupplyCleanup(hook_error()),
            MessagingCredentialsError::HookDelete(hook_error()),
            MessagingCredentialsError::HookDeleteCleanup(Box::new(
                MessagingCredentialsError::HookCleanup(hook_error()),
            )),
            MessagingCredentialsError::HookSavedCleanup(Box::new(MessagingCredentialsError::HookCleanup(hook_error()))),
            MessagingCredentialsError::HookStorageCleanup(Box::new(MessagingCredentialsError::HookCleanup(
                hook_error(),
            ))),
        ];
        for error in errors {
            assert!(!error.to_string().contains("sensitive-source-detail"));
            let mut debug = String::new();
            std::fmt::write(&mut debug, format_args!("{error:?}")).unwrap();
            assert!(!debug.contains("sensitive-source-detail"));
        }
    }

    #[tokio::test]
    async fn hook_draft_cancel_is_generation_safe() {
        let directory = tempfile::tempdir().unwrap();
        let store = keyring_core::mock::Store::new().unwrap();
        let owner = CredentialOwner::with_store(directory.path(), Some(store)).unwrap();
        let id = Uuid::new_v4();
        let first = owner
            .begin_hook_draft(id, Zeroizing::new("first".into()))
            .await
            .unwrap();
        let second = owner
            .begin_hook_draft(id, Zeroizing::new("second".into()))
            .await
            .unwrap();
        assert!(!owner.cancel_hook_draft(first).await.unwrap());
        assert!(
            owner
                .read_secret(first.credential_id())
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            owner
                .read_secret(second.credential_id())
                .await
                .unwrap()
                .is_some()
        );
        assert!(owner.cancel_hook_draft(second).await.unwrap());
        assert!(
            owner
                .read_secret(second.credential_id())
                .await
                .unwrap()
                .is_none()
        );
    }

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
