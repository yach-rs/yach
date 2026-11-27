use std::path::{Path, PathBuf};

use aves::flow::{
    FlowAppHookContext, FlowExecutionId, FlowExecutionStatus, FlowId, FlowInvocationKind, LifecycleCorrelation,
};
use aves::utils::database::connect_database;

use super::delegation;
use super::messages::PrepareStageReviewWorkspaceInput;
use super::types::{ProjectError, StageReviewPending, StageReviewWorkspace};
use super::workspace::{
    HandedOverProjectRoot, RootStore, WorkspaceError, WorkspaceIntent, WorkspaceIntentSource, YachWorkspaceHook,
    begin_landing, record_first_terminal_evidence,
};
use super::{GET_PROJECT_SQL, transfer};
use crate::utils::database::open_local_db;

const LOAD_FINISHED_EVIDENCE: &str = include_str!("workspace/queries/load_finished_evidence.sql");

struct ReviewExecution {
    project_id: String,
    flow_id: FlowId,
    execution_id: FlowExecutionId,
}

/// Resolve a review workspace solely from Project's durable execution facts.
pub(super) async fn prepare(
    config_dir: &Path,
    input: PrepareStageReviewWorkspaceInput,
    hook: Option<&YachWorkspaceHook>,
) -> Result<StageReviewWorkspace, ProjectError> {
    if let Some(record) = delegation::find_by_execution(config_dir, input.execution_id)
        .await
        .map_err(|error| ProjectError::DelegationJournal(Box::new(error)))?
    {
        return prepare_remote(
            config_dir,
            ReviewExecution {
                project_id: input.project_id,
                flow_id: input.flow_id,
                execution_id: input.execution_id,
            },
            record,
            hook,
        )
        .await;
    }
    let intent = WorkspaceIntent::load(config_dir, input.flow_id)
        .await?
        .ok_or(WorkspaceError::IntentNotFound)?;
    if intent.project_id.as_ref().map(|id| id.0.as_str()) != Some(input.project_id.as_str()) {
        return Err(WorkspaceError::CommitBackProjectMismatch.into());
    }
    let root = RootStore::new(config_dir)
        .load_execution(input.flow_id, input.execution_id)
        .await?
        .ok_or(WorkspaceError::RootRecordNotFound)?;
    let metadata = tokio::fs::symlink_metadata(&root.mount_point)
        .await
        .map_err(|source| WorkspaceError::WorkspaceIo {
            path: root.mount_point.clone(),
            source,
        })?;
    if !metadata.is_dir()
        || tokio::fs::canonicalize(&root.mount_point)
            .await
            .map_err(|source| WorkspaceError::WorkspaceIo {
                path: root.mount_point.clone(),
                source,
            })?
            != root.mount_point
    {
        return Err(WorkspaceError::RootRecordNotFound.into());
    }
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(LOAD_FINISHED_EVIDENCE, (input.execution_id.to_string(),))
        .await?;
    let Some(row) = rows.next().await? else {
        return Ok(StageReviewWorkspace::Pending {
            reason: StageReviewPending::EvidenceMissing,
        });
    };
    let status: FlowExecutionStatus = serde_json::from_str(&row.get::<String>(0)?)?;
    let correlations: Vec<LifecycleCorrelation> = serde_json::from_str(&row.get::<String>(1)?)?;
    if row.get::<String>(2)? != input.flow_id.to_string()
        || correlations
            .iter()
            .any(|item| item.flow_id != input.flow_id || item.flow_execution_id != input.execution_id)
    {
        return Err(WorkspaceError::FinishedEvidenceMismatch.into());
    }
    if !matches!(
        status,
        FlowExecutionStatus::Succeeded | FlowExecutionStatus::Failed | FlowExecutionStatus::Aborted
    ) {
        return Err(WorkspaceError::JobRecordNonterminal.into());
    }
    Ok(StageReviewWorkspace::Ready {
        flow_id: input.flow_id,
        execution_id: input.execution_id,
        status,
        correlations,
        root_id: root.root_id,
        mount_point: root.mount_point,
    })
}

/// Prepare a returned execution from its durable delegation identity.
pub(super) async fn prepare_returned(
    config_dir: &Path,
    project_id: String,
    flow_id: FlowId,
    execution_id: FlowExecutionId,
    record: delegation::MaterializationRecord,
    hook: Option<&YachWorkspaceHook>,
) -> Result<StageReviewWorkspace, ProjectError> {
    prepare_remote(
        config_dir,
        ReviewExecution {
            project_id,
            flow_id,
            execution_id,
        },
        record,
        hook,
    )
    .await
}

