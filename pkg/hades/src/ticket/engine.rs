use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use aves::auth::MachineIssuerId;
use aves::bus::BusRpcContext;
use aves::flow::{AbortInput, FlowError, FlowExecutionId, FlowExecutionStatus, FlowId, dispatch_abort};
use aves::utils::database::connect_database;
use corv::DiscussStreamingService;
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use turso::transaction::TransactionBehavior;
use uuid::Uuid;

use crate::gate::{
    DecisionKind, EvaluateGateInput, GateDecision, GateEvaluation, GatePolicySelection, GateSudoService,
    ListDecisionsInput, StageOutcomeEvidence, StageRunBasis,
};
use crate::project::workspace::WorkspaceCancelMode;
use crate::project::{
    InterruptDelegatedStageInput, LandDelegatedStageInput, LandExecutionInput, LandingOutcome, ProjectError,
    ProjectLandingState, ProjectSudoService, ReadStageLandingInput, SetWorkspaceCancelModeInput,
};
use crate::utils::database::open_local_db;

use super::commit_message::LandingMessage;
use super::completion::{SequenceEvent, flow_completion};
use super::interactive_node::ensure_reconciliation;
use super::messages::TicketBroadcast;
use super::types::{
    CloseReason, EntryStatus, FinishedStage, LaunchFailure, SequenceDefinition, StageLandingState, Ticket, TicketEntry,
    TicketError, TicketId, TicketState,
};

const SAVE_SEQUENCE_STATE: &str = include_str!("queries/save_sequence_state.sql");
const READ_SEQUENCE_STATE: &str = include_str!("queries/read_sequence_state.sql");
const FINISH_STAGE: &str = include_str!("queries/finish_stage.sql");
const ADVANCE_TICKET: &str = include_str!("queries/advance_ticket.sql");
const NEXT_STAGE: &str = include_str!("queries/next_stage.sql");
const RECORD_DECISION_DELIVERY: &str = include_str!("queries/record_decision_delivery.sql");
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
    pub(super) retries: RetrySchedule,
}

/// Tickets with a landing retry already scheduled; a ticket never holds more than one.
#[derive(Clone, Default)]
pub(super) struct RetrySchedule(Arc<StdMutex<HashSet<TicketId>>>);

impl RetrySchedule {
    /// Sends one LandingRetry after the retry delay, unless this ticket already has one waiting.
    pub(super) fn schedule(&self, sender: mpsc::Sender<SequenceEvent>, ticket_id: TicketId, stage_number: u32) {
        let fresh = self
            .0
            .lock()
            .map(|mut scheduled| scheduled.insert(ticket_id.clone()))
            .unwrap_or(true);
        if !fresh {
            return;
        }
        let scheduled = self.0.clone();
        tokio::spawn(async move {
            tokio::time::sleep(LANDING_RETRY_DELAY).await;
            if let Ok(mut scheduled) = scheduled.lock() {
                scheduled.remove(&ticket_id);
            }
            let _ = sender
                .send(SequenceEvent::LandingRetry {
                    ticket_id: ticket_id.0,
                    stage_number,
                })
                .await;
        });
    }
}

