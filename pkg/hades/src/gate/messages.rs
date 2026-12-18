use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

use aves::bus::BusRpcContext;
use aves::flow::FlowExecutionId;

use super::debate::{DebateBindingLookup, DebateBindingView, DebateBindingWrite};
use super::domain::GateDomain;
use super::policy::{CombinationMode, GatePolicySelection, QuorumPolicy, QuorumRule, RoleScope};
use super::types::{
    ApprovalBasis, DebateRoomEvidence, GateDecision, GateError, GateEvaluation, GateOpening, GateProgress, GateRole,
    GateVote, StageOutcomeEvidence, VoteAttribution, VoteDecision,
};

/// Gate actor request routed over the application bus.
pub struct GateRequest {
    pub payload: GateRequestPayload,
    pub reply_to: oneshot::Sender<Result<GateResponse, GateError>>,
}

/// Gate policy queries and privileged user decisions.
#[aves::bus_requests(
    marker = GateDomain,
    context = BusRpcContext,
    root_error = GateError,
    domain_error = GateError
)]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum GateRequestPayload {
    /// Verify only the durable evidence bound to this execution.
    #[privileged(reason = "Debate verification is internal gate authority")]
    #[serde(skip)]
    VerifyDebate {
        ticket_id: String,
        stage_number: u32,
        execution_id: FlowExecutionId,
    },
    /// Read the binding status for a room.
    #[privileged(reason = "Debate binding status is internal gate state")]
    #[serde(skip)]
    ReadDebateBindingForRoom { room_id: String },
    #[privileged(reason = "Debate bindings are internal gate authority")]
    #[serde(skip)]
    RecordDebateBinding {
        ticket_id: String,
        stage_number: u32,
        execution_id: FlowExecutionId,
        write: DebateBindingWrite,
    },
    #[privileged(reason = "Debate bindings are internal gate state")]
    #[serde(skip)]
    ReadDebateBinding { by: DebateBindingLookup },
    #[operation(name = "castAgentVote", kind = "mutation", response = GateVoteRecordedOutput, response_variant = "GateVoteRecorded")]
    CastAgentVote {
        ticket_id: String,
        stage_number: u32,
        execution_id: FlowExecutionId,
        decision: VoteDecision,
        reason: Option<String>,
    },
    #[serde(skip)]
    AttributedAgentVote {
        ticket_id: String,
        stage_number: u32,
        execution_id: FlowExecutionId,
        decision: VoteDecision,
        reason: Option<String>,
        attribution: VoteAttribution,
    },
    #[privileged(reason = "User gate votes are user-only gate authority")]
    #[serde(skip)]
    CastUserVote {
        ticket_id: String,
        stage_number: u32,
        execution_id: FlowExecutionId,
        decision: VoteDecision,
        reason: Option<String>,
    },
    #[privileged(reason = "Message-derived reviewer decisions must come from Ticket's verified request correlation")]
    #[serde(skip)]
    RecordReviewVote {
        ticket_id: String,
        stage_number: u32,
        execution_id: FlowExecutionId,
        decision: VoteDecision,
        request_correlation: String,
        decided_at: i64,
    },
    #[privileged(reason = "Gate evaluation is internal ticket policy")]
    #[serde(skip)]
    EvaluateGate {
        project_id: String,
        selection: GatePolicySelection,
        evidence: StageOutcomeEvidence,
    },
    #[privileged(reason = "Gate decision history is internal ticket state")]
    #[serde(skip)]
    ListDecisions { ticket_id: String, stage_number: u32 },
    #[privileged(reason = "User reconciles onboarding from durable gate decisions")]
    #[serde(skip)]
    ListUnlockCandidates { after: i64 },
    #[privileged(reason = "User approval decisions are internal gate authority")]
    #[serde(skip)]
    Approve {
        ticket_id: String,
        stage_number: u32,
        basis: ApprovalBasis,
    },
    #[privileged(reason = "User override decisions are internal gate authority")]
    #[serde(skip)]
    OverrideGate { ticket_id: String, stage_number: u32 },
    #[privileged(reason = "Gate role membership is user-only gate authority")]
    #[serde(skip)]
    UpsertRole {
        scope: RoleScope,
        role_id: String,
        name: String,
    },
    #[privileged(reason = "Gate role membership is user-only gate authority")]
    #[serde(skip)]
    DeleteRole { role_id: String },
    #[privileged(reason = "Gate role membership is user-only gate authority")]
    #[serde(skip)]
    AssignRole {
        role_id: String,
        agent_provider: String,
        agent_name: String,
    },
    #[privileged(reason = "Gate role membership is user-only gate authority")]
    #[serde(skip)]
    UnassignRole {
        role_id: String,
        agent_provider: String,
        agent_name: String,
    },
    #[privileged(reason = "Gate quorum policies are user-only gate authority")]
    #[serde(skip)]
    UpsertPolicy {
        policy_id: String,
        scope: RoleScope,
        mode: CombinationMode,
        rules: Vec<QuorumRule>,
    },
    #[privileged(reason = "Gate quorum policies are user-only gate authority")]
    #[serde(skip)]
    DeletePolicy { policy_id: String },
    #[operation(name = "listRoles", kind = "query", response = GateRolesListedOutput, response_variant = "GateRolesListed")]
    ListRoles { scope: RoleScope },
    #[operation(name = "listPolicies", kind = "query", response = GatePoliciesListedOutput, response_variant = "GatePoliciesListed")]
    ListPolicies { scope: RoleScope },
    #[operation(name = "validatePolicySelection", kind = "query", response = PolicySelectionValidOutput, response_variant = "PolicySelectionValid")]
    ValidatePolicySelection {
        project_id: String,
        selection: GatePolicySelection,
    },
    #[operation(name = "readGateProgress", kind = "query", response = GateProgressReadOutput, response_variant = "GateProgressRead")]
    ReadGateProgress { ticket_id: String, stage_number: u32 },
}

