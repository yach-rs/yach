use std::path::Path;

use aves::bus::BusRpcContext;
use aves::flow::{FlowExecutionId, FlowId};
use aves::utils::database::connect_database;
use tokio::sync::mpsc;

use crate::gate::{
    DecisionKind, EvaluateGateInput, GateEvaluation, GateSudoService, ListDecisionsInput, StageOutcomeEvidence,
};
use crate::project::{ProjectLandingState, ProjectSudoService, ReadStageLandingInput};
use crate::utils::database::open_local_db;

use super::completion::flow_completion;
use super::messages::TicketBroadcast;
use super::types::{
    CloseReason, EntryStatus, FinishedStage, SequenceDefinition, StageLandingState, Ticket, TicketError, TicketState,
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

/// Identity supplied by the event being processed, not the current ticket state.
#[derive(Clone, Copy)]
pub(super) struct StageRun {
    pub(super) stage_number: u32,
    pub(super) flow_id: FlowId,
    pub(super) execution_id: FlowExecutionId,
}

/// Domain services used to evaluate a stage and its landing.
pub(super) struct Services<'a> {
    pub(super) gate: &'a dyn GateSudoService,
    pub(super) project: &'a dyn ProjectSudoService,
}

/// Evaluate exact durable evidence; persisted opening effects remain pending for the effect owner.
pub(super) async fn process(
    config_dir: &Path,
    context: &BusRpcContext,
    services: Services<'_>,
    ticket: Ticket,
    run: StageRun,
    recheck_landing: bool,
    broadcasts: &mpsc::Sender<TicketBroadcast>,
) -> Result<bool, TicketError> {
    let Services { gate, project } = services;
    let StageRun {
        stage_number,
        flow_id,
        execution_id,
    } = run;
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
        gate.list_decisions(ListDecisionsInput {
            ticket_id: ticket.id.0.clone(),
            stage_number,
        })
        .await?
        .decisions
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
                project,
                super::settle::RunFacts {
                    ticket: &ticket,
                    entry,
                    run,
                },
                decision,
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
    let landing = match (&entry.sequence_state, recheck_landing) {
        (Some(state), false) if !matches!(state.landing, StageLandingState::Unavailable) => state.landing.clone(),
        _ => match project
            .read_stage_landing(ReadStageLandingInput { flow_id, execution_id })
            .await
            .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?
            .state
        {
            ProjectLandingState::Landed { landing } => StageLandingState::Landed {
                record_location: landing.record_location,
                has_work: landing.work.is_some(),
            },
            ProjectLandingState::NotLanded { reason } => StageLandingState::NotLanded { reason },
            ProjectLandingState::Unavailable => StageLandingState::Unavailable,
        },
    };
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
                gate.evaluate_gate(EvaluateGateInput {
                    rule: stage.gate,
                    evidence,
                })
                .await?
                .evaluation
            };
            let outcome = match entry.status {
                EntryStatus::Finished { outcome } => outcome,
                _ if decision_kind == Some(DecisionKind::Decline) => FinishedStage::Declined,
                _ if decision_kind == Some(DecisionKind::Override) => FinishedStage::OverrideSettled,
                _ => FinishedStage::Completed,
            };
            (evaluation, outcome, false, decisions)
        }
        SequenceDefinition::Publication { .. } => (GateEvaluation::Open, FinishedStage::Completed, true, Vec::new()),
    };
    let landed_work = matches!(landing, StageLandingState::Landed { has_work: true, .. });
    let settle_claim = super::settle::claim(config_dir, &ticket, entry, flow_id, execution_id).await?;
    let declined = decision_kind == Some(DecisionKind::Decline);
    let decline_ready = declined && !matches!(landing, StageLandingState::Unavailable);
    let can_advance = !declined && evaluation == GateEvaluation::Open && (publication || landed_work);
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
    let effect = if !publication && (declined || evaluation == GateEvaluation::Open) {
        "pending"
    } else {
        "none"
    };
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
                effect,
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
    if (evaluation == GateEvaluation::Open || decline_ready) && !matches!(entry.status, EntryStatus::Finished { .. }) {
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
            reason: CloseReason::Declined,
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
