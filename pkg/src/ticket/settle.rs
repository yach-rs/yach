use std::path::Path;

use aves::bus::BusRpcContext;
use aves::flow::{AbortInput, FlowExecutionId, FlowId, dispatch_abort};
use aves::utils::database::connect_database;
use tokio::sync::mpsc;

use crate::gate::{DecisionKind, GateDecision, GateSudoService, ListDecisionsInput};
use crate::project::workspace::WorkspaceCancelMode;
use crate::project::{ProjectSudoService, SetWorkspaceCancelModeInput};
use crate::utils::database::open_local_db;

use super::engine::StageRun;
use super::messages::TicketBroadcast;
use super::types::{
    ChildSource, CloseReason, EntryStatus, LaunchFailure, SequenceDefinition, Ticket, TicketEntry, TicketError,
    TicketState,
};

const CLAIM_SETTLE: &str = include_str!("queries/claim_settle.sql");
const READ_SETTLE: &str = include_str!("queries/read_settle.sql");
const UPDATE_SETTLE: &str = include_str!("queries/update_settle.sql");
const MISSING_SETTLE: &str = include_str!("queries/missing_settle.sql");
const DECLINE_UNSTARTED_TICKET: &str = include_str!("queries/decline_unstarted_ticket.sql");
const DECLINE_UNSTARTED_ENTRIES: &str = include_str!("queries/decline_unstarted_entries.sql");

/// Immutable ticket and entry snapshot paired with the exact child run.
pub(super) struct RunFacts<'a> {
    pub(super) ticket: &'a Ticket,
    pub(super) entry: &'a TicketEntry,
    pub(super) run: StageRun,
}

/// Decline a stage that has not claimed a child, without dispatching any work.
pub(super) async fn decline_unstarted(
    config_dir: &Path,
    gate: &dyn GateSudoService,
    ticket: &Ticket,
    verified_absent: bool,
) -> Result<bool, TicketError> {
    let Some(entry) = ticket
        .entries
        .iter()
        .find(|entry| entry.stage_number == ticket.current_stage)
    else {
        return Ok(false);
    };
    if entry.status != EntryStatus::Upcoming
        || entry.execution_id.is_some()
        || (entry.child_flow_id.is_some() && !verified_absent)
        || !matches!(entry.definition, SequenceDefinition::Stage { .. })
    {
        return Ok(false);
    }
    let decisions = gate
        .list_decisions(ListDecisionsInput {
            ticket_id: ticket.id.0.clone(),
            stage_number: entry.stage_number,
        })
        .await?
        .decisions;
    let latest = decisions
        .iter()
        .rev()
        .find(|decision| matches!(decision.kind, DecisionKind::Override | DecisionKind::Decline));
    if !latest.is_some_and(|decision| decision.kind == DecisionKind::Decline) {
        return Ok(false);
    }
    let database = open_local_db(config_dir).await?;
    let mut connection = connect_database(&database).await?;
    let transaction = connection.transaction().await?;
    let stage = i64::from(entry.stage_number);
    let closed = serde_json::to_string(&TicketState::Closed {
        reason: CloseReason::Declined,
    })?;
    let flow = entry.child_flow_id.map(|id| id.to_string());
    let definition = serde_json::to_string(&entry.definition)?;
    let changed = transaction
        .execute(
            DECLINE_UNSTARTED_TICKET,
            (ticket.id.0.as_str(), stage, closed, flow, definition),
        )
        .await?
        == 1;
    if changed {
        let never_started = serde_json::to_string(&EntryStatus::NeverStartedDeclined)?;
        transaction
            .execute(DECLINE_UNSTARTED_ENTRIES, (ticket.id.0.as_str(), stage, never_started))
            .await?;
    }
    transaction.commit().await?;
    Ok(changed)
}

/// The claim records intent, not proof that Flow received an abort.
pub(super) async fn claim(
    config_dir: &Path,
    ticket: &Ticket,
    entry: &TicketEntry,
    flow_id: FlowId,
    execution_id: FlowExecutionId,
) -> Result<Option<(String, String)>, TicketError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(
            READ_SETTLE,
            (
                ticket.id.0.as_str(),
                i64::from(entry.stage_number),
                flow_id.to_string(),
                execution_id.to_string(),
            ),
        )
        .await?;
    rows.next()
        .await?
        .map(|row| Ok((row.get(0)?, row.get(1)?)))
        .transpose()
}

/// Retain an unprocessed decision when reconciliation cannot find its child.
pub(super) async fn claim_missing_decision(
    config_dir: &Path,
    gate: &dyn GateSudoService,
    ticket: &Ticket,
    entry: &TicketEntry,
    flow_id: FlowId,
    execution_id: FlowExecutionId,
    broadcasts: &mpsc::Sender<TicketBroadcast>,
) -> Result<bool, TicketError> {
    if !matches!(entry.definition, SequenceDefinition::Stage { .. }) {
        return Ok(false);
    }
    let decisions = gate
        .list_decisions(ListDecisionsInput {
            ticket_id: ticket.id.0.clone(),
            stage_number: entry.stage_number,
        })
        .await?
        .decisions;
    let Some(decision) = latest(&decisions, ticket, entry, execution_id) else {
        return Ok(false);
    };
    if !matches!(decision.kind, DecisionKind::Override | DecisionKind::Decline) {
        return Ok(false);
    }
    let database = open_local_db(config_dir).await?;
    let changed = connect_database(&database)
        .await?
        .execute(
            CLAIM_SETTLE,
            (
                ticket.id.0.as_str(),
                i64::from(entry.stage_number),
                flow_id.to_string(),
                execution_id.to_string(),
                decision.id.as_str(),
            ),
        )
        .await?;
    if changed != 0 {
        let _ = broadcasts
            .send(TicketBroadcast::TicketChanged {
                ticket_id: ticket.id.clone(),
            })
            .await;
    }
    if let Some((decision_id, state)) = claim(config_dir, ticket, entry, flow_id, execution_id).await? {
        recover(
            config_dir,
            RunFacts {
                ticket,
                entry,
                run: StageRun {
                    stage_number: entry.stage_number,
                    flow_id,
                    execution_id,
                },
            },
            (&decision_id, &state),
            true,
            broadcasts,
        )
        .await?;
        return Ok(true);
    }
    Ok(false)
}

