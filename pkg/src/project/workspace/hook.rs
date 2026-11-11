use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use aves::flow::{
    FlowAppCheckpoint, FlowAppCheckpointFuture, FlowAppHookContext, FlowAppHookError, FlowAppHookFuture,
    FlowAppLandingContext, FlowAppWorkspaceHook, FlowExecutionId, FlowExecutionStatus,
};
use aves::runtime::ServiceReader;
use aves::utils::database::connect_database;
use jj_lib::backend::{ChangeId, CommitId};
use jj_lib::object_id::ObjectId as _;
use jj_lib::settings::UserSettings;
use tokio::runtime::Handle;

use super::jj::{JjLanding, recover_landing};
use super::record::{CaptureAbsentReason, LandingCapture};
use super::{
    AgentIdentity, DELETE_CHECKPOINT_SQL, JobRecord, JobRecordStore, LOAD_CHECKPOINT_SQL, LOAD_EXECUTION_ROOT_SQL,
    NodeCorrelation, RootAssemblyRecord, RootStore, SAVE_CHECKPOINT_SQL, WorkIdentity, WorkspaceCancelMode,
    WorkspaceError, WorkspaceIntent, WorkspaceIntentSource, archive_landing, checkpoint_jj, discard_workspace,
    takeoff_jj,
};
use crate::project::{GET_PROJECT_SQL, scripts::read_resolved_scripts, types::ProjectError};
use crate::ticket::{CaptureLandingInput, TicketSudoService};
use crate::utils::database::open_local_db;

pub(crate) struct YachWorkspaceHook {
    config_dir: PathBuf,
    settings: UserSettings,
    tickets: OnceLock<ServiceReader<dyn TicketSudoService>>,
}

impl YachWorkspaceHook {
    pub(crate) fn new(config_dir: PathBuf, settings: UserSettings) -> Self {
        Self {
            config_dir,
            settings,
            tickets: OnceLock::new(),
        }
    }

    pub(crate) fn set_ticket_reader(&self, tickets: ServiceReader<dyn TicketSudoService>) {
        let _ = self.tickets.set(tickets);
    }

    async fn capture_landing(&self, flow_id: aves::flow::FlowId, execution_id: FlowExecutionId) -> LandingCapture {
        let Some(service) = self.tickets.get().and_then(ServiceReader::get) else {
            return LandingCapture::Absent {
                reason: CaptureAbsentReason::TicketServiceUnavailable,
            };
        };
        let capture = match service
            .capture_landing(CaptureLandingInput { flow_id, execution_id })
            .await
        {
            Ok(output) => match output.capture {
                Some(capture) => capture,
                None => {
                    return LandingCapture::Absent {
                        reason: CaptureAbsentReason::NoTicketAssociation,
                    };
                }
            },
            Err(_) => {
                return LandingCapture::Absent {
                    reason: CaptureAbsentReason::TicketCaptureFailed,
                };
            }
        };
        match self.capture_project(&capture.project_id).await {
            Ok((scripts, schemas)) => LandingCapture::Captured {
                scripts: scripts.map(Box::new),
                schemas: Box::new(schemas),
                values: Box::new(serde_json::Value::Object(capture.values.into_iter().collect())),
            },
            Err(_) => LandingCapture::Absent {
                reason: CaptureAbsentReason::ProjectCaptureFailed,
            },
        }
    }

    async fn capture_project(
        &self,
        project_id: &str,
    ) -> Result<(Option<serde_json::Value>, serde_json::Value), ProjectError> {
        const SLOTS: &str = include_str!("../queries/list_slot_definitions.sql");
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut projects = connection.query(GET_PROJECT_SQL, (project_id,)).await?;
        if projects.next().await?.is_none() {
            return Err(ProjectError::NotFound);
        }
        let mut rows = connection.query(SLOTS, (project_id,)).await?;
        let mut schemas = serde_json::Map::new();
        while let Some(row) = rows.next().await? {
            schemas.insert(row.get(0)?, serde_json::from_str(&row.get::<String>(1)?)?);
        }
        let scripts = read_resolved_scripts(&self.config_dir, project_id)
            .await?
            .map(serde_json::to_value)
            .transpose()?;
        Ok((scripts, serde_json::Value::Object(schemas)))
    }

