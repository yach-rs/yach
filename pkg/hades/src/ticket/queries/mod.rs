//! SQL assets for the merge-back records.

use aves::flow::{FlowExecutionId, FlowId};
use std::path::PathBuf;
use turso::{Connection, Row, transaction::TransactionBehavior};
use uuid::Uuid;

use super::types::{
    CommitMessageRecord, MergeBackCleanupStatus, MergeBackRecord, MergeBackRefusal, MergeBackState,
    StageApprovalRecord, StageTakeoffRecord, TicketError, TicketId,
};

pub(super) const MERGE_BACK_GET: &str = include_str!("merge_back_get.sql");
pub(super) const MERGE_BACK_BY_EXECUTION: &str = include_str!("merge_back_by_execution.sql");
pub(super) const MERGE_BACK_CLEANUP_DONE: &str = include_str!("merge_back_cleanup_done.sql");
pub(super) const TAKEOFF_RECORD_UPSERT: &str = include_str!("takeoff_record_upsert.sql");
pub(super) const TAKEOFF_RECORD_GET: &str = include_str!("takeoff_record_get.sql");
pub(super) const APPROVAL_RECORD_UPSERT: &str = include_str!("approval_record_upsert.sql");
pub(super) const APPROVAL_RECORD_GET: &str = include_str!("approval_record_get.sql");
const APPROVAL_RECORD_DELETE: &str = include_str!("approval_record_delete.sql");
pub(super) const COMMIT_MESSAGE_GET: &str = include_str!("commit_message_get.sql");
pub(super) const COMMIT_MESSAGE_CANDIDATES: &str = include_str!("commit_message_candidates.sql");
pub(super) const COMMIT_MESSAGE_RECORD: &str = include_str!("commit_message_record.sql");
const RESERVE: &str = include_str!("merge_back_reserve.sql");
const PREPARE: &str = include_str!("merge_back_prepare.sql");
const EXECUTION: &str = include_str!("merge_back_execution.sql");
const CLAIM_FLOW: &str = include_str!("merge_back_claim_flow.sql");
const TRANSITION: &str = include_str!("merge_back_transition.sql");
const VERIFIED: &str = include_str!("merge_back_verified.sql");
const RESOLVE_SESSION: &str = include_str!("merge_back_resolve_session.sql");
const SESSION: &str = include_str!("merge_back_session.sql");
const SESSION_FAILED: &str = include_str!("merge_back_session_failed.sql");
const UNRESOLVED: &str = include_str!("merge_back_unresolved.sql");

/// Whether any return on the ticket still requires handling or cleanup.
pub(super) async fn has_unresolved_merge_back(conn: &Connection, ticket: &TicketId) -> Result<bool, TicketError> {
    let mut rows = conn.query(UNRESOLVED, (ticket.0.as_str(),)).await?;
    Ok(rows.next().await?.is_some())
}

pub(super) async fn get_takeoff(
    conn: &Connection,
    ticket: &TicketId,
    stage: u32,
) -> Result<Option<StageTakeoffRecord>, TicketError> {
    let mut rows = conn
        .query(TAKEOFF_RECORD_GET, (ticket.0.as_str(), i64::from(stage)))
        .await?;
    Ok(match rows.next().await? {
        Some(row) => Some(StageTakeoffRecord {
            branch: row.get(0)?,
            commit: row.get(1)?,
            overridden: row.get::<i64>(2)? != 0,
        }),
        None => None,
    })
}

pub(super) async fn get_approval(
    conn: &Connection,
    ticket: &TicketId,
    stage: u32,
) -> Result<Option<StageApprovalRecord>, TicketError> {
    let mut rows = conn
        .query(APPROVAL_RECORD_GET, (ticket.0.as_str(), i64::from(stage)))
        .await?;
    Ok(match rows.next().await? {
        Some(row) => Some(StageApprovalRecord {
            destination_override: row.get(0)?,
            edited_commit_message: row.get(1)?,
        }),
        None => None,
    })
}

