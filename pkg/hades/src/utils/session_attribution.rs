use std::sync::Arc;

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

/// Verified caller identity independent of its stage association.
pub(crate) struct VerifiedIdentity {
    pub(crate) session_id: DiscussSessionId,
    pub(crate) agent_provider: String,
    pub(crate) agent_name: String,
    active_agent: Option<String>,
}

/// Session attribution only. Display labels never establish an agent assignment.
pub(crate) struct VerifiedSession {
    pub(crate) session_id: DiscussSessionId,
    pub(crate) display_label: String,
    pub(crate) active_agent: Option<String>,
    pub(crate) stage: StageOutcome,
}

/// Stage association, including a verified session without a filing stage.
pub(crate) enum StageOutcome {
    Stage { ticket_id: TicketId, stage_number: u32 },
    Absent(UnresolvedSessionClass),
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

fn require_identity_service(
    service: Option<Arc<dyn DiscussIdentityService>>,
) -> Result<Arc<dyn DiscussIdentityService>, SessionBindingError> {
    service.ok_or(SessionBindingError::IdentityUnavailable)
}

/// Require an assigned agent for operations that act under its identity.
pub(crate) async fn resolve_verified_identity(
    projection: AuthProjection,
    identity: &ServiceReader<dyn DiscussIdentityService>,
) -> Result<VerifiedIdentity, SessionBindingError> {
    resolve_caller(projection, identity, false).await
}

/// Resolve the authenticated session even when it runs directly under a provider.
pub(crate) async fn resolve_verified_session(
    projection: AuthProjection,
    identity: &ServiceReader<dyn DiscussIdentityService>,
    stages: &impl StageResolver,
) -> Result<VerifiedSession, SessionBindingError> {
    let caller = resolve_caller(projection, identity, true).await?;
    let stage = resolve_stage_outcome(&caller, stages).await?;
    Ok(VerifiedSession {
        session_id: caller.session_id,
        display_label: caller.agent_name,
        active_agent: caller.active_agent,
        stage,
    })
}

async fn resolve_caller(
    projection: AuthProjection,
    identity: &ServiceReader<dyn DiscussIdentityService>,
    allow_provider_label: bool,
) -> Result<VerifiedIdentity, SessionBindingError> {
    let service = require_identity_service(identity.get())?;
    let resolved = service
        .resolve_session_identity(ResolveSessionIdentityInput {
            issuer: projection.issuer,
            subject: projection.sub,
            allow_provider_label,
        })
        .await
        .map_err(SessionBindingError::IdentityResolution)?;
    reject_flow_node(resolved.node_execution_id.is_some())?;
    Ok(VerifiedIdentity {
        session_id: resolved.discuss_session_id,
        agent_provider: resolved.agent_provider,
        agent_name: resolved.agent_name,
        active_agent: resolved.active_agent,
    })
}

/// Resolve a stage without consuming the verified identity.
async fn resolve_stage_outcome(
    identity: &VerifiedIdentity,
    stages: &impl StageResolver,
) -> Result<StageOutcome, SessionBindingError> {
    Ok(
        match stages
            .resolve_stage(identity.session_id)
            .await
            .map_err(SessionBindingError::Resolver)?
        {
            SessionStageResolution::Resolved {
                ticket_id,
                stage_number,
            } => StageOutcome::Stage {
                ticket_id,
                stage_number,
            },
            SessionStageResolution::Absent { class } => StageOutcome::Absent(class),
        },
    )
}

/// Bind an authenticated caller to its verified ticket stage.
pub(crate) async fn resolve_session_binding(
    projection: AuthProjection,
    identity: &ServiceReader<dyn DiscussIdentityService>,
    stages: &impl StageResolver,
) -> Result<SessionBinding, SessionBindingError> {
    let verified = resolve_verified_identity(projection, identity).await?;
    let (ticket_id, stage_number) = match resolve_stage_outcome(&verified, stages).await? {
        StageOutcome::Stage {
            ticket_id,
            stage_number,
        } => (ticket_id, stage_number),
        StageOutcome::Absent(class) => return Err(SessionBindingError::Unresolved(class)),
    };
    Ok(SessionBinding {
        ticket_id,
        stage_number,
        session_id: verified.session_id,
        agent_provider: verified.agent_provider,
        agent_name: verified.agent_name,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use aves::auth::{AuthProjection, MachineIssuerId};
    use aves::flow::NodeExecutionId;
    use aves::runtime::ServiceReader;
    use corv::{
        DiscussError, DiscussIdentityService, DiscussSessionId, ResolveSessionIdentityInput,
        SessionIdentityResolvedOutput,
    };
    use uuid::Uuid;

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
                active_agent: None,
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

    #[tokio::test]
    async fn provider_only_session_can_resolve_its_stage_but_not_act_as_a_named_agent() {
        struct ProviderOnly;

        #[async_trait::async_trait]
        impl DiscussIdentityService for ProviderOnly {
            async fn resolve_session_identity(
                &self,
                input: ResolveSessionIdentityInput,
            ) -> Result<SessionIdentityResolvedOutput, DiscussError> {
                if !input.allow_provider_label {
                    return Err(DiscussError::SessionIdentityUnassigned);
                }
                Ok(SessionIdentityResolvedOutput {
                    discuss_session_id: SESSION.parse().unwrap(),
                    agent_provider: "provider".into(),
                    agent_name: "provider".into(),
                    active_agent: None,
                    node_execution_id: None,
                })
            }
        }

        let reader =
            ServiceReader::from_published_test_service(Arc::new(ProviderOnly) as Arc<dyn DiscussIdentityService>);
        let stages = Stages {
            resolution: SessionStageResolution::Resolved {
                ticket_id: TicketId("ticket".into()),
                stage_number: 1,
            },
            calls: AtomicUsize::new(0),
        };
        let session = super::resolve_verified_session(projection(), &reader, &stages)
            .await
            .unwrap();
        assert_eq!(session.display_label, "provider");
        assert!(matches!(
            session.stage,
            super::StageOutcome::Stage { stage_number: 1, .. }
        ));
        assert!(matches!(
            resolve_session_binding(projection(), &reader, &stages).await,
            Err(SessionBindingError::IdentityResolution(
                DiscussError::SessionIdentityUnassigned
            ))
        ));
        assert_eq!(stages.calls.load(Ordering::SeqCst), 1);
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

    struct CountingIdentity(AtomicUsize);

    #[async_trait::async_trait]
    impl DiscussIdentityService for CountingIdentity {
        async fn resolve_session_identity(
            &self,
            input: ResolveSessionIdentityInput,
        ) -> Result<SessionIdentityResolvedOutput, DiscussError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            assert_eq!(input.subject, "verified-subject");
            Ok(SessionIdentityResolvedOutput {
                active_agent: None,
                discuss_session_id: SESSION.parse().unwrap(),
                agent_provider: "provider".into(),
                agent_name: "agent".into(),
                node_execution_id: None,
            })
        }
    }

    #[tokio::test]
    async fn stage_and_absent_outcomes_keep_the_single_verified_identity() {
        for resolution in [
            SessionStageResolution::Resolved {
                ticket_id: TicketId("ticket".into()),
                stage_number: 3,
            },
            SessionStageResolution::Absent {
                class: UnresolvedSessionClass::Unrecorded,
            },
        ] {
            let service = Arc::new(CountingIdentity(AtomicUsize::new(0)));
            let reader = ServiceReader::from_published_test_service(service.clone() as Arc<dyn DiscussIdentityService>);
            let stages = Stages {
                resolution: resolution.clone(),
                calls: AtomicUsize::new(0),
            };
            let verified = super::resolve_verified_identity(projection(), &reader)
                .await
                .unwrap();
            let outcome = super::resolve_stage_outcome(&verified, &stages)
                .await
                .unwrap();
            match resolution {
                SessionStageResolution::Resolved { .. } => assert!(
                    matches!(outcome, super::StageOutcome::Stage { ticket_id, stage_number: 3 } if ticket_id.0 == "ticket")
                ),
                SessionStageResolution::Absent { .. } => assert!(matches!(
                    outcome,
                    super::StageOutcome::Absent(UnresolvedSessionClass::Unrecorded)
                )),
            }
            assert_eq!(verified.session_id.to_string(), SESSION);
            assert_eq!(verified.agent_provider, "provider");
            assert_eq!(verified.agent_name, "agent");
            assert_eq!(service.0.load(Ordering::SeqCst), 1);
            assert_eq!(stages.calls.load(Ordering::SeqCst), 1);
        }
    }

    struct FailingStages;

    #[async_trait::async_trait]
    impl StageResolver for FailingStages {
        async fn resolve_stage(&self, _: DiscussSessionId) -> Result<SessionStageResolution, TicketError> {
            Err(TicketError::NotFound)
        }
    }

    #[tokio::test]
    async fn resolver_failure_is_preserved_by_both_entry_points() {
        let verified = super::resolve_verified_identity(projection(), &identity(false))
            .await
            .unwrap();
        assert!(matches!(
            super::resolve_stage_outcome(&verified, &FailingStages).await,
            Err(SessionBindingError::Resolver(TicketError::NotFound))
        ));
        assert!(matches!(
            resolve_session_binding(projection(), &identity(false), &FailingStages).await,
            Err(SessionBindingError::Resolver(TicketError::NotFound))
        ));
    }

    struct FlowNodeIdentity;

    #[async_trait::async_trait]
    impl DiscussIdentityService for FlowNodeIdentity {
        async fn resolve_session_identity(
            &self,
            _: ResolveSessionIdentityInput,
        ) -> Result<SessionIdentityResolvedOutput, DiscussError> {
            Ok(SessionIdentityResolvedOutput {
                active_agent: None,
                discuss_session_id: SESSION.parse().unwrap(),
                agent_provider: "provider".into(),
                agent_name: "agent".into(),
                node_execution_id: Some(NodeExecutionId(Uuid::nil())),
            })
        }
    }

    #[tokio::test]
    async fn flow_node_binding_is_rejected_before_stage_lookup() {
        let reader =
            ServiceReader::from_published_test_service(Arc::new(FlowNodeIdentity) as Arc<dyn DiscussIdentityService>);
        let stages = Stages {
            resolution: SessionStageResolution::Resolved {
                ticket_id: TicketId("ticket".into()),
                stage_number: 1,
            },
            calls: AtomicUsize::new(0),
        };
        assert!(matches!(
            resolve_session_binding(projection(), &reader, &stages).await,
            Err(SessionBindingError::Unresolved(
                UnresolvedSessionClass::ReviewerFlowAgent
            ))
        ));
        assert_eq!(stages.calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn missing_identity_service_is_unavailable() {
        assert!(matches!(
            super::require_identity_service(None),
            Err(SessionBindingError::IdentityUnavailable)
        ));
    }
}
