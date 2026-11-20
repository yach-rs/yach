mod actor;
mod domain;
mod handle;
mod identity;
mod messages;
mod policy;
mod types;

pub use domain::{GateDomain, GateSudoService};
pub use messages::{
    ApproveInput, CastUserVoteInput, EvaluateGateInput, GateBroadcast, ListDecisionsInput, ListUnlockCandidatesInput,
    OverrideGateInput, RecordReviewVoteInput, ValidatePolicySelectionInput, dispatch_validate_policy_selection,
    gate_operation_descriptors_with_root_error,
};
pub(crate) use messages::{ListRolesInput, ReadGateProgressInput, dispatch_list_roles, dispatch_read_gate_progress};
pub use policy::{GateIdentity, GatePolicySelection, RoleScope};
pub use types::{
    ApprovalBasis, DecisionKind, DecisionSigner, GateDecision, GateError, GateEvaluation, GateOpening, GateProgress,
    GateVote, OpeningBasis, StageOutcomeEvidence, StageRunBasis, VoteDecision,
};

const INSERT_DECISION_SQL: &str = include_str!("queries/insert_decision.sql");
const LIST_DECISIONS_SQL: &str = include_str!("queries/list_decisions.sql");

#[cfg(test)]
type TestArc<T> = std::sync::Arc<T>;

#[cfg(test)]
pub(super) fn unavailable_test_service() -> TestArc<dyn GateSudoService> {
    use self::domain::GateSudoServiceImpl;

    let (service, receiver) = GateSudoServiceImpl::channel(1);
    drop(receiver);
    service
}
