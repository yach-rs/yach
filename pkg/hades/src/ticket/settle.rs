use std::collections::HashSet;
use std::path::Path;

use aves::bus::BusRpcContext;
use aves::flow::{AbortInput, FlowExecutionId, FlowId, dispatch_abort};
use aves::utils::database::connect_database;
use corv::DiscussSessionId;
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::gate::{DecisionKind, GateDecision, GateSudoService, ListDecisionsInput};
use crate::project::{LandingOutcome, ProjectError, WorkspaceError};
use crate::utils::database::open_local_db;

use super::commit_message::LandingMessage;
use super::completion::{SequenceEvent, flow_completion, record_snapshot};
use super::engine::{StageEffects, StageRun};
use super::launch::{LaunchRecovery, adopt_child, recover_child, stage_delegation};
use super::messages::TicketBroadcast;
use super::storage_error::TicketStorageError;
use super::types::{
    CloseReason, EntryStatus, FinishedStage, LaunchFailure, SequenceDefinition, StageIdentity, Ticket, TicketEntry,
    TicketError, TicketId, TicketState,
};

const CLAIM_SETTLE: &str = include_str!("queries/claim_settle.sql");
const READ_SETTLE: &str = include_str!("queries/read_settle.sql");
const UPDATE_SETTLE: &str = include_str!("queries/update_settle.sql");
const MISSING_SETTLE: &str = include_str!("queries/missing_settle.sql");
const RECORD_LANDING_DISPOSITION: &str = include_str!("queries/record_landing_disposition.sql");
const LOAD_LANDING_DISPOSITION: &str = include_str!("queries/load_landing_disposition.sql");
const MARK_LANDING_LANDED: &str = include_str!("queries/mark_landing_landed.sql");
const LOAD_LANDING_EFFECT: &str = include_str!("queries/load_landing_effect.sql");
const RECORD_LANDING_LOST: &str = include_str!("queries/record_landing_lost.sql");
const LANDING_RETRY_DUE: &str = include_str!("queries/landing_retry_due.sql");
const CLAIM_CANCEL_SETTLE: &str = include_str!("queries/claim_cancel_settle.sql");
const CLOSE_CANCELLED: &str = include_str!("queries/close_cancelled.sql");
const CANCEL_UNSTARTED_ENTRIES: &str = include_str!("queries/cancel_unstarted_entries.sql");
const FINISH_STAGE: &str = include_str!("queries/finish_stage.sql");
const COMPLETE_SETTLE: &str = include_str!("queries/complete_settle.sql");
/// Basis recorded when cancellation discards an execution that no gate had accepted.
const CANCELLATION_BASIS: &str = "cancellation";
const CANCEL_TICKET: &str = include_str!("queries/cancel_ticket.sql");

/// Immutable ticket and entry snapshot paired with the exact child run.
pub(super) struct RunFacts<'a> {
    pub(super) ticket: &'a Ticket,
    pub(super) entry: &'a TicketEntry,
    pub(super) run: StageRun,
}

/// Route a frozen landing decision to the owner of this stage's execution.
pub(super) async fn land(
    config_dir: &Path,
    context: &BusRpcContext,
    effects: &dyn StageEffects,
    ticket: &Ticket,
    entry: &TicketEntry,
    execution_id: FlowExecutionId,
    decision: LandingOutcome,
) -> Result<bool, TicketError> {
    // A user-workspace stage worked in the project folder itself; there is nothing to land or discard.
    if entry.definition.user_workspace() {
        return Ok(true);
    }
    let delegation = stage_delegation(config_dir, ticket, entry.stage_number).await?;
    let commit_message = if decision == LandingOutcome::Accepted {
        let run = StageRun {
            stage_number: entry.stage_number,
            flow_id: entry.child_flow_id.ok_or(TicketError::LaunchAmbiguous)?,
            execution_id,
        };
        effects
            .admit_preparation(config_dir, context, ticket, run)
            .await?;
        match effects
            .landing_message(config_dir, context, ticket, run)
            .await?
        {
            LandingMessage::Mechanical => None,
            LandingMessage::Ready(message) => Some(message),
            LandingMessage::NotReady => {
                effects
                    .admit_preparation(config_dir, context, ticket, run)
                    .await?;
                return Ok(false);
            }
        }
    } else {
        None
    };
    match delegation {
        Some((id, executor)) => {
            effects
                .land_delegated(id, executor, decision, commit_message)
                .await?
        }
        None => {
            effects
                .land_execution_with_message(execution_id, decision, commit_message)
                .await?
        }
    };
    Ok(true)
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
    if decision.kind != DecisionKind::Override {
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
    if state == "completed" || (state == "missing" && missing) {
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

/// Store the first settled landing disposition; a later conflicting decision fails explicitly.
pub(super) async fn record_disposition(
    config_dir: &Path,
    ticket: &Ticket,
    entry: &TicketEntry,
    flow_id: FlowId,
    execution_id: FlowExecutionId,
    requested: LandingOutcome,
    basis: &str,
) -> Result<LandingOutcome, TicketError> {
    let execution = execution_id.to_string();
    let flow = flow_id.to_string();
    // The caller's snapshot is the state it expects; the insert succeeds only while that state is still durable.
    let expected_state = serde_json::to_string(&ticket.state)?;
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    connection
        .execute(
            RECORD_LANDING_DISPOSITION,
            (
                execution.as_str(),
                ticket.id.0.as_str(),
                i64::from(entry.stage_number),
                flow.as_str(),
                landing_decision_label(requested),
                basis,
                expected_state.as_str(),
            ),
        )
        .await?;
    let mut rows = connection
        .query(LOAD_LANDING_DISPOSITION, (execution.as_str(),))
        .await?;
    // No frozen row and a refused guarded insert means the ticket moved on from this snapshot.
    let row = rows.next().await?.ok_or(TicketError::StageFrozen)?;
    let stored: String = row.get(0)?;
    let settled = match stored.as_str() {
        "accepted" => LandingOutcome::Accepted,
        "discarded" => LandingOutcome::Discarded,
        other => {
            return Err(TicketError::UnexpectedResponse {
                expected: "accepted or discarded".to_owned(),
                actual: other.to_owned(),
            });
        }
    };
    if settled != requested {
        return Err(TicketError::LandingDispositionConflict);
    }
    Ok(settled)
}

/// Durably record that Project accepted this execution's landing handoff; only then may the stage advance.
pub(super) async fn mark_landing_landed(config_dir: &Path, execution_id: FlowExecutionId) -> Result<(), TicketError> {
    let database = open_local_db(config_dir).await?;
    connect_database(&database)
        .await?
        .execute(MARK_LANDING_LANDED, (execution_id.to_string(),))
        .await?;
    Ok(())
}

/// The durable landing effect (`pending` or `landed`) for this execution, if a disposition exists.
pub(super) async fn landing_effect(
    config_dir: &Path,
    execution_id: FlowExecutionId,
) -> Result<Option<String>, TicketError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(LOAD_LANDING_EFFECT, (execution_id.to_string(),))
        .await?;
    let Some(row) = rows.next().await? else {
        return Ok(None);
    };
    Ok(Some(row.get::<String>(0)?))
}

/// Whether a refused handoff can never succeed: the workspace's backing repository lost its commits.
pub(super) fn landing_lost(error: &TicketError) -> bool {
    let TicketError::ProjectValidation(error) = error else {
        return false;
    };
    matches!(&**error, ProjectError::Workspace(error) if matches!(&**error, WorkspaceError::BackingObjectsMissing(_)))
}

/// Records the stage's landing as permanently lost, so it shows as failed and is no longer retried.
pub(super) async fn record_landing_lost(
    config_dir: &Path,
    ticket: &Ticket,
    entry: &TicketEntry,
    flow_id: FlowId,
    execution_id: FlowExecutionId,
    broadcasts: &mpsc::Sender<TicketBroadcast>,
) -> Result<(), TicketError> {
    let failure = serde_json::to_string(&LaunchFailure::LandingLost)?;
    let database = open_local_db(config_dir).await?;
    let changed = connect_database(&database)
        .await?
        .execute(
            RECORD_LANDING_LOST,
            (
                ticket.id.0.as_str(),
                i64::from(entry.stage_number),
                flow_id.to_string(),
                execution_id.to_string(),
                failure,
            ),
        )
        .await?;
    if changed > 0 {
        let _ = broadcasts
            .send(TicketBroadcast::TicketChanged {
                ticket_id: ticket.id.clone(),
            })
            .await;
    }
    Ok(())
}

/// A pending landing is retried unless it has been recorded as permanently lost.
pub(super) async fn landing_retry_due(config_dir: &Path, execution_id: FlowExecutionId) -> Result<bool, TicketError> {
    let lost = serde_json::to_string(&LaunchFailure::LandingLost)?;
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(LANDING_RETRY_DUE, (execution_id.to_string(), lost))
        .await?;
    Ok(rows.next().await?.is_some())
}

fn landing_decision_label(outcome: LandingOutcome) -> &'static str {
    match outcome {
        LandingOutcome::Accepted => "accepted",
        LandingOutcome::Discarded => "discarded",
    }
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
                DecisionKind::Override => true,
                DecisionKind::Decline => false,
            }
    })
}