    async fn takeoff_inner(&self, context: FlowAppHookContext) -> Result<(), WorkspaceError> {
        let Some(intent) = WorkspaceIntent::load(&self.config_dir, context.flow_id).await? else {
            return Ok(());
        };
        let roots = RootStore::new(&self.config_dir);
        let (project_root, commit_hex, scope, kind) = match intent.source {
            WorkspaceIntentSource::Project { root } => {
                let path = root.as_path().to_path_buf();
                let commit = tokio::task::spawn_blocking(move || git_head(&path))
                    .await
                    .map_err(WorkspaceError::JobRecordWorker)?
                    .ok_or(WorkspaceError::ProjectNotGit)?;
                (
                    root.as_path().to_path_buf(),
                    commit,
                    intent.scope.clone().unwrap_or_default(),
                    false,
                )
            }
            WorkspaceIntentSource::RecordedRoot { reference } => {
                let prior = roots.load(&reference).await?;
                let scope = intent.scope.clone().unwrap_or_else(|| prior.scope.clone());
                RootStore::ensure_narrower(&prior.scope, &scope)?;
                (prior.project_root, prior.commit_id, scope, true)
            }
            WorkspaceIntentSource::RecordedLanding { flow_id, execution_id } => {
                let landing = JobRecordStore::new(&self.config_dir)
                    .read_landing(flow_id, execution_id)
                    .await?;
                let crate::project::ProjectLandingState::Landed { landing } = landing else {
                    return Err(WorkspaceError::RootRecordNotFound);
                };
                let work = landing.work.ok_or(WorkspaceError::RootRecordNotFound)?;
                let prior = roots.load(&landing.root_id).await?;
                let scope = intent.scope.clone().unwrap_or_else(|| prior.scope.clone());
                RootStore::ensure_narrower(&prior.scope, &scope)?;
                (prior.project_root, work.state, scope, true)
            }
            WorkspaceIntentSource::GitCommit { root, commit_id } => (
                root.as_path().to_path_buf(),
                commit_id,
                intent.scope.clone().unwrap_or_default(),
                false,
            ),
        };
        let commit = CommitId::try_from_hex(&commit_hex).ok_or(WorkspaceError::RootGitCommitKeyInvalid)?;
        let record = RootStore::record(
            context.flow_id,
            context.execution_id,
            &project_root,
            &context.execution_root,
            Some(&scope),
            commit_hex,
            kind,
        )?;
        let settings = self.settings.clone();
        let destination = context.execution_root;
        let scope_for_jj = scope.clone();
        tokio::task::spawn_blocking(move || takeoff_jj(&settings, &project_root, &destination, commit, &scope_for_jj))
            .await
            .map_err(WorkspaceError::JobRecordWorker)??;
        roots.save(&record).await
    }

