use std::path::PathBuf;

use aves::flow::FlowExecutionId;
use aves::utils::database::connect_database;
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::utils::database::open_local_db;

use super::messages::{GateBroadcast, GateRequest, GateRequestPayload, GateResponse};
use super::types::{
    ApprovalBasis, DecisionKind, DecisionSigner, GateDecision, GateError, GateEvaluation, GateRule,
    StageOutcomeEvidence, decision_id, decode_stage, encode_stage, recorded_at,
};
use super::{EVALUATE_DECISIONS_SQL, INSERT_DECISION_SQL, LIST_DECISIONS_SQL};
const UNLOCK_CANDIDATES_SQL: &str = include_str!("queries/unlock_candidates.sql");

/// Single owner of durable Gate decision history and policy evaluation.
pub(super) struct Actor {
    config_dir: PathBuf,
    requests: mpsc::Receiver<GateRequest>,
    broadcasts: mpsc::Sender<GateBroadcast>,
}

impl Actor {
    pub(super) fn new(
        config_dir: PathBuf,
        requests: mpsc::Receiver<GateRequest>,
        broadcasts: mpsc::Sender<GateBroadcast>,
    ) -> Self {
        Self {
            config_dir,
            requests,
            broadcasts,
        }
    }

    async fn handle_message(&mut self, payload: GateRequestPayload) -> Result<GateResponse, GateError> {
        match payload {
            GateRequestPayload::EvaluateGate { rule, evidence } => {
                let evaluation = self.evaluate_gate(rule, evidence).await?;
                Ok(GateResponse::GateEvaluated { evaluation })
            }
            GateRequestPayload::ListDecisions {
                ticket_id,
                stage_number,
            } => {
                let decisions = self.list_decisions(&ticket_id, stage_number).await?;
                Ok(GateResponse::GateDecisionsListed { decisions })
            }
            GateRequestPayload::ListUnlockCandidates { after } => {
                let database = open_local_db(&self.config_dir).await?;
                let connection = connect_database(&database).await?;
                let mut rows = connection.query(UNLOCK_CANDIDATES_SQL, (after,)).await?;
                let mut candidates = Vec::new();
                while let Some(row) = rows.next().await? {
                    candidates.push((
                        row.get(0)?,
                        row.get(1)?,
                        decode_stage(row.get(2)?)?,
                        DecisionKind::parse(&row.get::<String>(3)?)?,
                    ));
                }
                Ok(GateResponse::UnlockCandidatesListed { candidates })
            }
            GateRequestPayload::Approve {
                ticket_id,
                stage_number,
                basis,
            } => {
                if basis.ticket_id != ticket_id || basis.stage_number != stage_number {
                    return Err(GateError::BasisMismatch);
                }
                let decision = self
                    .record_decision(ticket_id, stage_number, DecisionKind::Approval, Some(basis))
                    .await?;
                Ok(GateResponse::GateDecisionRecorded { decision })
            }
            GateRequestPayload::Decline {
                ticket_id,
                stage_number,
            } => {
                let decision = self
                    .record_decision(ticket_id, stage_number, DecisionKind::Decline, None)
                    .await?;
                Ok(GateResponse::GateDecisionRecorded { decision })
            }
            GateRequestPayload::OverrideGate {
                ticket_id,
                stage_number,
            } => {
                let decision = self
                    .record_decision(ticket_id, stage_number, DecisionKind::Override, None)
                    .await?;
                Ok(GateResponse::GateDecisionRecorded { decision })
            }
        }
    }

    async fn record_decision(
        &self,
        ticket_id: String,
        stage_number: u32,
        kind: DecisionKind,
        basis: Option<ApprovalBasis>,
    ) -> Result<GateDecision, GateError> {
        let stage = encode_stage(stage_number)?;
        let recorded_at = recorded_at()?;
        let id = decision_id();
        let (basis_ticket, basis_stage, basis_execution) = match &basis {
            Some(basis) => (
                Some(basis.ticket_id.as_str()),
                Some(encode_stage(basis.stage_number)?),
                Some(basis.execution_id.to_string()),
            ),
            None => (None, None, None),
        };
        let database = open_local_db(&self.config_dir).await?;
        connect_database(&database)
            .await?
            .execute(
                INSERT_DECISION_SQL,
                (
                    id.as_str(),
                    ticket_id.as_str(),
                    stage,
                    kind.as_str(),
                    DecisionSigner::Unsigned.as_str(),
                    basis_ticket,
                    basis_stage,
                    basis_execution,
                    recorded_at,
                ),
            )
            .await?;

        let decision = GateDecision {
            id,
            ticket_id: ticket_id.clone(),
            stage_number,
            kind,
            signer: DecisionSigner::Unsigned,
            basis,
            recorded_at,
        };
        let _ = self
            .broadcasts
            .send(GateBroadcast::DecisionRecorded {
                ticket_id,
                stage_number,
                decision: decision.clone(),
            })
            .await;
        Ok(decision)
    }