/// Stored settled disposition for an execution: decision label, landing effect, and basis.
async fn stored_disposition(
    config_dir: &Path,
    execution_id: FlowExecutionId,
) -> Result<Option<(String, String, String)>, TicketError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(LOAD_LANDING_DISPOSITION, (execution_id.to_string(),))
        .await?;
    let Some(row) = rows.next().await? else {
        return Ok(None);
    };
    let decision: String = row.get(0)?;
    let effect: String = row.get(1)?;
    let basis: String = row.get(2)?;
    Ok(Some((decision, effect, basis)))
}

fn parse_outcome(label: &str) -> Result<LandingOutcome, TicketError> {
    match label {
        "accepted" => Ok(LandingOutcome::Accepted),
        "discarded" => Ok(LandingOutcome::Discarded),
        other => Err(TicketError::UnexpectedResponse {
            expected: "accepted or discarded".to_owned(),
            actual: other.to_owned(),
        }),
    }
}

/// Accepted work keeps its finished outcome; discarded cancelled work finishes as declined, never completed.
fn finished_outcome(settled: LandingOutcome, basis: &str) -> FinishedStage {
    match settled {
        LandingOutcome::Accepted if basis == "override" => FinishedStage::OverrideSettled,
        LandingOutcome::Accepted => FinishedStage::Completed,
        LandingOutcome::Discarded if basis == "publication" => FinishedStage::Failed,
        LandingOutcome::Discarded => FinishedStage::Declined,
    }
}

/// Record the cancellation request as the stable claim identity for the running execution.
async fn claim_cancellation(
    config_dir: &Path,
    ticket: &Ticket,
    entry: &TicketEntry,
    run: StageRun,
    request_id: Uuid,
) -> Result<(), TicketError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let flow = run.flow_id.to_string();
    let execution = run.execution_id.to_string();
    let decision = request_id.to_string();
    let cancelling = serde_json::to_string(&TicketState::Cancelling { request_id })?;
    connection
        .execute(
            CLAIM_CANCEL_SETTLE,
            (
                ticket.id.0.as_str(),
                i64::from(entry.stage_number),
                flow.as_str(),
                execution.as_str(),
                decision.as_str(),
                cancelling.as_str(),
            ),
        )
        .await?;
    Ok(())
}

/// Single transaction that closes a cancelling ticket; `finish` also settles the current run's stage row.
/// Returns false when the guard no longer matches (already closed, or a different request), and writes nothing.
async fn write_cancelled_close(
    config_dir: &Path,
    ticket: &Ticket,
    request_id: Uuid,
    finish: Option<(&TicketEntry, FlowId, FlowExecutionId, FinishedStage)>,
) -> Result<bool, TicketError> {
    let database = open_local_db(config_dir).await?;
    let mut connection = connect_database(&database).await?;
    let transaction = connection.transaction().await?;
    let stage = i64::from(ticket.current_stage);
    let cancelling = serde_json::to_string(&TicketState::Cancelling { request_id })?;
    let closed = serde_json::to_string(&TicketState::Closed {
        reason: CloseReason::Cancelled,
    })?;
    let never_started = serde_json::to_string(&EntryStatus::NeverStartedCancelled)?;
    let changed = transaction
        .execute(
            CLOSE_CANCELLED,
            (ticket.id.0.as_str(), cancelling.as_str(), closed.as_str()),
        )
        .await?;
    if changed != 1 {
        return Ok(false);
    }
    if let Some((entry, flow_id, execution_id, outcome)) = finish {
        let flow = flow_id.to_string();
        let execution = execution_id.to_string();
        let decision = request_id.to_string();
        if !matches!(entry.status, EntryStatus::Finished { .. }) {
            let status = serde_json::to_string(&EntryStatus::Finished { outcome })?;
            let finished = transaction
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
                .await?;
            if finished != 1 {
                return Ok(false);
            }
        }
        transaction
            .execute(
                COMPLETE_SETTLE,
                (
                    ticket.id.0.as_str(),
                    stage,
                    flow.as_str(),
                    execution.as_str(),
                    decision.as_str(),
                ),
            )
            .await?;
    }
    transaction
        .execute(
            CANCEL_UNSTARTED_ENTRIES,
            (ticket.id.0.as_str(), never_started.as_str(), stage),
        )
        .await?;
    transaction.commit().await?;
    Ok(true)
}

/// Settles the current run of a cancelling ticket. Gate advancement never runs here.
/// Waits for real terminal evidence before any Discarded disposition; an existing settled disposition is kept.
pub(super) async fn cancel_run(
    config_dir: &Path,
    context: &BusRpcContext,
    effects: &dyn StageEffects,
    ticket: &Ticket,
    run: StageRun,
    request_id: Uuid,
    broadcasts: &mpsc::Sender<TicketBroadcast>,
) -> Result<bool, TicketError> {
    if !fence_merge_back(config_dir, context, ticket).await? {
        return Ok(false);
    }
    let Some(entry) = ticket
        .entries
        .iter()
        .find(|entry| entry.stage_number == run.stage_number)
    else {
        return Ok(false);
    };
    if ticket.current_stage != run.stage_number
        || entry.child_flow_id != Some(run.flow_id)
        || entry.execution_id != Some(run.execution_id)
    {
        return Ok(false);
    }
    let Some(completion) = flow_completion(config_dir, run.execution_id).await? else {
        // The abort acknowledgment is only a dispatch receipt; the terminal snapshot settles the claim.
        if entry.status == EntryStatus::Running {
            claim_cancellation(config_dir, ticket, entry, run, request_id).await?;
            let decision = request_id.to_string();
            begin(
                config_dir,
                context,
                effects,
                RunFacts { ticket, entry, run },
                &decision,
                DecisionKind::Decline,
                broadcasts,
            )
            .await?;
        }
        return Ok(false);
    };
    if completion.flow_id != run.flow_id {
        return Ok(false);
    }
    let stored = stored_disposition(config_dir, run.execution_id).await?;
    let (requested, basis) = match &stored {
        Some((decision, _, basis)) => (parse_outcome(decision)?, basis.as_str()),
        None => (LandingOutcome::Discarded, CANCELLATION_BASIS),
    };
    let settled = record_disposition(
        config_dir,
        ticket,
        entry,
        run.flow_id,
        run.execution_id,
        requested,
        basis,
    )
    .await?;
    if landing_effect(config_dir, run.execution_id)
        .await?
        .as_deref()
        != Some("landed")
    {
        if matches!(
            effects
                .quiesce_writers(config_dir, context, ticket, run)
                .await?,
            super::review::WritersState::Pending
        ) {
            return Ok(false);
        }
        match land(config_dir, context, effects, ticket, entry, run.execution_id, settled).await {
            Ok(true) => mark_landing_landed(config_dir, run.execution_id).await?,
            Ok(false) => return Ok(false),
            Err(error) => {
                tracing::warn!(%error, "Cancellation landing handoff left pending");
                return Ok(false);
            }
        }
    }
    let outcome = finished_outcome(settled, basis);
    let closed = write_cancelled_close(
        config_dir,
        ticket,
        request_id,
        Some((entry, run.flow_id, run.execution_id, outcome)),
    )
    .await?;
    if closed {
        let _ = broadcasts
            .send(TicketBroadcast::TicketChanged {
                ticket_id: ticket.id.clone(),
            })
            .await;
    }
    Ok(false)
}

