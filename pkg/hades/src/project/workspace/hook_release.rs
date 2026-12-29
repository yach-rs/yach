use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use aves::flow::{FlowAppHookContext, FlowExecutionId, FlowId};
use aves::machine::messages::{UnpinContentInput, dispatch_unpin_content};
use aves::utils::database::connect_database;
use jj_lib::object_id::ObjectId as _;
use uuid::Uuid;

use super::git_link::{remove_worktree, worktree_is_registered};
use super::hook::YachWorkspaceHook;
use super::{
    DELETE_CHECKPOINT_SQL, JobRecordStore, RootAssemblyRecord, RootStore, WorkspaceError, WorkspaceIntent,
    discard_workspace,
};
use crate::project::delegation::{read as read_delegation, read_by_flow};
use crate::utils::database::open_local_db;

const RESULT_ACKNOWLEDGED_SQL: &str = include_str!("../delegation/queries/result_acknowledged.sql");
const RESULT_CLEANUP_DONE_SQL: &str = include_str!("../delegation/queries/result_cleanup_done.sql");
const LANDED_UNRELEASED_SQL: &str = include_str!("queries/landed_unreleased.sql");
const RESERVE_CLEANUP: &str = include_str!("queries/reserve_cleanup.sql");
const RESERVED_CLEANUP: &str = include_str!("queries/reserved_cleanup.sql");
const PENDING_CLEANUP: &str = include_str!("queries/pending_cleanup.sql");
const FINISH_CLEANUP: &str = include_str!("queries/finish_cleanup.sql");
const MY_DAY_ARTIFACTS: &str = include_str!("queries/list_my_day_workspace_artifacts.sql");
const DELETE_MY_DAY_ROOT: &str = include_str!("queries/delete_my_day_workspace_root.sql");

/// First cleanup failure, with database failures kept distinct for startup.
#[derive(Debug, thiserror::Error)]
#[error("{first}")]
pub(in crate::project) struct MyDayCleanupError {
    #[source]
    pub(in crate::project) first: WorkspaceError,
    pub(in crate::project) database_failed: bool,
}

impl From<WorkspaceError> for MyDayCleanupError {
    fn from(first: WorkspaceError) -> Self {
        let database_failed = is_cleanup_database_error(&first);
        Self { first, database_failed }
    }
}

fn is_cleanup_database_error(error: &WorkspaceError) -> bool {
    matches!(error, WorkspaceError::Database(_))
        || matches!(error, WorkspaceError::RootRecord(source) if source.is::<turso::Error>())
}

/// Removes only the durable workspace artifacts belonging to the retired flow.
pub(in crate::project) async fn cleanup_my_day_workspaces(
    data_dir: &Path,
    flow_id: FlowId,
) -> Result<(), MyDayCleanupError> {
    let db = open_local_db(data_dir)
        .await
        .map_err(WorkspaceError::from)?;
    let conn = connect_database(&db).await.map_err(WorkspaceError::from)?;
    let mut rows = conn
        .query(MY_DAY_ARTIFACTS, (flow_id.to_string(),))
        .await
        .map_err(cleanup_error)?;
    let mut artifacts = Vec::new();
    while let Some(row) = rows.next().await.map_err(cleanup_error)? {
        artifacts.push((
            row.get::<String>(0).map_err(cleanup_error)?,
            row.get::<Option<String>>(1).map_err(cleanup_error)?,
            row.get::<Option<String>>(2).map_err(cleanup_error)?,
            row.get::<String>(3).map_err(cleanup_error)?,
        ));
    }
    drop(rows);
    let mut first_error = None;
    let mut database_failed = false;
    for (execution, root_id, cleanup_id, record) in artifacts {
        let result = async {
            let root: RootAssemblyRecord = serde_json::from_str(&record).map_err(cleanup_error)?;
            if root.flow_id != flow_id
                || root.execution_id.to_string() != execution
                || root_id.as_ref().is_some_and(|id| id != &root.root_id)
            {
                return Err(WorkspaceError::JobRecordExecutionMismatch);
            }
            let reserved = cleanup_id
                .as_ref()
                .map(|id| cleanup_path(&root, Uuid::parse_str(id).map_err(cleanup_error)?))
                .transpose()?;
            cleanup_execution_workspace(&root).await?;
            if let Some(path) = reserved {
                remove_execution_root(&path).await?;
            }
            conn.execute(DELETE_CHECKPOINT_SQL, (execution.as_str(),))
                .await
                .map_err(cleanup_error)?;
            if let Some(id) = cleanup_id {
                conn.execute(FINISH_CLEANUP, (execution.as_str(), id))
                    .await
                    .map_err(cleanup_error)?;
            }
            if let Some(id) = root_id {
                conn.execute(DELETE_MY_DAY_ROOT, (id, execution.as_str(), record))
                    .await
                    .map_err(cleanup_error)?;
            }
            Ok::<(), WorkspaceError>(())
        }
        .await;
        if let Err(error) = result {
            database_failed |= is_cleanup_database_error(&error);
            if first_error.is_none() {
                first_error = Some(error);
            }
        }
    }
    match first_error {
        Some(first) => Err(MyDayCleanupError { first, database_failed }),
        None => Ok(()),
    }
}

