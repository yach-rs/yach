use std::path::PathBuf;

use aves::coordination::SignedBody;
use aves::flow::FlowExecutionId;
use aves::runtime::ServiceReader;
use aves::utils::database::connect_database;
use ed25519_dalek::{Signature, VerifyingKey};
use tokio::sync::mpsc;
use turso::transaction::TransactionBehavior;
use uuid::Uuid;

use crate::enclave::{EnclaveManagementService, ReadRootStateInput, RootStatus};
use crate::utils::database::open_local_db;

use super::messages::{GateBroadcast, GateRequest, GateRequestPayload, GateResponse};
use super::types::{
    AgentDecision, ApprovalBasis, DecisionKind, DecisionSigner, GateDecision, GateError, GateEvaluation, GateRule,
    SONYA_AUTHORITY_PURPOSE, SonyaActionScope, SonyaAuthority, SonyaAuthorityAction, SonyaAuthorityChange, SonyaDenial,
    SonyaDenialScope, StageOutcomeEvidence, decision_id, decode_stage, encode_stage, recorded_at,
};
use super::{EVALUATE_DECISIONS_SQL, INSERT_DECISION_SQL, LIST_DECISIONS_SQL};
const UNLOCK_CANDIDATES_SQL: &str = include_str!("queries/unlock_candidates.sql");
const AGENT_DECISION_TARGET_SQL: &str = include_str!("queries/agent_decision_target.sql");
const INSERT_AGENT_DECISION_SQL: &str = include_str!("queries/insert_agent_decision.sql");
const IS_JUST_DO_IT_SQL: &str = include_str!("../ticket/queries/is_just_do_it.sql");
const READ_SONYA_GENERAL_GRANT_SQL: &str = include_str!("queries/read_sonya_general_grant.sql");
const WRITE_SONYA_GENERAL_GRANT_SQL: &str = include_str!("queries/write_sonya_general_grant.sql");
const LIST_SONYA_DENIALS_SQL: &str = include_str!("queries/list_sonya_denials.sql");
const INSERT_SONYA_DENIAL_SQL: &str = include_str!("queries/insert_sonya_denial.sql");
const DELETE_SONYA_DENIAL_SQL: &str = include_str!("queries/delete_sonya_denial.sql");
const READ_SONYA_REQUEST_SQL: &str = include_str!("queries/read_sonya_request.sql");
const INSERT_SONYA_REQUEST_SQL: &str = include_str!("queries/insert_sonya_request.sql");

/// Single owner of durable Gate decision history and policy evaluation.
pub(super) struct Actor {
    config_dir: PathBuf,
    requests: mpsc::Receiver<GateRequest>,
    broadcasts: mpsc::Sender<GateBroadcast>,
    enclave: Option<ServiceReader<dyn EnclaveManagementService>>,
}

impl Actor {
    #[cfg(test)]
    pub(super) fn new(
        config_dir: PathBuf,
        requests: mpsc::Receiver<GateRequest>,
        broadcasts: mpsc::Sender<GateBroadcast>,
    ) -> Self {
        Self {
            config_dir,
            requests,
            broadcasts,
            enclave: None,
        }
    }

    pub(super) fn with_enclave(
        config_dir: PathBuf,
        requests: mpsc::Receiver<GateRequest>,
        broadcasts: mpsc::Sender<GateBroadcast>,
        enclave: ServiceReader<dyn EnclaveManagementService>,
    ) -> Self {
        Self {
            config_dir,
            requests,
            broadcasts,
            enclave: Some(enclave),
        }
    }

