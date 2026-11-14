use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::Duration;

use aves::auth::MachineIssuerId;
use aves::bus::BusRpcContext;
use aves::flow::{AbortInput, FlowError, FlowExecutionId, FlowExecutionStatus, FlowId, dispatch_abort};
use aves::utils::database::connect_database;
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use uuid::Uuid;

use crate::gate::{
    DecisionKind, EvaluateGateInput, GateDecision, GateEvaluation, GateRule, GateSudoService, ListDecisionsInput,
    StageOutcomeEvidence,
};
use crate::project::workspace::WorkspaceCancelMode;
use crate::project::{
    InterruptDelegatedStageInput, LandDelegatedStageInput, LandExecutionInput, LandingOutcome, ProjectError,
    ProjectLandingState, ProjectSudoService, ReadStageLandingInput, SetWorkspaceCancelModeInput,
};
use crate::utils::database::open_local_db;

use super::completion::{SequenceEvent, flow_completion};
use super::messages::TicketBroadcast;
use super::types::{
    CloseReason, EntryStatus, FinishedStage, SequenceDefinition, StageLandingState, Ticket, TicketEntry, TicketError,
    TicketId, TicketState,
};

const SAVE_SEQUENCE_STATE: &str = include_str!("queries/save_sequence_state.sql");
const FINISH_STAGE: &str = include_str!("queries/finish_stage.sql");
const ADVANCE_TICKET: &str = include_str!("queries/advance_ticket.sql");
const NEXT_STAGE: &str = include_str!("queries/next_stage.sql");
const RECORD_DECISION_DELIVERY: &str = include_str!("queries/record_decision_delivery.sql");
const DECLINE_UPCOMING: &str = include_str!("queries/decline_upcoming.sql");
const DECLINE_TICKET: &str = include_str!("queries/decline_ticket.sql");
const COMPLETE_SETTLE: &str = include_str!("queries/complete_settle.sql");
const CLEAR_MISSING_SETTLE: &str = include_str!("queries/clear_missing_settle.sql");

/// Delay before a pending landing handoff or failed settle pass is retried from the mailbox.
pub(super) const LANDING_RETRY_DELAY: Duration = Duration::from_secs(30);

/// Result of one sequence operation: the ticket and whether it advanced.
pub(super) type SequenceResult = (TicketId, Result<bool, TicketError>);

/// Pure sequence-engine bookkeeping owned by the actor's mailbox loop.
pub(super) struct SequenceWork {
    pub(super) operations: JoinSet<SequenceResult>,
    pub(super) evaluating: HashSet<TicketId>,
    pub(super) pending: HashMap<TicketId, SequenceEvent>,
    pub(super) startup_reconcile: bool,
}

impl SequenceWork {
    pub(super) fn new() -> Self {
        Self {
            operations: JoinSet::new(),
            evaluating: HashSet::new(),
            pending: HashMap::new(),
            startup_reconcile: true,
        }
    }

    pub(super) fn defer(&mut self, ticket_id: TicketId, event: SequenceEvent) {
        let retain_reconcile = self
            .pending
            .get(&ticket_id)
            .is_some_and(|previous| matches!(previous, SequenceEvent::Terminal { reconcile: true, .. }));
        if !retain_reconcile || matches!(event, SequenceEvent::Terminal { reconcile: true, .. }) {
            self.pending.insert(ticket_id, event);
        }
    }
}

/// Identity supplied by the event being processed, not the current ticket state.
#[derive(Clone, Copy)]
pub(super) struct StageRun {
    pub(super) stage_number: u32,
    pub(super) flow_id: FlowId,
    pub(super) execution_id: FlowExecutionId,
}

/// External effects one stage settlement makes; the seam lets tests stub them.
#[async_trait::async_trait]
pub(super) trait StageEffects: Send + Sync {
    async fn list_decisions(&self, ticket_id: &str, stage_number: u32) -> Result<Vec<GateDecision>, TicketError>;
    async fn evaluate_gate(
        &self,
        rule: GateRule,
        evidence: StageOutcomeEvidence,
    ) -> Result<GateEvaluation, TicketError>;
    async fn read_stage_landing(
        &self,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    ) -> Result<ProjectLandingState, TicketError>;
    async fn land_execution(&self, execution_id: FlowExecutionId, outcome: LandingOutcome) -> Result<(), TicketError>;
    async fn land_delegated(
        &self,
        _id: Uuid,
        _executor: MachineIssuerId,
        _outcome: LandingOutcome,
    ) -> Result<(), TicketError> {
        Err(project_error(ProjectError::RemoteUnavailable))
    }
    async fn interrupt_delegated(&self, _id: Uuid, _executor: MachineIssuerId) -> Result<(), TicketError> {
        Err(project_error(ProjectError::RemoteUnavailable))
    }
    async fn archive_before_abort(&self, flow_id: FlowId) -> Result<(), TicketError>;
    async fn abort(&self, context: &BusRpcContext, execution_id: FlowExecutionId) -> Result<(), FlowError> {
        dispatch_abort(context, AbortInput { execution_id }).await?;
        Ok(())
    }
}

/// Production adapter that routes each settlement call to the Gate or Project sudo service.
pub(super) struct SudoEffects<'a> {
    pub(super) gate: &'a dyn GateSudoService,
    pub(super) project: &'a dyn ProjectSudoService,
}

