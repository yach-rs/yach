//! Durable landing preparation for one execution, keyed by execution id in `job_records`.
//! Each phase stores its immutable result before the next starts. Parquet completion alone never
//! means Landed: `read_landing` reports Landed only when the ceremony phase is `done`.

use std::error::Error as StdError;
use std::path::Path;

use aves::coordination::DomainId;
use aves::flow::{FlowExecutionId, FlowExecutionStatus, FlowId, LifecycleCorrelation};
use aves::utils::database::connect_database;
use jj_lib::backend::{ChangeId, CommitId};
use jj_lib::object_id::ObjectId as _;
use serde::{Deserialize, Serialize};

use super::hook::evidence_error;
use super::jj::JjLanding;
use super::preserved::store::{Item, ItemKind, ItemState, PreservedStore};
use super::preserved::{patches, tree};
use super::publish::PublishedRecord;
use super::record::{
    ExecutionChainEffect, ExecutionEffectKind, ExecutionEffectSubmissionState, JobRecord, JobRecordStore,
    LandingCapture,
};
use super::task_capture::{read_chain, read_close};
use super::{INSERT_FINISHED_EVIDENCE_SQL, LOAD_FINISHED_EVIDENCE_SQL, WorkspaceError};
use crate::project::LandingOutcome;
use crate::project::types::created_at;
use crate::utils::database::open_local_db;
use jj_lib::settings::UserSettings;

pub(super) const LANDING_BEGIN_SQL: &str = include_str!("queries/landing_begin.sql");
pub(super) const LANDING_ROW_GET_SQL: &str = include_str!("queries/landing_row_get.sql");
pub(super) const LANDING_DECIDE_SQL: &str = include_str!("queries/landing_decide.sql");
pub(super) const LANDING_IDENTITY_SET_SQL: &str = include_str!("queries/landing_identity_set.sql");
pub(super) const LANDING_ARCHIVE_SET_SQL: &str = include_str!("queries/landing_archive_set.sql");
pub(super) const LANDING_STATE_GET_SQL: &str = include_str!("queries/job_landing_state_get.sql");
const LANDING_FREEZE_GET_SQL: &str = include_str!("queries/landing_freeze_get.sql");
const LANDING_CAPTURE_SET_SQL: &str = include_str!("queries/landing_capture_set.sql");
const LANDING_RECORD_SET_SQL: &str = include_str!("queries/landing_record_set.sql");
const LANDING_DESCRIPTOR_SET_SQL: &str = include_str!("queries/landing_descriptor_set.sql");
const LANDING_LOCAL_DONE_SQL: &str = include_str!("queries/landing_local_done.sql");
const LANDING_DONE_SQL: &str = include_str!("queries/landing_done.sql");
const TASK_CAPTURE_ASSOCIATION_UPSERT_SQL: &str = include_str!("queries/task_capture_association_upsert.sql");
const PRESERVED_PURGED_SQL: &str = include_str!("queries/preserved_staging_state.sql");

async fn preserved_purged(config_dir: &Path, ticket: &str) -> Result<bool, WorkspaceError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(PRESERVED_PURGED_SQL, (ticket,))
        .await
        .map_err(landing_error)?;
    let row = rows
        .next()
        .await
        .map_err(landing_error)?
        .ok_or(WorkspaceError::JobRecordDescriptorInvalid)?;
    Ok(row.get::<i64>(0).map_err(landing_error)? != 0)
}

/// A purge may race either index-first or final staging writes.
async fn preserved_write(
    config_dir: &Path,
    ticket: &str,
    result: Result<(), WorkspaceError>,
) -> Result<bool, WorkspaceError> {
    match result {
        Ok(()) => Ok(true),
        Err(_error) if preserved_purged(config_dir, ticket).await? => Ok(false),
        Err(error) => Err(error),
    }
}

fn capture_unavailable(error: &WorkspaceError) -> bool {
    matches!(
        error,
        WorkspaceError::LandingIncomplete
            | WorkspaceError::RootGitCommitKeyInvalid
            | WorkspaceError::BackingObjectsMissing(_)
    )
}

async fn mark_unavailable(store: &PreservedStore, config_dir: &Path, item: &mut Item) -> Result<(), WorkspaceError> {
    item.state = ItemState::Absent("capture_unavailable".into());
    preserved_write(config_dir, &item.ticket_id, store.mark(item).await).await?;
    Ok(())
}

/// Identity of the capture chain to stage.
pub(super) struct PatchCaptureIdentity<'a> {
    pub(super) ticket: &'a str,
    pub(super) stage: u32,
    pub(super) execution: FlowExecutionId,
    pub(super) base: &'a str,
    pub(super) delegated_head: Option<Option<&'a str>>,
}