/// Closes a cancelling ticket whose current stage never started. Any recorded child must be verified absent first.
pub(super) async fn close_unstarted_cancellation(
    config_dir: &Path,
    ticket: &Ticket,
    request_id: Uuid,
    verified_absent: bool,
    broadcasts: &mpsc::Sender<TicketBroadcast>,
) -> Result<bool, TicketError> {
    if ticket.state != (TicketState::Cancelling { request_id }) {
        return Ok(false);
    }
    let Some(entry) = ticket
        .entries
        .iter()
        .find(|entry| entry.stage_number == ticket.current_stage)
    else {
        return Ok(false);
    };
    let unstarted = matches!(entry.status, EntryStatus::Upcoming | EntryStatus::LaunchFailed)
        && entry.execution_id.is_none()
        && (entry.child_flow_id.is_none() || verified_absent);
    if !unstarted {
        return Ok(false);
    }
    let closed = write_cancelled_close(config_dir, ticket, request_id, None).await?;
    if closed {
        let _ = broadcasts
            .send(TicketBroadcast::TicketChanged {
                ticket_id: ticket.id.clone(),
            })
            .await;
    }
    Ok(closed)
}

/// Settles a cancelling ticket whose current stage has no execution. It closes, adopts, or waits; it never advances.
/// A recorded child is recovered by its unique flow before any absence is claimed.
pub(super) async fn cancel_unstarted(
    config_dir: &Path,
    context: &BusRpcContext,
    ticket: &Ticket,
    events: &mpsc::Sender<SequenceEvent>,
    broadcasts: &mpsc::Sender<TicketBroadcast>,
) -> Result<bool, TicketError> {
    if !fence_merge_back(config_dir, context, ticket).await? {
        return Ok(false);
    }
    let TicketState::Cancelling { request_id } = ticket.state else {
        return Ok(false);
    };
    let Some(entry) = ticket
        .entries
        .iter()
        .find(|entry| entry.stage_number == ticket.current_stage)
    else {
        return Ok(false);
    };
    if entry.execution_id.is_some() {
        return Ok(false);
    }
    let Some(flow_id) = entry.child_flow_id else {
        close_unstarted_cancellation(config_dir, ticket, request_id, false, broadcasts).await?;
        return Ok(false);
    };
    let stage = StageIdentity {
        ticket_id: ticket.id.clone(),
        stage_number: entry.stage_number,
    };
    match recover_child(context, flow_id).await? {
        LaunchRecovery::Active(detail) => {
            adopt_child(config_dir, &stage, flow_id, detail.execution.execution_id).await?;
            let _ = broadcasts
                .send(TicketBroadcast::TicketChanged {
                    ticket_id: ticket.id.clone(),
                })
                .await;
            let _ = events
                .send(SequenceEvent::Decision {
                    ticket_id: ticket.id.0.clone(),
                    stage_number: entry.stage_number,
                })
                .await;
        }
        LaunchRecovery::Terminal(detail) => {
            adopt_child(config_dir, &stage, flow_id, detail.execution.execution_id).await?;
            let _ = broadcasts
                .send(TicketBroadcast::TicketChanged {
                    ticket_id: ticket.id.clone(),
                })
                .await;
            record_snapshot(config_dir, events, detail.execution, true).await?;
        }
        LaunchRecovery::Absent => {
            close_unstarted_cancellation(config_dir, ticket, request_id, true, broadcasts).await?;
        }
    }
    Ok(false)
}

/// Wait for any active supplemental return to terminate before closing the ticket.
async fn fence_merge_back(config_dir: &Path, context: &BusRpcContext, ticket: &Ticket) -> Result<bool, TicketError> {
    let db = open_local_db(config_dir).await?;
    let conn = connect_database(&db).await?;
    for entry in &ticket.entries {
        let Some(record) = super::queries::get_merge_back(&conn, &ticket.id, entry.stage_number).await? else {
            continue;
        };
        if record.state != super::types::MergeBackState::Running {
            continue;
        }
        let flow = record.flow_id.ok_or(TicketError::LaunchAmbiguous)?;
        match recover_child(context, flow).await? {
            LaunchRecovery::Active(detail) => {
                if record
                    .execution_id
                    .is_some_and(|id| id != detail.execution.execution_id)
                {
                    return Err(TicketError::LaunchAmbiguous);
                }
                dispatch_abort(
                    context,
                    AbortInput {
                        execution_id: detail.execution.execution_id,
                    },
                )
                .await
                .map_err(TicketStorageError::from)?;
                return Ok(false);
            }
            LaunchRecovery::Terminal(_) => {}
            LaunchRecovery::Absent => return Err(TicketError::LaunchAmbiguous),
        }
    }
    Ok(true)
}

/// Durably moves an Active ticket to Cancelling; returns rows changed, so a repeat keeps the stored request id.
pub(super) async fn record_cancel_request(
    config_dir: &Path,
    ticket_id: &TicketId,
    request_id: Uuid,
) -> Result<u64, TicketError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let active = serde_json::to_string(&TicketState::Active)?;
    let cancelling = serde_json::to_string(&TicketState::Cancelling { request_id })?;
    Ok(connection
        .execute(CANCEL_TICKET, (ticket_id.0.as_str(), cancelling, active))
        .await?)
}

/// Request cancellation without racing an in-flight launch, retaining the first request identity.
pub(super) async fn request_cancel(
    config_dir: &Path,
    ticket_id: &TicketId,
    launch_busy: bool,
    ready_sessions: &HashSet<DiscussSessionId>,
    events: &mpsc::Sender<SequenceEvent>,
    broadcasts: &mpsc::Sender<TicketBroadcast>,
) -> Result<Ticket, TicketError> {
    if launch_busy {
        return Err(TicketError::LaunchBusy);
    }
    let ticket = super::shape::read_ticket(config_dir, ticket_id, ready_sessions).await?;
    if matches!(ticket.state, TicketState::Closed { .. }) {
        return Ok(ticket);
    }
    if ticket.state == TicketState::Active {
        record_cancel_request(config_dir, ticket_id, Uuid::new_v4()).await?;
    }
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    super::commit_message::fence_preparation(&connection, ticket_id, ticket.current_stage).await?;
    let ticket = super::shape::read_ticket(config_dir, ticket_id, ready_sessions).await?;
    match ticket.state {
        TicketState::Closed { .. } => return Ok(ticket),
        TicketState::Active => return Err(TicketError::StageFrozen),
        TicketState::Cancelling { .. } => {}
    }
    wake_cancelling(ticket_id, ticket.current_stage, events, broadcasts).await?;
    Ok(ticket)
}

/// Enqueues the current stage's decision so the engine settles the cancelling run, then announces the change.
pub(super) async fn wake_cancelling(
    ticket_id: &TicketId,
    stage_number: u32,
    events: &mpsc::Sender<SequenceEvent>,
    broadcasts: &mpsc::Sender<TicketBroadcast>,
) -> Result<(), TicketError> {
    events
        .send(SequenceEvent::Decision {
            ticket_id: ticket_id.0.clone(),
            stage_number,
        })
        .await
        .map_err(|_| TicketError::ChannelSend {
            target_domain: "ticket".to_owned(),
            operation: "cancel".to_owned(),
            cause: "Could not send the ticket request.".to_owned(),
        })?;
    let _ = broadcasts
        .send(TicketBroadcast::TicketChanged {
            ticket_id: ticket_id.clone(),
        })
        .await;
    Ok(())
}

