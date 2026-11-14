use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

use aves::bus::BusRpcContext;
use aves::coordination::SignedBody;
use aves::flow::FlowExecutionId;

use super::domain::GateDomain;
use super::types::{
    AgentDecision, ApprovalBasis, GateDecision, GateError, GateEvaluation, GateRule, SonyaActionScope,
    SonyaAuthorityChange, SonyaDenialScope, StageOutcomeEvidence,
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
    #[operation(name = "agentDecide", kind = "mutation", response = GateDecisionRecordedOutput, response_variant = "GateDecisionRecorded")]
    AgentDecide {
        ticket_id: String,
        stage_number: u32,
        execution_id: FlowExecutionId,
        decision: AgentDecision,
    },
    #[privileged(reason = "Gate evaluation is internal ticket policy")]
    #[serde(skip)]
    EvaluateGate {
        rule: GateRule,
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
    #[privileged(reason = "User decline decisions are internal gate authority")]
    #[serde(skip)]
    Decline { ticket_id: String, stage_number: u32 },
    #[privileged(reason = "User override decisions are internal gate authority")]
    #[serde(skip)]
    OverrideGate { ticket_id: String, stage_number: u32 },
    #[privileged(reason = "Sonya authority is durable user-only gate policy")]
    #[serde(skip)]
    ReadSonyaAuthority,
    #[privileged(reason = "Sonya general authority is durable user-only gate policy")]
    #[serde(skip)]
    SetSonyaGeneralGrant {
        granted: bool,
        authorization: SignedBody<SonyaAuthorityChange>,
    },
    #[privileged(reason = "Sonya revocations are durable user-only gate policy")]
    #[serde(skip)]
    AddSonyaDenial {
        scope: SonyaDenialScope,
        authorization: SignedBody<SonyaAuthorityChange>,
    },
    #[privileged(reason = "Sonya revocations are durable user-only gate policy")]
    #[serde(skip)]
    RemoveSonyaDenial {
        scope: SonyaDenialScope,
        authorization: SignedBody<SonyaAuthorityChange>,
    },
    #[privileged(reason = "Sonya authority evaluation is internal gate policy")]
    #[serde(skip)]
    EvaluateSonyaAuthority { scope: SonyaActionScope },
}

#[expect(
    clippy::disallowed_macros,
    reason = "Aves-generated protocol diagnostics use format!"
)]
mod responses {
    use super::super::types::{DecisionKind, SonyaAuthority};
    use super::{GateDecision, GateEvaluation};
    use serde::{Deserialize, Serialize};

    /// Responses to Gate actor requests.
    #[aves::bus_responses]
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub enum GateResponse {
        GateEvaluated {
            evaluation: GateEvaluation,
        },
        GateDecisionsListed {
            decisions: Vec<GateDecision>,
        },
        GateDecisionRecorded {
            decision: GateDecision,
        },
        UnlockCandidatesListed {
            candidates: Vec<(i64, String, u32, DecisionKind)>,
        },
        SonyaAuthorityRead {
            authority: SonyaAuthority,
        },
        SonyaAuthorityUpdated {
            authority: SonyaAuthority,
        },
        SonyaAuthorityEvaluated {
            permitted: bool,
        },
    }
}

pub use responses::{
    GateDecisionRecordedOutput, GateDecisionsListedOutput, GateEvaluatedOutput, GateResponse,
    SonyaAuthorityEvaluatedOutput, SonyaAuthorityReadOutput, SonyaAuthorityUpdatedOutput, UnlockCandidatesListedOutput,
};

/// Outbound-only Gate domain events.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum GateBroadcast {
    DecisionRecorded {
        ticket_id: String,
        stage_number: u32,
        decision: GateDecision,
    },
}
