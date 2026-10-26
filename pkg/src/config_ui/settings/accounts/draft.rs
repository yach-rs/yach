use std::sync::Arc;

use aves::bus::BusRpcContext;
use tokio::runtime::Handle;
use tyto::{
    ConnectionRecord, ConnectionTransport, EditConnection, MessagingCredentials as TytoCredentials, MessagingError,
    MessagingRuntimeService, NewConnection, TestConnectionInput, dispatch_test_connection,
};
use uuid::Uuid;

use crate::application_runtime::{CredentialDraft, CredentialOwner, MessagingCredentialsError};

/// UI identity combining the owner-issued credential UUID with this flow's monotonic revision.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct DraftIdentity {
    pub credential_id: Uuid,
    pub revision: u64,
}

/// Revision-tagged probe identity, invalidated whenever proposed transport changes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct ProbeIdentity {
    pub credential_id: Uuid,
    pub draft_revision: Option<u64>,
    pub transport_revision: u64,
}

/// Serializes draft operations on Tokio and delegates credential lifecycle to the runtime owner.
/// Call asynchronous operations from the supplied Tokio runtime, never GPUI's foreground executor.
pub(super) struct DraftController {
    runtime: Handle,
    owner: Arc<CredentialOwner>,
    service: Arc<dyn MessagingRuntimeService>,
    context: BusRpcContext,
    current: Option<(DraftIdentity, CredentialDraft)>,
    revision: u64,
    transport_revision: u64,
}

impl DraftController {
    pub(super) fn new(
        runtime: Handle,
        owner: Arc<CredentialOwner>,
        service: Arc<dyn MessagingRuntimeService>,
        context: BusRpcContext,
    ) -> Self {
        Self {
            runtime,
            owner,
            service,
            context,
            current: None,
            revision: 0,
            transport_revision: 0,
        }
    }

    pub(super) async fn begin(
        &mut self,
        credentials: TytoCredentials,
    ) -> Result<DraftIdentity, MessagingCredentialsError> {
        if let Some((identity, token)) = self.current {
            self.owner
                .cancel_draft(token, self.service.as_ref())
                .await?;
            self.current = None;
            debug_assert_eq!(identity.credential_id, token.credential_id());
        }
        self.revision = self
            .revision
            .checked_add(1)
            .ok_or(MessagingCredentialsError::OperationUnavailable)?;
        let id = Uuid::new_v4();
        let token = self
            .owner
            .begin_draft(id, credentials, self.service.as_ref())
            .await?;
        let identity = DraftIdentity {
            credential_id: token.credential_id(),
            revision: self.revision,
        };
        self.current = Some((identity, token));
        Ok(identity)
    }

    pub(super) fn current_token(&self, identity: DraftIdentity) -> Option<CredentialDraft> {
        self.current
            .filter(|(current, _)| *current == identity)
            .map(|(_, token)| token)
    }

    pub(super) async fn probe(
        &self,
        identity: ProbeIdentity,
        transport: ConnectionTransport,
    ) -> Result<bool, MessagingCredentialsError> {
        if !self.probe_is_current(identity) {
            return Ok(false);
        }
        let Some(revision) = identity.draft_revision else {
            return Ok(false);
        };
        let Some(token) = self.current_token(DraftIdentity {
            credential_id: identity.credential_id,
            revision,
        }) else {
            return Ok(false);
        };
        let result = self.owner.test_draft(&self.context, token, transport).await;
        if !self.probe_is_current(identity) {
            return Ok(false);
        }
        result
    }

    pub(super) fn next_probe(&mut self, identity: DraftIdentity) -> Option<ProbeIdentity> {
        self.current_token(identity)?;
        let revision = self.next_transport_revision()?;
        Some(ProbeIdentity {
            credential_id: identity.credential_id,
            draft_revision: Some(identity.revision),
            transport_revision: revision,
        })
    }