/// Stages the closed capture chain before landing can release its jj workspace.
pub(super) async fn stage_capture_patches(
    config_dir: &Path,
    settings: &UserSettings,
    mount: &Path,
    identity: PatchCaptureIdentity<'_>,
) -> Result<(), WorkspaceError> {
    let PatchCaptureIdentity {
        ticket,
        stage,
        execution,
        base,
        delegated_head,
    } = identity;
    if preserved_purged(config_dir, ticket).await? {
        return Ok(());
    }
    let store = PreservedStore::new(config_dir);
    let execution = execution.to_string();
    let db = open_local_db(config_dir).await?;
    let connection = connect_database(&db).await?;
    let closed = read_close(&connection, &execution)
        .await
        .map_err(landing_error)?;
    if let Some(existing) = store
        .list(ticket, Some(&execution))
        .await?
        .into_iter()
        .find(|item| item.kind == ItemKind::Patches && item.state != ItemState::Pending)
    {
        let mut check = existing;
        check.state = ItemState::Pending;
        check.location = None;
        preserved_write(config_dir, ticket, store.mark(&check).await).await?;
        return Ok(());
    }
    let commits = if let Some(head) = delegated_head {
        if closed.as_ref().and_then(Option::as_deref) != head || closed.is_none() {
            None
        } else if let Some(head) = head {
            let settings = settings.clone();
            let mount = mount.to_path_buf();
            let base = base.to_owned();
            let head = head.to_owned();
            let ticket = ticket.to_owned();
            let runtime = tokio::runtime::Handle::current();
            let result = tokio::task::spawn_blocking(move || {
                runtime.block_on(super::jj::delegated_capture_chain(
                    &settings, &mount, &base, &head, &ticket, stage,
                ))
            })
            .await
            .map_err(WorkspaceError::JobRecordWorker)?;
            match result {
                Ok(chain) => chain,
                Err(error) if capture_unavailable(&error) => None,
                Err(error) => return Err(error),
            }
        } else {
            None
        }
    } else {
        let chain = read_chain(&connection, &execution)
            .await
            .map_err(landing_error)?;
        if closed.is_none()
            || chain
                .iter()
                .any(|row| row.ticket_id != ticket || row.stage_number != i64::from(stage))
            || closed.as_ref().and_then(Option::as_deref) != chain.last().map(|row| row.commit_id.as_str())
        {
            None
        } else {
            Some(
                chain
                    .into_iter()
                    .map(|row| row.commit_id)
                    .collect::<Vec<_>>(),
            )
        }
    };
    let mut item = Item {
        ticket_id: ticket.to_owned(),
        item_id: execution.clone(),
        execution_id: Some(execution.clone()),
        stage_number: Some(i64::from(stage)),
        kind: ItemKind::Patches,
        state: if commits.is_some() {
            ItemState::Pending
        } else {
            ItemState::Absent("capture_chain_unavailable".into())
        },
        base: commits.as_ref().map(|_| base.to_owned()),
        patch_count: commits
            .as_ref()
            .map(|items| i64::try_from(items.len()))
            .transpose()
            .map_err(landing_error)?,
        location: None,
        accepted_at: None,
        source: Some(
            serde_json::to_string(&(
                mount,
                base,
                delegated_head.is_some(),
                delegated_head.flatten(),
                ticket,
                stage,
            ))
            .map_err(landing_error)?,
        ),
    };
    // Index first: the store fences this write against a concurrent purge.
    if !preserved_write(config_dir, ticket, store.mark(&item).await).await? {
        return Ok(());
    }
    let Some(commits) = commits else { return Ok(()) };
    let settings = settings.clone();
    let mount = mount.to_path_buf();
    let base_owned = base.to_owned();
    let runtime = tokio::runtime::Handle::current();
    let generated = tokio::task::spawn_blocking(move || {
        runtime.block_on(super::jj::capture_patches(&settings, &mount, &base_owned, &commits))
    })
    .await
    .map_err(WorkspaceError::JobRecordWorker)?;
    let generated = match generated {
        Ok(generated) => generated,
        Err(error) if capture_unavailable(&error) => return mark_unavailable(&store, config_dir, &mut item).await,
        Err(error) => return Err(error),
    };
    let data = patches::encode(base, &generated)?;
    item.state = ItemState::Complete;
    preserved_write(config_dir, ticket, store.stage(&item, &[("data", &data)]).await).await?;
    Ok(())
}