pub(super) async fn upsert_approval(
    conn: &mut Connection,
    ticket: &TicketId,
    stage: u32,
    record: &StageApprovalRecord,
) -> Result<(), TicketError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .await?;
    tx.execute(
        APPROVAL_RECORD_UPSERT,
        (
            ticket.0.as_str(),
            i64::from(stage),
            record.destination_override.as_deref(),
            record.edited_commit_message.as_deref(),
        ),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

pub(super) async fn delete_approval(conn: &Connection, ticket: &TicketId, stage: u32) -> Result<(), TicketError> {
    conn.execute(APPROVAL_RECORD_DELETE, (ticket.0.as_str(), i64::from(stage)))
        .await?;
    Ok(())
}

fn merge_state(state: MergeBackState) -> &'static str {
    match state {
        MergeBackState::Pending => "pending",
        MergeBackState::Running => "running",
        MergeBackState::FailedPreserved => "failed-preserved",
        MergeBackState::Verified => "verified",
        MergeBackState::Returned => "returned",
    }
}

fn merge_state_from_db_str(value: &str) -> Result<MergeBackState, TicketError> {
    match value {
        "pending" => Ok(MergeBackState::Pending),
        "running" => Ok(MergeBackState::Running),
        "failed-preserved" => Ok(MergeBackState::FailedPreserved),
        "verified" => Ok(MergeBackState::Verified),
        "returned" => Ok(MergeBackState::Returned),
        _ => Err(TicketError::LaunchAmbiguous),
    }
}

fn cleanup_from_db_str(value: &str) -> Result<MergeBackCleanupStatus, TicketError> {
    match value {
        "not-started" => Ok(MergeBackCleanupStatus::NotStarted),
        "done" => Ok(MergeBackCleanupStatus::Done),
        _ => Err(TicketError::LaunchAmbiguous),
    }
}

pub(super) async fn get_commit_message(
    conn: &Connection,
    ticket: &TicketId,
    stage: u32,
    execution: FlowExecutionId,
) -> Result<Option<CommitMessageRecord>, TicketError> {
    let mut rows = conn
        .query(
            COMMIT_MESSAGE_GET,
            (ticket.0.as_str(), i64::from(stage), execution.to_string()),
        )
        .await?;
    let Some(row) = rows.next().await? else { return Ok(None) };
    let state = serde_json::from_value(serde_json::Value::String(row.get(0)?))?;
    Ok(Some(CommitMessageRecord {
        ticket_id: ticket.clone(),
        stage_number: stage,
        execution_id: execution,
        state,
        message: row.get(1)?,
        fenced: row.get::<i64>(2)? != 0,
    }))
}

fn decode_merge_back(row: &Row, ticket: &TicketId, stage: u32) -> Result<MergeBackRecord, TicketError> {
    let parse_uuid = |value: String| Uuid::parse_str(&value).map_err(|_| TicketError::LaunchAmbiguous);
    let optional_uuid = |index| -> Result<Option<Uuid>, TicketError> {
        row.get::<Option<String>>(index)?
            .map(parse_uuid)
            .transpose()
    };
    let state = merge_state_from_db_str(&row.get::<String>(8)?)?;
    let cleanup_status = cleanup_from_db_str(&row.get::<String>(13)?)?;
    Ok(MergeBackRecord {
        ticket_id: ticket.clone(),
        stage_number: stage,
        attempt_id: parse_uuid(row.get(0)?)?,
        flow_id: optional_uuid(1)?.map(FlowId),
        execution_id: optional_uuid(2)?.map(FlowExecutionId),
        worktree_id: optional_uuid(3)?,
        worktree_path: row.get::<Option<String>>(4)?.map(PathBuf::from),
        destination: row.get(5)?,
        destination_pinned: row.get::<i64>(6)? != 0,
        phase_ref_oid: row.get(7)?,
        state,
        terminal_evidence: row.get(9)?,
        refusal_reason: row
            .get::<Option<String>>(10)?
            .as_deref()
            .map(MergeBackRefusal::from_db_str),
        returned_commit: row.get(11)?,
        returned_attempt_id: optional_uuid(12)?,
        cleanup_status,
        managed_parent: row.get::<Option<String>>(14)?.map(PathBuf::from),
        destination_tip: row.get(15)?,
        session_resolved_attempt_id: optional_uuid(16)?,
        session_resolved_commit: row.get(17)?,
        session_id: row
            .get::<Option<String>>(18)?
            .map(|value| value.parse().map_err(|_| TicketError::LaunchAmbiguous))
            .transpose()?,
        session_failed: row.get::<i64>(19)? != 0,
    })
}