/// The identity and recorded mount point of an execution to release.
struct ReleaseTarget {
    flow_id: FlowId,
    execution_id: FlowExecutionId,
    execution_root: std::path::PathBuf,
}

/// Executions whose landing is done while their root record still exists.
async fn landed_unreleased(
    config_dir: &Path,
    only: Option<FlowExecutionId>,
) -> Result<Vec<(FlowId, FlowExecutionId, std::path::PathBuf)>, WorkspaceError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(LANDED_UNRELEASED_SQL, (only.map(|id| id.to_string()),))
        .await
        .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
    let mut found = Vec::new();
    while let Some(row) = rows
        .next()
        .await
        .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?
    {
        let record: String = row
            .get(0)
            .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
        let root: RootAssemblyRecord =
            serde_json::from_str(&record).map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
        found.push((root.flow_id, root.execution_id, root.mount_point));
    }
    Ok(found)
}

impl YachWorkspaceHook {
    /// Drives the same release used by the landing worker, observing durable completion.
    pub(in crate::project) async fn release_landed_for_ticket(
        &self,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    ) -> Result<crate::project::messages::LandedReleaseStatus, WorkspaceError> {
        use crate::project::messages::{LandedReleaseRefusal, LandedReleaseStatus};
        let Some(row) = super::landing::read_row(self.config_dir(), execution_id).await? else {
            return Ok(LandedReleaseStatus::NotYetReleased);
        };
        if row.flow_id != flow_id.to_string() || row.decision != Some(crate::project::LandingOutcome::Accepted) {
            return Ok(LandedReleaseStatus::Refused {
                reason: LandedReleaseRefusal::IdentityMismatch,
            });
        }
        if row.phase != "done" {
            return Ok(LandedReleaseStatus::NotYetReleased);
        }
        let Some(identity) = row.identity.as_deref() else {
            return Ok(LandedReleaseStatus::NotYetReleased);
        };
        if let Err(error) = super::landing_record::frozen_git_identity(identity) {
            return match error {
                WorkspaceError::CommitBackIdentityMismatch => Ok(LandedReleaseStatus::Refused {
                    reason: LandedReleaseRefusal::IdentityMismatch,
                }),
                error => Err(error),
            };
        }
        let Some(intent) = WorkspaceIntent::load(self.config_dir(), flow_id).await? else {
            return Ok(LandedReleaseStatus::Refused {
                reason: LandedReleaseRefusal::IntentMissing,
            });
        };
        if intent.controller.is_some() || intent.user_folder().is_some() || intent.is_gate_review() {
            return Ok(LandedReleaseStatus::Refused {
                reason: LandedReleaseRefusal::IdentityMismatch,
            });
        }
        let roots = RootStore::new(self.config_dir());
        let Some(root) = roots.load_execution(flow_id, execution_id).await? else {
            return Ok(LandedReleaseStatus::Released);
        };
        match self
            .release_execution(flow_id, execution_id, &root.mount_point)
            .await
        {
            Ok(()) if roots.load_execution(flow_id, execution_id).await?.is_none() => Ok(LandedReleaseStatus::Released),
            Ok(()) => Ok(LandedReleaseStatus::NotYetReleased),
            Err(WorkspaceError::CommitBackIdentityMismatch) => Ok(LandedReleaseStatus::Refused {
                reason: LandedReleaseRefusal::PhaseTipMoved,
            }),
            Err(error) => Err(error),
        }
    }
    pub(super) async fn release_inner(&self, context: FlowAppHookContext) -> Result<(), WorkspaceError> {
        self.release_execution(context.flow_id, context.execution_id, &context.execution_root)
            .await
    }