/// Stages the accepted commit's tree, retaining the first acceptance time on retry.
pub(super) async fn stage_accepted_tree(
    config_dir: &Path,
    settings: &UserSettings,
    mount: &Path,
    ticket: &str,
    stage: u32,
    execution: FlowExecutionId,
    commit: &str,
) -> Result<(), WorkspaceError> {
    if preserved_purged(config_dir, ticket).await? {
        return Ok(());
    }
    let store = PreservedStore::new(config_dir);
    let execution = execution.to_string();
    let existing = store
        .list(ticket, Some(&execution))
        .await?
        .into_iter()
        .find(|item| item.kind == ItemKind::Tree && item.item_id == execution);
    let accepted_at = existing
        .as_ref()
        .and_then(|item| item.accepted_at)
        .unwrap_or_else(|| chrono::Utc::now().timestamp_millis());
    let mut item = Item {
        ticket_id: ticket.to_owned(),
        item_id: execution.clone(),
        execution_id: Some(execution),
        stage_number: Some(i64::from(stage)),
        kind: ItemKind::Tree,
        state: ItemState::Pending,
        base: None,
        patch_count: None,
        location: None,
        accepted_at: Some(accepted_at),
        source: Some(serde_json::to_string(&(mount, commit)).map_err(landing_error)?),
    };
    if !preserved_write(config_dir, ticket, store.mark(&item).await).await? {
        return Ok(());
    }
    if existing.is_some_and(|item| item.state != ItemState::Pending) {
        return Ok(());
    }
    let settings = settings.clone();
    let mount = mount.to_path_buf();
    let commit_id = commit.to_owned();
    let runtime = tokio::runtime::Handle::current();
    let files =
        tokio::task::spawn_blocking(move || runtime.block_on(tree::committed_files(&settings, &mount, &commit_id)))
            .await
            .map_err(WorkspaceError::JobRecordWorker)?;
    let files = match files {
        Ok(files) => files,
        Err(error) if capture_unavailable(&error) => return mark_unavailable(&store, config_dir, &mut item).await,
        Err(error) => return Err(error),
    };
    let data = tree::encode(commit, &files)?;
    item.state = ItemState::Complete;
    preserved_write(config_dir, ticket, store.stage(&item, &[("data", &data)]).await).await?;
    Ok(())
}

/// Atomically replaces the attribution tuple for the accepted stage execution.
pub(super) async fn associate_capture(
    connection: &turso::Connection,
    ticket: &str,
    stage: u32,
    execution: FlowExecutionId,
    landed: &str,
    head: Option<&str>,
    base: &str,
) -> Result<(), WorkspaceError> {
    let now = created_at().map_err(|_| WorkspaceError::RetentionClock)?;
    connection
        .execute(
            TASK_CAPTURE_ASSOCIATION_UPSERT_SQL,
            (ticket, i64::from(stage), execution.to_string(), landed, head, base, now),
        )
        .await
        .map_err(landing_error)?;
    Ok(())
}

/// Records immutable terminal evidence, rejecting mismatched execution identities or replays.
pub(in crate::project) async fn record_first_terminal_evidence(
    config_dir: &Path,
    flow_id: FlowId,
    execution_id: FlowExecutionId,
    status: &FlowExecutionStatus,
    correlations: &[LifecycleCorrelation],
) -> Result<(), WorkspaceError> {
    if !matches!(
        status,
        FlowExecutionStatus::Succeeded | FlowExecutionStatus::Failed | FlowExecutionStatus::Aborted
    ) {
        return Err(WorkspaceError::JobRecordNonterminal);
    }
    if correlations
        .iter()
        .any(|correlation| correlation.flow_id != flow_id || correlation.flow_execution_id != execution_id)
    {
        return Err(WorkspaceError::FinishedEvidenceMismatch);
    }
    let status_json = serde_json::to_string(status).map_err(evidence_error)?;
    let correlations_json = serde_json::to_string(correlations).map_err(evidence_error)?;
    let db = open_local_db(config_dir).await?;
    let connection = connect_database(&db).await?;
    connection
        .execute(
            INSERT_FINISHED_EVIDENCE_SQL,
            (
                execution_id.to_string(),
                flow_id.to_string(),
                status_json.clone(),
                correlations_json.clone(),
            ),
        )
        .await
        .map_err(evidence_error)?;
    let mut rows = connection
        .query(LOAD_FINISHED_EVIDENCE_SQL, (execution_id.to_string(),))
        .await
        .map_err(evidence_error)?;
    let row = rows
        .next()
        .await
        .map_err(evidence_error)?
        .ok_or(WorkspaceError::FinishedEvidenceMissing)?;
    let recorded: String = row.get(0).map_err(evidence_error)?;
    let recorded_correlations: String = row.get(1).map_err(evidence_error)?;
    let recorded_flow: String = row.get(2).map_err(evidence_error)?;
    if recorded != status_json || recorded_correlations != correlations_json || recorded_flow != flow_id.to_string() {
        return Err(WorkspaceError::FinishedEvidenceMismatch);
    }
    Ok(())
}

/// Inputs and publication identity frozen independently from the ceremony phase.
pub(super) struct FrozenRecord {
    pub(super) capture: Option<LandingCapture>,
    pub(super) record: Option<JobRecord>,
    pub(super) descriptor: Option<PublishedRecord>,
}