/// Record one attempt's resolution, accepting only an identical replay.
pub(super) async fn resolve_merge_back_session(
    conn: &Connection,
    ticket: &TicketId,
    stage: u32,
    attempt: Uuid,
    commit: &str,
) -> Result<bool, TicketError> {
    Ok(conn
        .execute(
            RESOLVE_SESSION,
            (ticket.0.as_str(), i64::from(stage), attempt.to_string(), commit),
        )
        .await?
        == 1)
}

/// Reserve the session identity for the live attempt.
pub(super) async fn record_merge_back_session(
    conn: &Connection,
    ticket: &TicketId,
    stage: u32,
    attempt: Uuid,
    session: corv::DiscussSessionId,
) -> Result<bool, TicketError> {
    Ok(conn
        .execute(
            SESSION,
            (
                ticket.0.as_str(),
                i64::from(stage),
                attempt.to_string(),
                session.to_string(),
            ),
        )
        .await?
        == 1)
}

/// Mark a live merge-back session failed without affecting another attempt.
pub(super) async fn fail_merge_back_session(
    conn: &Connection,
    session: corv::DiscussSessionId,
) -> Result<bool, TicketError> {
    Ok(conn.execute(SESSION_FAILED, (session.to_string(),)).await? == 1)
}

pub(super) async fn get_merge_back(
    conn: &Connection,
    ticket: &TicketId,
    stage: u32,
) -> Result<Option<MergeBackRecord>, TicketError> {
    let mut rows = conn
        .query(MERGE_BACK_GET, (ticket.0.as_str(), i64::from(stage)))
        .await?;
    rows.next()
        .await?
        .map(|row| decode_merge_back(&row, ticket, stage))
        .transpose()
}

pub(super) async fn merge_back_by_execution(
    conn: &Connection,
    flow: FlowId,
    execution: FlowExecutionId,
) -> Result<Option<MergeBackRecord>, TicketError> {
    let mut rows = conn
        .query(MERGE_BACK_BY_EXECUTION, (flow.to_string(), execution.to_string()))
        .await?;
    let Some(row) = rows.next().await? else { return Ok(None) };
    let ticket = TicketId(row.get(0)?);
    let stage = u32::try_from(row.get::<i64>(1)?).map_err(|_| TicketError::StageNumberInvalid)?;
    drop(rows);
    Ok(get_merge_back(conn, &ticket, stage)
        .await?
        .filter(|item| item.flow_id == Some(flow) && item.execution_id == Some(execution)))
}

/// Reserve fresh attempt identity and retain a previously reserved worktree on retry.
pub(super) async fn reserve_merge_back(
    conn: &mut Connection,
    ticket: &TicketId,
    stage: u32,
    expected_attempt: Option<Uuid>,
) -> Result<Option<(Uuid, Uuid)>, TicketError> {
    reserve_merge_back_with_override(conn, ticket, stage, expected_attempt, None).await
}

/// Reserve a new attempt and persist an optional replacement decision atomically.
pub(super) async fn reserve_merge_back_with_override(
    conn: &mut Connection,
    ticket: &TicketId,
    stage: u32,
    expected_attempt: Option<Uuid>,
    replacement: Option<&str>,
) -> Result<Option<(Uuid, Uuid)>, TicketError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .await?;
    let old = get_merge_back(&tx, ticket, stage).await?;
    if old.as_ref().map(|item| item.attempt_id) != expected_attempt {
        return Ok(None);
    }
    if replacement.is_some() && old.as_ref().is_some_and(|item| item.destination_pinned) {
        return Err(TicketError::ProjectValidation(Box::new(
            crate::project::ProjectError::Workspace(Box::new(
                crate::project::WorkspaceError::MergeBackDestinationPinned,
            )),
        )));
    }
    let attempt = Uuid::new_v4();
    let worktree = old
        .and_then(|item| item.worktree_id)
        .unwrap_or_else(Uuid::new_v4);
    let changed = tx
        .execute(
            RESERVE,
            (
                ticket.0.as_str(),
                i64::from(stage),
                attempt.to_string(),
                worktree.to_string(),
                expected_attempt.map(|id| id.to_string()),
            ),
        )
        .await?;
    if changed == 1
        && let Some(destination) = replacement
    {
        let approval = get_approval(&tx, ticket, stage).await?;
        let message = approval
            .as_ref()
            .and_then(|record| record.edited_commit_message.as_deref());
        tx.execute(
            APPROVAL_RECORD_UPSERT,
            (ticket.0.as_str(), i64::from(stage), Some(destination), message),
        )
        .await?;
    }
    tx.commit().await?;
    Ok((changed == 1).then_some((attempt, worktree)))
}