    /// Release one landing immediately; recover outstanding releases at startup and hourly.
    pub(super) async fn release_landed_executions(&self, only: Option<FlowExecutionId>) {
        let executions = match landed_unreleased(self.config_dir(), only).await {
            Ok(executions) => executions,
            Err(error) => {
                tracing::warn!(%error, "landed workspace release deferred");
                return;
            }
        };
        for (flow_id, execution_id, mount) in executions {
            if let Err(error) = self.release_execution(flow_id, execution_id, &mount).await {
                tracing::debug!(%execution_id, %error, "landed workspace release deferred");
            }
        }
    }

    /// Releases one execution's local workspace, checkpoints, root record and archive once its landing is done.
    /// Idempotent: Flow's later retention cleanup repeats it as a no-op.
    pub(super) async fn release_execution(
        &self,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
        execution_root: &Path,
    ) -> Result<(), WorkspaceError> {
        let _release = self.release_lock.lock().await;
        let context = ReleaseTarget {
            flow_id,
            execution_id,
            execution_root: execution_root.to_path_buf(),
        };
        let Some(intent) = WorkspaceIntent::load(self.config_dir(), context.flow_id).await? else {
            return Ok(());
        };
        if intent.is_gate_review() || intent.user_folder().is_some() {
            return Ok(());
        }
        let ticket = crate::ticket::archive_artifact::ticket_for_stage_flow(self.config_dir(), &flow_id.to_string())
            .await
            .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
        if let Some(ticket) = ticket
            && !super::preserved::sweep::execution_settled(
                self.config_dir(),
                self.settings(),
                &ticket,
                &execution_id.to_string(),
                execution_root,
            )
            .await?
        {
            return Err(WorkspaceError::LandingIncomplete);
        }
        let delegated = if intent.controller.is_some() {
            ensure_result_acknowledged(self.config_dir(), context.flow_id, context.execution_id).await?
        } else {
            None
        };
        let roots = RootStore::new(self.config_dir());
        let root = roots
            .load_execution(context.flow_id, context.execution_id)
            .await?;
        if let Some(root) = &root {
            validate_release_root(&context.execution_root, root).await?;
            if root.phase_branch.is_some() {
                let row = super::landing::read_row(self.config_dir(), context.execution_id)
                    .await?
                    .ok_or(WorkspaceError::LandingNotBegun)?;
                if row.flow_id != context.flow_id.to_string() || row.phase != "done" {
                    return Err(WorkspaceError::LandingIncomplete);
                }
                if row.decision == Some(crate::project::LandingOutcome::Accepted) {
                    let identity = super::landing_record::frozen_git_identity(
                        row.identity
                            .as_deref()
                            .ok_or(WorkspaceError::LandingIncomplete)?,
                    )?;
                    verify_phase_tip(root, &identity.commit_id().hex()).await?;
                }
            }
        } else {
            match tokio::fs::symlink_metadata(&context.execution_root).await {
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Ok(_) => return Err(WorkspaceError::JobRecordPathInvalid),
                Err(source) => {
                    return Err(WorkspaceError::WorkspaceIo {
                        path: context.execution_root.clone(),
                        source,
                    });
                }
            }
        }
        JobRecordStore::new(self.config_dir())
            .release_payload(context.flow_id, context.execution_id)
            .await?;
        if let Some((id, result, false)) = delegated {
            let bus = &self
                .task_fence()
                .ok_or(WorkspaceError::LandingHandoffUnavailable)?
                .0;
            let tag = ["yach-pack-", &id.to_string(), "-", &result.transfer_id.to_string()].concat();
            dispatch_unpin_content(bus, UnpinContentInput { tag })
                .await
                .map_err(|error| WorkspaceError::PublishMachine(Box::new(error)))?;
            let config = self.config_dir().clone();
            let commit = result.commit.clone();
            tokio::task::spawn_blocking(move || {
                crate::project::transfer::unpin_delegation_result(&config, id, &commit)
            })
            .await
            .map_err(WorkspaceError::JobRecordWorker)?
            .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
            let db = open_local_db(self.config_dir()).await?;
            let changed = connect_database(&db)
                .await?
                .execute(
                    RESULT_CLEANUP_DONE_SQL,
                    (id.to_string(), result.commit, result.transfer_id.to_string()),
                )
                .await
                .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
            if changed != 1 {
                return Err(WorkspaceError::ResultNotAcknowledged);
            }
        }
        if let Some(root) = &root {
            self.detach_workspace(root).await?;
        }
        let db = open_local_db(self.config_dir()).await?;
        connect_database(&db)
            .await?
            .execute(DELETE_CHECKPOINT_SQL, (context.execution_id.to_string(),))
            .await
            .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
        let archive = self
            .config_dir()
            .join("work")
            .join(context.execution_id.to_string());
        match tokio::fs::remove_dir_all(&archive).await {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(source) => return Err(WorkspaceError::WorkspaceIo { path: archive, source }),
        }
        roots.release_execution(context.execution_id).await?;
        if root.is_some() {
            self.cleanup_ready.notify_one();
        }
        Ok(())
    }