pub(super) async fn frozen_record(
    config_dir: &Path,
    flow_id: FlowId,
    execution_id: FlowExecutionId,
) -> Result<FrozenRecord, WorkspaceError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(LANDING_FREEZE_GET_SQL, (execution_id.to_string(),))
        .await
        .map_err(landing_error)?;
    let row = rows
        .next()
        .await
        .map_err(landing_error)?
        .ok_or(WorkspaceError::LandingNotBegun)?;
    if row.get::<String>(0).map_err(landing_error)? != flow_id.to_string() {
        return Err(WorkspaceError::JobRecordExecutionMismatch);
    }
    let capture: Option<String> = row.get(1).map_err(landing_error)?;
    let record: Option<String> = row.get(2).map_err(landing_error)?;
    let descriptor: Option<String> = row.get(3).map_err(landing_error)?;
    Ok(FrozenRecord {
        capture: capture
            .map(|json| serde_json::from_str(&json))
            .transpose()
            .map_err(landing_error)?,
        record: record
            .map(|json| serde_json::from_str(&json))
            .transpose()
            .map_err(landing_error)?,
        descriptor: descriptor
            .map(|json| serde_json::from_str(&json))
            .transpose()
            .map_err(landing_error)?,
    })
}

async fn freeze<T: Serialize>(
    config_dir: &Path,
    execution_id: FlowExecutionId,
    sql: &str,
    value: &T,
) -> Result<(), WorkspaceError> {
    let json = serde_json::to_string(value).map_err(landing_error)?;
    let database = open_local_db(config_dir).await?;
    connect_database(&database)
        .await?
        .execute(sql, (execution_id.to_string(), json))
        .await
        .map_err(landing_error)?;
    Ok(())
}

pub(super) async fn freeze_capture(
    config_dir: &Path,
    execution_id: FlowExecutionId,
    capture: &LandingCapture,
) -> Result<(), WorkspaceError> {
    freeze(config_dir, execution_id, LANDING_CAPTURE_SET_SQL, capture).await
}

pub(super) async fn freeze_record(
    config_dir: &Path,
    execution_id: FlowExecutionId,
    record: &JobRecord,
) -> Result<(), WorkspaceError> {
    freeze(config_dir, execution_id, LANDING_RECORD_SET_SQL, record).await
}

pub(super) async fn freeze_descriptor(
    config_dir: &Path,
    execution_id: FlowExecutionId,
    descriptor: &PublishedRecord,
) -> Result<(), WorkspaceError> {
    freeze(config_dir, execution_id, LANDING_DESCRIPTOR_SET_SQL, descriptor).await
}

/// Landing phase row for one execution, read after each boundary.
pub(super) struct LandingRow {
    pub(super) flow_id: String,
    pub(super) decision: Option<LandingOutcome>,
    pub(super) identity: Option<String>,
    pub(super) discard_retention_deadline: Option<i64>,
    pub(super) discarded_at: Option<i64>,
    pub(super) phase: String,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum StoredIdentity {
    Jj { change_id: String, commit_id: String },
    Git { commit_id: String },
}

/// Creates the awaiting-decision row once; repeated calls keep the existing row.
pub(in crate::project) async fn begin(
    config_dir: &Path,
    flow_id: FlowId,
    execution_id: FlowExecutionId,
) -> Result<(), WorkspaceError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    connection
        .execute(LANDING_BEGIN_SQL, (execution_id.to_string(), flow_id.to_string()))
        .await
        .map_err(landing_error)?;
    let row = read_row(config_dir, execution_id)
        .await?
        .ok_or(WorkspaceError::LandingNotBegun)?;
    if row.flow_id != flow_id.to_string() {
        return Err(WorkspaceError::JobRecordExecutionMismatch);
    }
    Ok(())
}

/// Records that the original executor still owes the immutable signed disposition.
pub(super) async fn pending_executor_signing(
    config_dir: &Path,
    execution_id: FlowExecutionId,
    kind: ExecutionEffectKind,
    domain: DomainId,
) -> Result<(), WorkspaceError> {
    let store = JobRecordStore::new(config_dir);
    if let Some(existing) = store.read_execution_effect(execution_id, kind).await? {
        if existing.domain != domain {
            return Err(WorkspaceError::JobRecordExecutionMismatch);
        }
        if existing.signed_bytes.is_some()
            || existing.submission_state == ExecutionEffectSubmissionState::AwaitingExecutorSigning
        {
            return Ok(());
        }
        return Err(WorkspaceError::DelegatedDispositionConflict);
    }
    store
        .persist_execution_effect(&ExecutionChainEffect {
            execution_id,
            kind,
            domain,
            signed_bytes: None,
            event_id: None,
            submission_state: ExecutionEffectSubmissionState::AwaitingExecutorSigning,
        })
        .await
}

/// Discard time and deadline, frozen once in the first decision write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct FrozenDiscard {
    pub(super) discarded_at: i64,
    pub(super) deadline: i64,
}