    /// Starts a guarded test for a persisted credential without creating a replacement draft.
    pub(super) fn next_existing_probe(&mut self, connection: &ConnectionRecord) -> Option<ProbeIdentity> {
        let revision = self.next_transport_revision()?;
        Some(ProbeIdentity {
            credential_id: connection.credential_id.0,
            draft_revision: None,
            transport_revision: revision,
        })
    }

    fn next_transport_revision(&mut self) -> Option<u64> {
        self.transport_revision = self.transport_revision.checked_add(1)?;
        Some(self.transport_revision)
    }

    pub(super) fn probe_is_current(&self, identity: ProbeIdentity) -> bool {
        self.transport_revision == identity.transport_revision
            && identity.draft_revision.is_none_or(|revision| {
                self.current.is_some_and(|(draft, _)| {
                    draft.credential_id == identity.credential_id && draft.revision == revision
                })
            })
    }

    /// Checks a persisted credential directly without replacing or removing it.
    pub(super) async fn probe_existing(
        &self,
        identity: ProbeIdentity,
        connection: &ConnectionRecord,
        transport: ConnectionTransport,
    ) -> Result<bool, MessagingError> {
        if identity.credential_id != connection.credential_id.0 || !self.probe_is_current(identity) {
            return Ok(false);
        }
        let result = dispatch_test_connection(
            &self.context,
            TestConnectionInput {
                transport,
                credential_id: connection.credential_id,
            },
        )
        .await;
        if !self.probe_is_current(identity) {
            return Ok(false);
        }
        result.map(|_| true)
    }

    pub(super) async fn save_new(
        &mut self,
        identity: DraftIdentity,
        input: NewConnection,
    ) -> Result<ConnectionRecord, MessagingCredentialsError> {
        let token = self
            .current_token(identity)
            .ok_or(MessagingCredentialsError::OperationUnavailable)?;
        let result = self
            .owner
            .save_new(&self.context, self.service.as_ref(), token, input)
            .await;
        if result.is_ok() {
            self.current = None;
        }
        result
    }

    pub(super) async fn save_edit(
        &mut self,
        previous: &ConnectionRecord,
        replacement: Option<DraftIdentity>,
        input: EditConnection,
    ) -> Result<ConnectionRecord, MessagingCredentialsError> {
        let token = replacement
            .map(|identity| {
                self.current_token(identity)
                    .ok_or(MessagingCredentialsError::OperationUnavailable)
            })
            .transpose()?;
        let result = self
            .owner
            .save_edit(&self.context, self.service.as_ref(), previous, token, input)
            .await;
        if result.is_ok() && replacement.is_some() {
            self.current = None;
        }
        result
    }

    pub(super) async fn delete_connection(&self, previous: &ConnectionRecord) -> Result<(), MessagingCredentialsError> {
        self.owner
            .delete_connection(&self.context, self.service.as_ref(), previous)
            .await
    }

    pub(super) fn cancel(&mut self, identity: DraftIdentity) {
        let Some(token) = self.current_token(identity) else {
            return;
        };
        self.current = None;
        let owner = Arc::clone(&self.owner);
        let service = Arc::clone(&self.service);
        self.runtime.spawn(async move {
            let _ = owner.cancel_draft(token, service.as_ref()).await;
        });
    }

    /// Completes owner cleanup before a retained setup form is dismissed.
    pub(super) async fn cancel_and_wait(&mut self, identity: DraftIdentity) {
        let Some(token) = self.current_token(identity) else {
            return;
        };
        self.current = None;
        let _ = self.owner.cancel_draft(token, self.service.as_ref()).await;
    }

    /// Cancels whichever draft belongs to this form, including a probe not yet reported to GPUI.
    pub(super) async fn cancel_current_and_wait(&mut self) {
        if let Some((identity, _)) = self.current {
            self.cancel_and_wait(identity).await;
        }
    }

    pub(super) fn abandon(&mut self) {
        if let Some((identity, _)) = self.current {
            self.cancel(identity);
        }
    }
}

impl Drop for DraftController {
    fn drop(&mut self) {
        self.abandon();
    }
}