#[async_trait::async_trait]
impl StageEffects for SudoEffects<'_> {
    async fn list_decisions(&self, ticket_id: &str, stage_number: u32) -> Result<Vec<GateDecision>, TicketError> {
        let output = self
            .gate
            .list_decisions(ListDecisionsInput {
                ticket_id: ticket_id.to_owned(),
                stage_number,
            })
            .await?;
        Ok(output.decisions)
    }

    async fn evaluate_gate(
        &self,
        rule: GateRule,
        evidence: StageOutcomeEvidence,
    ) -> Result<GateEvaluation, TicketError> {
        let output = self
            .gate
            .evaluate_gate(EvaluateGateInput { rule, evidence })
            .await?;
        Ok(output.evaluation)
    }

    async fn read_stage_landing(
        &self,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    ) -> Result<ProjectLandingState, TicketError> {
        let output = self
            .project
            .read_stage_landing(ReadStageLandingInput { flow_id, execution_id })
            .await
            .map_err(project_error)?;
        Ok(output.state)
    }

    async fn land_execution(&self, execution_id: FlowExecutionId, outcome: LandingOutcome) -> Result<(), TicketError> {
        self.project
            .land_execution(LandExecutionInput { execution_id, outcome })
            .await
            .map_err(project_error)?;
        Ok(())
    }

    async fn land_delegated(
        &self,
        delegation_id: Uuid,
        executor: MachineIssuerId,
        decision: LandingOutcome,
    ) -> Result<(), TicketError> {
        self.project
            .land_delegated_stage(LandDelegatedStageInput {
                delegation_id,
                executor,
                decision,
            })
            .await
            .map_err(project_error)?;
        Ok(())
    }

    async fn interrupt_delegated(&self, delegation_id: Uuid, executor: MachineIssuerId) -> Result<(), TicketError> {
        self.project
            .interrupt_delegated_stage(InterruptDelegatedStageInput {
                delegation_id,
                executor,
            })
            .await
            .map_err(project_error)?;
        Ok(())
    }

    async fn archive_before_abort(&self, flow_id: FlowId) -> Result<(), TicketError> {
        self.project
            .set_workspace_cancel_mode(SetWorkspaceCancelModeInput {
                flow_id,
                cancel_mode: WorkspaceCancelMode::Archive,
            })
            .await
            .map_err(project_error)?;
        Ok(())
    }
}

fn project_error(error: ProjectError) -> TicketError {
    TicketError::ProjectValidation(Box::new(error))
}

/// Evaluate exact durable evidence; a landing advances the ticket only once its handoff is durably landed.
pub(super) async fn process(
    config_dir: &Path,
    context: &BusRpcContext,
    effects: &dyn StageEffects,
    ticket: Ticket,
    run: StageRun,
    recheck_landing: bool,
    broadcasts: &mpsc::Sender<TicketBroadcast>,
) -> Result<bool, TicketError> {
    let StageRun {
        stage_number,
        flow_id,
        execution_id,
    } = run;
    // A cancelling ticket is settled by cancellation only; it never runs gate advancement.
    if let TicketState::Cancelling { request_id } = ticket.state {
        return super::settle::cancel_run(config_dir, context, effects, &ticket, run, request_id, broadcasts).await;
    }
    if ticket.state != TicketState::Active || ticket.current_stage != stage_number {
        return Ok(false);
    }
    let Some(entry) = ticket
        .entries
        .iter()
        .find(|entry| entry.stage_number == stage_number)
    else {
        return Ok(false);
    };
    if entry.child_flow_id != Some(flow_id)
        || entry.execution_id != Some(execution_id)
        || !matches!(entry.status, EntryStatus::Running | EntryStatus::Finished { .. })
    {
        return Ok(false);
    }
    let decisions = if matches!(entry.definition, SequenceDefinition::Stage { .. }) {
        effects.list_decisions(&ticket.id.0, stage_number).await?
    } else {
        Vec::new()
    };
    let decision = super::settle::latest(&decisions, &ticket, entry, execution_id);
    let decision_kind = decision.map(|decision| decision.kind);
    let completion = flow_completion(config_dir, execution_id).await?;
    if completion.is_none() {
        if let Some(decision) = decision {
            super::settle::begin(
                config_dir,
                context,
                effects,
                super::settle::RunFacts {
                    ticket: &ticket,
                    entry,
                    run,
                },
                decision.id.as_str(),
                decision.kind,
                broadcasts,
            )
            .await?;
        }
        return Ok(false);
    }
    let Some(completion) = completion else { return Ok(false) };
    if completion.flow_id != flow_id {
        return Ok(false);
    }
    let (evaluation, outcome, publication, decisions) = match &entry.definition {
        SequenceDefinition::Stage { stage } => {
            let evidence = StageOutcomeEvidence {
                ticket_id: ticket.id.0.clone(),
                stage_number,
                execution_id,
                flow_completed: true,
            };
            let evaluation = if decision_kind == Some(DecisionKind::Decline) {
                GateEvaluation::WaitingForWork
            } else {
                effects.evaluate_gate(stage.gate, evidence).await?
            };
            let outcome = match entry.status {
                EntryStatus::Finished { outcome } => outcome,
                _ if decision_kind == Some(DecisionKind::Decline) => FinishedStage::Declined,
                _ if decision_kind == Some(DecisionKind::Override) => FinishedStage::OverrideSettled,
                _ => FinishedStage::Completed,
            };
            (evaluation, outcome, false, decisions)
        }
        SequenceDefinition::Publication { .. } => (
            GateEvaluation::Open,
            if completion.status == FlowExecutionStatus::Succeeded {
                FinishedStage::Completed
            } else {
                FinishedStage::Failed
            },
            true,
            Vec::new(),
        ),
    };
    // Settle the disposition durably first, then hand it to Project; an unavailable receiver leaves the effect pending.
    let disposition = match (decision_kind, publication, evaluation) {
        (Some(DecisionKind::Decline), _, _) => Some((LandingOutcome::Discarded, "decline")),
        (_, true, _) => Some((
            if completion.status == FlowExecutionStatus::Succeeded {
                LandingOutcome::Accepted
            } else {
                LandingOutcome::Discarded
            },
            "publication",
        )),
        (_, false, GateEvaluation::Open) => Some((
            LandingOutcome::Accepted,
            if decision_kind == Some(DecisionKind::Override) {
                "override"
            } else {
                "gate_open"
            },
        )),
        _ => None,
    };
    if let Some((requested, basis)) = disposition {
        let settled =
            super::settle::record_disposition(config_dir, &ticket, entry, flow_id, execution_id, requested, basis)
                .await?;
        if super::settle::landing_effect(config_dir, execution_id)
            .await?
            .as_deref()
            != Some("landed")
        {
            match super::settle::land(config_dir, effects, &ticket, entry, execution_id, settled).await {
                Ok(()) => super::settle::mark_landing_landed(config_dir, execution_id).await?,
                Err(error) => tracing::warn!(%error, "Landing handoff left pending"),
            }
        }
    }
    let landing = match (&entry.sequence_state, recheck_landing) {
        (Some(state), false) if !matches!(state.landing, StageLandingState::Unavailable) => state.landing.clone(),
        _ => match effects.read_stage_landing(flow_id, execution_id).await? {
            ProjectLandingState::Landed { landing } => StageLandingState::Landed {
                record_location: landing.record_location,
                has_work: landing.work.is_some(),
                work_commit: landing.work.map(|work| work.state),
            },
            ProjectLandingState::NotLanded { reason } => StageLandingState::NotLanded { reason },
            ProjectLandingState::Unavailable => StageLandingState::Unavailable,
        },
    };
    // Advance only after this disposition's handoff succeeds; unrelated landing evidence is not an acknowledgment.
    let persisted_landed = super::settle::landing_effect(config_dir, execution_id)
        .await?
        .as_deref()
        == Some("landed");
    let effect_landed = persisted_landed;
    let settle_claim = super::settle::claim(config_dir, &ticket, entry, flow_id, execution_id).await?;
    let declined = decision_kind == Some(DecisionKind::Decline)
        || (publication && completion.status != FlowExecutionStatus::Succeeded);
    let decline_ready = declined && effect_landed;
    let can_advance = !declined && evaluation == GateEvaluation::Open && effect_landed;
    persist_sequence(
        config_dir,
        SequenceSettlement {
            ticket: &ticket,
            entry,
            run,
            landing,
            evaluation,
            outcome,
            publication,
            decisions,
            settle_claim,
            declined,
            decline_ready,
            can_advance,
        },
        broadcasts,
    )
    .await
}