impl FrozenDiscard {
    /// Reads the clock once and freezes the retention window from it.
    pub(super) fn at_clock(retention_days: u32) -> Result<Self, WorkspaceError> {
        let discarded_at = created_at().map_err(|_| WorkspaceError::RetentionClock)?;
        Ok(Self {
            discarded_at,
            deadline: frozen_deadline(discarded_at, retention_days)?,
        })
    }
}

const SECONDS_PER_DAY: i64 = 86_400;

/// Adds the retention window to the discard time with checked arithmetic.
pub(super) fn frozen_deadline(discarded_at: i64, retention_days: u32) -> Result<i64, WorkspaceError> {
    i64::from(retention_days)
        .checked_mul(SECONDS_PER_DAY)
        .and_then(|window| discarded_at.checked_add(window))
        .ok_or(WorkspaceError::RetentionDeadlineOverflow)
}

/// Fixes the decision on first answer. A later, different answer is refused, never overwritten.
/// The discard freeze is written only by the first decision; the CAS ignores it on retries.
pub(super) async fn decide(
    config_dir: &Path,
    execution_id: FlowExecutionId,
    decision: LandingOutcome,
    discard: Option<FrozenDiscard>,
) -> Result<LandingRow, WorkspaceError> {
    let discard = if decision == LandingOutcome::Discarded {
        discard
    } else {
        None
    };
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let (discarded_at, deadline) = discard.map_or((None, None), |frozen| {
        (Some(frozen.discarded_at), Some(frozen.deadline))
    });
    connection
        .execute(
            LANDING_DECIDE_SQL,
            (
                execution_id.to_string(),
                decision_to_db(decision),
                discarded_at,
                deadline,
            ),
        )
        .await
        .map_err(landing_error)?;
    let row = read_row(config_dir, execution_id)
        .await?
        .ok_or(WorkspaceError::LandingNotBegun)?;
    if row.decision != Some(decision) {
        return Err(WorkspaceError::LandingDecisionFrozen);
    }
    Ok(row)
}

/// Stores the snapshot identity once; an existing identity is kept so retries reuse it.
pub(super) async fn set_identity(
    config_dir: &Path,
    execution_id: FlowExecutionId,
    identity: &JjLanding,
) -> Result<(), WorkspaceError> {
    let json = encode_identity(identity)?;
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    connection
        .execute(LANDING_IDENTITY_SET_SQL, (execution_id.to_string(), json))
        .await
        .map_err(landing_error)?;
    Ok(())
}

/// Records the completed archive and advances the phase to archived; a no-op once recorded.
pub(super) async fn record_archive(
    config_dir: &Path,
    execution_id: FlowExecutionId,
    identity: &JjLanding,
) -> Result<(), WorkspaceError> {
    let json = encode_identity(identity)?;
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    connection
        .execute(LANDING_ARCHIVE_SET_SQL, (execution_id.to_string(), json))
        .await
        .map_err(landing_error)?;
    Ok(())
}

pub(super) async fn read_row(
    config_dir: &Path,
    execution_id: FlowExecutionId,
) -> Result<Option<LandingRow>, WorkspaceError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(LANDING_ROW_GET_SQL, (execution_id.to_string(),))
        .await
        .map_err(landing_error)?;
    let Some(row) = rows.next().await.map_err(landing_error)? else {
        return Ok(None);
    };
    let flow_id: String = row.get(0).map_err(landing_error)?;
    let decision: Option<String> = row.get(1).map_err(landing_error)?;
    let identity: Option<String> = row.get(2).map_err(landing_error)?;
    let decision = decision.as_deref().map(decision_from_db).transpose()?;
    let discard_retention_deadline: Option<i64> = row.get(4).map_err(landing_error)?;
    let phase = row.get(5).map_err(landing_error)?;
    let discarded_at: Option<i64> = row.get(6).map_err(landing_error)?;
    Ok(Some(LandingRow {
        flow_id,
        decision,
        identity,
        discard_retention_deadline,
        discarded_at,
        phase,
    }))
}

pub(super) fn encode_identity(identity: &JjLanding) -> Result<String, WorkspaceError> {
    let stored = match identity {
        JjLanding::Jj { change_id, commit_id } => StoredIdentity::Jj {
            change_id: change_id.hex(),
            commit_id: commit_id.hex(),
        },
        JjLanding::Git { commit_id } => StoredIdentity::Git {
            commit_id: commit_id.hex(),
        },
    };
    serde_json::to_string(&stored).map_err(landing_error)
}

pub(super) fn decode_identity(json: &str) -> Result<JjLanding, WorkspaceError> {
    let stored: StoredIdentity = serde_json::from_str(json).map_err(landing_error)?;
    match stored {
        StoredIdentity::Jj { change_id, commit_id } => Ok(JjLanding::Jj {
            change_id: ChangeId::try_from_hex(&change_id).ok_or(WorkspaceError::RootGitCommitKeyInvalid)?,
            commit_id: CommitId::try_from_hex(&commit_id).ok_or(WorkspaceError::RootGitCommitKeyInvalid)?,
        }),
        StoredIdentity::Git { commit_id } => Ok(JjLanding::Git {
            commit_id: CommitId::try_from_hex(&commit_id).ok_or(WorkspaceError::RootGitCommitKeyInvalid)?,
        }),
    }
}