    async fn handle_message(&mut self, payload: GateRequestPayload) -> Result<GateResponse, GateError> {
        match payload {
            GateRequestPayload::AgentDecide {
                ticket_id,
                stage_number,
                execution_id,
                decision,
            } => {
                let decision = self
                    .agent_decide(ticket_id, stage_number, execution_id, decision)
                    .await?;
                Ok(GateResponse::GateDecisionRecorded { decision })
            }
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
            GateRequestPayload::ReadSonyaAuthority => {
                let authority = self.read_sonya_authority().await?;
                Ok(GateResponse::SonyaAuthorityRead { authority })
            }
            GateRequestPayload::SetSonyaGeneralGrant { granted, authorization } => {
                self.authorize_sonya_change(SonyaAuthorityAction::SetGeneralGrant { granted }, authorization)
                    .await?;
                let authority = self.read_sonya_authority().await?;
                Ok(GateResponse::SonyaAuthorityUpdated { authority })
            }
            GateRequestPayload::AddSonyaDenial { scope, authorization } => {
                self.authorize_sonya_change(SonyaAuthorityAction::AddDenial { scope }, authorization)
                    .await?;
                let authority = self.read_sonya_authority().await?;
                Ok(GateResponse::SonyaAuthorityUpdated { authority })
            }
            GateRequestPayload::RemoveSonyaDenial { scope, authorization } => {
                self.authorize_sonya_change(SonyaAuthorityAction::RemoveDenial { scope }, authorization)
                    .await?;
                let authority = self.read_sonya_authority().await?;
                Ok(GateResponse::SonyaAuthorityUpdated { authority })
            }
            GateRequestPayload::EvaluateSonyaAuthority { scope } => {
                let authority = self.read_sonya_authority().await?;
                Ok(GateResponse::SonyaAuthorityEvaluated {
                    permitted: authority.permits(&scope),
                })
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
                    .record_decision(
                        ticket_id,
                        stage_number,
                        DecisionKind::Approval,
                        DecisionSigner::User,
                        Some(basis),
                    )
                    .await?;
                Ok(GateResponse::GateDecisionRecorded { decision })
            }
            GateRequestPayload::Decline {
                ticket_id,
                stage_number,
            } => {
                let decision = self
                    .record_decision(
                        ticket_id,
                        stage_number,
                        DecisionKind::Decline,
                        DecisionSigner::User,
                        None,
                    )
                    .await?;
                Ok(GateResponse::GateDecisionRecorded { decision })
            }
            GateRequestPayload::OverrideGate {
                ticket_id,
                stage_number,
            } => {
                let decision = self
                    .record_decision(
                        ticket_id,
                        stage_number,
                        DecisionKind::Override,
                        DecisionSigner::User,
                        None,
                    )
                    .await?;
                Ok(GateResponse::GateDecisionRecorded { decision })
            }
        }
    }

    async fn agent_decide(
        &self,
        ticket_id: String,
        stage_number: u32,
        execution_id: FlowExecutionId,
        decision: AgentDecision,
    ) -> Result<GateDecision, GateError> {
        let stage = encode_stage(stage_number)?;
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(AGENT_DECISION_TARGET_SQL, (ticket_id.as_str(), stage))
            .await?;
        let row = rows.next().await?.ok_or(GateError::BasisMismatch)?;
        let project_id: String = row.get(0)?;
        let scope = SonyaActionScope {
            project_id,
            ticket_id: ticket_id.clone(),
            stage_number,
        };
        if !self.read_sonya_authority().await?.permits(&scope) {
            return Err(GateError::AgentNotAuthorized);
        }
        let stored_execution: Option<String> = row.get(1)?;
        let flow_id: Option<String> = row.get(2)?;
        let status: String = row.get(3)?;
        let ticket_state: String = row.get(4)?;
        let current_stage: i64 = row.get(5)?;
        let completed_flow: Option<String> = row.get(6)?;
        let completed_status: Option<String> = row.get(7)?;
        if stored_execution.as_deref() != Some(execution_id.to_string().as_str())
            || status != "\"running\""
            || ticket_state != "\"active\""
            || current_stage != stage
        {
            return Err(GateError::BasisExecutionMismatch);
        }
        drop(rows);
        let just_do_it = if decision == AgentDecision::Approve {
            let mut rows = connection
                .query(IS_JUST_DO_IT_SQL, (ticket_id.as_str(), stage))
                .await?;
            rows.next()
                .await?
                .ok_or(GateError::BasisMismatch)?
                .get::<i64>(0)?
                != 0
        } else {
            false
        };
        let (kind, basis) = match decision {
            AgentDecision::Approve if just_do_it => (DecisionKind::Override, None),
            AgentDecision::Approve => {
                if flow_id.is_none()
                    || flow_id != completed_flow
                    || !matches!(completed_status.as_deref(), Some("Succeeded" | "Failed" | "Aborted"))
                {
                    return Err(GateError::BasisExecutionMismatch);
                }
                (
                    DecisionKind::Approval,
                    Some(ApprovalBasis {
                        ticket_id: ticket_id.clone(),
                        stage_number,
                        execution_id,
                    }),
                )
            }
            AgentDecision::Decline => (DecisionKind::Decline, None),
            AgentDecision::Override => (DecisionKind::Override, None),
        };
        self.record_decision(ticket_id, stage_number, kind, DecisionSigner::Agent, basis)
            .await
    }