#[expect(
    clippy::disallowed_macros,
    reason = "Aves-generated protocol diagnostics use format!"
)]
mod responses {
    use super::super::types::DecisionKind;
    use super::DebateBindingView;
    use super::{
        DebateRoomEvidence, GateDecision, GateEvaluation, GateOpening, GateProgress, GateRole, GateVote, QuorumPolicy,
    };
    use serde::{Deserialize, Serialize};

    /// Responses to Gate actor requests.
    #[aves::bus_responses]
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub enum GateResponse {
        DebateVerified {
            evaluation: GateEvaluation,
        },
        DebateBindingForRoomRead {
            binding: Option<DebateRoomEvidence>,
        },
        DebateBindingRecorded {
            binding: DebateBindingView,
        },
        DebateBindingRead {
            binding: Option<DebateBindingView>,
        },
        GateEvaluated {
            evaluation: GateEvaluation,
        },
        GateDecisionsListed {
            decisions: Vec<GateDecision>,
            opening: Option<GateOpening>,
            counted_votes: Vec<GateVote>,
        },
        GateVoteRecorded {
            vote: GateVote,
        },
        GateRoleUpserted {
            role: GateRole,
        },
        GateRoleDeleted {
            role_id: String,
        },
        GateRoleAssigned {
            role_id: String,
            agent_provider: String,
            agent_name: String,
        },
        GateRoleUnassigned {
            role_id: String,
            agent_provider: String,
            agent_name: String,
        },
        GatePolicyUpserted {
            policy: QuorumPolicy,
        },
        GatePolicyDeleted {
            policy_id: String,
        },
        GateRolesListed {
            roles: Vec<GateRole>,
        },
        GatePoliciesListed {
            policies: Vec<QuorumPolicy>,
        },
        PolicySelectionValid {},
        GateProgressRead {
            progress: Option<GateProgress>,
        },
        GateDecisionRecorded {
            decision: GateDecision,
        },
        UnlockCandidatesListed {
            candidates: Vec<(i64, String, u32, DecisionKind)>,
        },
    }
}

pub use responses::{
    DebateBindingForRoomReadOutput, DebateBindingReadOutput, DebateBindingRecordedOutput, DebateVerifiedOutput,
    GateDecisionRecordedOutput, GateDecisionsListedOutput, GateEvaluatedOutput, GatePoliciesListedOutput,
    GatePolicyDeletedOutput, GatePolicyUpsertedOutput, GateProgressReadOutput, GateResponse, GateRoleAssignedOutput,
    GateRoleDeletedOutput, GateRoleUnassignedOutput, GateRoleUpsertedOutput, GateRolesListedOutput,
    GateVoteRecordedOutput, PolicySelectionValidOutput, UnlockCandidatesListedOutput,
};

/// Outbound-only Gate domain events.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum GateBroadcast {
    DecisionRecorded {
        ticket_id: String,
        stage_number: u32,
        decision: GateDecision,
    },
    VoteRecorded {
        ticket_id: String,
        stage_number: u32,
        vote: GateVote,
    },
    EvaluationChanged {
        ticket_id: String,
        stage_number: u32,
        execution_id: FlowExecutionId,
        evaluation: GateEvaluation,
    },
    /// A reviewer role, a role assignment or a quorum policy changed, in any scope.
    PoliciesChanged,
}
