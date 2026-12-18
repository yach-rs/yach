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

use super::debate::{DebateBackerRecord, DebateBindingState, DebateChildCorrelation, DebateParticipantBinding};
use super::policy::{GateIdentity, GatePolicySelection, PolicyEvidence, QuorumPolicy, RoleScope, RuleEvidence};

/// The identities and role scopes frozen for a gate debate.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FrozenRoster {
    pub members: Vec<FrozenMember>,
    pub roles: Vec<FrozenRole>,
}

/// One participant and the roles it held when the debate was reserved.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FrozenMember {
    pub identity: GateIdentity,
    pub role_ids: Vec<String>,
    pub label: String,
}

/// The scope of a role at debate reservation.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FrozenRole {
    pub role_id: String,
    pub scope: RoleScope,
}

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
        let StageRunBasis::Execution { execution_id, .. } = self.run;
        Some(execution_id)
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
    Quorum {
        policy: PolicyEvidence,
    },
    /// The bound room's accepted proposal and its frozen authority.
    Debate {
        policy: Box<QuorumPolicy>,
        roster: FrozenRoster,
        participants: Vec<DebateParticipantBinding>,
        correlation: DebateChildCorrelation,
        room_id: String,
        proposal_id: String,
        answer: String,
        backers: Vec<DebateBackerRecord>,
    },
    UserOpen {
        decision_id: String,
    },
    Override {
        decision_id: String,
    },
    Historical {
        provenance: String,
    },
}

/// Whether terminal evidence is stored for a bound room.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DebateRoomEvidence {
    pub evidence_stored: bool,
    pub state: DebateBindingState,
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
    #[error("Could not open Gate storage.")]
    #[specta(skip)]
    Database(#[from] DatabaseError),
    #[error("Could not read or write gate decisions.")]
    #[specta(skip)]
    Query(#[from] turso::Error),
    /// JSON data could not be encoded or decoded.
    #[error("Could not process Gate data.")]
    #[specta(skip)]
    Decode(#[from] serde_json::Error),
    #[error("The Gate request context is invalid.")]
    #[specta(skip)]
    DispatchContext(#[from] DispatchContextError),
    #[error("Gate request authentication failed.")]
    #[specta(skip)]
    Auth(#[from] AvesAuthError),
    #[error("Could not deliver the Gate request.")]
    ChannelSend,
    #[error("Could not receive the Gate response.")]
    ChannelReceive,
    #[error("The approval basis does not match this ticket phase.")]
    BasisMismatch,
    #[error("The recorded approval belongs to a different phase execution.")]
    BasisExecutionMismatch,
    #[error("The gate phase number must be positive.")]
    InvalidStageNumber,
    #[error("Could not read the system clock for the gate decision.")]
    Clock,
    #[error("Gate storage contains an unknown decision kind.")]
    StoredDecisionInvalid,
    #[error("Gate storage contains an unknown signer.")]
    StoredSignerInvalid,
    /// An opened gate no longer accepts votes.
    #[error("This gate is already open.")]
    GateAlreadyOpen,
    /// Quorum decisions are made in their debate, not the legacy vote ledger.
    #[error("{}", crate::labels::GATE_QUORUM_VOTE_REFUSED)]
    QuorumVoteRefused,
    #[error("The agent is not authorized to decide this gate.")]
    AgentNotAuthorized,
    /// The requested role does not exist.
    #[error("The gate role does not exist.")]
    UnknownRole,
    /// Built-in human roles cannot be modified.
    #[error("Built-in human roles cannot be modified.")]
    BuiltInRole,
    /// A required role or agent field is empty.
    #[error("Role and agent fields must not be empty.")]
    InvalidRoleInput,
    /// A policy identifier or threshold is invalid.
    #[error("The policy ID and approval thresholds must be valid.")]
    InvalidPolicyInput,
    /// The requested policy does not exist.
    #[error("The gate policy does not exist.")]
    UnknownPolicy,
    /// The policy and role or project scopes do not match.
    #[error("The gate policy scope does not match.")]
    ScopeMismatch,
    /// The acting identity could not be resolved.
    #[error("The gate reviewer identity could not be resolved.")]
    IdentityUnresolved,
    /// The identity service could not resolve the reviewer.
    #[error("Could not resolve the gate reviewer identity.")]
    #[specta(skip)]
    IdentityResolution(#[from] DiscussError),
    /// The identity service has not been published.
    #[error("The gate reviewer identity service is unavailable.")]
    IdentityServiceUnavailable,
    /// The role or policy is still referenced.
    #[error("The gate role or policy is still in use.")]
    InUse,
    #[error("Gate expected {expected}, but received {actual}.")]
    UnexpectedResponse { expected: String, actual: String },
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
            Self::QuorumVoteRefused => "gate_quorum_vote_refused",
            Self::AgentNotAuthorized => "gate_agent_not_authorized",
            Self::UnknownRole => "gate_unknown_role",
            Self::BuiltInRole => "gate_built_in_role",
            Self::InvalidRoleInput => "gate_invalid_role_input",
            Self::InvalidPolicyInput => "gate_invalid_policy_input",
            Self::UnknownPolicy => "gate_unknown_policy",
            Self::ScopeMismatch => "gate_scope_mismatch",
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