fn decision_to_db(decision: LandingOutcome) -> &'static str {
    match decision {
        LandingOutcome::Accepted => "accepted",
        LandingOutcome::Discarded => "discarded",
    }
}

/// Advances only after the caller has completed the corresponding native effects.
pub(super) async fn advance(
    config_dir: &Path,
    execution_id: FlowExecutionId,
    decision: LandingOutcome,
    done: bool,
) -> Result<(), WorkspaceError> {
    let db = open_local_db(config_dir).await?;
    let sql = if done { LANDING_DONE_SQL } else { LANDING_LOCAL_DONE_SQL };
    connect_database(&db)
        .await?
        .execute(sql, (execution_id.to_string(), decision_to_db(decision)))
        .await
        .map_err(landing_error)?;
    let row = read_row(config_dir, execution_id)
        .await?
        .ok_or(WorkspaceError::LandingNotBegun)?;
    let expected = if done { "done" } else { "local_ref_done" };
    if row.decision != Some(decision) || row.phase != expected {
        return Err(WorkspaceError::LandingIncomplete);
    }
    Ok(())
}

fn decision_from_db(value: &str) -> Result<LandingOutcome, WorkspaceError> {
    match value {
        "accepted" => Ok(LandingOutcome::Accepted),
        "discarded" => Ok(LandingOutcome::Discarded),
        _ => Err(landing_error(std::io::Error::from(std::io::ErrorKind::InvalidData))),
    }
}

fn landing_error(error: impl StdError + Send + Sync + 'static) -> WorkspaceError {
    WorkspaceError::RootRecord(Box::new(error))
}

#[cfg(test)]
mod tests {
    use aves::flow::{FlowExecutionId, FlowId};
    use jj_lib::backend::{ChangeId, CommitId};
    use tempfile::TempDir;
    use uuid::Uuid;

    use super::{
        FrozenDiscard, associate_capture, begin, decide, decode_identity, encode_identity, freeze_capture,
        frozen_deadline, read_row, set_identity,
    };
    use crate::project::LandingOutcome;
    use crate::project::ProjectLandingState;
    use crate::project::workspace::jj::JjLanding;
    use crate::project::workspace::preserved::store::{ItemKind, ItemState, PreservedStore};
    use crate::project::workspace::record::LandingCapture;
    use crate::project::workspace::task_capture::write_close;
    use crate::project::workspace::{JobRecordStore, WorkspaceError};
    use crate::utils::database::open_local_db;
    use crate::utils::migrations::apply_all_migrations;
    use aves::utils::database::connect_database;

