use aves::bus::EventBus;
use aves::config::BootDirectories;
use aves::runtime::{ConstructionFacade, DomainCallbacks, DomainDescriptorFactory, DomainFuture, ServicePublisher};
use aves::utils::errors::SharedInfraError;

use crate::utils::events::YachBroadcast;

use super::handle;
use super::messages::{
    ApproveInput, AssignRoleInput, CastUserVoteInput, DebateBindingForRoomReadOutput, DebateBindingReadOutput,
    DebateBindingRecordedOutput, DebateVerifiedOutput, DeletePolicyInput, DeleteRoleInput, EvaluateGateInput,
    GateBroadcast, GateDecisionRecordedOutput, GateDecisionsListedOutput, GateEvaluatedOutput, GatePolicyDeletedOutput,
    GatePolicyUpsertedOutput, GatePrivilegedApprove, GatePrivilegedAssignRole, GatePrivilegedCastUserVote,
    GatePrivilegedDeletePolicy, GatePrivilegedDeleteRole, GatePrivilegedEvaluateGate, GatePrivilegedListDecisions,
    GatePrivilegedListUnlockCandidates, GatePrivilegedOverrideGate, GatePrivilegedReadDebateBinding,
    GatePrivilegedReadDebateBindingForRoom, GatePrivilegedRecordDebateBinding, GatePrivilegedRecordReviewVote,
    GatePrivilegedUnassignRole, GatePrivilegedUpsertPolicy, GatePrivilegedUpsertRole, GatePrivilegedVerifyDebate,
    GateRequest, GateRequestPayload, GateRoleAssignedOutput, GateRoleDeletedOutput, GateRoleUnassignedOutput,
    GateRoleUpsertedOutput, GateSudoServicePrivilegeMapping, GateVoteRecordedOutput, ListDecisionsInput,
    ListUnlockCandidatesInput, OverrideGateInput, ReadDebateBindingForRoomInput, ReadDebateBindingInput,
    RecordDebateBindingInput, RecordReviewVoteInput, UnassignRoleInput, UnlockCandidatesListedOutput,
    UpsertPolicyInput, UpsertRoleInput, VerifyDebateInput,
};
use super::types::GateError;

/// Marker for Yach's policy-only gate domain.
pub struct GateDomain;

aves::domain! {
    marker GateDomain;

    request GateRequestPayload => GateResponse
    error = GateError
    transport = GateError
    transport_error_path = SharedInfraError
    target = "gate";

    pub service GateSudoService {
        VerifyDebate => DebateVerified,
        ReadDebateBindingForRoom => DebateBindingForRoomRead,
        RecordDebateBinding => DebateBindingRecorded,
        ReadDebateBinding => DebateBindingRead,
        EvaluateGate => GateEvaluated,
        ListDecisions => GateDecisionsListed,
        ListUnlockCandidates => UnlockCandidatesListed,
        Approve => GateDecisionRecorded,
        OverrideGate => GateDecisionRecorded,
        CastUserVote => GateVoteRecorded,
        RecordReviewVote => GateVoteRecorded,
        UpsertRole => GateRoleUpserted,
        DeleteRole => GateRoleDeleted,
        AssignRole => GateRoleAssigned,
        UnassignRole => GateRoleUnassigned,
        UpsertPolicy => GatePolicyUpserted,
        DeletePolicy => GatePolicyDeleted,
    }

    outbound GateBroadcast => GateBroadcast {
        DecisionRecorded { ticket_id, stage_number, decision } => DecisionRecorded { ticket_id, stage_number, decision },
        VoteRecorded { ticket_id, stage_number, vote } => VoteRecorded { ticket_id, stage_number, vote },
        EvaluationChanged { ticket_id, stage_number, execution_id, evaluation } => EvaluationChanged { ticket_id, stage_number, execution_id, evaluation },
    }
}

impl From<SharedInfraError> for GateError {
    fn from(error: SharedInfraError) -> Self {
        match error {
            SharedInfraError::ChannelSend { .. } => Self::ChannelSend,
            SharedInfraError::ChannelRecv { .. }
            | SharedInfraError::OneshotReplyTimeout { .. }
            | SharedInfraError::OneshotReplyMissing { .. } => Self::ChannelReceive,
        }
    }
}

pub(super) use __Gate_generated_routing::GateGeneratedHandler;

impl DomainDescriptorFactory<EventBus<YachBroadcast>> for GateDomain
where
    YachBroadcast: Clone + Send + 'static,
    GateBroadcast: Into<YachBroadcast> + Clone + Send + 'static,
{
    fn callbacks() -> DomainCallbacks<EventBus<YachBroadcast>> {
        fn construct<'facade, 'bus>(
            facade: &'facade mut ConstructionFacade<'bus, EventBus<YachBroadcast>>,
        ) -> DomainFuture<'facade>
        where
            YachBroadcast: Clone + Send + 'static,
            GateBroadcast: Into<YachBroadcast> + Clone + Send + 'static,
        {
            let config_dir = facade
                .reader::<BootDirectories>()
                .get()
                .expect("Config boot directories must be published")
                .data_dir
                .clone();
            let service: ServicePublisher<dyn GateSudoService> = facade.publisher();
            let identity = facade.reader::<dyn corv::DiscussIdentityService>();
            let future = handle::new(facade.bus_mut(), config_dir, service, identity);
            Box::pin(async move {
                let handler = future.await;
                tokio::spawn(async move { handler.run().await });
            })
        }
        DomainCallbacks {
            new: construct,
            start: |_| Box::pin(async {}),
            stop: |_| Box::pin(async {}),
        }
    }
}