/// Switch the unique run to archive before issuing its one abort outside the actor.
pub(super) async fn begin(
    config_dir: &Path,
    context: &BusRpcContext,
    effects: &dyn StageEffects,
    facts: RunFacts<'_>,
    decision_id: &str,
    kind: DecisionKind,
    broadcasts: &mpsc::Sender<TicketBroadcast>,
) -> Result<(), TicketError> {
    let RunFacts {
        ticket,
        entry,
        run: StageRun {
            flow_id, execution_id, ..
        },
    } = facts;
    if entry.status != EntryStatus::Running
        || (kind != DecisionKind::Override && !matches!(ticket.state, TicketState::Cancelling { .. }))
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
                decision_id,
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
    let delegation = stage_delegation(config_dir, ticket, entry.stage_number).await?;
    if delegation.is_none() {
        effects.archive_before_abort(flow_id).await?;
    }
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
        != 1
    {
        return Ok(());
    }
    let _ = broadcasts
        .send(TicketBroadcast::TicketChanged {
            ticket_id: ticket.id.clone(),
        })
        .await;
    // Acknowledgment is only a dispatch receipt; terminal evidence still settles the claim.
    let result = match delegation {
        Some((id, executor)) => effects.interrupt_delegated(id, executor).await,
        None => effects
            .abort(context, execution_id)
            .await
            .map_err(|error| TicketError::from(TicketStorageError::from(error))),
    };
    if let Err(error) = result {
        // Reopen the same claim so the mailbox retry re-drives abort; a terminal that already
        // moved it past `dispatched` makes this compare-and-set a no-op.
        connection
            .execute(
                UPDATE_SETTLE,
                (
                    ticket.id.0.as_str(),
                    i64::from(entry.stage_number),
                    flow_id.to_string(),
                    execution_id.to_string(),
                    claim_id.as_str(),
                    "dispatched",
                    "pending",
                ),
            )
            .await?;
        let _ = broadcasts
            .send(TicketBroadcast::TicketChanged {
                ticket_id: ticket.id.clone(),
            })
            .await;
        tracing::warn!(%error, "Ticket settle abort dispatch failed; retry scheduled");
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    use aves::bus::BusRpcContext;
    use aves::flow::{FlowError, FlowExecutionId, FlowId};
    use aves::utils::database::connect_database;
    use tempfile::tempdir;
    use tokio::sync::mpsc;
    use uuid::Uuid;

    use super::{
        CLAIM_SETTLE, RunFacts, UPDATE_SETTLE, begin, cancel_unstarted, close_unstarted_cancellation,
        record_disposition,
    };
    use crate::gate::{DecisionKind, GateDecision, GateEvaluation, GatePolicySelection, StageOutcomeEvidence};
    use crate::project::{LandingOutcome, ProjectLandingState};
    use crate::ticket::completion::SequenceEvent;
    use crate::ticket::engine::{StageEffects, StageRun, process};
    use crate::ticket::types::{
        ChildSource, CloseReason, EntryStatus, FinishedStage, ProjectId, SequenceDefinition, Ticket, TicketEntry,
        TicketError, TicketId, TicketState,
    };
    use crate::utils::database::open_local_db;
    use crate::utils::migrations::apply_all_migrations;

    const SEED_TICKET: &str = "INSERT INTO tickets (id, project_id, title, state, current_stage, shape_path) VALUES (?1, ?2, ?3, '\"active\"', 1, '')";
    const SEED_STAGE: &str = "INSERT INTO ticket_stages (ticket_id, stage_number, definition, status, child_flow_id, execution_id) VALUES (?1, 1, ?2, '\"running\"', ?3, ?4)";

    /// Records archive and abort calls for settlement tests.
    #[derive(Default)]
    struct AbortEffects {
        archived: Mutex<u32>,
        abort_succeeds: bool,
        aborted: Mutex<Vec<FlowExecutionId>>,
        interrupted: Mutex<Vec<Uuid>>,
    }

    impl AbortEffects {
        fn archived(&self) -> u32 {
            *self.archived.lock().unwrap()
        }
    }

    #[async_trait::async_trait]
    impl StageEffects for AbortEffects {
        async fn list_decisions(&self, _ticket_id: &str, _stage_number: u32) -> Result<Vec<GateDecision>, TicketError> {
            Ok(Vec::new())
        }

        async fn evaluate_gate(
            &self,
            _project_id: String,
            _selection: GatePolicySelection,
            _evidence: StageOutcomeEvidence,
        ) -> Result<GateEvaluation, TicketError> {
            Ok(GateEvaluation::WaitingForWork)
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
            _outcome: LandingOutcome,
        ) -> Result<(), TicketError> {
            Ok(())
        }

        async fn archive_before_abort(&self, _flow_id: FlowId) -> Result<(), TicketError> {
            *self.archived.lock().unwrap() += 1;
            Ok(())
        }

        async fn abort(&self, _context: &BusRpcContext, execution_id: FlowExecutionId) -> Result<(), FlowError> {
            self.aborted.lock().unwrap().push(execution_id);
            if self.abort_succeeds {
                Ok(())
            } else {
                Err(FlowError::RequestChannelClosed)
            }
        }

        async fn interrupt_delegated(
            &self,
            id: Uuid,
            _executor: aves::auth::MachineIssuerId,
        ) -> Result<(), TicketError> {
            self.interrupted.lock().unwrap().push(id);
            if self.abort_succeeds {
                Ok(())
            } else {
                Err(TicketError::ProjectValidation(Box::new(
                    crate::project::ProjectError::RemoteUnavailable,
                )))
            }
        }
    }

    async fn seed_running_stage(
        directory: &Path,
        ticket: &Ticket,
        entry: &TicketEntry,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    ) {
        let database = open_local_db(directory).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        connection
            .execute(
                SEED_TICKET,
                (
                    ticket.id.0.as_str(),
                    ticket.project_id.0.as_str(),
                    ticket.title.as_str(),
                ),
            )
            .await
            .unwrap();
        let definition = serde_json::to_string(&entry.definition).unwrap();
        connection
            .execute(
                SEED_STAGE,
                (
                    ticket.id.0.as_str(),
                    definition.as_str(),
                    flow_id.to_string(),
                    execution_id.to_string(),
                ),
            )
            .await
            .unwrap();
    }

    async fn claim_rows(directory: &Path, execution_id: FlowExecutionId) -> Vec<(String, String)> {
        let database = open_local_db(directory).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let mut rows = connection
            .query(
                "SELECT decision_id, state FROM ticket_stage_settle WHERE execution_id = ?1",
                (execution_id.to_string(),),
            )
            .await
            .unwrap();
        let mut found = Vec::new();
        while let Some(row) = rows.next().await.unwrap() {
            found.push((row.get::<String>(0).unwrap(), row.get::<String>(1).unwrap()));
        }
        found
    }

    fn facts<'a>(
        ticket: &'a Ticket,
        entry: &'a TicketEntry,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    ) -> RunFacts<'a> {
        RunFacts {
            ticket,
            entry,
            run: StageRun {
                stage_number: 1,
                flow_id,
                execution_id,
            },
        }
    }

    fn fixture() -> (Ticket, TicketEntry, FlowId, FlowExecutionId) {
        let flow_id = FlowId(Uuid::new_v4());
        let execution_id = FlowExecutionId(Uuid::new_v4());
        let entry = TicketEntry {
            stage_number: 1,
            definition: SequenceDefinition::Publication {
                child: ChildSource::Referenced { flow_id },
                name: None,
            },
            status: EntryStatus::Running,
            child_flow_id: Some(flow_id),
            execution_id: Some(execution_id),
            session_id: None,
            session_state: None,
            launch_failure: None,
            sequence_state: None,
            reopen_reason: None,
        };
        let ticket = Ticket {
            id: TicketId("ticket-1".to_owned()),
            project_id: ProjectId("project-1".to_owned()),
            title: "ticket".to_owned(),
            work_instruction: None,
            tags: Vec::new(),
            state: TicketState::Active,
            current_stage: 1,
            entries: vec![entry.clone()],
            closed_at: None,
        };
        (ticket, entry, flow_id, execution_id)
    }

    #[tokio::test]
    async fn public_cancel_guard_and_repeated_requests_preserve_identity() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let (ticket, entry, flow_id, execution_id) = fixture();
        seed_running_stage(directory.path(), &ticket, &entry, flow_id, execution_id).await;
        let (events, mut event_rx) = mpsc::channel(8);
        let (broadcasts, _broadcast_rx) = mpsc::channel(8);
        let ready = std::collections::HashSet::new();

        let busy = super::request_cancel(directory.path(), &ticket.id, true, &ready, &events, &broadcasts).await;
        assert!(matches!(busy, Err(TicketError::LaunchBusy)));
        assert_eq!(ticket_state(directory.path()).await.as_deref(), Some("\"active\""));
        assert!(event_rx.try_recv().is_err());

        let first = super::request_cancel(directory.path(), &ticket.id, false, &ready, &events, &broadcasts)
            .await
            .unwrap();
        let second = super::request_cancel(directory.path(), &ticket.id, false, &ready, &events, &broadcasts)
            .await
            .unwrap();
        assert!(matches!(first.state, TicketState::Cancelling { .. }));
        assert_eq!(first.state, second.state);
        assert!(matches!(
            event_rx.try_recv(),
            Ok(SequenceEvent::Decision { stage_number: 1, .. })
        ));
        assert!(matches!(
            event_rx.try_recv(),
            Ok(SequenceEvent::Decision { stage_number: 1, .. })
        ));
    }

    #[tokio::test]
    async fn first_landing_disposition_is_durable_and_conflicts_fail() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let (ticket, entry, flow_id, execution_id) = fixture();
        seed_running_stage(directory.path(), &ticket, &entry, flow_id, execution_id).await;

        let first = record_disposition(
            directory.path(),
            &ticket,
            &entry,
            flow_id,
            execution_id,
            LandingOutcome::Accepted,
            "gate_open",
        )
        .await
        .unwrap();
        assert_eq!(first, LandingOutcome::Accepted);

        let repeat = record_disposition(
            directory.path(),
            &ticket,
            &entry,
            flow_id,
            execution_id,
            LandingOutcome::Accepted,
            "gate_open",
        )
        .await
        .unwrap();
        assert_eq!(repeat, LandingOutcome::Accepted);

        let conflict = record_disposition(
            directory.path(),
            &ticket,
            &entry,
            flow_id,
            execution_id,
            LandingOutcome::Discarded,
            "decline",
        )
        .await;
        assert!(matches!(conflict, Err(TicketError::LandingDispositionConflict)));
    }

    #[tokio::test]
    async fn restart_retries_keep_first_settled_disposition_and_basis() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let (ticket, entry, flow_id, execution_id) = fixture();
        seed_running_stage(directory.path(), &ticket, &entry, flow_id, execution_id).await;
        record_disposition(
            directory.path(),
            &ticket,
            &entry,
            flow_id,
            execution_id,
            LandingOutcome::Accepted,
            "gate_open",
        )
        .await
        .unwrap();

        // A restart that recomputes the same outcome under a different basis keeps the first basis.
        let same_outcome = record_disposition(
            directory.path(),
            &ticket,
            &entry,
            flow_id,
            execution_id,
            LandingOutcome::Accepted,
            "override",
        )
        .await
        .unwrap();
        assert_eq!(same_outcome, LandingOutcome::Accepted);

        let conflict = record_disposition(
            directory.path(),
            &ticket,
            &entry,
            flow_id,
            execution_id,
            LandingOutcome::Discarded,
            "decline",
        )
        .await;
        assert!(matches!(conflict, Err(TicketError::LandingDispositionConflict)));

        // The conflict must not overwrite the stored disposition, so a later retry still settles as accepted.
        let database = open_local_db(directory.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let mut rows = connection
            .query(
                "SELECT decision || '|' || basis || '|' || landing_effect FROM ticket_landing_dispositions WHERE execution_id = ?1",
                (execution_id.to_string().as_str(),),
            )
            .await
            .unwrap();
        let stored: String = rows.next().await.unwrap().unwrap().get(0).unwrap();
        assert_eq!(stored, "accepted|gate_open|pending");
    }

    /// A failed abort leaves the claim pending so a retry re-drives it.
    #[tokio::test]
    async fn delegated_interrupt_reverts_pending_on_unavailable_and_retries() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let (ticket, entry, flow_id, execution_id) = fixture();
        seed_running_stage(directory.path(), &ticket, &entry, flow_id, execution_id).await;
        let id = Uuid::new_v4();
        let executor = aves::auth::MachineIssuerId::from(iroh::SecretKey::from_bytes(&[8; 32]).public());
        let database = open_local_db(directory.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        connection
            .execute(
                "UPDATE ticket_stages SET delegation_id = ?1, placement_machine = ?2 WHERE ticket_id = ?3",
                (id.to_string(), executor.to_string(), ticket.id.0.as_str()),
            )
            .await
            .unwrap();
        let (broadcasts, _receiver) = mpsc::channel(8);
        let failing = AbortEffects::default();
        assert!(
            begin(
                directory.path(),
                &BusRpcContext::unavailable(),
                &failing,
                facts(&ticket, &entry, flow_id, execution_id),
                "decision-1",
                DecisionKind::Override,
                &broadcasts
            )
            .await
            .is_err()
        );
        assert_eq!(*failing.interrupted.lock().unwrap(), vec![id]);
        assert_eq!(failing.archived(), 0);
        assert!(failing.aborted.lock().unwrap().is_empty());
        assert_eq!(
            claim_rows(directory.path(), execution_id).await,
            vec![("decision-1".to_owned(), "pending".to_owned())]
        );
        let recovered = AbortEffects {
            abort_succeeds: true,
            ..Default::default()
        };
        begin(
            directory.path(),
            &BusRpcContext::unavailable(),
            &recovered,
            facts(&ticket, &entry, flow_id, execution_id),
            "decision-1",
            DecisionKind::Override,
            &broadcasts,
        )
        .await
        .unwrap();
        assert_eq!(*recovered.interrupted.lock().unwrap(), vec![id]);
        assert_eq!(
            claim_rows(directory.path(), execution_id).await,
            vec![("decision-1".to_owned(), "dispatched".to_owned())]
        );
    }

    #[tokio::test]
    async fn failed_abort_dispatch_reverts_the_claim_so_a_retry_redispatches() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let (ticket, entry, flow_id, execution_id) = fixture();
        seed_running_stage(directory.path(), &ticket, &entry, flow_id, execution_id).await;
        let effects = AbortEffects::default();
        let context = BusRpcContext::unavailable();
        let (broadcasts, _receiver) = mpsc::channel(8);

        let first = begin(
            directory.path(),
            &context,
            &effects,
            facts(&ticket, &entry, flow_id, execution_id),
            "decision-1",
            DecisionKind::Override,
            &broadcasts,
        )
        .await;
        assert!(first.is_err());
        assert_eq!(effects.archived(), 1);
        assert_eq!(
            claim_rows(directory.path(), execution_id).await,
            vec![("decision-1".to_owned(), "pending".to_owned())]
        );

        // The retry finds the same pending claim, archives again, and does not insert a second claim.
        let second = begin(
            directory.path(),
            &context,
            &effects,
            facts(&ticket, &entry, flow_id, execution_id),
            "decision-1",
            DecisionKind::Override,
            &broadcasts,
        )
        .await;
        assert!(second.is_err());
        assert_eq!(effects.archived(), 2);
        assert_eq!(*effects.aborted.lock().unwrap(), vec![execution_id, execution_id]);
        assert_eq!(
            claim_rows(directory.path(), execution_id).await,
            vec![("decision-1".to_owned(), "pending".to_owned())]
        );
    }

    /// A positive abort acknowledgment leaves one dispatched claim; a repeat begin neither archives nor re-aborts.
    #[tokio::test]
    async fn acknowledged_abort_leaves_one_dispatched_claim_and_is_not_redispatched() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let (ticket, entry, flow_id, execution_id) = fixture();
        seed_running_stage(directory.path(), &ticket, &entry, flow_id, execution_id).await;
        let effects = AbortEffects {
            abort_succeeds: true,
            ..Default::default()
        };
        let context = BusRpcContext::unavailable();
        let (broadcasts, _receiver) = mpsc::channel(8);

        let first = begin(
            directory.path(),
            &context,
            &effects,
            facts(&ticket, &entry, flow_id, execution_id),
            "decision-1",
            DecisionKind::Override,
            &broadcasts,
        )
        .await;
        assert!(first.is_ok());
        assert_eq!(effects.archived(), 1);
        assert_eq!(
            claim_rows(directory.path(), execution_id).await,
            vec![("decision-1".to_owned(), "dispatched".to_owned())]
        );

        // The claim is no longer pending, so the repeat returns before archiving or sending another abort.
        let second = begin(
            directory.path(),
            &context,
            &effects,
            facts(&ticket, &entry, flow_id, execution_id),
            "decision-1",
            DecisionKind::Override,
            &broadcasts,
        )
        .await;
        assert!(second.is_ok());
        assert_eq!(effects.archived(), 1);
        assert_eq!(*effects.aborted.lock().unwrap(), vec![execution_id]);
        assert_eq!(
            claim_rows(directory.path(), execution_id).await,
            vec![("decision-1".to_owned(), "dispatched".to_owned())]
        );
    }

    /// A terminal that already completed the claim must not be reopened by a late abort-failure revert.
    #[tokio::test]
    async fn completed_terminal_is_not_reopened_by_a_late_abort_revert() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let (ticket, entry, flow_id, execution_id) = fixture();
        seed_running_stage(directory.path(), &ticket, &entry, flow_id, execution_id).await;
        let database = open_local_db(directory.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let ticket_id = ticket.id.0.clone();
        let flow = flow_id.to_string();
        let execution = execution_id.to_string();

        connection
            .execute(
                CLAIM_SETTLE,
                (
                    ticket_id.as_str(),
                    1_i64,
                    flow.as_str(),
                    execution.as_str(),
                    "decision-1",
                ),
            )
            .await
            .unwrap();
        connection
            .execute(
                UPDATE_SETTLE,
                (
                    ticket_id.as_str(),
                    1_i64,
                    flow.as_str(),
                    execution.as_str(),
                    "decision-1",
                    "pending",
                    "dispatched",
                ),
            )
            .await
            .unwrap();
        // Terminal evidence completes the claim (same effect as complete_settle.sql).
        connection
            .execute(
                "UPDATE ticket_stage_settle SET state = 'completed' WHERE execution_id = ?1",
                (execution.as_str(),),
            )
            .await
            .unwrap();

        let revert = connection
            .execute(
                UPDATE_SETTLE,
                (
                    ticket_id.as_str(),
                    1_i64,
                    flow.as_str(),
                    execution.as_str(),
                    "decision-1",
                    "dispatched",
                    "pending",
                ),
            )
            .await
            .unwrap();
        assert_eq!(revert, 0);
        assert_eq!(
            claim_rows(directory.path(), execution_id).await,
            vec![("decision-1".to_owned(), "completed".to_owned())]
        );
    }

    /// Project stand-in for cancellation: records handoffs and can refuse them to model a pending landing.
    #[derive(Default)]
    struct CancelEffects {
        land_fails: bool,
        landed: Mutex<Vec<LandingOutcome>>,
        abort_succeeds: AtomicBool,
        aborted: Mutex<Vec<FlowExecutionId>>,
    }

    impl CancelEffects {
        fn landed(&self) -> Vec<LandingOutcome> {
            self.landed.lock().unwrap().clone()
        }
    }

    #[async_trait::async_trait]
    impl StageEffects for CancelEffects {
        async fn list_decisions(&self, _ticket_id: &str, _stage_number: u32) -> Result<Vec<GateDecision>, TicketError> {
            Ok(Vec::new())
        }

        async fn evaluate_gate(
            &self,
            _project_id: String,
            _selection: GatePolicySelection,
            _evidence: StageOutcomeEvidence,
        ) -> Result<GateEvaluation, TicketError> {
            Ok(GateEvaluation::WaitingForWork)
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
            Ok(())
        }

        async fn abort(&self, _context: &BusRpcContext, execution_id: FlowExecutionId) -> Result<(), FlowError> {
            self.aborted.lock().unwrap().push(execution_id);
            if self.abort_succeeds.load(Ordering::SeqCst) {
                Ok(())
            } else {
                Err(FlowError::RequestChannelClosed)
            }
        }
    }

    /// Running stage 1 with an upcoming stage 2, already cancelling under `request_id`.
    fn cancelling_fixture(request_id: Uuid) -> (Ticket, FlowId, FlowExecutionId) {
        let (mut ticket, entry, flow_id, execution_id) = fixture();
        ticket.state = TicketState::Cancelling { request_id };
        ticket.entries.push(TicketEntry {
            stage_number: 2,
            status: EntryStatus::Upcoming,
            child_flow_id: None,
            execution_id: None,
            ..entry
        });
        (ticket, flow_id, execution_id)
    }

    async fn seed_cancelling(directory: &Path, ticket: &Ticket) {
        let database = open_local_db(directory).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let state = serde_json::to_string(&ticket.state).unwrap();
        connection
            .execute(
                "INSERT INTO tickets (id, project_id, title, state, current_stage, shape_path) VALUES (?1, ?2, ?3, ?4, 1, '')",
                (ticket.id.0.as_str(), ticket.project_id.0.as_str(), ticket.title.as_str(), state.as_str()),
            )
            .await
            .unwrap();
        for entry in &ticket.entries {
            let definition = serde_json::to_string(&entry.definition).unwrap();
            let status = serde_json::to_string(&entry.status).unwrap();
            let flow = entry.child_flow_id.map(|id| id.to_string());
            let execution = entry.execution_id.map(|id| id.to_string());
            connection
                .execute(
                    "INSERT INTO ticket_stages (ticket_id, stage_number, definition, status, child_flow_id, execution_id) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    (
                        ticket.id.0.as_str(),
                        i64::from(entry.stage_number),
                        definition.as_str(),
                        status.as_str(),
                        flow,
                        execution,
                    ),
                )
                .await
                .unwrap();
        }
    }

    async fn complete_flow(directory: &Path, flow_id: FlowId, execution_id: FlowExecutionId, status: &str) {
        let database = open_local_db(directory).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        connection
            .execute(
                "INSERT INTO flow_completions (execution_id, flow_id, status, completed_at) VALUES (?1, ?2, ?3, 1)",
                (execution_id.to_string(), flow_id.to_string(), status),
            )
            .await
            .unwrap();
    }

    async fn text(directory: &Path, sql: &str, key: &str) -> Option<String> {
        let database = open_local_db(directory).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let mut rows = connection.query(sql, (key,)).await.unwrap();
        rows.next()
            .await
            .unwrap()
            .map(|row| row.get::<String>(0).unwrap())
    }

    async fn stage_status(directory: &Path, stage: i64) -> Option<String> {
        let database = open_local_db(directory).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let mut rows = connection
            .query(
                "SELECT status FROM ticket_stages WHERE ticket_id = ?1 AND stage_number = ?2",
                ("ticket-1", stage),
            )
            .await
            .unwrap();
        rows.next()
            .await
            .unwrap()
            .map(|row| row.get::<String>(0).unwrap())
    }

    async fn disposition(directory: &Path, execution_id: FlowExecutionId) -> Option<String> {
        text(
            directory,
            "SELECT decision || '|' || basis || '|' || landing_effect FROM ticket_landing_dispositions WHERE execution_id = ?1",
            &execution_id.to_string(),
        )
        .await
    }

    async fn ticket_state(directory: &Path) -> Option<String> {
        text(directory, "SELECT state FROM tickets WHERE id = ?1", "ticket-1").await
    }

    async fn current_stage(directory: &Path) -> Option<String> {
        text(
            directory,
            "SELECT CAST(current_stage AS TEXT) FROM tickets WHERE id = ?1",
            "ticket-1",
        )
        .await
    }

    fn json<T: serde::Serialize>(value: &T) -> String {
        serde_json::to_string(value).unwrap()
    }

    #[tokio::test]
    async fn cancelled_completed_run_discards_closes_and_never_advances() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let request_id = Uuid::new_v4();
        let (ticket, flow_id, execution_id) = cancelling_fixture(request_id);
        seed_cancelling(directory.path(), &ticket).await;
        complete_flow(directory.path(), flow_id, execution_id, "Succeeded").await;
        let effects = CancelEffects::default();
        let (broadcasts, _receiver) = mpsc::channel(8);
        let run = StageRun {
            stage_number: 1,
            flow_id,
            execution_id,
        };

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

        assert!(!advanced, "a cancelling ticket never advances");
        assert_eq!(effects.landed(), vec![LandingOutcome::Discarded]);
        assert_eq!(
            disposition(directory.path(), execution_id).await.as_deref(),
            Some("discarded|cancellation|landed")
        );
        assert_eq!(
            ticket_state(directory.path()).await,
            Some(json(&TicketState::Closed {
                reason: CloseReason::Cancelled
            }))
        );
        assert_eq!(current_stage(directory.path()).await.as_deref(), Some("1"));
        assert_eq!(
            stage_status(directory.path(), 1).await,
            Some(json(&EntryStatus::Finished {
                outcome: FinishedStage::Declined
            }))
        );
        assert_eq!(
            stage_status(directory.path(), 2).await,
            Some(json(&EntryStatus::NeverStartedCancelled))
        );
    }

    #[tokio::test]
    async fn pending_handoff_keeps_cancelling_until_retry_lands() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let request_id = Uuid::new_v4();
        let (ticket, flow_id, execution_id) = cancelling_fixture(request_id);
        seed_cancelling(directory.path(), &ticket).await;
        complete_flow(directory.path(), flow_id, execution_id, "Succeeded").await;
        let (broadcasts, _receiver) = mpsc::channel(8);
        let run = StageRun {
            stage_number: 1,
            flow_id,
            execution_id,
        };
        let cancelling = json(&TicketState::Cancelling { request_id });

        let failing = CancelEffects {
            land_fails: true,
            ..Default::default()
        };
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
            Some("discarded|cancellation|pending")
        );
        assert_eq!(ticket_state(directory.path()).await, Some(cancelling.clone()));
        assert_eq!(
            stage_status(directory.path(), 1).await,
            Some(json(&EntryStatus::Running))
        );

        // The retry reads the stored disposition and completes the same handoff without changing it.
        let recovered = CancelEffects::default();
        let advanced = process(
            directory.path(),
            &BusRpcContext::unavailable(),
            &recovered,
            ticket,
            run,
            true,
            &broadcasts,
        )
        .await
        .unwrap();
        assert!(!advanced);
        assert_eq!(recovered.landed(), vec![LandingOutcome::Discarded]);
        assert_eq!(
            disposition(directory.path(), execution_id).await.as_deref(),
            Some("discarded|cancellation|landed")
        );
        assert_eq!(
            ticket_state(directory.path()).await,
            Some(json(&TicketState::Closed {
                reason: CloseReason::Cancelled
            }))
        );
    }

    #[tokio::test]
    async fn stored_accepted_disposition_survives_cancellation() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let request_id = Uuid::new_v4();
        let (ticket, flow_id, execution_id) = cancelling_fixture(request_id);
        seed_cancelling(directory.path(), &ticket).await;
        complete_flow(directory.path(), flow_id, execution_id, "Aborted").await;
        // The override was settled as accepted before the cancellation; its landing is still pending.
        record_disposition(
            directory.path(),
            &ticket,
            &ticket.entries[0],
            flow_id,
            execution_id,
            LandingOutcome::Accepted,
            "override",
        )
        .await
        .unwrap();
        let effects = CancelEffects::default();
        let (broadcasts, _receiver) = mpsc::channel(8);
        let run = StageRun {
            stage_number: 1,
            flow_id,
            execution_id,
        };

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
        assert_eq!(effects.landed(), vec![LandingOutcome::Accepted]);
        assert_eq!(
            disposition(directory.path(), execution_id).await.as_deref(),
            Some("accepted|override|landed")
        );
        assert_eq!(
            stage_status(directory.path(), 1).await,
            Some(json(&EntryStatus::Finished {
                outcome: FinishedStage::OverrideSettled
            }))
        );
        assert_eq!(
            ticket_state(directory.path()).await,
            Some(json(&TicketState::Closed {
                reason: CloseReason::Cancelled
            }))
        );
    }

    /// With no Flow completion, abort dispatch is the only Project-facing effect; it fails here, so nothing lands.
    #[tokio::test]
    async fn running_cancellation_waits_for_terminal_evidence_before_discarding() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let request_id = Uuid::new_v4();
        let (ticket, flow_id, execution_id) = cancelling_fixture(request_id);
        seed_cancelling(directory.path(), &ticket).await;
        let effects = CancelEffects::default();
        let (broadcasts, _receiver) = mpsc::channel(8);
        let run = StageRun {
            stage_number: 1,
            flow_id,
            execution_id,
        };
        let cancelling = json(&TicketState::Cancelling { request_id });
        let request = request_id.to_string();

        let first = process(
            directory.path(),
            &BusRpcContext::unavailable(),
            &effects,
            ticket.clone(),
            run,
            false,
            &broadcasts,
        )
        .await;
        assert!(first.is_err(), "the failed abort must surface for retry");
        assert!(effects.landed().is_empty());
        assert_eq!(disposition(directory.path(), execution_id).await, None);
        assert_eq!(
            claim_rows(directory.path(), execution_id).await,
            vec![(request.clone(), "pending".to_owned())]
        );
        assert_eq!(ticket_state(directory.path()).await, Some(cancelling.clone()));

        // A repeat finds the same request claim; it does not insert a second claim or land anything.
        let second = process(
            directory.path(),
            &BusRpcContext::unavailable(),
            &effects,
            ticket,
            run,
            false,
            &broadcasts,
        )
        .await;
        assert!(second.is_err());
        assert!(effects.landed().is_empty());
        assert_eq!(
            claim_rows(directory.path(), execution_id).await,
            vec![(request, "pending".to_owned())]
        );
    }

    #[tokio::test]
    async fn cancellation_restarts_retry_abort_and_wait_for_terminal_before_handoff() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let request_id = Uuid::new_v4();
        let (ticket, flow_id, execution_id) = cancelling_fixture(request_id);
        seed_cancelling(directory.path(), &ticket).await;
        let run = StageRun {
            stage_number: 1,
            flow_id,
            execution_id,
        };
        let effects = CancelEffects::default();
        let (broadcasts, _receiver) = mpsc::channel(32);
        let ready = Default::default();

        // A failed dispatch leaves the durable claim pending for a new controller instance.
        assert!(
            process(
                directory.path(),
                &BusRpcContext::unavailable(),
                &effects,
                ticket.clone(),
                run,
                false,
                &broadcasts
            )
            .await
            .is_err()
        );
        assert_eq!(
            claim_rows(directory.path(), execution_id).await,
            vec![(request_id.to_string(), "pending".to_owned())]
        );
        let restarted = super::super::shape::read_ticket(directory.path(), &ticket.id, &ready)
            .await
            .unwrap();
        let context = BusRpcContext::unavailable();
        effects.abort_succeeds.store(true, Ordering::SeqCst);
        assert!(
            !process(
                directory.path(),
                &context,
                &effects,
                restarted.clone(),
                run,
                false,
                &broadcasts
            )
            .await
            .unwrap()
        );
        assert_eq!(
            claim_rows(directory.path(), execution_id).await,
            vec![(request_id.to_string(), "dispatched".to_owned())]
        );
        assert_eq!(disposition(directory.path(), execution_id).await, None);
        assert!(effects.landed().is_empty());
        assert_eq!(
            ticket_state(directory.path()).await,
            Some(json(&TicketState::Cancelling { request_id }))
        );

        // Startup reconciliation re-arms an acknowledged abort if the exact child is still active.
        let after_restart = super::super::shape::read_ticket(directory.path(), &ticket.id, &ready)
            .await
            .unwrap();
        let entry = &after_restart.entries[0];
        let claim = super::claim(directory.path(), &after_restart, entry, flow_id, execution_id)
            .await
            .unwrap()
            .unwrap();
        super::recover(
            directory.path(),
            RunFacts {
                ticket: &after_restart,
                entry,
                run,
            },
            (&claim.0, &claim.1),
            false,
            &broadcasts,
        )
        .await
        .unwrap();
        assert!(
            !process(
                directory.path(),
                &context,
                &effects,
                after_restart.clone(),
                run,
                true,
                &broadcasts
            )
            .await
            .unwrap()
        );
        assert_eq!(
            *effects.aborted.lock().unwrap(),
            vec![execution_id, execution_id, execution_id]
        );
        assert_eq!(disposition(directory.path(), execution_id).await, None);
        assert!(effects.landed().is_empty());

        complete_flow(directory.path(), flow_id, execution_id, "Aborted").await;
        let failing = CancelEffects {
            land_fails: true,
            ..Default::default()
        };
        assert!(
            !process(
                directory.path(),
                &context,
                &failing,
                after_restart,
                run,
                true,
                &broadcasts
            )
            .await
            .unwrap()
        );
        assert_eq!(
            disposition(directory.path(), execution_id).await.as_deref(),
            Some("discarded|cancellation|pending")
        );
        assert_eq!(
            ticket_state(directory.path()).await,
            Some(json(&TicketState::Cancelling { request_id }))
        );
        let after_handoff_restart = super::super::shape::read_ticket(directory.path(), &ticket.id, &ready)
            .await
            .unwrap();
        assert!(
            !process(
                directory.path(),
                &context,
                &effects,
                after_handoff_restart,
                run,
                true,
                &broadcasts
            )
            .await
            .unwrap()
        );
        assert_eq!(effects.landed(), vec![LandingOutcome::Discarded]);
        assert_eq!(
            disposition(directory.path(), execution_id).await.as_deref(),
            Some("discarded|cancellation|landed")
        );
        assert_eq!(
            ticket_state(directory.path()).await,
            Some(json(&TicketState::Closed {
                reason: CloseReason::Cancelled
            }))
        );
        assert_eq!(
            stage_status(directory.path(), 2).await,
            Some(json(&EntryStatus::NeverStartedCancelled))
        );
    }

    #[tokio::test]
    async fn unstarted_cancellation_closes_without_fabricated_completion() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let request_id = Uuid::new_v4();
        let (mut ticket, _, _) = cancelling_fixture(request_id);
        ticket.entries[0].status = EntryStatus::Upcoming;
        ticket.entries[0].child_flow_id = None;
        ticket.entries[0].execution_id = None;
        seed_cancelling(directory.path(), &ticket).await;
        let (broadcasts, _receiver) = mpsc::channel(8);

        let closed = close_unstarted_cancellation(directory.path(), &ticket, request_id, false, &broadcasts)
            .await
            .unwrap();
        assert!(closed);
        assert_eq!(
            ticket_state(directory.path()).await,
            Some(json(&TicketState::Closed {
                reason: CloseReason::Cancelled
            }))
        );
        assert_eq!(
            stage_status(directory.path(), 1).await,
            Some(json(&EntryStatus::NeverStartedCancelled))
        );
        assert_eq!(
            stage_status(directory.path(), 2).await,
            Some(json(&EntryStatus::NeverStartedCancelled))
        );

        // The stored state is closed, so a repeat writes nothing and reports no change.
        let repeat = close_unstarted_cancellation(directory.path(), &ticket, request_id, false, &broadcasts)
            .await
            .unwrap();
        assert!(!repeat);
    }

    #[tokio::test]
    async fn cancel_unstarted_without_child_closes_and_never_advances() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let request_id = Uuid::new_v4();
        let (mut ticket, _, _) = cancelling_fixture(request_id);
        ticket.entries[0].status = EntryStatus::Upcoming;
        ticket.entries[0].child_flow_id = None;
        ticket.entries[0].execution_id = None;
        seed_cancelling(directory.path(), &ticket).await;
        let (broadcasts, _receiver) = mpsc::channel(8);
        let (events, _events_receiver) = mpsc::channel::<SequenceEvent>(8);

        let advanced = cancel_unstarted(
            directory.path(),
            &BusRpcContext::unavailable(),
            &ticket,
            &events,
            &broadcasts,
        )
        .await
        .unwrap();

        assert!(!advanced);
        assert_eq!(
            ticket_state(directory.path()).await,
            Some(json(&TicketState::Closed {
                reason: CloseReason::Cancelled
            }))
        );
    }

    /// A recorded child that cannot be recovered must surface an error and leave the Cancelling state untouched.
    #[tokio::test]
    async fn cancel_unstarted_with_unrecoverable_child_mutates_nothing() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let request_id = Uuid::new_v4();
        let (mut ticket, _, _) = cancelling_fixture(request_id);
        ticket.entries[0].status = EntryStatus::LaunchFailed;
        ticket.entries[0].execution_id = None;
        seed_cancelling(directory.path(), &ticket).await;
        let (broadcasts, _receiver) = mpsc::channel(8);
        let (events, _events_receiver) = mpsc::channel::<SequenceEvent>(8);
        let cancelling = json(&TicketState::Cancelling { request_id });

        let result = cancel_unstarted(
            directory.path(),
            &BusRpcContext::unavailable(),
            &ticket,
            &events,
            &broadcasts,
        )
        .await;

        assert!(result.is_err());
        assert_eq!(ticket_state(directory.path()).await, Some(cancelling));
        assert_eq!(
            stage_status(directory.path(), 1).await,
            Some(json(&EntryStatus::LaunchFailed))
        );
    }

    async fn set_ticket_state(directory: &Path, state: &TicketState) {
        let database = open_local_db(directory).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let state = json(state);
        connection
            .execute("UPDATE tickets SET state = ?1 WHERE id = 'ticket-1'", (state.as_str(),))
            .await
            .unwrap();
    }

    /// A normal pass with a stale Active snapshot must not freeze Accepted after a cancel request committed.
    #[tokio::test]
    async fn stale_active_snapshot_cannot_freeze_accepted_after_cancel_commits() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let (ticket, entry, flow_id, execution_id) = fixture();
        seed_running_stage(directory.path(), &ticket, &entry, flow_id, execution_id).await;
        set_ticket_state(
            directory.path(),
            &TicketState::Cancelling {
                request_id: Uuid::new_v4(),
            },
        )
        .await;

        let stale = record_disposition(
            directory.path(),
            &ticket,
            &entry,
            flow_id,
            execution_id,
            LandingOutcome::Accepted,
            "gate_open",
        )
        .await;

        assert!(matches!(stale, Err(TicketError::StageFrozen)));
        assert_eq!(disposition(directory.path(), execution_id).await, None);
    }

    /// A frozen Accepted disposition wins over stale passes and cancellation conflicts, and keeps its basis.
    #[tokio::test]
    async fn frozen_accepted_survives_stale_pass_and_cancellation_snapshot() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let (ticket, entry, flow_id, execution_id) = fixture();
        seed_running_stage(directory.path(), &ticket, &entry, flow_id, execution_id).await;
        let frozen = record_disposition(
            directory.path(),
            &ticket,
            &entry,
            flow_id,
            execution_id,
            LandingOutcome::Accepted,
            "override",
        )
        .await
        .unwrap();
        assert_eq!(frozen, LandingOutcome::Accepted);

        let cancelling = TicketState::Cancelling {
            request_id: Uuid::new_v4(),
        };
        set_ticket_state(directory.path(), &cancelling).await;
        let mut cancel_ticket = ticket.clone();
        cancel_ticket.state = cancelling;

        let stale = record_disposition(
            directory.path(),
            &ticket,
            &entry,
            flow_id,
            execution_id,
            LandingOutcome::Accepted,
            "gate_open",
        )
        .await
        .unwrap();
        assert_eq!(stale, LandingOutcome::Accepted);

        let conflict = record_disposition(
            directory.path(),
            &cancel_ticket,
            &entry,
            flow_id,
            execution_id,
            LandingOutcome::Discarded,
            "cancellation",
        )
        .await;
        assert!(matches!(conflict, Err(TicketError::LandingDispositionConflict)));
        assert_eq!(
            disposition(directory.path(), execution_id).await.as_deref(),
            Some("accepted|override|pending")
        );
    }

    /// Cancelling unstarted later work must not rewrite an accepted historical stage.
    #[tokio::test]
    async fn cancelling_later_unstarted_stage_leaves_accepted_history_untouched() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let request_id = Uuid::new_v4();
        let (mut ticket, _, _) = cancelling_fixture(request_id);
        ticket.entries[0].status = EntryStatus::Finished {
            outcome: FinishedStage::Completed,
        };
        ticket.entries[1].definition = ticket.entries[0].definition.clone();
        ticket.current_stage = 2;
        seed_cancelling(directory.path(), &ticket).await;
        let (broadcasts, _receiver) = mpsc::channel(8);

        let closed = close_unstarted_cancellation(directory.path(), &ticket, request_id, false, &broadcasts)
            .await
            .unwrap();

        assert!(closed);
        assert_eq!(
            stage_status(directory.path(), 1).await,
            Some(json(&EntryStatus::Finished {
                outcome: FinishedStage::Completed
            }))
        );
        assert_eq!(
            stage_status(directory.path(), 2).await,
            Some(json(&EntryStatus::NeverStartedCancelled))
        );
    }
}