    async fn record_decision(
        &self,
        ticket_id: String,
        stage_number: u32,
        kind: DecisionKind,
        signer: DecisionSigner,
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
        let sql = if signer == DecisionSigner::Agent {
            INSERT_AGENT_DECISION_SQL
        } else {
            INSERT_DECISION_SQL
        };
        let changed = connect_database(&database)
            .await?
            .execute(
                sql,
                (
                    id.as_str(),
                    ticket_id.as_str(),
                    stage,
                    kind.as_str(),
                    signer.as_str(),
                    basis_ticket,
                    basis_stage,
                    basis_execution,
                    recorded_at,
                ),
            )
            .await?;
        if signer == DecisionSigner::Agent && changed == 0 {
            return Err(GateError::AgentNotAuthorized);
        }

        let decision = GateDecision {
            id,
            ticket_id: ticket_id.clone(),
            stage_number,
            kind,
            signer,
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

    async fn read_sonya_authority(&self) -> Result<SonyaAuthority, GateError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut grant_rows = connection.query(READ_SONYA_GENERAL_GRANT_SQL, ()).await?;
        // An absent grant row is denial, never a default grant.
        let general_grant = match grant_rows.next().await? {
            Some(row) => row.get::<i64>(0)? != 0,
            None => false,
        };
        let mut rows = connection.query(LIST_SONYA_DENIALS_SQL, ()).await?;
        let mut denials = Vec::new();
        while let Some(row) = rows.next().await? {
            denials.push(read_denial(
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            )?);
        }
        Ok(SonyaAuthority { general_grant, denials })
    }

    #[cfg(test)]
    async fn set_sonya_general_grant(&self, granted: bool) -> Result<(), GateError> {
        let updated_at = recorded_at()?;
        let database = open_local_db(&self.config_dir).await?;
        connect_database(&database)
            .await?
            .execute(WRITE_SONYA_GENERAL_GRANT_SQL, (i64::from(granted), updated_at))
            .await?;
        Ok(())
    }

    #[cfg(test)]
    async fn add_sonya_denial(&self, scope: SonyaDenialScope) -> Result<(), GateError> {
        let (kind, project_id, ticket_id, stage) = scope.storage_key()?;
        let recorded_at = recorded_at()?;
        let database = open_local_db(&self.config_dir).await?;
        connect_database(&database)
            .await?
            .execute(
                INSERT_SONYA_DENIAL_SQL,
                (kind, project_id, ticket_id, stage, recorded_at),
            )
            .await?;
        Ok(())
    }

    #[cfg(test)]
    async fn remove_sonya_denial(&self, scope: SonyaDenialScope) -> Result<(), GateError> {
        let (kind, project_id, ticket_id, stage) = scope.storage_key()?;
        let database = open_local_db(&self.config_dir).await?;
        connect_database(&database)
            .await?
            .execute(DELETE_SONYA_DENIAL_SQL, (kind, project_id, ticket_id, stage))
            .await?;
        Ok(())
    }

    async fn authorize_sonya_change(
        &self,
        action: SonyaAuthorityAction,
        authorization: SignedBody<SonyaAuthorityChange>,
    ) -> Result<(), GateError> {
        let service = self
            .enclave
            .as_ref()
            .and_then(ServiceReader::get)
            .ok_or(GateError::SonyaAuthorizationUnavailable)?;
        let root = service
            .read_root_state(ReadRootStateInput {})
            .await
            .map_err(|_| GateError::SonyaAuthorizationUnavailable)?
            .status;
        let public_key = match root {
            RootStatus::Plaintext { public_key } | RootStatus::Unlocked { public_key } => public_key,
            RootStatus::Rootless | RootStatus::Locked { .. } => return Err(GateError::SonyaAuthorizationUnavailable),
        };
        verify_sonya_authorization(&action, &authorization, public_key)?;
        self.persist_sonya_change(&authorization.body).await
    }

    async fn persist_sonya_change(&self, change: &SonyaAuthorityChange) -> Result<(), GateError> {
        let payload = serde_json::to_string(change).map_err(|_| GateError::SonyaAuthorizationUnavailable)?;
        let request_id = change.request_id.to_string();
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let mut rows = tx
            .query(READ_SONYA_REQUEST_SQL, (request_id.as_str(),))
            .await?;
        if let Some(row) = rows.next().await? {
            let existing: String = row.get(0)?;
            drop(rows);
            if existing != payload {
                return Err(GateError::SonyaAuthorizationUnavailable);
            }
            tx.commit().await?;
            return Ok(());
        }
        drop(rows);
        let now = recorded_at()?;
        match &change.action {
            SonyaAuthorityAction::SetGeneralGrant { granted } => {
                tx.execute(WRITE_SONYA_GENERAL_GRANT_SQL, (i64::from(*granted), now))
                    .await?;
            }
            SonyaAuthorityAction::AddDenial { scope } => {
                let (kind, project, ticket, stage) = scope.storage_key()?;
                tx.execute(INSERT_SONYA_DENIAL_SQL, (kind, project, ticket, stage, now))
                    .await?;
            }
            SonyaAuthorityAction::RemoveDenial { scope } => {
                let (kind, project, ticket, stage) = scope.storage_key()?;
                tx.execute(DELETE_SONYA_DENIAL_SQL, (kind, project, ticket, stage))
                    .await?;
            }
        }
        tx.execute(INSERT_SONYA_REQUEST_SQL, (request_id.as_str(), payload.as_str()))
            .await?;
        tx.commit().await?;
        Ok(())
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
            Self::Agent => "agent",
        }
    }