    async fn list_decisions(&self, ticket_id: &str, stage_number: u32) -> Result<Vec<GateDecision>, GateError> {
        let stage = encode_stage(stage_number)?;
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(LIST_DECISIONS_SQL, (ticket_id, stage))
            .await?;
        let mut decisions = Vec::new();
        while let Some(row) = rows.next().await? {
            decisions.push(GateDecision {
                id: row.get(0)?,
                ticket_id: row.get(1)?,
                stage_number: decode_stage(row.get(2)?)?,
                kind: DecisionKind::parse(&row.get::<String>(3)?)?,
                signer: DecisionSigner::parse(&row.get::<String>(4)?)?,
                basis: read_basis(row.get(5)?, row.get(6)?, row.get(7)?)?,
                recorded_at: row.get(8)?,
            });
        }
        Ok(decisions)
    }

    async fn evaluate_gate(&self, rule: GateRule, evidence: StageOutcomeEvidence) -> Result<GateEvaluation, GateError> {
        let stage = encode_stage(evidence.stage_number)?;
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(EVALUATE_DECISIONS_SQL, (evidence.ticket_id.as_str(), stage))
            .await?;
        let mut override_recorded = false;
        let mut matching_approval = false;
        let mut stale_approval = false;
        while let Some(row) = rows.next().await? {
            match DecisionKind::parse(&row.get::<String>(0)?)? {
                DecisionKind::Override => override_recorded = true,
                DecisionKind::Approval => {
                    let basis = read_basis(row.get(1)?, row.get(2)?, row.get(3)?)?;
                    let matches_evidence = basis.is_some_and(|basis| {
                        basis.ticket_id == evidence.ticket_id
                            && basis.stage_number == evidence.stage_number
                            && basis.execution_id == evidence.execution_id
                    });
                    matching_approval |= matches_evidence;
                    stale_approval |= !matches_evidence;
                }
                DecisionKind::Decline => {}
            }
        }
        if override_recorded {
            return Ok(GateEvaluation::Open);
        }
        match rule {
            GateRule::FlowCompletes if evidence.flow_completed => Ok(GateEvaluation::Open),
            GateRule::FlowCompletes => Ok(GateEvaluation::WaitingForWork),
            GateRule::FlowCompletesWithApproval if stale_approval && !matching_approval => {
                Err(GateError::BasisExecutionMismatch)
            }
            GateRule::FlowCompletesWithApproval if !evidence.flow_completed => Ok(GateEvaluation::WaitingForWork),
            GateRule::FlowCompletesWithApproval if matching_approval => Ok(GateEvaluation::Open),
            GateRule::FlowCompletesWithApproval => Ok(GateEvaluation::WaitingForApproval),
        }
    }
}

impl DecisionKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Approval => "approval",
            Self::Decline => "decline",
            Self::Override => "override",
        }
    }

    fn parse(value: &str) -> Result<Self, GateError> {
        match value {
            "approval" => Ok(Self::Approval),
            "decline" => Ok(Self::Decline),
            "override" => Ok(Self::Override),
            _ => Err(GateError::StoredDecisionInvalid),
        }
    }
}

impl DecisionSigner {
    fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Unsigned => "unsigned",
        }
    }

    fn parse(value: &str) -> Result<Self, GateError> {
        match value {
            "user" => Ok(Self::User),
            "unsigned" => Ok(Self::Unsigned),
            _ => Err(GateError::StoredSignerInvalid),
        }
    }
}

fn read_basis(
    ticket_id: Option<String>,
    stage_number: Option<i64>,
    execution_id: Option<String>,
) -> Result<Option<ApprovalBasis>, GateError> {
    match (ticket_id, stage_number, execution_id) {
        (Some(ticket_id), Some(stage_number), Some(execution_id)) => Ok(Some(ApprovalBasis {
            ticket_id,
            stage_number: decode_stage(stage_number)?,
            execution_id: FlowExecutionId(
                Uuid::parse_str(&execution_id).map_err(|_| GateError::StoredDecisionInvalid)?,
            ),
        })),
        (None, None, None) => Ok(None),
        _ => Err(GateError::BasisMismatch),
    }
}

/// Drives Gate requests while its generated bus handler remains open.
pub(super) async fn run_actor(mut actor: Actor) {
    while let Some(request) = actor.requests.recv().await {
        let result = actor.handle_message(request.payload).await;
        let _ = request.reply_to.send(result);
    }
}

#[cfg(test)]
mod tests;
