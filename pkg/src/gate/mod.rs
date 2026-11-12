mod actor;
mod domain;
mod handle;
mod messages;
mod types;

pub use domain::{GateDomain, GateSudoService};
pub use messages::{
    ApproveInput, DeclineInput, EvaluateGateInput, GateBroadcast, ListDecisionsInput, ListUnlockCandidatesInput,
    OverrideGateInput, gate_operation_descriptors_with_root_error,
};
pub use types::{
    ApprovalBasis, DecisionKind, DecisionSigner, GateDecision, GateError, GateEvaluation, GateRule,
    StageOutcomeEvidence,
};

const INSERT_DECISION_SQL: &str = include_str!("queries/insert_decision.sql");
const LIST_DECISIONS_SQL: &str = include_str!("queries/list_decisions.sql");
const EVALUATE_DECISIONS_SQL: &str = include_str!("queries/evaluate_decisions.sql");

#[cfg(test)]
type TestArc<T> = std::sync::Arc<T>;

#[cfg(test)]
pub(super) fn unavailable_test_service() -> TestArc<dyn GateSudoService> {
    use self::domain::GateSudoServiceImpl;

    let (service, receiver) = GateSudoServiceImpl::channel(1);
    drop(receiver);
    service
}
