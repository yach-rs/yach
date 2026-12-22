//! Resolve host-owned conversations without deciding their provider or launch state locally.

use corv::DiscussSessionId;
use hades::user::WorkshopRoom;
use hermes::{Call, CallError, CallSuccess, HostBinding, PipeClient, ScopeSelection};

use crate::common::{HostReason, HostStatus};

/// The caller sets Loading before awaiting and retains successful sessions for their host.
pub(crate) type SessionResult = Result<DiscussSessionId, HostStatus>;

/// Ensure and launch the project's Sonya conversation on the captured host.
pub(crate) async fn project_session(client: &PipeClient, binding: &HostBinding, project_id: String) -> SessionResult {
    ensure_scope(client, binding, ScopeSelection::Project { project_id }).await
}

/// Ensure and launch the application Sonya conversation on the captured host.
pub(crate) async fn application_session(client: &PipeClient, binding: &HostBinding) -> SessionResult {
    ensure_scope(client, binding, ScopeSelection::Application).await
}

async fn ensure_scope(client: &PipeClient, binding: &HostBinding, scope: ScopeSelection) -> SessionResult {
    require_support(client, binding).await?;
    match client
        .request_bound(binding, Call::EnsureScopeSession { scope })
        .await
    {
        Ok(CallSuccess::ScopeSession { session }) => Ok(session),
        Ok(_) => Err(HostStatus::ErrorWithRetry(HostReason::HostError)),
        Err(error) => Err(status(error)),
    }
}

/// Open the named room's researcher; retain the answer only for the captured host.
pub(crate) async fn researcher_session(
    client: &PipeClient,
    binding: &HostBinding,
    room: WorkshopRoom,
) -> SessionResult {
    require_support(client, binding).await?;
    match client
        .request_bound(binding, Call::OpenResearcherSession { room })
        .await
    {
        Ok(CallSuccess::ResearcherSession { session }) => Ok(session),
        Ok(_) => Err(HostStatus::ErrorWithRetry(HostReason::HostError)),
        Err(error) => Err(status(error)),
    }
}

async fn require_support(client: &PipeClient, binding: &HostBinding) -> Result<(), HostStatus> {
    if client.proven_binding().as_ref() != Some(binding) {
        return Err(HostStatus::ErrorWithRetry(HostReason::StaleGeneration));
    }
    let support = client.discover_features().await;
    if client.proven_binding().as_ref() != Some(binding) {
        return Err(HostStatus::ErrorWithRetry(HostReason::StaleGeneration));
    }
    match support {
        Ok(features) if features.scope_sessions => Ok(()),
        Ok(_) => Err(HostStatus::Unavailable(HostReason::Unsupported)),
        Err(error) => Err(status(error)),
    }
}

fn status(error: CallError) -> HostStatus {
    match error {
        CallError::Unsupported => HostStatus::Unavailable(HostReason::Unsupported),
        CallError::SupportUnknown => HostStatus::Unavailable(HostReason::SupportUnknown),
        CallError::OutcomeUnknown => HostStatus::OutcomeUnknown,
        CallError::NotAuthorized => HostStatus::ErrorWithRetry(HostReason::NotAuthorized),
        CallError::StaleGeneration => HostStatus::ErrorWithRetry(HostReason::StaleGeneration),
        CallError::TransportUnavailable | CallError::NotReady => {
            HostStatus::ErrorWithRetry(HostReason::TransportUnavailable)
        }
        CallError::Capacity => HostStatus::ErrorWithRetry(HostReason::Capacity),
        CallError::Host => HostStatus::ErrorWithRetry(HostReason::HostError),
    }
}
