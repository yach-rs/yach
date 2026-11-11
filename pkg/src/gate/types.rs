use std::time::{SystemTime, UNIX_EPOCH};

use aves::auth::AvesAuthError;
use aves::bus::DispatchContextError;
use aves::flow::FlowExecutionId;
use aves::runtime::GeneratedCallError;
use aves::utils::database::DatabaseError;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::application_ui::labels::gate as labels;

/// Policy applied to one flow-and-gate stage pair.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum GateRule {
    /// The gate opens when the associated flow completes.
    FlowCompletes,
    /// The gate opens after flow completion and user approval.
    FlowCompletesWithApproval,
}

/// Ticket-owned evidence supplied to Gate for a single stage execution.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StageOutcomeEvidence {
    pub ticket_id: String,
    pub stage_number: u32,
    pub execution_id: FlowExecutionId,
    pub flow_completed: bool,
}

/// Evaluation result for a gate under its rule and recorded history.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum GateEvaluation {
    Open,
    WaitingForWork,
    WaitingForApproval,
}

/// User decision signer; unsigned values are retained for the initial release.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum DecisionSigner {
    User,
    Unsigned,
}

/// Persisted decision kind, kept distinct for future signing and history.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum DecisionKind {
    Approval,
    Decline,
    Override,
}

/// Execution-specific basis composed by Ticket after terminal verification.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalBasis {
    pub ticket_id: String,
    pub stage_number: u32,
    pub execution_id: FlowExecutionId,
}

/// Durable record of one user gate decision.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GateDecision {
    pub id: String,
    pub ticket_id: String,
    pub stage_number: u32,
    pub kind: DecisionKind,
    pub signer: DecisionSigner,
    pub basis: Option<ApprovalBasis>,
    pub recorded_at: i64,
}

/// Typed Gate storage, dispatch, and decision validation failures.
#[derive(Debug, Error, specta::Type)]
pub enum GateError {
    #[error("{}", labels::GATE_DATABASE_FAILED)]
    #[specta(skip)]
    Database(#[from] DatabaseError),
    #[error("{}", labels::GATE_QUERY_FAILED)]
    #[specta(skip)]
    Query(#[from] turso::Error),
    #[error("{}", labels::GATE_DISPATCH_CONTEXT_INVALID)]
    #[specta(skip)]
    DispatchContext(#[from] DispatchContextError),
    #[error("{}", labels::GATE_AUTHENTICATION_FAILED)]
    #[specta(skip)]
    Auth(#[from] AvesAuthError),
    #[error("{}", labels::GATE_CHANNEL_SEND_FAILED)]
    ChannelSend,
    #[error("{}", labels::GATE_CHANNEL_RECEIVE_FAILED)]
    ChannelReceive,
    #[error("{}", labels::GATE_DECISION_BASIS_MISMATCH)]
    BasisMismatch,
    #[error("{}", labels::GATE_DECISION_EXECUTION_MISMATCH)]
    BasisExecutionMismatch,
    #[error("{}", labels::GATE_STAGE_NUMBER_INVALID)]
    InvalidStageNumber,
    #[error("{}", labels::GATE_CLOCK_UNAVAILABLE)]
    Clock,
    #[error("{}", labels::GATE_STORED_DECISION_INVALID)]
    StoredDecisionInvalid,
    #[error("{}", labels::GATE_STORED_SIGNER_INVALID)]
    StoredSignerInvalid,
    #[error("{}", labels::gate_unexpected_response(.expected, .actual))]
    UnexpectedResponse { expected: String, actual: String },
}

impl rspc::Error for GateError {
    fn into_procedure_error(self) -> rspc::ProcedureError {
        rspc::ProcedureError::Resolver(rspc::ResolverError::new(self.to_string(), Some(self)))
    }
}

impl GateError {
    /// Stable client-facing error code for Gate bus failures.
    pub(crate) fn rpc_code(&self) -> &'static str {
        match self {
            Self::Database(_) | Self::Query(_) => "database",
            Self::DispatchContext(_) | Self::Auth(_) | Self::ChannelSend | Self::ChannelReceive => "infrastructure",
            Self::BasisMismatch => "gate_decision_basis_mismatch",
            Self::BasisExecutionMismatch => "gate_decision_execution_mismatch",
            Self::InvalidStageNumber => "gate_stage_number_invalid",
            Self::Clock => "clock_unavailable",
            Self::StoredDecisionInvalid => "gate_stored_decision_invalid",
            Self::StoredSignerInvalid => "gate_stored_signer_invalid",
            Self::UnexpectedResponse { .. } => "unexpected_response",
        }
    }
}

impl From<GeneratedCallError<GateError>> for GateError {
    fn from(error: GeneratedCallError<GateError>) -> Self {
        match error {
            GeneratedCallError::DomainError(error) => error,
            GeneratedCallError::Authentication(error) => error.into(),
            GeneratedCallError::InputClosed => Self::ChannelSend,
            GeneratedCallError::ReplyDropped => Self::ChannelReceive,
            GeneratedCallError::UnexpectedResponse { expected, actual } => Self::UnexpectedResponse {
                expected: expected.to_owned(),
                actual: actual.to_owned(),
            },
        }
    }
}

pub(super) fn decision_id() -> String {
    Uuid::new_v4().to_string()
}

pub(super) fn recorded_at() -> Result<i64, GateError> {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| GateError::Clock)?
        .as_secs();
    i64::try_from(seconds).map_err(|_| GateError::Clock)
}

pub(super) fn encode_stage(stage_number: u32) -> Result<i64, GateError> {
    if stage_number == 0 {
        return Err(GateError::InvalidStageNumber);
    }
    Ok(i64::from(stage_number))
}

pub(super) fn decode_stage(stage_number: i64) -> Result<u32, GateError> {
    u32::try_from(stage_number)
        .ok()
        .filter(|stage| *stage > 0)
        .ok_or(GateError::InvalidStageNumber)
}
