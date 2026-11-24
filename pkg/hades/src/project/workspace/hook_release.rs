use std::io::ErrorKind;
use std::path::Path;

use aves::flow::{FlowAppHookContext, FlowExecutionId, FlowId};
use aves::machine::messages::{UnpinContentInput, dispatch_unpin_content};
use aves::utils::database::connect_database;

use super::git_link::remove_worktree;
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

/// The identity and recorded mount point of an execution to release.
struct ReleaseTarget {
    flow_id: FlowId,
    execution_id: FlowExecutionId,
    execution_root: std::path::PathBuf,
}

/// Executions whose landing is done while their root record still exists.
async fn landed_unreleased(
    config_dir: &Path,
) -> Result<Vec<(FlowId, FlowExecutionId, std::path::PathBuf)>, WorkspaceError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(LANDED_UNRELEASED_SQL, ())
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
    pub(super) async fn release_inner(&self, context: FlowAppHookContext) -> Result<(), WorkspaceError> {
        self.release_execution(context.flow_id, context.execution_id, &context.execution_root)
            .await
    }

    /// Releases every finished execution whose landing completed but whose workspace is still recorded.
    /// Runs at startup and hourly so release never waits on Flow's history pruning; failures are retried later.
    pub(crate) async fn release_landed_executions(&self) {
        let executions = match landed_unreleased(self.config_dir()).await {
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
            validate_release_root(self.config_dir(), &context.execution_root, root).await?;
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
            cleanup_execution_workspace(root).await?;
        }
        let db = open_local_db(self.config_dir()).await?;
        connect_database(&db)
            .await?
            .execute(DELETE_CHECKPOINT_SQL, (context.execution_id.to_string(),))
            .await
            .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
        roots.release_execution(context.execution_id).await?;
        let archive = self
            .config_dir()
            .join("work")
            .join(context.execution_id.to_string());
        match tokio::fs::remove_dir_all(&archive).await {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(source) => Err(WorkspaceError::WorkspaceIo { path: archive, source }),
        }
    }
}

/// Deregisters the worktree and attempts both cleanup fallbacks even after an error.
pub(super) async fn cleanup_execution_workspace(root: &RootAssemblyRecord) -> Result<(), WorkspaceError> {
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

pub(super) async fn remove_execution_root(path: &Path) -> Result<(), WorkspaceError> {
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

/// Refuses deletion unless the recorded session is a confined, non-project execution root.
pub(super) async fn validate_release_root(
    config_dir: &Path,
    path: &Path,
    root: &RootAssemblyRecord,
) -> Result<(), WorkspaceError> {
    let config = tokio::fs::canonicalize(config_dir)
        .await
        .map_err(|source| WorkspaceError::WorkspaceIo {
            path: config_dir.to_path_buf(),
            source,
        })?;
    if root.mount_point == config
        || !root.mount_point.starts_with(&config)
        || root.mount_point.starts_with(&root.project_root)
        || root.project_root.starts_with(&root.mount_point)
    {
        return Err(WorkspaceError::JobRecordPathInvalid);
    }
    let metadata = match tokio::fs::symlink_metadata(path).await {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound && path == root.mount_point.as_path() => return Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => return Err(WorkspaceError::JobRecordPathInvalid),
        Err(source) => {
            return Err(WorkspaceError::WorkspaceIo {
                path: path.to_path_buf(),
                source,
            });
        }
    };
    if !metadata.file_type().is_dir() {
        return Err(WorkspaceError::JobRecordPathInvalid);
    }
    let canonical = tokio::fs::canonicalize(path)
        .await
        .map_err(|source| WorkspaceError::WorkspaceIo {
            path: path.to_path_buf(),
            source,
        })?;
    if canonical != root.mount_point {
        return Err(WorkspaceError::JobRecordPathInvalid);
    }
    Ok(())
}