/// Re-arm a retained claim only after startup confirms the exact child is active.
pub(super) async fn recover(
    config_dir: &Path,
    facts: RunFacts<'_>,
    claim: (&str, &str),
    missing: bool,
    broadcasts: &mpsc::Sender<TicketBroadcast>,
) -> Result<(), TicketError> {
    let RunFacts {
        ticket,
        entry,
        run: StageRun {
            flow_id, execution_id, ..
        },
    } = facts;
    let (decision_id, state) = claim;
    if state == "completed" || state == "missing" {
        return Ok(());
    }
    let database = open_local_db(config_dir).await?;
    let mut connection = connect_database(&database).await?;
    let transaction = connection.transaction().await?;
    let stage = i64::from(entry.stage_number);
    let flow = flow_id.to_string();
    let execution = execution_id.to_string();
    let target = if missing { "missing" } else { "pending" };
    let changed = transaction
        .execute(
            UPDATE_SETTLE,
            (
                ticket.id.0.as_str(),
                stage,
                flow.as_str(),
                execution.as_str(),
                decision_id,
                state,
                target,
            ),
        )
        .await?
        == 1;
    if changed && missing {
        let failure = serde_json::to_string(&LaunchFailure::SettleExecutionMissing)?;
        transaction
            .execute(
                MISSING_SETTLE,
                (
                    ticket.id.0.as_str(),
                    stage,
                    flow.as_str(),
                    execution.as_str(),
                    decision_id,
                    failure,
                ),
            )
            .await?;
    }
    transaction.commit().await?;
    if changed {
        let _ = broadcasts
            .send(TicketBroadcast::TicketChanged {
                ticket_id: ticket.id.clone(),
            })
            .await;
    }
    Ok(())
}

/// Select the latest decision applicable to this exact execution.
pub(super) fn latest<'a>(
    decisions: &'a [GateDecision],
    ticket: &Ticket,
    entry: &TicketEntry,
    execution_id: FlowExecutionId,
) -> Option<&'a GateDecision> {
    decisions.iter().rev().find(|decision| {
        decision.ticket_id == ticket.id.0
            && decision.stage_number == entry.stage_number
            && match decision.kind {
                DecisionKind::Approval => decision.basis.as_ref().is_some_and(|basis| {
                    basis.ticket_id == ticket.id.0
                        && basis.stage_number == entry.stage_number
                        && basis.execution_id == execution_id
                }),
                DecisionKind::Override | DecisionKind::Decline => true,
            }
    })
}

/// Switch the unique run to archive before issuing its one abort outside the actor.
pub(super) async fn begin(
    config_dir: &Path,
    context: &BusRpcContext,
    project: &dyn ProjectSudoService,
    facts: RunFacts<'_>,
    decision: &GateDecision,
    broadcasts: &mpsc::Sender<TicketBroadcast>,
) -> Result<(), TicketError> {
    let RunFacts {
        ticket,
        entry,
        run: StageRun {
            flow_id, execution_id, ..
        },
    } = facts;
    if entry.status != EntryStatus::Running || !matches!(decision.kind, DecisionKind::Override | DecisionKind::Decline)
    {
        return Ok(());
    }
    if matches!(&entry.definition, SequenceDefinition::Stage { stage } if matches!(stage.child, ChildSource::Interactive { .. }))
    {
        return Ok(());
    }
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let claimed = connection
        .execute(
            CLAIM_SETTLE,
            (
                ticket.id.0.as_str(),
                i64::from(entry.stage_number),
                flow_id.to_string(),
                execution_id.to_string(),
                decision.id.as_str(),
            ),
        )
        .await?;
    if claimed != 0 {
        let _ = broadcasts
            .send(TicketBroadcast::TicketChanged {
                ticket_id: ticket.id.clone(),
            })
            .await;
    }
    let Some((claim_id, state)) = claim(config_dir, ticket, entry, flow_id, execution_id).await? else {
        return Ok(());
    };
    if state != "pending" {
        return Ok(());
    }
    project
        .set_workspace_cancel_mode(SetWorkspaceCancelModeInput {
            flow_id,
            cancel_mode: WorkspaceCancelMode::Archive,
        })
        .await
        .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?;
    if connection
        .execute(
            UPDATE_SETTLE,
            (
                ticket.id.0.as_str(),
                i64::from(entry.stage_number),
                flow_id.to_string(),
                execution_id.to_string(),
                claim_id.as_str(),
                "pending",
                "dispatched",
            ),
        )
        .await?
        == 1
    {
        let _ = broadcasts
            .send(TicketBroadcast::TicketChanged {
                ticket_id: ticket.id.clone(),
            })
            .await;
        let context = context.clone();
        tokio::spawn(async move {
            if let Err(error) = dispatch_abort(&context, AbortInput { execution_id }).await {
                tracing::error!(%error, "Ticket settle abort failed");
            }
        });
    }
    Ok(())
}