    #[tokio::test]
    async fn delegated_missing_series_is_durable_and_retryable() {
        let temp = TempDir::new().unwrap();
        apply_all_migrations(temp.path()).await.unwrap();
        let execution = FlowExecutionId(Uuid::new_v4());
        let database = open_local_db(temp.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        write_close(&connection, &execution.to_string(), None, 1)
            .await
            .unwrap();
        let config = jj_lib::config::StackedConfig::with_defaults();
        let settings = jj_lib::settings::UserSettings::from_config_and_home_dir(config, None).unwrap();
        for _ in 0..2 {
            super::stage_capture_patches(
                temp.path(),
                &settings,
                temp.path(),
                super::PatchCaptureIdentity {
                    ticket: "ticket",
                    stage: 1,
                    execution,
                    base: "base",
                    delegated_head: Some(None),
                },
            )
            .await
            .unwrap();
        }
        let items = PreservedStore::new(temp.path())
            .list("ticket", None)
            .await
            .unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].kind, ItemKind::Patches);
        assert_eq!(items[0].state, ItemState::Absent("capture_chain_unavailable".into()));
    }

    #[test]
    fn legacy_identity_and_git_identity_round_trip() {
        let change = "11111111111111111111111111111111";
        let commit = "2222222222222222222222222222222222222222";
        let legacy = ["{\"change_id\":\"", change, "\",\"commit_id\":\"", commit, "\"}"].concat();
        let jj = JjLanding::Jj {
            change_id: ChangeId::try_from_hex(change).unwrap(),
            commit_id: CommitId::try_from_hex(commit).unwrap(),
        };
        assert_eq!(decode_identity(&legacy).unwrap(), jj);
        assert_eq!(decode_identity(&encode_identity(&jj).unwrap()).unwrap(), jj);
        let git = JjLanding::Git {
            commit_id: CommitId::try_from_hex(commit).unwrap(),
        };
        let encoded = encode_identity(&git).unwrap();
        assert_eq!(encoded, ["{\"commit_id\":\"", commit, "\"}"].concat());
        assert_eq!(decode_identity(&encoded).unwrap(), git);
    }

    #[tokio::test]
    async fn retry_keeps_the_first_identity_for_each_variant() {
        let temp = TempDir::new().unwrap();
        apply_all_migrations(temp.path()).await.unwrap();
        let commit = CommitId::try_from_hex("2222222222222222222222222222222222222222").unwrap();
        let other = CommitId::try_from_hex("3333333333333333333333333333333333333333").unwrap();
        let identities = [
            JjLanding::Jj {
                change_id: ChangeId::try_from_hex("11111111111111111111111111111111").unwrap(),
                commit_id: commit.clone(),
            },
            JjLanding::Git { commit_id: commit },
        ];
        for identity in identities {
            let execution = FlowExecutionId(Uuid::new_v4());
            begin(temp.path(), FlowId(Uuid::new_v4()), execution)
                .await
                .unwrap();
            decide(temp.path(), execution, LandingOutcome::Accepted, None)
                .await
                .unwrap();
            set_identity(temp.path(), execution, &identity)
                .await
                .unwrap();
            set_identity(
                temp.path(),
                execution,
                &JjLanding::Git {
                    commit_id: other.clone(),
                },
            )
            .await
            .unwrap();
            let row = read_row(temp.path(), execution).await.unwrap().unwrap();
            assert_eq!(decode_identity(row.identity.as_deref().unwrap()).unwrap(), identity);
        }
    }

    #[tokio::test]
    async fn association_replaces_the_whole_tuple_for_a_later_empty_execution() {
        let temp = TempDir::new().unwrap();
        apply_all_migrations(temp.path()).await.unwrap();
        let db = open_local_db(temp.path()).await.unwrap();
        let connection = connect_database(&db).await.unwrap();
        let first = FlowExecutionId(Uuid::new_v4());
        let second = FlowExecutionId(Uuid::new_v4());
        associate_capture(&connection, "ticket", 2, first, "landed-a", Some("head-a"), "base-a")
            .await
            .unwrap();
        associate_capture(&connection, "ticket", 2, second, "landed-b", None, "base-b")
            .await
            .unwrap();
        let mut rows = connection.query(
            "SELECT execution_id, landed_commit_id, head_commit_id, base_commit_id FROM task_capture_associations WHERE ticket_id = ?1 AND stage_number = ?2",
            ("ticket", 2_i64),
        ).await.unwrap();
        let row = rows.next().await.unwrap().unwrap();
        assert_eq!(row.get::<String>(0).unwrap(), second.to_string());
        assert_eq!(row.get::<String>(1).unwrap(), "landed-b");
        assert_eq!(row.get::<Option<String>>(2).unwrap(), None);
        assert_eq!(row.get::<String>(3).unwrap(), "base-b");
    }

    #[tokio::test]
    async fn association_is_frozen_with_the_first_capture() {
        let temp = TempDir::new().unwrap();
        apply_all_migrations(temp.path()).await.unwrap();
        let execution = FlowExecutionId(Uuid::new_v4());
        begin(temp.path(), FlowId(Uuid::new_v4()), execution)
            .await
            .unwrap();
        let capture = LandingCapture::Captured {
            stage_ref: None,
            project_id: Some("project-a".into()),
            ticket_id: Some("ticket-a".into()),
            stage_number: Some(2),
            schema_version_id: Some(8),
            ticket_shape: Some(Box::new(serde_json::json!({}))),
            scripts: None,
            schemas: Box::new(serde_json::json!({})),
            values: Box::new(serde_json::json!({})),
        };
        freeze_capture(temp.path(), execution, &capture)
            .await
            .unwrap();
        let database = open_local_db(temp.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let mut rows = connection.query("SELECT captured_project_id, captured_ticket_id, captured_stage_number FROM job_records WHERE execution_id = ?1", (execution.to_string(),)).await.unwrap();
        let row = rows.next().await.unwrap().unwrap();
        assert_eq!(row.get::<String>(0).unwrap(), "project-a");
        assert_eq!(row.get::<String>(1).unwrap(), "ticket-a");
        assert_eq!(row.get::<i64>(2).unwrap(), 2);
    }

    #[tokio::test]
    async fn decision_is_frozen_after_first_answer() {
        let temp = TempDir::new().unwrap();
        apply_all_migrations(temp.path()).await.unwrap();
        let execution = FlowExecutionId(Uuid::new_v4());
        let flow = FlowId(Uuid::new_v4());
        begin(temp.path(), flow, execution).await.unwrap();
        let first = decide(temp.path(), execution, LandingOutcome::Accepted, None)
            .await
            .unwrap();
        assert_eq!(first.decision, Some(LandingOutcome::Accepted));
        let contrary = decide(temp.path(), execution, LandingOutcome::Discarded, None).await;
        assert!(matches!(contrary, Err(WorkspaceError::LandingDecisionFrozen)));
        let repeat = decide(temp.path(), execution, LandingOutcome::Accepted, None)
            .await
            .unwrap();
        assert_eq!(repeat.decision, Some(LandingOutcome::Accepted));
    }

    #[tokio::test]
    async fn decision_without_begin_is_refused() {
        let temp = TempDir::new().unwrap();
        apply_all_migrations(temp.path()).await.unwrap();
        let execution = FlowExecutionId(Uuid::new_v4());
        let refused = decide(temp.path(), execution, LandingOutcome::Accepted, None).await;
        assert!(matches!(refused, Err(WorkspaceError::LandingNotBegun)));
    }

    #[tokio::test]
    async fn begin_rejects_execution_reused_for_another_flow() {
        let temp = TempDir::new().unwrap();
        apply_all_migrations(temp.path()).await.unwrap();
        let execution = FlowExecutionId(Uuid::new_v4());
        let flow = FlowId(Uuid::new_v4());
        begin(temp.path(), flow, execution).await.unwrap();
        begin(temp.path(), flow, execution).await.unwrap();
        assert!(matches!(
            begin(temp.path(), FlowId(Uuid::new_v4()), execution).await,
            Err(WorkspaceError::JobRecordExecutionMismatch)
        ));
    }

    #[tokio::test]
    async fn begun_landing_is_not_reported_landed() {
        let temp = TempDir::new().unwrap();
        apply_all_migrations(temp.path()).await.unwrap();
        let execution = FlowExecutionId(Uuid::new_v4());
        let flow = FlowId(Uuid::new_v4());
        begin(temp.path(), flow, execution).await.unwrap();
        let state = JobRecordStore::new(temp.path())
            .read_landing(flow, execution)
            .await
            .unwrap();
        assert!(matches!(state, ProjectLandingState::NotLanded { .. }));
    }

    #[tokio::test]
    async fn discarded_decision_records_no_archive() {
        let temp = TempDir::new().unwrap();
        apply_all_migrations(temp.path()).await.unwrap();
        let execution = FlowExecutionId(Uuid::new_v4());
        let flow = FlowId(Uuid::new_v4());
        begin(temp.path(), flow, execution).await.unwrap();
        let row = decide(temp.path(), execution, LandingOutcome::Discarded, None)
            .await
            .unwrap();
        assert_eq!(row.decision, Some(LandingOutcome::Discarded));
        assert!(row.identity.is_none());
        assert_eq!(row.phase, "decided");
    }

    #[tokio::test]
    async fn retry_keeps_first_frozen_deadline() {
        let temp = TempDir::new().unwrap();
        apply_all_migrations(temp.path()).await.unwrap();
        let execution = FlowExecutionId(Uuid::new_v4());
        let flow = FlowId(Uuid::new_v4());
        begin(temp.path(), flow, execution).await.unwrap();
        let first = FrozenDiscard {
            discarded_at: 1_000,
            deadline: frozen_deadline(1_000, 7).unwrap(),
        };
        // A changed setting and clock must not move the frozen deadline on retry.
        let later = FrozenDiscard {
            discarded_at: 500_000,
            deadline: frozen_deadline(500_000, 30).unwrap(),
        };
        let row = decide(temp.path(), execution, LandingOutcome::Discarded, Some(first))
            .await
            .unwrap();
        assert_eq!(row.discard_retention_deadline, Some(first.deadline));
        let retry = decide(temp.path(), execution, LandingOutcome::Discarded, Some(later))
            .await
            .unwrap();
        assert_eq!(retry.discard_retention_deadline, Some(first.deadline));
    }

    #[tokio::test]
    async fn accepted_decision_freezes_no_deadline() {
        let temp = TempDir::new().unwrap();
        apply_all_migrations(temp.path()).await.unwrap();
        let execution = FlowExecutionId(Uuid::new_v4());
        let flow = FlowId(Uuid::new_v4());
        begin(temp.path(), flow, execution).await.unwrap();
        let frozen = FrozenDiscard {
            discarded_at: 1_000,
            deadline: frozen_deadline(1_000, 7).unwrap(),
        };
        let row = decide(temp.path(), execution, LandingOutcome::Accepted, Some(frozen))
            .await
            .unwrap();
        assert_eq!(row.decision, Some(LandingOutcome::Accepted));
        assert_eq!(row.discard_retention_deadline, None);
    }

    #[test]
    fn frozen_deadline_adds_the_window_once() {
        assert_eq!(frozen_deadline(1_000, 7).unwrap(), 1_000 + 7 * 86_400);
        assert_ne!(frozen_deadline(1_000, 7).unwrap(), frozen_deadline(1_000, 30).unwrap());
    }

    #[test]
    fn frozen_deadline_overflow_is_typed() {
        assert!(matches!(
            frozen_deadline(i64::MAX, 1),
            Err(WorkspaceError::RetentionDeadlineOverflow)
        ));
    }
}