    async fn landing_inner(&self, context: FlowAppLandingContext) -> Result<(), WorkspaceError> {
        let execution = context.execution;
        let Some(intent) = WorkspaceIntent::load(&self.config_dir, execution.flow_id).await? else {
            return Ok(());
        };
        let execution_id = execution.execution_id.to_string();
        let execution_root = execution.execution_root.clone();
        let config_dir = self.config_dir.clone();
        let landed = if context.status == FlowExecutionStatus::Aborted {
            if intent.cancel_mode == WorkspaceCancelMode::Archive {
                if let Some(identity) = recover_landing(&execution_root, &config_dir, &execution_id).await? {
                    Some(identity)
                } else {
                    let settings = self.settings.clone();
                    let root = execution_root.clone();
                    let runtime = Handle::current();
                    let identity =
                        tokio::task::spawn_blocking(move || runtime.block_on(checkpoint_jj(&settings, &root)))
                            .await
                            .map_err(WorkspaceError::JobRecordWorker)??;
                    let database = open_local_db(&self.config_dir).await?;
                    connect_database(&database)
                        .await?
                        .execute(
                            SAVE_CHECKPOINT_SQL,
                            (
                                execution.execution_id.to_string(),
                                identity.change_id.hex(),
                                identity.commit_id.hex(),
                            ),
                        )
                        .await
                        .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
                    archive_landing(&execution_root, &config_dir, &execution_id, &identity).await?;
                    Some(identity)
                }
            } else {
                discard_workspace(&execution_root).await?;
                None
            }
        } else {
            let identity = load_checkpoint(&self.config_dir, execution.execution_id)
                .await?
                .ok_or(WorkspaceError::WorkingCopyCommitMissing)?;
            archive_landing(&execution_root, &config_dir, &execution_id, &identity).await?;
            Some(identity)
        };
        let root = load_execution_root(&self.config_dir, execution.execution_id).await?;
        let capture = self
            .capture_landing(execution.flow_id, execution.execution_id)
            .await;
        let node_correlations = context
            .correlations
            .into_iter()
            .map(|correlation| NodeCorrelation {
                flow_node_id: correlation.flow_node_id,
                node_execution_id: correlation.node_execution_id,
            })
            .collect::<Vec<_>>();
        let agents = intent
            .agent_identity
            .map(|identity| {
                vec![AgentIdentity {
                    provider: identity.provider,
                    agent: identity.agent,
                    nodes: node_correlations.clone(),
                }]
            })
            .unwrap_or_default();
        JobRecordStore::new(&self.config_dir)
            .land(&JobRecord {
                execution_id: execution.execution_id,
                flow_id: execution.flow_id,
                outcome: context.status,
                agent_identity_available: !agents.is_empty(),
                agents,
                node_correlations,
                scope: root.scope.clone(),
                root,
                capture,
                work: landed.map(|landed| WorkIdentity {
                    logical: landed.change_id.hex(),
                    state: landed.commit_id.hex(),
                    physical: execution.execution_id.to_string(),
                }),
            })
            .await
    }

    async fn release_inner(&self, context: FlowAppHookContext) -> Result<(), WorkspaceError> {
        if WorkspaceIntent::load(&self.config_dir, context.flow_id)
            .await?
            .is_none()
        {
            return Ok(());
        }
        JobRecordStore::new(&self.config_dir)
            .delete(context.execution_id)
            .await?;
        let db = open_local_db(&self.config_dir).await?;
        connect_database(&db)
            .await?
            .execute(DELETE_CHECKPOINT_SQL, (context.execution_id.to_string(),))
            .await
            .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
        RootStore::new(&self.config_dir)
            .release_execution(context.execution_id)
            .await?;
        let archive = self
            .config_dir
            .join("work")
            .join(context.execution_id.to_string());
        match tokio::fs::remove_dir_all(&archive).await {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(source) => Err(WorkspaceError::WorkspaceIo { path: archive, source }),
        }
    }
}

impl FlowAppWorkspaceHook for YachWorkspaceHook {
    fn checkpoint(&self, context: FlowAppHookContext) -> FlowAppCheckpointFuture<'_> {
        Box::pin(async move { self.checkpoint_inner(context).await.map_err(hook_error) })
    }
    fn restore(&self, context: FlowAppHookContext) -> FlowAppHookFuture<'_> {
        Box::pin(async move { self.restore_inner(context).await.map_err(hook_error) })
    }
    fn takeoff(&self, context: FlowAppHookContext) -> FlowAppHookFuture<'_> {
        Box::pin(async move { self.takeoff_inner(context).await.map_err(hook_error) })
    }
    fn landing(&self, context: FlowAppLandingContext) -> FlowAppHookFuture<'_> {
        Box::pin(async move { self.landing_inner(context).await.map_err(hook_error) })
    }
    fn release_artifacts(&self, context: FlowAppHookContext) -> FlowAppHookFuture<'_> {
        Box::pin(async move { self.release_inner(context).await.map_err(hook_error) })
    }
}

impl YachWorkspaceHook {
    async fn checkpoint_inner(&self, context: FlowAppHookContext) -> Result<FlowAppCheckpoint, WorkspaceError> {
        if WorkspaceIntent::load(&self.config_dir, context.flow_id)
            .await?
            .is_none()
        {
            return Ok(FlowAppCheckpoint::Flow);
        }
        let settings = self.settings.clone();
        let root = context.execution_root.clone();
        let runtime = Handle::current();
        let identity = tokio::task::spawn_blocking(move || runtime.block_on(checkpoint_jj(&settings, &root)))
            .await
            .map_err(WorkspaceError::JobRecordWorker)??;
        let db = open_local_db(&self.config_dir).await?;
        connect_database(&db)
            .await?
            .execute(
                SAVE_CHECKPOINT_SQL,
                (
                    context.execution_id.to_string(),
                    identity.change_id.hex(),
                    identity.commit_id.hex(),
                ),
            )
            .await
            .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
        Ok(FlowAppCheckpoint::App)
    }