impl SequenceWork {
    pub(super) fn new() -> Self {
        Self {
            operations: JoinSet::new(),
            evaluating: HashSet::new(),
            pending: HashMap::new(),
            startup_reconcile: true,
            retries: RetrySchedule::default(),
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
    async fn admit_preparation(
        &self,
        _config_dir: &Path,
        _context: &BusRpcContext,
        _ticket: &Ticket,
        _run: StageRun,
    ) -> Result<(), TicketError> {
        Ok(())
    }
    async fn landing_message(
        &self,
        _config_dir: &Path,
        _context: &BusRpcContext,
        _ticket: &Ticket,
        _run: StageRun,
    ) -> Result<LandingMessage, TicketError> {
        Ok(LandingMessage::Mechanical)
    }
    async fn land_execution_with_message(
        &self,
        execution_id: FlowExecutionId,
        outcome: LandingOutcome,
        _message: Option<String>,
    ) -> Result<(), TicketError> {
        self.land_execution(execution_id, outcome).await
    }
    async fn merge_back_terminal(
        &self,
        _config_dir: &Path,
        _ticket: &Ticket,
        _flow: FlowId,
        _execution: FlowExecutionId,
    ) -> Result<bool, TicketError> {
        Ok(false)
    }
    async fn launch_merge_back(
        &self,
        _config_dir: &Path,
        _context: &BusRpcContext,
        _ticket: &Ticket,
        _entry: &TicketEntry,
    ) -> Result<(), TicketError> {
        Ok(())
    }
    async fn quiesce_writers(
        &self,
        config_dir: &Path,
        context: &BusRpcContext,
        ticket: &Ticket,
        run: StageRun,
    ) -> Result<super::review::WritersState, TicketError> {
        super::review::quiesce_writers(config_dir, context, None, ticket, run).await
    }
    async fn reconcile_blocked(&self, _config_dir: &Path, _context: &BusRpcContext, _ticket: &Ticket, _run: StageRun) {}
    async fn dispatch_reviews(
        &self,
        _config_dir: &Path,
        _context: &BusRpcContext,
        _ticket: &Ticket,
        _run: StageRun,
    ) -> Result<(), TicketError> {
        Ok(())
    }
    async fn list_decisions(&self, ticket_id: &str, stage_number: u32) -> Result<Vec<GateDecision>, TicketError>;
    async fn evaluate_gate(
        &self,
        project_id: String,
        selection: GatePolicySelection,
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
        _message: Option<String>,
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
    pub(super) discuss: Option<&'a dyn DiscussStreamingService>,
}

#[async_trait::async_trait]
impl StageEffects for SudoEffects<'_> {
    async fn admit_preparation(
        &self,
        config_dir: &Path,
        context: &BusRpcContext,
        ticket: &Ticket,
        run: StageRun,
    ) -> Result<(), TicketError> {
        super::commit_message::admit_preparation(
            config_dir,
            context,
            self.project,
            &ticket.id,
            run.stage_number,
            run.execution_id,
        )
        .await
    }
    async fn landing_message(
        &self,
        config_dir: &Path,
        context: &BusRpcContext,
        ticket: &Ticket,
        run: StageRun,
    ) -> Result<LandingMessage, TicketError> {
        super::commit_message::landing_message(config_dir, context, &ticket.id, run.stage_number, run.execution_id)
            .await
    }
    async fn land_execution_with_message(
        &self,
        execution_id: FlowExecutionId,
        outcome: LandingOutcome,
        commit_message: Option<String>,
    ) -> Result<(), TicketError> {
        self.project
            .land_execution(LandExecutionInput {
                execution_id,
                outcome,
                commit_message,
            })
            .await
            .map_err(project_error)?;
        Ok(())
    }
    async fn merge_back_terminal(
        &self,
        config_dir: &Path,
        ticket: &Ticket,
        flow: FlowId,
        execution: FlowExecutionId,
    ) -> Result<bool, TicketError> {
        super::merge_back_terminal::handle_terminal(config_dir, self.project, ticket, flow, execution).await
    }
    async fn launch_merge_back(
        &self,
        config_dir: &Path,
        context: &BusRpcContext,
        ticket: &Ticket,
        entry: &TicketEntry,
    ) -> Result<(), TicketError> {
        let SequenceDefinition::Stage { stage } = &entry.definition else {
            return Ok(());
        };
        let Some(config) = stage.merge_back.as_ref().filter(|config| config.enabled) else {
            return Ok(());
        };
        if entry.definition.user_workspace() {
            return Ok(());
        }
        let identity = super::types::StageIdentity {
            ticket_id: ticket.id.clone(),
            stage_number: entry.stage_number,
        };
        super::merge_back_compose::recover_merge_back(config_dir, context, self.project, ticket, &identity, config)
            .await?;
        Ok(())
    }
    async fn quiesce_writers(
        &self,
        config_dir: &Path,
        context: &BusRpcContext,
        ticket: &Ticket,
        run: StageRun,
    ) -> Result<super::review::WritersState, TicketError> {
        super::review::quiesce_writers(config_dir, context, self.discuss, ticket, run).await
    }
    async fn reconcile_blocked(&self, config_dir: &Path, context: &BusRpcContext, ticket: &Ticket, run: StageRun) {
        if let Err(error) = ensure_reconciliation(config_dir, context, self.project, self.discuss, ticket, run).await {
            tracing::warn!(%error, "Sonya reconciliation failed");
        }
    }
    async fn dispatch_reviews(
        &self,
        config_dir: &Path,
        context: &BusRpcContext,
        ticket: &Ticket,
        run: StageRun,
    ) -> Result<(), TicketError> {
        super::review::dispatch_agents(config_dir, context, self.gate, self.project, ticket, run).await
    }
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
        project_id: String,
        selection: GatePolicySelection,
        evidence: StageOutcomeEvidence,
    ) -> Result<GateEvaluation, TicketError> {
        let output = self
            .gate
            .evaluate_gate(EvaluateGateInput {
                project_id,
                selection,
                evidence,
            })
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
            .land_execution(LandExecutionInput {
                execution_id,
                outcome,
                commit_message: None,
            })
            .await
            .map_err(project_error)?;
        Ok(())
    }

    async fn land_delegated(
        &self,
        delegation_id: Uuid,
        executor: MachineIssuerId,
        decision: LandingOutcome,
        commit_message: Option<String>,
    ) -> Result<(), TicketError> {
        self.project
            .land_delegated_stage(LandDelegatedStageInput {
                delegation_id,
                executor,
                decision,
                disposition: None,
                commit_message,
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
    if effects
        .merge_back_terminal(config_dir, &ticket, flow_id, execution_id)
        .await?
    {
        let _ = broadcasts
            .send(TicketBroadcast::TicketChanged {
                ticket_id: ticket.id.clone(),
            })
            .await;
        return Ok(false);
    }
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
            if let Err(error) = effects
                .admit_preparation(config_dir, context, &ticket, run)
                .await
            {
                tracing::warn!(%error, "Commit message preparation deferred");
            }
            let evidence = StageOutcomeEvidence {
                ticket_id: ticket.id.0.clone(),
                stage_number,
                run: StageRunBasis::Execution { flow_id, execution_id },
                flow_completed: true,
            };
            let evaluation = effects
                .evaluate_gate(ticket.project_id.0.clone(), stage.gate.clone(), evidence)
                .await?;
            if evaluation == GateEvaluation::Blocked {
                effects
                    .reconcile_blocked(config_dir, context, &ticket, run)
                    .await;
            }
            if matches!(stage.gate, GatePolicySelection::Quorum { .. })
                && matches!(evaluation, GateEvaluation::WaitingForApproval | GateEvaluation::Blocked)
                && let Err(error) = effects
                    .dispatch_reviews(config_dir, context, &ticket, run)
                    .await
            {
                tracing::warn!(%error, "Agent review dispatch failed");
            }
            let outcome = match entry.status {
                EntryStatus::Finished { outcome } => outcome,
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
        // A landing already recorded as lost is never handed off again.
        if super::settle::landing_effect(config_dir, execution_id)
            .await?
            .as_deref()
            != Some("landed")
            && entry.launch_failure != Some(LaunchFailure::LandingLost)
        {
            let message_ready =
                if !publication && !entry.definition.user_workspace() && settled == LandingOutcome::Accepted {
                    match effects
                        .admit_preparation(config_dir, context, &ticket, run)
                        .await
                    {
                        Ok(()) => !matches!(
                            effects
                                .landing_message(config_dir, context, &ticket, run)
                                .await?,
                            LandingMessage::NotReady
                        ),
                        Err(error) => {
                            tracing::warn!(%error, "Commit message preparation deferred");
                            false
                        }
                    }
                } else {
                    true
                };
            let ready = message_ready
                && (publication
                    || settled != LandingOutcome::Accepted
                    || matches!(
                        effects
                            .quiesce_writers(config_dir, context, &ticket, run)
                            .await?,
                        super::review::WritersState::Ready
                    ));
            if ready {
                match super::settle::land(config_dir, context, effects, &ticket, entry, execution_id, settled).await {
                    Ok(true) => {
                        super::settle::mark_landing_landed(config_dir, execution_id).await?;
                        if settled == LandingOutcome::Accepted {
                            effects
                                .launch_merge_back(config_dir, context, &ticket, entry)
                                .await?;
                        }
                    }
                    Ok(false) => {}
                    Err(error) if super::settle::landing_lost(&error) => {
                        tracing::warn!(%error, "Landing lost: the workspace's backing commits are gone");
                        super::settle::record_landing_lost(
                            config_dir,
                            &ticket,
                            entry,
                            flow_id,
                            execution_id,
                            broadcasts,
                        )
                        .await?;
                    }
                    Err(error) => tracing::warn!(%error, "Landing handoff left pending"),
                }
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
    let declined = publication && completion.status != FlowExecutionStatus::Succeeded;
    let decline_ready = declined && effect_landed;
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut merge_back = super::queries::get_merge_back(&connection, &ticket.id, stage_number).await?;
    if merge_back.is_none() && persisted_landed && matches!(disposition, Some((LandingOutcome::Accepted, _))) {
        effects
            .launch_merge_back(config_dir, context, &ticket, entry)
            .await?;
        merge_back = super::queries::get_merge_back(&connection, &ticket.id, stage_number).await?;
    }
    let mut blocked = merge_back.is_some_and(|record| record.state != super::types::MergeBackState::Returned);
    for previous in ticket
        .entries
        .iter()
        .filter(|entry| entry.stage_number < stage_number)
    {
        if super::queries::get_merge_back(&connection, &ticket.id, previous.stage_number)
            .await?
            .is_some_and(|record| record.state != super::types::MergeBackState::Returned)
        {
            blocked = true;
            break;
        }
    }
    let can_advance = !blocked && !declined && evaluation == GateEvaluation::Open && effect_landed;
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
    // Immediate: these transactions read then write, and a deferred read snapshot goes stale under concurrent writers.
    let transaction = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .await?;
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
    let unresolved = super::queries::has_unresolved_merge_back(&transaction, &ticket.id).await?;
    let can_advance = can_advance && (next.is_some() || !unresolved);
    let decline_ready = decline_ready && !unresolved;
    let flow = flow_id.to_string();
    let execution = execution_id.to_string();
    let landing = serde_json::to_string(&landing)?;
    let gate_state = serde_json::to_string(&evaluation)?;
    let expected_status = serde_json::to_string(&entry.status)?;
    let mut previous = transaction
        .query(
            READ_SEQUENCE_STATE,
            (ticket.id.0.as_str(), stage, flow.as_str(), execution.as_str()),
        )
        .await?;
    let mut changed = match previous.next().await? {
        Some(row) => row.get::<String>(0)? != landing || row.get::<String>(1)? != gate_state,
        None => true,
    };
    drop(previous);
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
        changed = true;
    }
    if decline_ready {
        let closed = serde_json::to_string(&TicketState::Closed {
            reason: CloseReason::PublicationFailed,
        })?;
        changed |= transaction
            .execute(DECLINE_TICKET, (ticket.id.0.as_str(), stage, closed))
            .await?
            == 1;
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
        let updated = transaction
            .execute(
                ADVANCE_TICKET,
                (ticket.id.0.as_str(), stage, next_stage, state.as_str()),
            )
            .await?
            == 1;
        changed |= updated;
        advanced = updated && next.is_some();
    }
    transaction.commit().await?;
    if changed {
        let _ = broadcasts
            .send(TicketBroadcast::TicketChanged {
                ticket_id: ticket.id.clone(),
            })
            .await;
    }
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

    use super::{SequenceSettlement, StageEffects, StageRun, persist_sequence, process};
    use crate::gate::{
        ApprovalBasis, DecisionKind, DecisionSigner, GateDecision, GateEvaluation, GatePolicySelection,
        StageOutcomeEvidence,
    };
    use crate::project::{LandingOutcome, ProjectLandingState};
    use crate::tasks::StageTaskSetup;
    use crate::ticket::types::{
        ChildSource, CloseReason, EntryStatus, FinishedStage, ProjectId, SequenceDefinition, StageDefinition,
        StageLandingState, Ticket, TicketEntry, TicketError, TicketId, TicketState,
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
            _project_id: String,
            _selection: GatePolicySelection,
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
            _message: Option<String>,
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
                merge_back: None,
                commit_preparation: None,
                name: None,
                child: ChildSource::Referenced { flow_id },
                gate: GatePolicySelection::UserOpen,
                permission_set_ids: Vec::new(),
                task: StageTaskSetup::Unconfigured,
                workbook: None,
                global_workbooks: Vec::new(),
                review_schema_id: None,
                workspace: Default::default(),
            },
        };
        Ticket {
            id: TicketId("ticket-1".to_owned()),
            project_id: ProjectId("project-1".to_owned()),
            title: "ticket".to_owned(),
            work_instruction: None,
            tags: Vec::new(),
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
            closed_at: None,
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
    async fn unchanged_sequence_does_not_broadcast() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let flow_id = FlowId(Uuid::new_v4());
        let execution_id = FlowExecutionId(Uuid::new_v4());
        let ticket = ticket_fixture(EntryStatus::Running, flow_id, execution_id);
        seed(directory.path(), &ticket).await;
        let (broadcasts, mut receiver) = mpsc::channel(4);
        for _ in 0..2 {
            persist_sequence(
                directory.path(),
                SequenceSettlement {
                    ticket: &ticket,
                    entry: &ticket.entries[0],
                    run: StageRun {
                        stage_number: 1,
                        flow_id,
                        execution_id,
                    },
                    landing: StageLandingState::Unavailable,
                    evaluation: GateEvaluation::WaitingForApproval,
                    outcome: FinishedStage::Completed,
                    publication: false,
                    decisions: Vec::new(),
                    settle_claim: None,
                    declined: false,
                    decline_ready: false,
                    can_advance: false,
                },
                &broadcasts,
            )
            .await
            .unwrap();
        }
        assert!(matches!(
            receiver.try_recv(),
            Ok(crate::ticket::TicketBroadcast::TicketChanged { .. })
        ));
        assert!(matches!(receiver.try_recv(), Err(mpsc::error::TryRecvError::Empty)));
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
        let failing = StubEffects::new(vec![decision(DecisionKind::Override)], true);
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
            vec![(delegation_id, LandingOutcome::Accepted)]
        );
        assert!(failing.landed().is_empty());
        assert_eq!(
            disposition(directory.path(), execution_id).await.as_deref(),
            Some("accepted|override|pending")
        );
        let recovered = StubEffects::new(vec![decision(DecisionKind::Override)], false);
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
            vec![(delegation_id, LandingOutcome::Accepted)]
        );
        assert_eq!(
            disposition(directory.path(), execution_id).await.as_deref(),
            Some("accepted|override|landed")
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
                name: None,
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