/// Values validated by Project when it creates or resumes the owned worktree.
pub(super) struct MergeBackPreparation<'a> {
    pub(super) worktree_path: &'a str,
    pub(super) managed_parent: &'a str,
    pub(super) destination: &'a str,
    pub(super) destination_tip: &'a str,
    pub(super) phase_ref_oid: &'a str,
}

pub(super) async fn persist_prepare_result(
    conn: &mut Connection,
    ticket: &TicketId,
    stage: u32,
    attempt: Uuid,
    preparation: &MergeBackPreparation<'_>,
) -> Result<bool, TicketError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .await?;
    let changed = tx
        .execute(
            PREPARE,
            (
                ticket.0.as_str(),
                i64::from(stage),
                attempt.to_string(),
                preparation.worktree_path,
                preparation.managed_parent,
                preparation.destination,
                preparation.destination_tip,
                preparation.phase_ref_oid,
            ),
        )
        .await?;
    tx.commit().await?;
    Ok(changed == 1)
}

/// Claim the unique flow before exposing it to Flow.
pub(super) async fn claim_merge_back_flow(
    conn: &mut Connection,
    ticket: &TicketId,
    stage: u32,
    attempt: Uuid,
    flow: FlowId,
) -> Result<bool, TicketError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .await?;
    let changed = tx
        .execute(
            CLAIM_FLOW,
            (
                ticket.0.as_str(),
                i64::from(stage),
                attempt.to_string(),
                flow.to_string(),
            ),
        )
        .await?;
    tx.commit().await?;
    Ok(changed == 1)
}

pub(super) async fn record_execution(
    conn: &mut Connection,
    ticket: &TicketId,
    stage: u32,
    attempt: Uuid,
    flow: FlowId,
    execution: FlowExecutionId,
) -> Result<bool, TicketError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .await?;
    let changed = tx
        .execute(
            EXECUTION,
            (
                ticket.0.as_str(),
                i64::from(stage),
                attempt.to_string(),
                flow.to_string(),
                execution.to_string(),
            ),
        )
        .await?;
    tx.commit().await?;
    Ok(changed == 1)
}

pub(super) struct TransitionEvidence<'a> {
    pub(super) evidence: Option<&'a str>,
    pub(super) refusal: Option<MergeBackRefusal>,
}

pub(super) async fn transition_merge_back(
    conn: &mut Connection,
    ticket: &TicketId,
    stage: u32,
    attempt: Uuid,
    expected: MergeBackState,
    next: MergeBackState,
    detail: TransitionEvidence<'_>,
) -> Result<bool, TicketError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .await?;
    let changed = tx
        .execute(
            TRANSITION,
            (
                ticket.0.as_str(),
                i64::from(stage),
                attempt.to_string(),
                merge_state(expected),
                merge_state(next),
                detail.evidence,
                detail.refusal.map(MergeBackRefusal::key),
            ),
        )
        .await?;
    tx.commit().await?;
    Ok(changed == 1)
}

pub(super) async fn record_verified_result(
    conn: &mut Connection,
    ticket: &TicketId,
    stage: u32,
    attempt: Uuid,
    expected: MergeBackState,
    commit: &str,
) -> Result<bool, TicketError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .await?;
    let changed = tx
        .execute(
            VERIFIED,
            (
                ticket.0.as_str(),
                i64::from(stage),
                attempt.to_string(),
                commit,
                merge_state(expected),
            ),
        )
        .await?;
    tx.commit().await?;
    Ok(changed == 1)
}

pub(super) async fn mark_cleanup_done(
    conn: &mut Connection,
    ticket: &TicketId,
    stage: u32,
    attempt: Uuid,
) -> Result<bool, TicketError> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .await?;
    let changed = tx
        .execute(
            MERGE_BACK_CLEANUP_DONE,
            (ticket.0.as_str(), i64::from(stage), attempt.to_string()),
        )
        .await?;
    tx.commit().await?;
    Ok(changed == 1)
}