    async fn restore_inner(&self, context: FlowAppHookContext) -> Result<(), WorkspaceError> {
        let Some(intent) = WorkspaceIntent::load(&self.config_dir, context.flow_id).await? else {
            return Ok(());
        };
        let root = load_execution_root(&self.config_dir, context.execution_id).await?;
        let commit = load_checkpoint(&self.config_dir, context.execution_id)
            .await?
            .map(|id| id.commit_id.hex())
            .unwrap_or(root.commit_id);
        let parent = CommitId::try_from_hex(&commit).ok_or(WorkspaceError::RootGitCommitKeyInvalid)?;
        let scope = intent.scope.unwrap_or(root.scope);
        let project = root.project_root;
        let destination = context.execution_root;
        let settings = self.settings.clone();
        tokio::task::spawn_blocking(move || takeoff_jj(&settings, &project, &destination, parent, &scope))
            .await
            .map_err(WorkspaceError::JobRecordWorker)??;
        Ok(())
    }
}

async fn load_checkpoint(
    config_dir: &Path,
    execution_id: FlowExecutionId,
) -> Result<Option<JjLanding>, WorkspaceError> {
    let db = open_local_db(config_dir).await?;
    let connection = connect_database(&db).await?;
    let mut rows = connection
        .query(LOAD_CHECKPOINT_SQL, (execution_id.to_string(),))
        .await
        .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
    let Some(row) = rows
        .next()
        .await
        .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?
    else {
        return Ok(None);
    };
    let change = row
        .get::<String>(0)
        .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
    let commit = row
        .get::<String>(1)
        .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
    let change_id = ChangeId::try_from_hex(&change).ok_or(WorkspaceError::RootGitCommitKeyInvalid)?;
    let commit_id = CommitId::try_from_hex(&commit).ok_or(WorkspaceError::RootGitCommitKeyInvalid)?;
    Ok(Some(JjLanding { change_id, commit_id }))
}

fn hook_error(error: WorkspaceError) -> FlowAppHookError {
    Box::new(error)
}

pub(crate) fn git_head(root: &Path) -> Option<String> {
    gix::open(root)
        .ok()?
        .head_id()
        .ok()
        .map(|id| id.to_string())
}

async fn load_execution_root(
    config_dir: &Path,
    execution_id: FlowExecutionId,
) -> Result<RootAssemblyRecord, WorkspaceError> {
    let db = open_local_db(config_dir).await?;
    let connection = connect_database(&db).await?;
    let mut rows = connection
        .query(LOAD_EXECUTION_ROOT_SQL, (execution_id.to_string(),))
        .await
        .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
    let row = rows
        .next()
        .await
        .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?
        .ok_or(WorkspaceError::RootRecordNotFound)?;
    let json = row
        .get::<String>(0)
        .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
    serde_json::from_str(&json).map_err(|error| WorkspaceError::RootRecord(Box::new(error)))
}

#[cfg(test)]
mod tests {
    use std::fs;
    #[cfg(unix)]
    use std::os::unix::fs::symlink;
    use std::path::{Path, PathBuf};

    use arrow::array::Array as _;
    use aves::flow::{
        FlowAppCheckpoint, FlowAppHookContext, FlowAppLandingContext, FlowAppWorkspaceHook, FlowExecutionId,
        FlowExecutionStatus, FlowId, FlowInvocationKind,
    };
    use gix::config::tree::Committer;
    use gix::object::tree::EntryKind;
    use gix::refs::transaction::PreviousValue;
    use jj_lib::config::{ConfigLayer, ConfigSource, StackedConfig};
    use jj_lib::object_id::ObjectId as _;
    use jj_lib::settings::UserSettings;
    use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
    use tempfile::TempDir;
    use uuid::Uuid;

    use super::{YachWorkspaceHook, load_execution_root};
    use crate::project::workspace::{
        HandedOverProjectRoot, WorkspaceCancelMode, WorkspaceError, WorkspaceIntent, WorkspaceIntentSource,
        WorkspaceService,
    };
    use crate::utils::database::{apply_all_migrations, open_local_db};
    use aves::utils::database::connect_database;

