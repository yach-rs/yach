use aves::auth::AuthProjection;
use aves::bus::BusRpcContext;
use aves::runtime::ServiceReader;
use corv::{DiscussError, DiscussIdentityService, DiscussSessionId, ResolveSessionIdentityInput};
use serde::{Deserialize, Serialize};

use crate::ticket::{
    ResolveSessionStageInput, SessionStageResolution, TicketError, TicketId, dispatch_resolve_session_stage,
};

/// Session classes that cannot be resolved to a filing stage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum UnresolvedSessionClass {
    ReviewerFlowAgent,
    WorkshopResearcher,
    ProjectOrApplicationSonya,
    TicketSonyaOutsideConversation,
    /// Ad-hoc chats, delegated-harness subagents and flow agents with no recorded session mapping.
    /// The delegation root files on behalf of delegated-harness subagents.
    Unrecorded,
}

/// A verified session and the ticket stage it belongs to.
pub(crate) struct SessionBinding {
    pub(crate) ticket_id: TicketId,
    pub(crate) stage_number: u32,
    pub(crate) session_id: DiscussSessionId,
    pub(crate) agent_provider: String,
    pub(crate) agent_name: String,
}

/// Failures to bind a verified caller to a ticket stage.
#[derive(Debug)]
pub(crate) enum SessionBindingError {
    IdentityUnavailable,
    IdentityResolution(DiscussError),
    Unresolved(UnresolvedSessionClass),
    Resolver(TicketError),
}

/// Resolves a verified session without depending on Ticket's implementation.
#[async_trait::async_trait]
pub(crate) trait StageResolver: Send + Sync {
    async fn resolve_stage(&self, session_id: DiscussSessionId) -> Result<SessionStageResolution, TicketError>;
}

#[async_trait::async_trait]
impl StageResolver for BusRpcContext {
    async fn resolve_stage(&self, session_id: DiscussSessionId) -> Result<SessionStageResolution, TicketError> {
        Ok(
            dispatch_resolve_session_stage(self, ResolveSessionStageInput { session_id })
                .await?
                .resolution,
        )
    }
}

fn reject_flow_node(is_flow_node: bool) -> Result<(), SessionBindingError> {
    if is_flow_node {
        Err(SessionBindingError::Unresolved(
            UnresolvedSessionClass::ReviewerFlowAgent,
        ))
    } else {
        Ok(())
    }
}