    /// Persist the destination before rename. Until release removes the root, only this path may resume it.
    async fn detach_workspace(&self, root: &RootAssemblyRecord) -> Result<(), WorkspaceError> {
        validate_release_root(&root.mount_point, root).await?;
        let db = open_local_db(self.config_dir()).await?;
        let conn = connect_database(&db).await?;
        let execution = root.execution_id.to_string();
        let record = serde_json::to_string(root).map_err(cleanup_error)?;
        let candidate = Uuid::new_v4();
        if cleanup_path(root, candidate)?
            .try_exists()
            .map_err(cleanup_error)?
        {
            return Err(WorkspaceError::JobRecordPathInvalid);
        }
        conn.execute(
            RESERVE_CLEANUP,
            (execution.as_str(), candidate.to_string(), record.as_str()),
        )
        .await
        .map_err(cleanup_error)?;
        let mut rows = conn
            .query(RESERVED_CLEANUP, (execution, record))
            .await
            .map_err(cleanup_error)?;
        let row = rows
            .next()
            .await
            .map_err(cleanup_error)?
            .ok_or(WorkspaceError::JobRecordExecutionMismatch)?;
        let id: String = row.get(0).map_err(cleanup_error)?;
        drop(rows);
        let destination = cleanup_path(root, Uuid::parse_str(&id).map_err(cleanup_error)?)?;
        let source = root.project_root.clone();
        let mount = root.mount_point.clone();
        tokio::task::spawn_blocking(move || {
            if mount.try_exists().map_err(cleanup_error)? {
                if destination.try_exists().map_err(cleanup_error)? {
                    return Err(WorkspaceError::JobRecordPathInvalid);
                }
                std::fs::rename(&mount, destination).map_err(cleanup_error)?;
            }
            // With the checkout moved, gix removes only the worktree administration.
            remove_worktree(&source, &mount)?;
            if worktree_is_registered(&source, &mount)? {
                return Err(WorkspaceError::LandingIncomplete);
            }
            Ok(())
        })
        .await
        .map_err(WorkspaceError::JobRecordWorker)?
    }

    /// No open query or release lock spans recursive filesystem deletion.
    pub(super) async fn drain_cleanup(&self) -> Result<(), WorkspaceError> {
        let db = open_local_db(self.config_dir()).await?;
        let conn = connect_database(&db).await?;
        let mut rows = conn
            .query(PENDING_CLEANUP, ())
            .await
            .map_err(cleanup_error)?;
        let mut pending = Vec::new();
        while let Some(row) = rows.next().await.map_err(cleanup_error)? {
            pending.push((
                row.get::<String>(0).map_err(cleanup_error)?,
                row.get::<String>(1).map_err(cleanup_error)?,
                row.get::<String>(2).map_err(cleanup_error)?,
            ));
        }
        drop(rows);
        for (execution, id, record) in pending {
            let result = async {
                let root: RootAssemblyRecord = serde_json::from_str(&record).map_err(cleanup_error)?;
                if root.execution_id.to_string() != execution {
                    return Err(WorkspaceError::JobRecordExecutionMismatch);
                }
                let path = cleanup_path(&root, Uuid::parse_str(&id).map_err(cleanup_error)?)?;
                remove_execution_root(&path).await?;
                conn.execute(FINISH_CLEANUP, (execution.as_str(), id))
                    .await
                    .map_err(cleanup_error)?;
                Ok(())
            }
            .await;
            if let Err(error) = result {
                tracing::warn!(%execution, %error, "workspace cleanup deferred");
            }
        }
        Ok(())
    }
}

fn cleanup_error(error: impl std::error::Error + Send + Sync + 'static) -> WorkspaceError {
    WorkspaceError::RootRecord(Box::new(error))
}

fn cleanup_path(root: &RootAssemblyRecord, id: Uuid) -> Result<PathBuf, WorkspaceError> {
    let parent = root
        .managed_parent
        .as_deref()
        .ok_or(WorkspaceError::JobRecordPathInvalid)?;
    if id == root.execution_id.0 || root.mount_point != parent.join(root.execution_id.to_string()) {
        return Err(WorkspaceError::JobRecordPathInvalid);
    }
    YachWorkspaceHook::managed_root(
        parent,
        FlowExecutionId(id),
        &parent.join(id.to_string()),
        Some(&root.project_root),
        false,
    )
}