    fn project(root: &Path) -> String {
        let repo = gix::init(root).unwrap();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/main.rs"), "committed\n").unwrap();
        let blob = repo.write_blob(b"committed\n").unwrap().detach();
        let ignore = repo.write_blob(b"ignored.txt\n").unwrap().detach();
        let mut tree = repo
            .edit_tree(gix::ObjectId::empty_tree(repo.object_hash()))
            .unwrap();
        tree.upsert("src/main.rs", EntryKind::Blob, blob).unwrap();
        tree.upsert(".gitignore", EntryKind::Blob, ignore).unwrap();
        let tree_id = tree.write().unwrap().detach();
        let signature = gix::actor::SignatureRef {
            name: "Fixture".into(),
            email: "fixture@example.invalid".into(),
            time: "1700000000 +0000",
        };
        let id = repo
            .commit_as(
                signature,
                signature,
                "HEAD",
                "fixture",
                tree_id,
                std::iter::empty::<gix::ObjectId>(),
            )
            .unwrap()
            .detach()
            .to_string();
        repo.index_from_tree(&tree_id)
            .unwrap()
            .write(Default::default())
            .unwrap();
        id
    }

    fn worktree_files(root: &Path, current: &Path, output: &mut Vec<(std::path::PathBuf, Vec<u8>)>) {
        for item in fs::read_dir(current).unwrap() {
            let item = item.unwrap();
            if item.file_name() == ".git" {
                continue;
            }
            let path = item.path();
            if item.file_type().unwrap().is_dir() {
                worktree_files(root, &path, output);
            } else if item.file_type().unwrap().is_file() {
                output.push((path.strip_prefix(root).unwrap().to_path_buf(), fs::read(path).unwrap()));
            }
        }
        output.sort_by(|a, b| a.0.cmp(&b.0));
    }

    fn settings() -> UserSettings {
        let mut user = ConfigLayer::empty(ConfigSource::User);
        user.set_value("user.name", "Fixture").unwrap();
        user.set_value("user.email", "fixture@example.invalid")
            .unwrap();
        let mut config = StackedConfig::with_defaults();
        config.add_layer(user);
        UserSettings::from_config(config).unwrap()
    }

    async fn workspace_fixture() -> (TempDir, PathBuf, FlowAppHookContext, YachWorkspaceHook, String) {
        let temp = TempDir::new().unwrap();
        apply_all_migrations(temp.path()).await.unwrap();
        let project_root = temp.path().join("project");
        let execution_root = temp.path().join("run");
        fs::create_dir_all(&project_root).unwrap();
        fs::create_dir_all(&execution_root).unwrap();
        let project_commit = project(&project_root);
        let context = FlowAppHookContext {
            execution_id: FlowExecutionId(Uuid::new_v4()),
            flow_id: FlowId(Uuid::new_v4()),
            definition_revision: 1,
            execution_root: execution_root.clone(),
            invocation_kind: FlowInvocationKind::Manual,
        };
        WorkspaceIntent::save(
            temp.path(),
            WorkspaceIntent {
                flow_id: context.flow_id,
                source: WorkspaceIntentSource::Project {
                    root: HandedOverProjectRoot::new(&project_root).unwrap(),
                },
                scope: None,
                agent_identity: None,
                cancel_mode: WorkspaceCancelMode::Discard,
            },
        )
        .await
        .unwrap();
        let hook = YachWorkspaceHook::new(temp.path().to_path_buf(), settings());
        hook.takeoff(context.clone()).await.unwrap();
        (temp, project_root, context, hook, project_commit)
    }

