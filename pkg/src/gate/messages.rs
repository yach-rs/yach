use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

use aves::bus::BusRpcContext;

use super::types::{ApprovalBasis, GateDecision, GateError, GateEvaluation, GateRule, StageOutcomeEvidence};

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
}

#[expect(
    clippy::disallowed_macros,
    reason = "Aves-generated protocol diagnostics use format!"
)]
mod responses {
    use super::super::types::DecisionKind;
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
    }
}

pub use responses::{
    GateDecisionRecordedOutput, GateDecisionsListedOutput, GateEvaluatedOutput, GateResponse,
    UnlockCandidatesListedOutput,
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