/// Refuse release while the recorded execution branch no longer names the landed commit.
pub(super) async fn verify_phase_tip(root: &RootAssemblyRecord, expected: &str) -> Result<(), WorkspaceError> {
    let branch = root
        .phase_branch
        .clone()
        .ok_or(WorkspaceError::LandingIncomplete)?;
    let project = root.project_root.clone();
    let expected = expected.to_owned();
    tokio::task::spawn_blocking(move || {
        let repo = gix::open(project).map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
        let name = ["refs/heads/", &branch].concat();
        let reference = repo
            .try_find_reference(name.as_str())
            .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
        if reference
            .and_then(|reference| reference.try_id().map(|id| id.detach().to_string()))
            .as_deref()
            != Some(expected.as_str())
        {
            return Err(WorkspaceError::CommitBackIdentityMismatch);
        }
        Ok(())
    })
    .await
    .map_err(WorkspaceError::JobRecordWorker)?
}

/// Deregisters the worktree and attempts both cleanup fallbacks even after an error.
pub(super) async fn cleanup_execution_workspace(root: &RootAssemblyRecord) -> Result<(), WorkspaceError> {
    validate_release_root(&root.mount_point, root).await?;
    let source = root.project_root.clone();
    let mount = root.mount_point.clone();
    let deregister = tokio::task::spawn_blocking(move || remove_worktree(&source, &mount))
        .await
        .map_err(WorkspaceError::JobRecordWorker)
        .and_then(|result| result);
    let discard = discard_workspace(&root.mount_point).await;
    let remove = remove_execution_root(&root.mount_point).await;
    deregister.and(discard).and(remove)
}

pub(in crate::project) async fn remove_execution_root(path: &Path) -> Result<(), WorkspaceError> {
    match tokio::fs::remove_dir_all(path).await {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(source) => Err(WorkspaceError::WorkspaceIo {
            path: path.to_path_buf(),
            source,
        }),
    }
}

async fn ensure_result_acknowledged(
    config_dir: &Path,
    flow: FlowId,
    execution: FlowExecutionId,
) -> Result<Option<(uuid::Uuid, crate::project::delegation::DelegationResult, bool)>, WorkspaceError> {
    let id = read_by_flow(config_dir, flow)
        .await
        .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?
        .ok_or(WorkspaceError::ResultNotAcknowledged)?;
    let record = read_delegation(config_dir, id)
        .await
        .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?
        .ok_or(WorkspaceError::ResultNotAcknowledged)?;
    if record.execution_id != Some(execution) {
        return Err(WorkspaceError::ResultNotAcknowledged);
    }
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(RESULT_ACKNOWLEDGED_SQL, (id.to_string(),))
        .await
        .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
    let row = rows
        .next()
        .await
        .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?
        .ok_or(WorkspaceError::ResultNotAcknowledged)?;
    if row
        .get::<i64>(0)
        .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?
        != 1
    {
        return Err(WorkspaceError::ResultNotAcknowledged);
    }
    if matches!(
        record.manifest.purpose,
        crate::project::delegation::DelegationPurpose::WorkshopTrial { .. }
    ) {
        return if record.trial_terminal.is_some() {
            Ok(None)
        } else {
            Err(WorkspaceError::ResultNotAcknowledged)
        };
    }
    let result = record.result.ok_or(WorkspaceError::ResultNotAcknowledged)?;
    if result.descriptor.delegation_id != id || result.descriptor.transfer_id != result.transfer_id {
        return Err(WorkspaceError::ResultNotAcknowledged);
    }
    let cleaned = match row
        .get::<i64>(1)
        .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?
    {
        0 => false,
        1 => true,
        _ => return Err(WorkspaceError::ResultNotAcknowledged),
    };
    Ok(Some((id, result, cleaned)))
}

/// Refuses deletion unless the root is the recorded parent's non-project execution child.
pub(super) async fn validate_release_root(path: &Path, root: &RootAssemblyRecord) -> Result<(), WorkspaceError> {
    let parent = root
        .managed_parent
        .as_deref()
        .ok_or(WorkspaceError::JobRecordPathInvalid)?;
    if path != root.mount_point {
        return Err(WorkspaceError::JobRecordPathInvalid);
    }
    YachWorkspaceHook::managed_root(parent, root.execution_id, path, Some(&root.project_root), false)?;
    Ok(())
}