/// Facts frozen by the terminal-evaluation pass before the guarded sequence transaction.
struct SequenceSettlement<'a> {
    ticket: &'a Ticket,
    entry: &'a TicketEntry,
    run: StageRun,
    landing: StageLandingState,
    evaluation: GateEvaluation,
    outcome: FinishedStage,
    publication: bool,
    decisions: Vec<GateDecision>,
    settle_claim: Option<(String, String)>,
    declined: bool,
    decline_ready: bool,
    can_advance: bool,
}

/// Commit the stage result and any advancement against the still-current ticket snapshot.
async fn persist_sequence(
    config_dir: &Path,
    settled: SequenceSettlement<'_>,
    broadcasts: &mpsc::Sender<TicketBroadcast>,
) -> Result<bool, TicketError> {
    let SequenceSettlement {
        ticket,
        entry,
        run: StageRun {
            stage_number,
            flow_id,
            execution_id,
        },
        landing,
        evaluation,
        outcome,
        publication,
        decisions,
        settle_claim,
        declined,
        decline_ready,
        can_advance,
    } = settled;
    let database = open_local_db(config_dir).await?;
    let mut connection = connect_database(&database).await?;
    let transaction = connection.transaction().await?;
    let stage = i64::from(stage_number);
    let mut rows = transaction
        .query(NEXT_STAGE, (ticket.id.0.as_str(), stage))
        .await?;
    let next = rows
        .next()
        .await?
        .ok_or(TicketError::StageNumberInvalid)?
        .get::<Option<i64>>(0)?;
    drop(rows);
    let flow = flow_id.to_string();
    let execution = execution_id.to_string();
    let landing = serde_json::to_string(&landing)?;
    let gate_state = serde_json::to_string(&evaluation)?;
    let expected_status = serde_json::to_string(&entry.status)?;
    if transaction
        .execute(
            SAVE_SEQUENCE_STATE,
            (
                ticket.id.0.as_str(),
                stage,
                flow.as_str(),
                execution.as_str(),
                landing.as_str(),
                gate_state.as_str(),
                expected_status.as_str(),
            ),
        )
        .await?
        != 1
    {
        return Ok(false);
    }
    if let Some((decision_id, _)) = settle_claim {
        transaction
            .execute(
                COMPLETE_SETTLE,
                (
                    ticket.id.0.as_str(),
                    stage,
                    flow.as_str(),
                    execution.as_str(),
                    decision_id.as_str(),
                ),
            )
            .await?;
        let missing = serde_json::to_string(&super::types::LaunchFailure::SettleExecutionMissing)?;
        transaction
            .execute(
                CLEAR_MISSING_SETTLE,
                (ticket.id.0.as_str(), stage, flow.as_str(), execution.as_str(), missing),
            )
            .await?;
    }
    for decision in decisions {
        transaction
            .execute(
                RECORD_DECISION_DELIVERY,
                (decision.id.as_str(), ticket.id.0.as_str(), stage),
            )
            .await?;
    }
    if ((!declined && evaluation == GateEvaluation::Open) || decline_ready)
        && !matches!(entry.status, EntryStatus::Finished { .. })
    {
        let status = serde_json::to_string(&EntryStatus::Finished { outcome })?;
        if transaction
            .execute(
                FINISH_STAGE,
                (
                    ticket.id.0.as_str(),
                    stage,
                    flow.as_str(),
                    execution.as_str(),
                    status.as_str(),
                ),
            )
            .await?
            != 1
        {
            return Ok(false);
        }
    }
    if decline_ready {
        let never_started = serde_json::to_string(&EntryStatus::NeverStartedDeclined)?;
        let closed = serde_json::to_string(&TicketState::Closed {
            reason: if publication {
                CloseReason::PublicationFailed
            } else {
                CloseReason::Declined
            },
        })?;
        transaction
            .execute(DECLINE_UPCOMING, (ticket.id.0.as_str(), stage, never_started))
            .await?;
        transaction
            .execute(DECLINE_TICKET, (ticket.id.0.as_str(), stage, closed))
            .await?;
    }
    let mut advanced = false;
    if can_advance {
        let next_stage = next.unwrap_or(stage);
        let state = if next.is_some() {
            TicketState::Active
        } else {
            TicketState::Closed {
                reason: if publication {
                    CloseReason::Published
                } else {
                    CloseReason::Completed
                },
            }
        };
        let state = serde_json::to_string(&state)?;
        advanced = transaction
            .execute(
                ADVANCE_TICKET,
                (ticket.id.0.as_str(), stage, next_stage, state.as_str()),
            )
            .await?
            == 1
            && next.is_some();
    }
    transaction.commit().await?;
    let _ = broadcasts
        .send(TicketBroadcast::TicketChanged {
            ticket_id: ticket.id.clone(),
        })
        .await;
    Ok(advanced)
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Mutex;

    use aves::bus::BusRpcContext;
    use aves::flow::{FlowExecutionId, FlowId};
    use aves::utils::database::connect_database;
    use tempfile::tempdir;
    use tokio::sync::mpsc;
    use uuid::Uuid;

    use super::{StageEffects, StageRun, process};
    use crate::gate::{
        ApprovalBasis, DecisionKind, DecisionSigner, GateDecision, GateEvaluation, GateRule, StageOutcomeEvidence,
    };
    use crate::project::{LandingOutcome, ProjectLandingState};
    use crate::ticket::types::{
        ChildSource, CloseReason, EntryStatus, FinishedStage, ProjectId, SequenceDefinition, StageDefinition, Ticket,
        TicketEntry, TicketError, TicketId, TicketState,
    };
    use crate::utils::database::open_local_db;
    use crate::utils::migrations::apply_all_migrations;

    /// Gate and Project stand-in that records what settlement asked of Project.
    struct StubEffects {
        decisions: Vec<GateDecision>,
        land_fails: bool,
        landed: Mutex<Vec<LandingOutcome>>,
        archived: Mutex<u32>,
        remote_landed: Mutex<Vec<(Uuid, LandingOutcome)>>,
    }

    impl StubEffects {
        fn new(decisions: Vec<GateDecision>, land_fails: bool) -> Self {
            Self {
                decisions,
                land_fails,
                landed: Mutex::new(Vec::new()),
                archived: Mutex::new(0),
                remote_landed: Mutex::new(Vec::new()),
            }
        }

        fn landed(&self) -> Vec<LandingOutcome> {
            self.landed.lock().unwrap().clone()
        }

        fn archived(&self) -> u32 {
            *self.archived.lock().unwrap()
        }
    }

    #[async_trait::async_trait]
    impl StageEffects for StubEffects {
        async fn list_decisions(&self, _ticket_id: &str, _stage_number: u32) -> Result<Vec<GateDecision>, TicketError> {
            Ok(self.decisions.clone())
        }

        async fn evaluate_gate(
            &self,
            _rule: GateRule,
            _evidence: StageOutcomeEvidence,
        ) -> Result<GateEvaluation, TicketError> {
            Ok(GateEvaluation::Open)
        }

        async fn read_stage_landing(
            &self,
            _flow_id: FlowId,
            _execution_id: FlowExecutionId,
        ) -> Result<ProjectLandingState, TicketError> {
            Ok(ProjectLandingState::NotLanded { reason: None })
        }

        async fn land_execution(
            &self,
            _execution_id: FlowExecutionId,
            outcome: LandingOutcome,
        ) -> Result<(), TicketError> {
            self.landed.lock().unwrap().push(outcome);
            if self.land_fails {
                return Err(TicketError::StageFrozen);
            }
            Ok(())
        }

        async fn archive_before_abort(&self, _flow_id: FlowId) -> Result<(), TicketError> {
            *self.archived.lock().unwrap() += 1;
            Ok(())
        }

        async fn land_delegated(
            &self,
            id: Uuid,
            _executor: aves::auth::MachineIssuerId,
            outcome: LandingOutcome,
        ) -> Result<(), TicketError> {
            self.remote_landed.lock().unwrap().push((id, outcome));
            if self.land_fails {
                return Err(TicketError::ProjectValidation(Box::new(
                    crate::project::ProjectError::RemoteUnavailable,
                )));
            }
            Ok(())
        }
    }

    fn decision(kind: DecisionKind) -> GateDecision {
        GateDecision {
            id: "decision-1".to_owned(),
            ticket_id: "ticket-1".to_owned(),
            stage_number: 1,
            kind,
            signer: DecisionSigner::User,
            basis: None,
            recorded_at: 1,
        }
    }

    /// An approval whose basis names this exact execution, as Ticket composes it after terminal verification.
    fn approval(execution_id: FlowExecutionId) -> GateDecision {
        GateDecision {
            id: "decision-approval".to_owned(),
            ticket_id: "ticket-1".to_owned(),
            stage_number: 1,
            kind: DecisionKind::Approval,
            signer: DecisionSigner::User,
            basis: Some(ApprovalBasis {
                ticket_id: "ticket-1".to_owned(),
                stage_number: 1,
                execution_id,
            }),
            recorded_at: 1,
        }
    }

    fn ticket_fixture(status: EntryStatus, flow_id: FlowId, execution_id: FlowExecutionId) -> Ticket {
        let definition = SequenceDefinition::Stage {
            stage: StageDefinition {
                child: ChildSource::Referenced { flow_id },
                gate: GateRule::FlowCompletesWithApproval,
                permission_set_ids: Vec::new(),
            },
        };
        Ticket {
            id: TicketId("ticket-1".to_owned()),
            project_id: ProjectId("project-1".to_owned()),
            title: "ticket".to_owned(),
            state: TicketState::Active,
            current_stage: 1,
            entries: vec![TicketEntry {
                stage_number: 1,
                definition,
                status,
                child_flow_id: Some(flow_id),
                execution_id: Some(execution_id),
                session_id: None,
                session_state: None,
                launch_failure: None,
                sequence_state: None,
                reopen_reason: None,
            }],
        }
    }

    async fn seed(config_dir: &Path, ticket: &Ticket) {
        let database = open_local_db(config_dir).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let entry = &ticket.entries[0];
        let state = serde_json::to_string(&ticket.state).unwrap();
        connection
            .execute(
                "INSERT INTO tickets (id, project_id, title, state, current_stage, shape_path) VALUES (?1, ?2, ?3, ?4, 1, '')",
                (ticket.id.0.as_str(), ticket.project_id.0.as_str(), ticket.title.as_str(), state.as_str()),
            )
            .await
            .unwrap();
        let definition = serde_json::to_string(&entry.definition).unwrap();
        let status = serde_json::to_string(&entry.status).unwrap();
        let flow = entry.child_flow_id.unwrap().to_string();
        let execution = entry.execution_id.unwrap().to_string();
        connection
            .execute(
                "INSERT INTO ticket_stages (ticket_id, stage_number, definition, status, child_flow_id, execution_id) VALUES (?1, 1, ?2, ?3, ?4, ?5)",
                (ticket.id.0.as_str(), definition.as_str(), status.as_str(), flow.as_str(), execution.as_str()),
            )
            .await
            .unwrap();
    }

    async fn complete_flow(config_dir: &Path, flow_id: FlowId, execution_id: FlowExecutionId, status: &str) {
        let database = open_local_db(config_dir).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let flow = flow_id.to_string();
        let execution = execution_id.to_string();
        connection
            .execute(
                "INSERT INTO flow_completions (execution_id, flow_id, status, completed_at) VALUES (?1, ?2, ?3, 1)",
                (execution.as_str(), flow.as_str(), status),
            )
            .await
            .unwrap();
    }

    /// Reads one text column for the given key; the key is an execution id or a ticket id.
    async fn scalar(config_dir: &Path, sql: &str, key: &str) -> Option<String> {
        let database = open_local_db(config_dir).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let mut rows = connection.query(sql, (key,)).await.unwrap();
        rows.next()
            .await
            .unwrap()
            .map(|row| row.get::<String>(0).unwrap())
    }

    /// Decision, basis and landing effect stored for one execution, joined for comparison.
    async fn disposition(config_dir: &Path, execution_id: FlowExecutionId) -> Option<String> {
        scalar(
            config_dir,
            "SELECT decision || '|' || basis || '|' || landing_effect FROM ticket_landing_dispositions WHERE execution_id = ?1",
            &execution_id.to_string(),
        )
        .await
    }

    async fn ticket_state(config_dir: &Path) -> Option<String> {
        scalar(config_dir, "SELECT state FROM tickets WHERE id = ?1", "ticket-1").await
    }

    async fn stage_status(config_dir: &Path) -> Option<String> {
        scalar(
            config_dir,
            "SELECT status FROM ticket_stages WHERE ticket_id = ?1 AND stage_number = 1",
            "ticket-1",
        )
        .await
    }

    async fn current_stage(config_dir: &Path) -> Option<String> {
        scalar(
            config_dir,
            "SELECT CAST(current_stage AS TEXT) FROM tickets WHERE id = ?1",
            "ticket-1",
        )
        .await
    }

    /// Adds a second, not-yet-started stage so a landed first stage has somewhere to advance.
    async fn seed_next_stage(config_dir: &Path, ticket: &Ticket) {
        let database = open_local_db(config_dir).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let definition = serde_json::to_string(&ticket.entries[0].definition).unwrap();
        let status = serde_json::to_string(&EntryStatus::Upcoming).unwrap();
        connection
            .execute(
                "INSERT INTO ticket_stages (ticket_id, stage_number, definition, status, child_flow_id, execution_id) VALUES ('ticket-1', 2, ?1, ?2, NULL, NULL)",
                (definition.as_str(), status.as_str()),
            )
            .await
            .unwrap();
    }

    fn finished(outcome: FinishedStage) -> String {
        serde_json::to_string(&EntryStatus::Finished { outcome }).unwrap()
    }

    #[tokio::test]
    async fn delegated_landing_retries_after_remote_unavailable() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let flow_id = FlowId(Uuid::new_v4());
        let execution_id = FlowExecutionId(Uuid::new_v4());
        let ticket = ticket_fixture(EntryStatus::Running, flow_id, execution_id);
        seed(directory.path(), &ticket).await;
        complete_flow(directory.path(), flow_id, execution_id, "Succeeded").await;
        let delegation_id = Uuid::new_v4();
        let executor = aves::auth::MachineIssuerId::from(iroh::SecretKey::from_bytes(&[7; 32]).public());
        let database = open_local_db(directory.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        connection
            .execute(
                "UPDATE ticket_stages SET delegation_id = ?1, placement_machine = ?2 WHERE ticket_id = ?3",
                (delegation_id.to_string(), executor.to_string(), ticket.id.0.as_str()),
            )
            .await
            .unwrap();
        let (broadcasts, _receiver) = mpsc::channel(8);
        let run = StageRun {
            stage_number: 1,
            flow_id,
            execution_id,
        };
        let failing = StubEffects::new(vec![decision(DecisionKind::Decline)], true);
        process(
            directory.path(),
            &BusRpcContext::unavailable(),
            &failing,
            ticket.clone(),
            run,
            false,
            &broadcasts,
        )
        .await
        .unwrap();
        assert_eq!(
            *failing.remote_landed.lock().unwrap(),
            vec![(delegation_id, LandingOutcome::Discarded)]
        );
        assert!(failing.landed().is_empty());
        assert_eq!(
            disposition(directory.path(), execution_id).await.as_deref(),
            Some("discarded|decline|pending")
        );
        let recovered = StubEffects::new(vec![decision(DecisionKind::Decline)], false);
        process(
            directory.path(),
            &BusRpcContext::unavailable(),
            &recovered,
            ticket,
            run,
            false,
            &broadcasts,
        )
        .await
        .unwrap();
        assert_eq!(
            *recovered.remote_landed.lock().unwrap(),
            vec![(delegation_id, LandingOutcome::Discarded)]
        );
        assert_eq!(
            disposition(directory.path(), execution_id).await.as_deref(),
            Some("discarded|decline|landed")
        );
    }

    #[tokio::test]
    async fn override_on_completed_flow_settles_accepted_with_override_basis() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let flow_id = FlowId(Uuid::new_v4());
        let execution_id = FlowExecutionId(Uuid::new_v4());
        let ticket = ticket_fixture(EntryStatus::Running, flow_id, execution_id);
        seed(directory.path(), &ticket).await;
        complete_flow(directory.path(), flow_id, execution_id, "Succeeded").await;
        let effects = StubEffects::new(vec![decision(DecisionKind::Override)], false);
        let (broadcasts, _receiver) = mpsc::channel(8);

        let advanced = process(
            directory.path(),
            &BusRpcContext::unavailable(),
            &effects,
            ticket,
            StageRun {
                stage_number: 1,
                flow_id,
                execution_id,
            },
            false,
            &broadcasts,
        )
        .await
        .unwrap();

        assert!(!advanced, "a single-stage ticket closes instead of advancing");
        assert_eq!(effects.landed(), vec![LandingOutcome::Accepted]);
        assert_eq!(
            disposition(directory.path(), execution_id).await.as_deref(),
            Some("accepted|override|landed")
        );
        let completed = serde_json::to_string(&TicketState::Closed {
            reason: CloseReason::Completed,
        })
        .unwrap();
        assert_eq!(
            ticket_state(directory.path()).await.as_deref(),
            Some(completed.as_str())
        );
        assert_eq!(
            stage_status(directory.path()).await.as_deref(),
            Some(finished(FinishedStage::OverrideSettled).as_str())
        );
    }

    #[tokio::test]
    async fn decline_on_completed_flow_settles_discarded_and_closes_ticket() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let flow_id = FlowId(Uuid::new_v4());
        let execution_id = FlowExecutionId(Uuid::new_v4());
        let ticket = ticket_fixture(EntryStatus::Running, flow_id, execution_id);
        seed(directory.path(), &ticket).await;
        complete_flow(directory.path(), flow_id, execution_id, "Succeeded").await;
        let effects = StubEffects::new(vec![decision(DecisionKind::Decline)], false);
        let (broadcasts, _receiver) = mpsc::channel(8);

        let advanced = process(
            directory.path(),
            &BusRpcContext::unavailable(),
            &effects,
            ticket,
            StageRun {
                stage_number: 1,
                flow_id,
                execution_id,
            },
            false,
            &broadcasts,
        )
        .await
        .unwrap();

        assert!(!advanced);
        assert_eq!(effects.landed(), vec![LandingOutcome::Discarded]);
        assert_eq!(
            disposition(directory.path(), execution_id).await.as_deref(),
            Some("discarded|decline|landed")
        );
        assert_eq!(
            stage_status(directory.path()).await.as_deref(),
            Some(finished(FinishedStage::Declined).as_str())
        );
        let closed = serde_json::to_string(&TicketState::Closed {
            reason: CloseReason::Declined,
        })
        .unwrap();
        assert_eq!(ticket_state(directory.path()).await.as_deref(), Some(closed.as_str()));
    }

    #[tokio::test]
    async fn override_during_running_flow_waits_for_abort_then_settles_accepted() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let flow_id = FlowId(Uuid::new_v4());
        let execution_id = FlowExecutionId(Uuid::new_v4());
        let ticket = ticket_fixture(EntryStatus::Running, flow_id, execution_id);
        seed(directory.path(), &ticket).await;
        let effects = StubEffects::new(vec![decision(DecisionKind::Override)], false);
        let (broadcasts, _receiver) = mpsc::channel(8);
        let run = StageRun {
            stage_number: 1,
            flow_id,
            execution_id,
        };

        // Before Flow reports completion, the override only archives the workspace and requests the abort.
        let result = process(
            directory.path(),
            &BusRpcContext::unavailable(),
            &effects,
            ticket.clone(),
            run,
            false,
            &broadcasts,
        )
        .await;
        assert!(result.is_err());
        assert_eq!(effects.archived(), 1);
        assert!(
            effects.landed().is_empty(),
            "nothing lands before the aborted run completes"
        );
        assert_eq!(disposition(directory.path(), execution_id).await, None);

        complete_flow(directory.path(), flow_id, execution_id, "Aborted").await;
        let advanced = process(
            directory.path(),
            &BusRpcContext::unavailable(),
            &effects,
            ticket,
            run,
            false,
            &broadcasts,
        )
        .await
        .unwrap();
        assert!(!advanced);
        assert_eq!(effects.archived(), 1, "the cancel mode is selected once per run");
        assert_eq!(effects.landed(), vec![LandingOutcome::Accepted]);
        assert_eq!(
            disposition(directory.path(), execution_id).await.as_deref(),
            Some("accepted|override|landed")
        );
    }

    #[tokio::test]
    async fn landing_handoff_failure_blocks_advancement_until_retry_lands() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let flow_id = FlowId(Uuid::new_v4());
        let execution_id = FlowExecutionId(Uuid::new_v4());
        let ticket = ticket_fixture(EntryStatus::Running, flow_id, execution_id);
        seed(directory.path(), &ticket).await;
        seed_next_stage(directory.path(), &ticket).await;
        complete_flow(directory.path(), flow_id, execution_id, "Succeeded").await;
        let (broadcasts, _receiver) = mpsc::channel(8);
        let run = StageRun {
            stage_number: 1,
            flow_id,
            execution_id,
        };

        let failing = StubEffects::new(vec![decision(DecisionKind::Override)], true);
        let advanced = process(
            directory.path(),
            &BusRpcContext::unavailable(),
            &failing,
            ticket,
            run,
            false,
            &broadcasts,
        )
        .await
        .unwrap();
        assert!(!advanced, "a pending landing must not advance the ticket");
        assert_eq!(failing.landed(), vec![LandingOutcome::Accepted]);
        assert_eq!(
            disposition(directory.path(), execution_id).await.as_deref(),
            Some("accepted|override|pending")
        );
        assert_eq!(current_stage(directory.path()).await.as_deref(), Some("1"));
        let active = serde_json::to_string(&TicketState::Active).unwrap();
        assert_eq!(ticket_state(directory.path()).await.as_deref(), Some(active.as_str()));
        assert_eq!(
            stage_status(directory.path()).await.as_deref(),
            Some(finished(FinishedStage::OverrideSettled).as_str())
        );

        // Storage now holds the finished stage; the retry reads that state and Project accepts the handoff.
        let retried_ticket = ticket_fixture(
            EntryStatus::Finished {
                outcome: FinishedStage::OverrideSettled,
            },
            flow_id,
            execution_id,
        );
        let recovered = StubEffects::new(vec![decision(DecisionKind::Override)], false);
        let advanced = process(
            directory.path(),
            &BusRpcContext::unavailable(),
            &recovered,
            retried_ticket,
            run,
            false,
            &broadcasts,
        )
        .await
        .unwrap();
        assert!(advanced, "a durably landed stage advances to the next stage");
        assert_eq!(recovered.landed(), vec![LandingOutcome::Accepted]);
        assert_eq!(
            disposition(directory.path(), execution_id).await.as_deref(),
            Some("accepted|override|landed")
        );
        assert_eq!(current_stage(directory.path()).await.as_deref(), Some("2"));
    }

    #[tokio::test]
    async fn early_approval_on_aborted_flow_lands_accepted_and_advances() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let flow_id = FlowId(Uuid::new_v4());
        let execution_id = FlowExecutionId(Uuid::new_v4());
        let ticket = ticket_fixture(EntryStatus::Running, flow_id, execution_id);
        seed(directory.path(), &ticket).await;
        seed_next_stage(directory.path(), &ticket).await;
        let effects = StubEffects::new(vec![approval(execution_id)], false);
        let (broadcasts, _receiver) = mpsc::channel(8);
        let run = StageRun {
            stage_number: 1,
            flow_id,
            execution_id,
        };

        // The early approval waits for Flow's terminal status; it neither lands nor archives anything yet.
        let advanced = process(
            directory.path(),
            &BusRpcContext::unavailable(),
            &effects,
            ticket.clone(),
            run,
            false,
            &broadcasts,
        )
        .await
        .unwrap();
        assert!(!advanced);
        assert!(
            effects.landed().is_empty(),
            "an approval alone does not settle a running flow"
        );
        assert_eq!(effects.archived(), 0);
        assert_eq!(disposition(directory.path(), execution_id).await, None);

        complete_flow(directory.path(), flow_id, execution_id, "Aborted").await;
        let advanced = process(
            directory.path(),
            &BusRpcContext::unavailable(),
            &effects,
            ticket,
            run,
            false,
            &broadcasts,
        )
        .await
        .unwrap();
        assert!(advanced, "an open gate advances even though the Flow ended aborted");
        assert_eq!(effects.landed(), vec![LandingOutcome::Accepted]);
        assert_eq!(
            disposition(directory.path(), execution_id).await.as_deref(),
            Some("accepted|gate_open|landed")
        );
        assert_eq!(current_stage(directory.path()).await.as_deref(), Some("2"));
        assert_eq!(
            stage_status(directory.path()).await.as_deref(),
            Some(finished(FinishedStage::Completed).as_str())
        );
    }

    #[tokio::test]
    async fn decline_during_running_flow_waits_for_abort_then_discards_and_closes() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let flow_id = FlowId(Uuid::new_v4());
        let execution_id = FlowExecutionId(Uuid::new_v4());
        let ticket = ticket_fixture(EntryStatus::Running, flow_id, execution_id);
        seed(directory.path(), &ticket).await;
        let effects = StubEffects::new(vec![decision(DecisionKind::Decline)], false);
        let (broadcasts, _receiver) = mpsc::channel(8);
        let run = StageRun {
            stage_number: 1,
            flow_id,
            execution_id,
        };

        let result = process(
            directory.path(),
            &BusRpcContext::unavailable(),
            &effects,
            ticket.clone(),
            run,
            false,
            &broadcasts,
        )
        .await;
        assert!(result.is_err());
        assert_eq!(effects.archived(), 1);
        assert!(
            effects.landed().is_empty(),
            "a decline does not discard before the aborted run completes"
        );
        assert_eq!(disposition(directory.path(), execution_id).await, None);

        complete_flow(directory.path(), flow_id, execution_id, "Aborted").await;
        let advanced = process(
            directory.path(),
            &BusRpcContext::unavailable(),
            &effects,
            ticket,
            run,
            false,
            &broadcasts,
        )
        .await
        .unwrap();
        assert!(!advanced);
        assert_eq!(effects.archived(), 1, "the cancel mode is selected once per run");
        assert_eq!(effects.landed(), vec![LandingOutcome::Discarded]);
        assert_eq!(
            disposition(directory.path(), execution_id).await.as_deref(),
            Some("discarded|decline|landed")
        );
        assert_eq!(
            stage_status(directory.path()).await.as_deref(),
            Some(finished(FinishedStage::Declined).as_str())
        );
        let closed = serde_json::to_string(&TicketState::Closed {
            reason: CloseReason::Declined,
        })
        .unwrap();
        assert_eq!(ticket_state(directory.path()).await.as_deref(), Some(closed.as_str()));
    }

    #[tokio::test]
    async fn decline_landing_failure_keeps_ticket_open_until_discard_lands() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let flow_id = FlowId(Uuid::new_v4());
        let execution_id = FlowExecutionId(Uuid::new_v4());
        let ticket = ticket_fixture(EntryStatus::Running, flow_id, execution_id);
        seed(directory.path(), &ticket).await;
        complete_flow(directory.path(), flow_id, execution_id, "Succeeded").await;
        let (broadcasts, _receiver) = mpsc::channel(8);
        let run = StageRun {
            stage_number: 1,
            flow_id,
            execution_id,
        };

        let failing = StubEffects::new(vec![decision(DecisionKind::Decline)], true);
        let advanced = process(
            directory.path(),
            &BusRpcContext::unavailable(),
            &failing,
            ticket.clone(),
            run,
            false,
            &broadcasts,
        )
        .await
        .unwrap();
        assert!(!advanced);
        assert_eq!(failing.landed(), vec![LandingOutcome::Discarded]);
        assert_eq!(
            disposition(directory.path(), execution_id).await.as_deref(),
            Some("discarded|decline|pending")
        );
        let active = serde_json::to_string(&TicketState::Active).unwrap();
        assert_eq!(ticket_state(directory.path()).await.as_deref(), Some(active.as_str()));
        let running = serde_json::to_string(&EntryStatus::Running).unwrap();
        assert_eq!(stage_status(directory.path()).await.as_deref(), Some(running.as_str()));

        // The decline is not final until Project confirms the discard; the retry then closes the ticket.
        let recovered = StubEffects::new(vec![decision(DecisionKind::Decline)], false);
        let advanced = process(
            directory.path(),
            &BusRpcContext::unavailable(),
            &recovered,
            ticket,
            run,
            false,
            &broadcasts,
        )
        .await
        .unwrap();
        assert!(!advanced);
        assert_eq!(recovered.landed(), vec![LandingOutcome::Discarded]);
        assert_eq!(
            disposition(directory.path(), execution_id).await.as_deref(),
            Some("discarded|decline|landed")
        );
        assert_eq!(
            stage_status(directory.path()).await.as_deref(),
            Some(finished(FinishedStage::Declined).as_str())
        );
        let closed = serde_json::to_string(&TicketState::Closed {
            reason: CloseReason::Declined,
        })
        .unwrap();
        assert_eq!(ticket_state(directory.path()).await.as_deref(), Some(closed.as_str()));
    }

    #[tokio::test]
    async fn restart_with_conflicting_decline_fails_and_keeps_first_settled_landing() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let flow_id = FlowId(Uuid::new_v4());
        let execution_id = FlowExecutionId(Uuid::new_v4());
        let ticket = ticket_fixture(EntryStatus::Running, flow_id, execution_id);
        seed(directory.path(), &ticket).await;
        complete_flow(directory.path(), flow_id, execution_id, "Succeeded").await;
        let (broadcasts, _receiver) = mpsc::channel(8);
        let run = StageRun {
            stage_number: 1,
            flow_id,
            execution_id,
        };

        let failing = StubEffects::new(vec![decision(DecisionKind::Override)], true);
        process(
            directory.path(),
            &BusRpcContext::unavailable(),
            &failing,
            ticket,
            run,
            false,
            &broadcasts,
        )
        .await
        .unwrap();
        assert_eq!(
            disposition(directory.path(), execution_id).await.as_deref(),
            Some("accepted|override|pending")
        );

        // A restart reads the stored Finished stage; a conflicting decline must fail before any Project call.
        let restarted_ticket = ticket_fixture(
            EntryStatus::Finished {
                outcome: FinishedStage::OverrideSettled,
            },
            flow_id,
            execution_id,
        );
        let restarted = StubEffects::new(vec![decision(DecisionKind::Decline)], false);
        let result = process(
            directory.path(),
            &BusRpcContext::unavailable(),
            &restarted,
            restarted_ticket,
            run,
            false,
            &broadcasts,
        )
        .await;
        assert!(matches!(result, Err(TicketError::LandingDispositionConflict)));
        assert!(restarted.landed().is_empty());
        assert_eq!(
            disposition(directory.path(), execution_id).await.as_deref(),
            Some("accepted|override|pending")
        );
        let active = serde_json::to_string(&TicketState::Active).unwrap();
        assert_eq!(ticket_state(directory.path()).await.as_deref(), Some(active.as_str()));
    }

    #[tokio::test]
    async fn publication_terminal_status_selects_disposition_and_waits_for_handoff() {
        for (status, expected, reason, outcome, stored) in [
            (
                "Succeeded",
                LandingOutcome::Accepted,
                CloseReason::Published,
                FinishedStage::Completed,
                "accepted|publication|landed",
            ),
            (
                "Failed",
                LandingOutcome::Discarded,
                CloseReason::PublicationFailed,
                FinishedStage::Failed,
                "discarded|publication|landed",
            ),
            (
                "Aborted",
                LandingOutcome::Discarded,
                CloseReason::PublicationFailed,
                FinishedStage::Failed,
                "discarded|publication|landed",
            ),
        ] {
            let directory = tempdir().unwrap();
            apply_all_migrations(directory.path()).await.unwrap();
            let flow_id = FlowId(Uuid::new_v4());
            let execution_id = FlowExecutionId(Uuid::new_v4());
            let mut ticket = ticket_fixture(EntryStatus::Running, flow_id, execution_id);
            ticket.entries[0].definition = SequenceDefinition::Publication {
                child: ChildSource::Referenced { flow_id },
            };
            seed(directory.path(), &ticket).await;
            complete_flow(directory.path(), flow_id, execution_id, status).await;
            let run = StageRun {
                stage_number: 1,
                flow_id,
                execution_id,
            };
            let (broadcasts, _receiver) = mpsc::channel(8);
            let failing = StubEffects::new(Vec::new(), true);
            assert!(
                !process(
                    directory.path(),
                    &BusRpcContext::unavailable(),
                    &failing,
                    ticket.clone(),
                    run,
                    false,
                    &broadcasts
                )
                .await
                .unwrap()
            );
            assert_eq!(failing.landed(), vec![expected]);
            assert_eq!(
                ticket_state(directory.path()).await,
                Some(serde_json::to_string(&TicketState::Active).unwrap())
            );

            let restarted = super::super::shape::read_ticket(directory.path(), &ticket.id, &Default::default())
                .await
                .unwrap();
            let recovered = StubEffects::new(Vec::new(), false);
            assert!(
                !process(
                    directory.path(),
                    &BusRpcContext::unavailable(),
                    &recovered,
                    restarted,
                    run,
                    true,
                    &broadcasts
                )
                .await
                .unwrap()
            );
            assert_eq!(recovered.landed(), vec![expected]);
            assert_eq!(stage_status(directory.path()).await, Some(finished(outcome)));
            assert_eq!(
                ticket_state(directory.path()).await,
                Some(serde_json::to_string(&TicketState::Closed { reason }).unwrap())
            );
            assert_eq!(
                disposition(directory.path(), execution_id).await.as_deref(),
                Some(stored)
            );
        }
    }
}