    #[tokio::test]
    async fn lifecycle_hooks_without_intent_do_not_create_workspace_artifacts() {
        let temp = TempDir::new().unwrap();
        apply_all_migrations(temp.path()).await.unwrap();
        let mut user = ConfigLayer::empty(ConfigSource::User);
        user.set_value("user.name", "Fixture").unwrap();
        user.set_value("user.email", "fixture@example.invalid")
            .unwrap();
        let mut config = StackedConfig::with_defaults();
        config.add_layer(user);
        let hook = YachWorkspaceHook::new(temp.path().to_path_buf(), UserSettings::from_config(config).unwrap());
        let context = FlowAppHookContext {
            execution_id: FlowExecutionId(Uuid::new_v4()),
            flow_id: FlowId(Uuid::new_v4()),
            definition_revision: 1,
            execution_root: temp.path().join("execution"),
            invocation_kind: FlowInvocationKind::Manual,
        };
        hook.takeoff(context.clone()).await.unwrap();
        hook.landing(FlowAppLandingContext {
            execution: context.clone(),
            status: FlowExecutionStatus::Succeeded,
            correlations: Vec::new(),
        })
        .await
        .unwrap();
        hook.release_artifacts(context.clone()).await.unwrap();
        assert!(!context.execution_root.exists());
        assert!(!temp.path().join("work").exists());
        assert!(!temp.path().join("job_records").exists());
    }