/// Return a verified existing remote review root, or defer incomplete materialization.
async fn prepare_remote(
    config_dir: &Path,
    input: ReviewExecution,
    record: delegation::MaterializationRecord,
    hook: Option<&YachWorkspaceHook>,
) -> Result<StageReviewWorkspace, ProjectError> {
    if record.result_effect.as_deref() != Some("done") {
        return Ok(StageReviewWorkspace::Pending {
            reason: StageReviewPending::ResultNotFetched,
        });
    }
    let Some(evidence) = delegation::read_terminal_evidence(config_dir, record.id)
        .await
        .map_err(|error| ProjectError::DelegationJournal(Box::new(error)))?
    else {
        return Ok(StageReviewWorkspace::Pending {
            reason: StageReviewPending::EvidenceMissing,
        });
    };
    if evidence.flow_id != input.flow_id
        || evidence.execution_id != input.execution_id
        || evidence
            .correlations
            .iter()
            .any(|item| item.flow_id != input.flow_id || item.flow_execution_id != input.execution_id)
    {
        return Err(WorkspaceError::FinishedEvidenceMismatch.into());
    }
    let stored = delegation::read(config_dir, record.id)
        .await
        .map_err(|error| ProjectError::DelegationJournal(Box::new(error)))?
        .ok_or(ProjectError::NotFound)?;
    if stored.manifest.project_id != input.project_id
        || stored.manifest.flow_id != input.flow_id
        || stored.execution_id != Some(input.execution_id)
        || stored.result.as_ref().map(|result| result.commit.as_str()) != record.result_commit.as_deref()
    {
        return Err(ProjectError::TaskDataInvalid);
    }
    let mut intent = WorkspaceIntent::load(config_dir, input.flow_id)
        .await?
        .ok_or(WorkspaceError::IntentNotFound)?;
    if intent.project_id.as_ref().map(|id| id.0.as_str()) != Some(input.project_id.as_str()) {
        return Err(WorkspaceError::CommitBackProjectMismatch.into());
    }
    let roots = RootStore::new(config_dir);
    let root = if record.local_materialization_phase == "ready" {
        let id = record
            .local_ready_root_id
            .as_deref()
            .ok_or(WorkspaceError::RootRecordNotFound)?;
        let root = roots.load(id).await?;
        if root.root_id != id {
            return Err(WorkspaceError::RootRecordNotFound.into());
        }
        root
    } else {
        if !matches!(record.local_materialization_phase.as_str(), "absent" | "prepared") {
            return Err(ProjectError::TaskDataInvalid);
        }
        let hook = hook.ok_or(WorkspaceError::LandingHandoffUnavailable)?;
        let commit = record
            .result_commit
            .as_deref()
            .ok_or(ProjectError::TaskDataInvalid)?;
        let commit_id = gix::ObjectId::from_hex(commit.as_bytes()).map_err(|_| ProjectError::TaskDataInvalid)?;
        let existing = roots
            .load_execution(input.flow_id, input.execution_id)
            .await?;
        let parent = match &existing {
            Some(root) => root
                .managed_parent
                .clone()
                .ok_or(WorkspaceError::JobRecordPathInvalid)?,
            None => hook.managed_parent()?,
        };
        let database = open_local_db(config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(GET_PROJECT_SQL, (input.project_id.as_str(),))
            .await?;
        let row = rows.next().await?.ok_or(ProjectError::NotFound)?;
        let binding: Option<String> = row.get(2)?;
        let project_root = if let Some(binding) = &binding {
            HandedOverProjectRoot::new(Path::new(binding))?
                .as_path()
                .to_path_buf()
        } else {
            transfer::store_path(config_dir)
        };
        let project_root = tokio::fs::canonicalize(&project_root)
            .await
            .map_err(|source| WorkspaceError::WorkspaceIo {
                path: project_root,
                source,
            })?;
        let execution_root = parent.join(input.execution_id.to_string());
        YachWorkspaceHook::managed_root(&parent, input.execution_id, &execution_root, Some(&project_root), false)?;
        if let Some(root) = &existing {
            YachWorkspaceHook::managed_root(
                &parent,
                input.execution_id,
                &root.mount_point,
                Some(&root.project_root),
                false,
            )?;
        }
        if record.local_materialization_phase == "absent" {
            match tokio::fs::symlink_metadata(&execution_root).await {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(source) => {
                    return Err(WorkspaceError::WorkspaceIo {
                        path: execution_root,
                        source,
                    }
                    .into());
                }
                Ok(_) => return Err(WorkspaceError::JobRecordPathInvalid.into()),
            }
        }
        delegation::set_materialization_prepared(config_dir, record.id)
            .await
            .map_err(|error| ProjectError::DelegationJournal(Box::new(error)))?;
        if record.local_materialization_phase == "prepared" {
            remove_prepared_root(&parent, input.execution_id, &execution_root, Some(&project_root)).await?;
        }
        if let Some(binding) = binding {
            let path = PathBuf::from(binding);
            let root = HandedOverProjectRoot::new(&path)?;
            let project = root.as_path().to_path_buf();
            let store = transfer::store_path(config_dir);
            tokio::task::spawn_blocking(move || transfer::import_commit(&store, commit_id, &project))
                .await
                .map_err(WorkspaceError::JobRecordWorker)?
                .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
            intent.source = WorkspaceIntentSource::GitCommit {
                root,
                commit_id: commit.to_owned(),
            };
        } else {
            intent.source = WorkspaceIntentSource::TransferCommit {
                commit_id: commit.to_owned(),
            };
        }
        WorkspaceIntent::save(config_dir, intent).await?;
        hook.takeoff_inner(FlowAppHookContext {
            flow_id: input.flow_id,
            execution_id: input.execution_id,
            definition_revision: stored.manifest.definition.revision,
            execution_root: execution_root.clone(),
            invocation_kind: FlowInvocationKind::Manual,
        })
        .await?;
        let root = roots
            .load_execution(input.flow_id, input.execution_id)
            .await?
            .ok_or(WorkspaceError::RootRecordNotFound)?;
        if root.mount_point != execution_root || root.managed_parent.as_deref() != Some(parent.as_path()) {
            return Err(WorkspaceError::JobRecordPathInvalid.into());
        }
        record_first_terminal_evidence(
            config_dir,
            input.flow_id,
            input.execution_id,
            &evidence.status,
            &evidence.correlations,
        )
        .await?;
        begin_landing(config_dir, input.flow_id, input.execution_id).await?;
        delegation::set_materialization_ready(config_dir, record.id, &root.root_id)
            .await
            .map_err(|error| ProjectError::DelegationJournal(Box::new(error)))?;
        root
    };
    if root.flow_id != input.flow_id || root.execution_id != input.execution_id {
        return Err(WorkspaceError::JobRecordExecutionMismatch.into());
    }
    let metadata = tokio::fs::symlink_metadata(&root.mount_point)
        .await
        .map_err(|source| WorkspaceError::WorkspaceIo {
            path: root.mount_point.clone(),
            source,
        })?;
    if !metadata.is_dir()
        || tokio::fs::canonicalize(&root.mount_point)
            .await
            .map_err(|source| WorkspaceError::WorkspaceIo {
                path: root.mount_point.clone(),
                source,
            })?
            != root.mount_point
    {
        return Err(WorkspaceError::RootRecordNotFound.into());
    }
    Ok(StageReviewWorkspace::Ready {
        flow_id: input.flow_id,
        execution_id: input.execution_id,
        status: evidence.status,
        correlations: evidence.correlations,
        root_id: root.root_id,
        mount_point: root.mount_point,
    })
}

/// Remove only the authorized direct UUID child of the managed parent.
async fn remove_prepared_root(
    parent: &Path,
    execution_id: FlowExecutionId,
    path: &Path,
    project: Option<&Path>,
) -> Result<(), WorkspaceError> {
    YachWorkspaceHook::managed_root(parent, execution_id, path, project, false)?;
    match tokio::fs::symlink_metadata(path).await {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(source) => {
            return Err(WorkspaceError::WorkspaceIo {
                path: path.to_path_buf(),
                source,
            });
        }
        Ok(metadata) if !metadata.is_dir() => return Err(WorkspaceError::JobRecordPathInvalid),
        Ok(_) => {}
    }
    tokio::fs::remove_dir_all(path)
        .await
        .map_err(|source| WorkspaceError::WorkspaceIo {
            path: path.to_path_buf(),
            source,
        })
}
