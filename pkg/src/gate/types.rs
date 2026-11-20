use std::time::{SystemTime, UNIX_EPOCH};

use aves::auth::AvesAuthError;
use aves::bus::DispatchContextError;
use aves::flow::{FlowExecutionId, FlowId};
use aves::runtime::GeneratedCallError;
use aves::utils::database::DatabaseError;
use corv::DiscussError;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use super::policy::{GateIdentity, GatePolicySelection, PolicyEvidence, RoleScope, RuleEvidence};
use crate::application_ui::labels::gate as labels;

/// A configured role and its current members.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GateRole {
    pub id: String,
    pub scope: RoleScope,
    pub name: String,
    pub members: Vec<GateIdentity>,
    pub built_in: bool,
}

/// A read-only view of an instance's current or frozen progress.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GateProgress {
    pub selection: GatePolicySelection,
    pub run: StageRunBasis,
    pub evaluation: GateEvaluation,
    pub rules: Vec<RuleEvidence>,
    pub votes: Vec<GateVote>,
    pub opening: Option<GateOpening>,
}

impl GateProgress {
    /// Returns the execution when this gate belongs to a flow run.
    pub fn execution_id(&self) -> Option<FlowExecutionId> {
        match self.run {
            StageRunBasis::Execution { execution_id, .. } => Some(execution_id),
            StageRunBasis::Conversation => None,
        }
    }
}

/// The work underlying a stage gate.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum StageRunBasis {
    /// A stage backed by a flow execution.
    Execution {
        #[schemars(with = "String")]
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    },
    /// A stage backed by the ticket conversation, without a flow.
    Conversation,
}

/// Ticket-owned evidence supplied to Gate for a single stage execution.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StageOutcomeEvidence {
    pub ticket_id: String,
    pub stage_number: u32,
    pub run: StageRunBasis,
    pub flow_completed: bool,
}

/// Evaluation result for a gate under its rule and recorded history.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum GateEvaluation {
    Open,
    WaitingForWork,
    WaitingForApproval,
    /// The selected policy cannot currently be satisfied.
    Blocked,
}

/// Origin of a locally recorded gate decision, not a cryptographic signature.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum DecisionSigner {
    User,
    Agent,
}

/// A reviewer's vote.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum VoteDecision {
    Yes,
    No,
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

/// Durable attributed vote for one execution.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GateVote {
    pub vote_id: String,
    pub ticket_id: String,
    pub stage_number: u32,
    pub execution_id: FlowExecutionId,
    pub identity: GateIdentity,
    pub decision: VoteDecision,
    pub reason: Option<String>,
    pub discuss_session_id: Option<String>,
    pub node_execution_id: Option<String>,
    pub request_correlation: Option<String>,
    pub recorded_at: i64,
}

/// Attribution resolved by the Gate adapter.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct VoteAttribution {
    pub discuss_session_id: String,
    pub agent_provider: String,
    pub agent_name: String,
    pub node_execution_id: Option<String>,
}

/// Durable opening basis.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum OpeningBasis {
    Quorum,
    Override,
    UserOpen,
    Historical,
}

/// Frozen evidence for a gate opening.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum OpeningEvidence {
    Quorum { policy: PolicyEvidence },
    UserOpen { decision_id: String },
    Override { decision_id: String },
    Historical { provenance: String },
}

/// The first durable opening of a ticket stage gate.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GateOpening {
    pub ticket_id: String,
    pub stage_number: u32,
    pub basis: OpeningBasis,
    pub opened_at: i64,
    pub execution_id: Option<FlowExecutionId>,
    pub evidence: OpeningEvidence,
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
    /// JSON data could not be encoded or decoded.
    #[error("{}", labels::GATE_JSON_FAILED)]
    #[specta(skip)]
    Decode(#[from] serde_json::Error),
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
    /// An opened gate no longer accepts votes.
    #[error("{}", labels::GATE_ALREADY_OPEN)]
    GateAlreadyOpen,
    #[error("{}", labels::GATE_AGENT_NOT_AUTHORIZED)]
    AgentNotAuthorized,
    /// The requested role does not exist.
    #[error("{}", labels::GATE_UNKNOWN_ROLE)]
    UnknownRole,
    /// Built-in human roles cannot be modified.
    #[error("{}", labels::GATE_BUILT_IN_ROLE)]
    BuiltInRole,
    /// A required role or agent field is empty.
    #[error("{}", labels::GATE_INVALID_ROLE_INPUT)]
    InvalidRoleInput,
    /// A policy identifier or threshold is invalid.
    #[error("{}", labels::GATE_INVALID_POLICY_INPUT)]
    InvalidPolicyInput,
    /// The requested policy does not exist.
    #[error("{}", labels::GATE_UNKNOWN_POLICY)]
    UnknownPolicy,
    /// The policy and role or project scopes do not match.
    #[error("{}", labels::GATE_SCOPE_MISMATCH)]
    ScopeMismatch,
    /// Conversation stages cannot use quorum policies.
    #[error("{}", labels::GATE_CONVERSATION_QUORUM)]
    ConversationQuorum,
    /// The acting identity could not be resolved.
    #[error("{}", labels::GATE_IDENTITY_UNRESOLVED)]
    IdentityUnresolved,
    /// The identity service could not resolve the reviewer.
    #[error("{}", labels::GATE_IDENTITY_RESOLUTION_FAILED)]
    #[specta(skip)]
    IdentityResolution(#[from] DiscussError),
    /// The identity service has not been published.
    #[error("{}", labels::GATE_IDENTITY_SERVICE_UNAVAILABLE)]
    IdentityServiceUnavailable,
    /// The role or policy is still referenced.
    #[error("{}", labels::GATE_IN_USE)]
    InUse,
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
            Self::Decode(_) => "gate_decode",
            Self::DispatchContext(_) | Self::Auth(_) | Self::ChannelSend | Self::ChannelReceive => "infrastructure",
            Self::BasisMismatch => "gate_decision_basis_mismatch",
            Self::BasisExecutionMismatch => "gate_decision_execution_mismatch",
            Self::InvalidStageNumber => "gate_stage_number_invalid",
            Self::Clock => "clock_unavailable",
            Self::StoredDecisionInvalid => "gate_stored_decision_invalid",
            Self::StoredSignerInvalid => "gate_stored_signer_invalid",
            Self::GateAlreadyOpen => "gate_already_open",
            Self::AgentNotAuthorized => "gate_agent_not_authorized",
            Self::UnknownRole => "gate_unknown_role",
            Self::BuiltInRole => "gate_built_in_role",
            Self::InvalidRoleInput => "gate_invalid_role_input",
            Self::InvalidPolicyInput => "gate_invalid_policy_input",
            Self::UnknownPolicy => "gate_unknown_policy",
            Self::ScopeMismatch => "gate_scope_mismatch",
            Self::ConversationQuorum => "gate_conversation_quorum",
            Self::IdentityUnresolved => "gate_identity_unresolved",
            Self::IdentityResolution(_) => "gate_identity_resolution_failed",
            Self::IdentityServiceUnavailable => "gate_identity_service_unavailable",
            Self::InUse => "gate_in_use",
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