    fn parse(value: &str) -> Result<Self, GateError> {
        match value {
            "user" => Ok(Self::User),
            "agent" => Ok(Self::Agent),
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

fn verify_sonya_authorization(
    action: &SonyaAuthorityAction,
    authorization: &SignedBody<SonyaAuthorityChange>,
    public_key: [u8; 32],
) -> Result<(), GateError> {
    if authorization.body.action != *action || authorization.signer.0 != public_key {
        return Err(GateError::SonyaAuthorizationUnavailable);
    }
    let key = VerifyingKey::from_bytes(&public_key).map_err(|_| GateError::SonyaAuthorizationUnavailable)?;
    let mut preimage = Vec::from(SONYA_AUTHORITY_PURPOSE.as_bytes());
    serde_json::to_writer(&mut preimage, &authorization.body).map_err(|_| GateError::SonyaAuthorizationUnavailable)?;
    key.verify_strict(&preimage, &Signature::from_bytes(&authorization.sig))
        .map_err(|_| GateError::SonyaAuthorizationUnavailable)
}

fn read_denial(
    scope: String,
    project_id: String,
    ticket_id: String,
    stage_number: i64,
    recorded_at: i64,
) -> Result<SonyaDenial, GateError> {
    let scope = match scope.as_str() {
        "project" => SonyaDenialScope::Project { project_id },
        "ticket" => SonyaDenialScope::Ticket { ticket_id },
        "flow" => SonyaDenialScope::Flow {
            ticket_id,
            stage_number: decode_stage(stage_number)?,
        },
        _ => return Err(GateError::StoredAuthorityInvalid),
    };
    Ok(SonyaDenial { scope, recorded_at })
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
