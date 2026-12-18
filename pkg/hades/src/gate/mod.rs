mod actor;
mod debate;
mod debate_verify;
mod domain;
mod handle;
mod identity;
mod messages;
mod policy;
mod types;

pub use debate::{
    DebateBackerRecord, DebateBindingLookup, DebateBindingState, DebateBindingView, DebateBindingWrite,
    DebateBlockReason, DebateChildCorrelation, DebateLaunchState, DebateOutcomeKind, DebateOutcomeRecord,
    DebateParticipantBinding,
};
pub use domain::{GateDomain, GateSudoService};
pub use messages::{
    ApproveInput, CastUserVoteInput, DebateBindingForRoomReadOutput, DebateBindingReadOutput,
    DebateBindingRecordedOutput, DebateVerifiedOutput, EvaluateGateInput, GateBroadcast, ListDecisionsInput,
    ListUnlockCandidatesInput, OverrideGateInput, ReadDebateBindingForRoomInput, ReadDebateBindingInput,
    RecordDebateBindingInput, RecordReviewVoteInput, ValidatePolicySelectionInput, VerifyDebateInput,
    dispatch_validate_policy_selection, gate_operation_descriptors_with_root_error,
};
pub use messages::{
    ListPoliciesInput, ListRolesInput, ReadGateProgressInput, dispatch_list_policies, dispatch_list_roles,
    dispatch_read_gate_progress,
};
#[cfg(test)]
pub(crate) use policy::QuorumRule;
pub(crate) use policy::{CombinationMode, QuorumPolicy};
pub use policy::{GateIdentity, GatePolicySelection, RoleScope};
pub use types::{
    ApprovalBasis, DebateRoomEvidence, DecisionKind, DecisionSigner, FrozenMember, FrozenRole, FrozenRoster,
    GateDecision, GateError, GateEvaluation, GateOpening, GateProgress, GateVote, OpeningBasis, OpeningEvidence,
    StageOutcomeEvidence, StageRunBasis, VoteDecision,
};

const INSERT_DECISION_SQL: &str = include_str!("queries/insert_decision.sql");
const LIST_DECISIONS_SQL: &str = include_str!("queries/list_decisions.sql");

#[cfg(any(test, feature = "test-support"))]
type TestArc<T> = std::sync::Arc<T>;

#[cfg(any(test, feature = "test-support"))]
pub fn unavailable_test_service() -> TestArc<dyn GateSudoService> {
    use self::domain::GateSudoServiceImpl;

    let (service, receiver) = GateSudoServiceImpl::channel(1);
    drop(receiver);
    service
}