    #[tokio::test]
    async fn release_after_landing_is_repeatable_and_removes_archive_record_and_roots() {
        let temp = TempDir::new().unwrap();
        apply_all_migrations(temp.path()).await.unwrap();
        let project_root = temp.path().join("project");
        let execution_root = temp.path().join("run");
        fs::create_dir_all(&project_root).unwrap();
        fs::create_dir_all(&execution_root).unwrap();
        let project_commit = project(&project_root);
        let initial_head = gix::open(&project_root)
            .unwrap()
            .head_id()
            .unwrap()
            .to_string();
        let initial_head_name = gix::open(&project_root)
            .unwrap()
            .head_name()
            .unwrap()
            .unwrap()
            .to_string();
        let mut initial_files = Vec::new();
        worktree_files(&project_root, &project_root, &mut initial_files);
        let initial_index = fs::read(project_root.join(".git/index")).unwrap();
        let initial_config = fs::read(project_root.join(".git/config")).unwrap();
        let flow_id = FlowId(Uuid::new_v4());
        let execution_id = FlowExecutionId(Uuid::new_v4());
        let context = FlowAppHookContext {
            execution_id,
            flow_id,
            definition_revision: 1,
            execution_root: execution_root.clone(),
            invocation_kind: FlowInvocationKind::Manual,
        };
        WorkspaceIntent::save(
            temp.path(),
            WorkspaceIntent {
                flow_id,
                source: WorkspaceIntentSource::Project {
                    root: HandedOverProjectRoot::new(&project_root).unwrap(),
                },
                scope: None,
                agent_identity: None,
                cancel_mode: WorkspaceCancelMode::Discard,
            },
        )
        .await
        .unwrap();
        let hook = YachWorkspaceHook::new(temp.path().to_path_buf(), settings());
        hook.takeoff(context.clone()).await.unwrap();
        assert!(!execution_root.join(".git").exists());
        assert!(!project_root.join(".jj").exists());
        fs::write(execution_root.join("src/main.rs"), "agent edit\n").unwrap();
        assert_eq!(hook.checkpoint(context.clone()).await.unwrap(), FlowAppCheckpoint::App);
        hook.landing(FlowAppLandingContext {
            execution: context.clone(),
            status: FlowExecutionStatus::Succeeded,
            correlations: Vec::new(),
        })
        .await
        .unwrap();
        let archive = temp.path().join("work").join(execution_id.to_string());
        assert!(archive.is_dir());
        assert!(!archive.join(".git").exists());
        let record_file = fs::read_dir(temp.path().join("job_records"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let mut reader = ParquetRecordBatchReaderBuilder::try_new(fs::File::open(&record_file).unwrap())
            .unwrap()
            .build()
            .unwrap();
        let batch = reader.next().unwrap().unwrap();
        let work_id_index = batch.schema().index_of("work_state_id").unwrap();
        let landed_commit = batch
            .column(work_id_index)
            .as_any()
            .downcast_ref::<arrow::array::StringArray>()
            .unwrap()
            .value(0)
            .to_owned();
        let service = WorkspaceService::new(temp.path().to_path_buf(), settings());
        let result = service
            .commit_back(&project_root, &[execution_id], Some("yach/review-f4"))
            .await
            .unwrap();
        let project_repo = gix::open(&project_root).unwrap();
        let landed_ref = project_repo
            .find_reference("refs/heads/yach/review-f4")
            .unwrap();
        assert_eq!(landed_ref.id().to_string(), landed_commit);
        assert_eq!(result.final_commit_id.hex(), landed_commit);
        assert_eq!(project_repo.head_id().unwrap().to_string(), initial_head);
        assert_eq!(
            project_repo.head_name().unwrap().unwrap().to_string(),
            initial_head_name
        );
        let landed_object = project_repo.find_object(landed_ref.id()).unwrap();
        let landed = landed_object.try_into_commit().unwrap();
        let parents = landed
            .parent_ids()
            .map(|parent| parent.to_string())
            .collect::<Vec<_>>();
        assert_eq!(parents, [project_commit.clone()]);
        let mut final_files = Vec::new();
        worktree_files(&project_root, &project_root, &mut final_files);
        assert_eq!(final_files, initial_files);
        assert_eq!(fs::read(project_root.join(".git/index")).unwrap(), initial_index);
        assert_eq!(fs::read(project_root.join(".git/config")).unwrap(), initial_config);
        assert!(
            service
                .commit_back(&project_root, &[execution_id], Some("yach/review-f4"))
                .await
                .is_ok()
        );
        let mut occupied_project = gix::open(&project_root).unwrap();
        {
            let mut config = occupied_project.config_snapshot_mut();
            config.set_value(&Committer::NAME, "Fixture").unwrap();
            config
                .set_value(&Committer::EMAIL, "fixture@example.invalid")
                .unwrap();
            config.commit().unwrap();
        }
        let baseline = gix::ObjectId::from_hex(project_commit.as_bytes()).unwrap();
        occupied_project
            .reference(
                "refs/heads/yach/occupied",
                baseline,
                PreviousValue::MustNotExist,
                "fixture",
            )
            .unwrap();
        assert!(
            service
                .commit_back(&project_root, &[execution_id], Some("yach/occupied"))
                .await
                .is_err()
        );
        assert_eq!(
            gix::open(&project_root)
                .unwrap()
                .find_reference("refs/heads/yach/occupied")
                .unwrap()
                .id()
                .detach(),
            baseline
        );
        hook.landing(FlowAppLandingContext {
            execution: context.clone(),
            status: FlowExecutionStatus::Succeeded,
            correlations: Vec::new(),
        })
        .await
        .unwrap();
        let root = load_execution_root(temp.path(), execution_id)
            .await
            .unwrap();
        assert_eq!(root.commit_id, project_commit);
        hook.release_artifacts(context.clone()).await.unwrap();
        hook.release_artifacts(context).await.unwrap();
        assert!(!archive.exists());
        assert!(
            gix::open(&project_root)
                .unwrap()
                .find_commit(landed_ref.id().detach())
                .is_ok()
        );
        let database = open_local_db(temp.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let mut record_rows = connection
            .query("SELECT execution_id FROM job_records", ())
            .await
            .unwrap();
        assert!(record_rows.next().await.unwrap().is_none());
        let mut root_rows = connection
            .query("SELECT execution_id FROM workspace_roots", ())
            .await
            .unwrap();
        assert!(root_rows.next().await.unwrap().is_none());
        assert!(!record_file.exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn checkpoint_commits_symlink_and_skips_ignored_file() {
        let (temp, project_root, context, hook, _) = workspace_fixture().await;
        symlink("src/main.rs", context.execution_root.join("source-link")).unwrap();
        fs::write(context.execution_root.join("ignored.txt"), "must not land\n").unwrap();

        assert_eq!(
            hook.checkpoint(context.clone()).await.unwrap(),
            aves::flow::FlowAppCheckpoint::App
        );

        let database = open_local_db(temp.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let mut rows = connection
            .query(
                "SELECT commit_id FROM workspace_checkpoints WHERE execution_id = ?1",
                (context.execution_id.to_string(),),
            )
            .await
            .unwrap();
        let row = rows.next().await.unwrap().unwrap();
        let commit = row.get::<String>(0).unwrap();
        let repo = gix::open(&project_root).unwrap();
        let object_id = gix::ObjectId::from_hex(commit.as_bytes()).unwrap();
        let landed = repo.find_commit(object_id).unwrap();
        let tree = landed.tree().unwrap();
        assert!(tree.lookup_entry_by_path("source-link").unwrap().is_some());
        assert!(tree.lookup_entry_by_path("ignored.txt").unwrap().is_none());
    }

    #[tokio::test]
    async fn restore_brings_back_checkpoint_into_fresh_root() {
        let (_temp, _project_root, context, hook, _) = workspace_fixture().await;
        fs::write(context.execution_root.join("src/main.rs"), "checkpointed\n").unwrap();
        hook.checkpoint(context.clone()).await.unwrap();
        fs::remove_dir_all(&context.execution_root).unwrap();
        fs::create_dir_all(&context.execution_root).unwrap();

        hook.restore(context.clone()).await.unwrap();

        assert_eq!(
            fs::read(context.execution_root.join("src/main.rs")).unwrap(),
            b"checkpointed\n"
        );
        assert!(context.execution_root.join(".jj").is_dir());
    }

    #[tokio::test]
    async fn success_landing_records_last_checkpoint_without_extra_commit() {
        let (temp, project_root, context, hook, _) = workspace_fixture().await;
        fs::write(context.execution_root.join("src/main.rs"), "landed state\n").unwrap();
        hook.checkpoint(context.clone()).await.unwrap();
        let database = open_local_db(temp.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let mut rows = connection
            .query(
                "SELECT commit_id FROM workspace_checkpoints WHERE execution_id = ?1",
                (context.execution_id.to_string(),),
            )
            .await
            .unwrap();
        let checkpoint_id = rows
            .next()
            .await
            .unwrap()
            .unwrap()
            .get::<String>(0)
            .unwrap();

        hook.landing(FlowAppLandingContext {
            execution: context.clone(),
            status: FlowExecutionStatus::Succeeded,
            correlations: Vec::new(),
        })
        .await
        .unwrap();

        let archive = temp
            .path()
            .join("work")
            .join(context.execution_id.to_string());
        let landing = super::super::jj::load_landing(&archive.join("landing.json")).unwrap();
        assert_eq!(landing.commit_id.hex(), checkpoint_id);
        let record = fs::read_dir(temp.path().join("job_records"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let mut batches = ParquetRecordBatchReaderBuilder::try_new(fs::File::open(record).unwrap())
            .unwrap()
            .build()
            .unwrap();
        let batch = batches.next().unwrap().unwrap();
        let state = batch
            .column(batch.schema().index_of("work_state_id").unwrap())
            .as_any()
            .downcast_ref::<arrow::array::StringArray>()
            .unwrap();
        assert_eq!(state.value(0), checkpoint_id);
        assert!(
            gix::open(&project_root)
                .unwrap()
                .find_commit(gix::ObjectId::from_hex(checkpoint_id.as_bytes()).unwrap())
                .is_ok()
        );
    }

    #[tokio::test]
    async fn aborted_landing_tears_down_and_commit_back_rejects() {
        let (temp, project_root, context, hook, _) = workspace_fixture().await;
        fs::write(context.execution_root.join("src/main.rs"), "discard me\n").unwrap();

        hook.landing(FlowAppLandingContext {
            execution: context.clone(),
            status: FlowExecutionStatus::Aborted,
            correlations: Vec::new(),
        })
        .await
        .unwrap();

        assert!(!context.execution_root.join(".jj").exists());
        let archive = temp
            .path()
            .join("work")
            .join(context.execution_id.to_string());
        assert!(!archive.exists());
        let record = fs::read_dir(temp.path().join("job_records"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let mut batches = ParquetRecordBatchReaderBuilder::try_new(fs::File::open(record).unwrap())
            .unwrap()
            .build()
            .unwrap();
        let batch = batches.next().unwrap().unwrap();
        let text = |name: &str| {
            batch
                .column(batch.schema().index_of(name).unwrap())
                .as_any()
                .downcast_ref::<arrow::array::StringArray>()
                .unwrap()
        };
        assert_eq!(text("outcome").value(0), "Aborted");
        assert!(text("work_logical_id").is_null(0));
        assert!(text("work_state_id").is_null(0));
        assert!(text("work_physical_id").is_null(0));
        assert!(matches!(
            WorkspaceService::new(temp.path().to_path_buf(), settings())
                .commit_back(&project_root, &[context.execution_id], Some("yach/aborted"))
                .await,
            Err(WorkspaceError::CommitBackNoWork)
        ));
    }
}