/// Bind an authenticated caller to its verified ticket stage.
pub(crate) async fn resolve_session_binding(
    projection: AuthProjection,
    identity: &ServiceReader<dyn DiscussIdentityService>,
    stages: &impl StageResolver,
) -> Result<SessionBinding, SessionBindingError> {
    let service = identity
        .get()
        .ok_or(SessionBindingError::IdentityUnavailable)?;
    let resolved = service
        .resolve_session_identity(ResolveSessionIdentityInput {
            issuer: projection.issuer,
            subject: projection.sub,
        })
        .await
        .map_err(SessionBindingError::IdentityResolution)?;
    reject_flow_node(resolved.node_execution_id.is_some())?;
    let session_id = resolved.discuss_session_id;
    let (ticket_id, stage_number) = match stages
        .resolve_stage(session_id)
        .await
        .map_err(SessionBindingError::Resolver)?
    {
        SessionStageResolution::Resolved {
            ticket_id,
            stage_number,
        } => (ticket_id, stage_number),
        SessionStageResolution::Absent { class } => return Err(SessionBindingError::Unresolved(class)),
    };
    Ok(SessionBinding {
        ticket_id,
        stage_number,
        session_id,
        agent_provider: resolved.agent_provider,
        agent_name: resolved.agent_name,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use aves::auth::{AuthProjection, MachineIssuerId};
    use aves::runtime::ServiceReader;
    use corv::{
        DiscussError, DiscussIdentityService, DiscussSessionId, ResolveSessionIdentityInput,
        SessionIdentityResolvedOutput,
    };

    use super::{
        SessionBindingError, StageResolver, UnresolvedSessionClass, reject_flow_node, resolve_session_binding,
    };
    use crate::ticket::{SessionStageResolution, TicketError, TicketId};

    const SESSION: &str = "00000000-0000-4000-8000-000000000001";

    struct Identity {
        reject: bool,
    }

    #[async_trait::async_trait]
    impl DiscussIdentityService for Identity {
        async fn resolve_session_identity(
            &self,
            input: ResolveSessionIdentityInput,
        ) -> Result<SessionIdentityResolvedOutput, DiscussError> {
            assert_eq!(input.subject, "verified-subject");
            if self.reject {
                return Err(DiscussError::SessionIdentityUnknown);
            }
            Ok(SessionIdentityResolvedOutput {
                discuss_session_id: SESSION.parse().unwrap(),
                agent_provider: "provider".into(),
                agent_name: "agent".into(),
                node_execution_id: None,
            })
        }
    }

    struct Stages {
        resolution: SessionStageResolution,
        calls: AtomicUsize,
    }

    #[async_trait::async_trait]
    impl StageResolver for Stages {
        async fn resolve_stage(&self, session_id: DiscussSessionId) -> Result<SessionStageResolution, TicketError> {
            assert_eq!(session_id.to_string(), SESSION);
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(self.resolution.clone())
        }
    }

    fn projection() -> AuthProjection {
        AuthProjection::new(
            MachineIssuerId::from(iroh::SecretKey::from_bytes(&[1; 32]).public()),
            "verified-subject".into(),
            Vec::new(),
        )
    }

    fn identity(reject: bool) -> ServiceReader<dyn DiscussIdentityService> {
        ServiceReader::from_published_test_service(Arc::new(Identity { reject }))
    }

    #[test]
    fn flow_node_identity_is_rejected_before_ticket_resolution() {
        assert!(matches!(
            reject_flow_node(true),
            Err(SessionBindingError::Unresolved(
                UnresolvedSessionClass::ReviewerFlowAgent
            ))
        ));
        assert!(reject_flow_node(false).is_ok());
    }

    #[tokio::test]
    async fn absent_session_classes_are_preserved() {
        for class in [
            UnresolvedSessionClass::WorkshopResearcher,
            UnresolvedSessionClass::ProjectOrApplicationSonya,
        ] {
            let stages = Stages {
                resolution: SessionStageResolution::Absent { class },
                calls: AtomicUsize::new(0),
            };
            let result = resolve_session_binding(projection(), &identity(false), &stages).await;
            assert!(matches!(result, Err(SessionBindingError::Unresolved(actual)) if actual == class));
            assert_eq!(stages.calls.load(Ordering::SeqCst), 1);
        }
    }

    #[tokio::test]
    async fn resolved_stage_is_the_only_source_of_ticket_and_filing() {
        let stages = Stages {
            resolution: SessionStageResolution::Resolved {
                ticket_id: TicketId("resolved-ticket".into()),
                stage_number: 7,
            },
            calls: AtomicUsize::new(0),
        };
        let attribution = resolve_session_binding(projection(), &identity(false), &stages)
            .await
            .unwrap();
        assert_eq!(attribution.ticket_id.0, "resolved-ticket");
        assert_eq!(attribution.stage_number, 7);
        assert_eq!(attribution.session_id.to_string(), SESSION);
        assert_eq!(attribution.agent_provider, "provider");
        assert_eq!(attribution.agent_name, "agent");
    }

    #[tokio::test]
    async fn unresolvable_identity_fails_closed_before_ticket_lookup() {
        let stages = Stages {
            resolution: SessionStageResolution::Resolved {
                ticket_id: TicketId("ticket".into()),
                stage_number: 1,
            },
            calls: AtomicUsize::new(0),
        };
        let result = resolve_session_binding(projection(), &identity(true), &stages).await;
        assert!(matches!(
            result,
            Err(SessionBindingError::IdentityResolution(
                DiscussError::SessionIdentityUnknown
            ))
        ));
        assert_eq!(stages.calls.load(Ordering::SeqCst), 0);
    }
}
