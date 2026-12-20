use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

use aves::flow::{FlowExecutionId, FlowId};
use aves::utils::database::connect_database;
use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use futures_util::io::Cursor;
use jj_lib::backend::{CommitId, CopyId, TreeValue};
use jj_lib::merged_tree_builder::MergedTreeBuilder;
use jj_lib::object_id::ObjectId as _;
use jj_lib::repo::Repo as _;
use jj_lib::repo_path::RepoPathBuf;
use jj_lib::settings::UserSettings;
use serde::{Deserialize, Serialize};
use tokio::runtime::Handle;
use turso::Connection;

use super::jj::load_workspace_for_landing;
use super::{LandingWork, RootAssemblyRecord, RootStore, WorkspaceError, WorkspaceIntent};
use crate::project::actor::Actor;
use crate::project::delegation::read_by_flow;
use crate::project::delegation::{self, DelegationPhase, DelegationPurpose};
use crate::project::messages::{CaptureDelegatedTaskInput, CaptureTaskInput, TaskCaptureAdmittedOutput};
use crate::project::types::{CaptureCompleter, ProjectError};
use crate::tasks::TaskId;
use crate::utils::database::open_local_db;
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};

const INSERT: &str = include_str!("queries/task_capture_insert.sql");
const LAST: &str = include_str!("queries/task_capture_last.sql");
const LIST: &str = include_str!("queries/task_capture_list.sql");
const CLOSE_GET: &str = include_str!("queries/task_capture_close_get.sql");
const CLOSE_SET: &str = include_str!("queries/task_capture_close_set.sql");
const STAGE_EXECUTION: &str = include_str!("queries/task_capture_stage_execution.sql");
const CAPTURE_VERSION: &str = "yach-task-capture-v1\n";

#[derive(Deserialize)]
pub(super) struct CaptureOrigin {
    pub(super) ticket_id: String,
    pub(super) stage_number: u32,
    pub(super) task_id: TaskId,
}

pub(super) fn decode_capture_description(description: &str) -> Option<CaptureOrigin> {
    serde_json::from_str(description.strip_prefix(CAPTURE_VERSION)?).ok()
}

impl Actor {
    /// Resolves and admits capture without reading the workspace or contacting a peer.
    pub(in crate::project) async fn admit_task_capture(&self, input: CaptureTaskInput) -> Result<(), ProjectError> {
        let db = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&db).await?;
        let mut rows = connection
            .query(
                STAGE_EXECUTION,
                (input.ticket_id.0.as_str(), i64::from(input.stage_number)),
            )
            .await?;
        let Some(row) = rows.next().await? else { return Ok(()) };
        let flow: Option<String> = row.get(0)?;
        let execution: Option<String> = row.get(1)?;
        let (Some(flow), Some(execution)) = (flow, execution) else {
            return Ok(());
        };
        let flow_id = FlowId(uuid::Uuid::parse_str(&flow).map_err(|_| ProjectError::TaskDataInvalid)?);
        let execution_id =
            FlowExecutionId(uuid::Uuid::parse_str(&execution).map_err(|_| ProjectError::TaskDataInvalid)?);
        drop(rows);
        if let Some(id) = read_by_flow(&self.config_dir, flow_id)
            .await
            .map_err(|error| ProjectError::DelegationJournal(Box::new(error)))?
        {
            return self.admit_delegated_capture(input, id, execution_id).await;
        }
        let Some(root) = RootStore::new(&self.config_dir)
            .load_execution(flow_id, execution_id)
            .await?
        else {
            return Ok(());
        };
        if root.managed_parent.is_none() {
            return Ok(());
        }
        let intent = WorkspaceIntent::load(&self.config_dir, flow_id)
            .await?
            .ok_or(WorkspaceError::IntentNotFound)?;
        let project_id = intent.project_id.ok_or(ProjectError::NotFound)?;
        let project = self
            .load_project(&project_id.0)
            .await?
            .ok_or(ProjectError::NotFound)?;
        if root.project_root != project.local_root()? {
            return Err(WorkspaceError::CommitBackProjectMismatch.into());
        }
        let identity = CaptureIdentity {
            ticket_id: input.ticket_id.0,
            stage_number: input.stage_number,
            task_id: input.task_id.0.to_string(),
            subject: input.subject,
            owners: input.owners,
            completer: input.completer,
        };
        self.landing
            .as_ref()
            .ok_or(WorkspaceError::LandingHandoffUnavailable)?
            .send(LandingWork::Capture(CaptureItem {
                flow_id,
                execution_id,
                paths: input.paths,
                identity,
            }))
            .map_err(|_| WorkspaceError::LandingHandoffUnavailable)?;
        Ok(())
    }

    /// Queue peer delivery without holding the actor or landing worker on network I/O.
    async fn admit_delegated_capture(
        &self,
        input: CaptureTaskInput,
        id: uuid::Uuid,
        execution_id: FlowExecutionId,
    ) -> Result<(), ProjectError> {
        let Some(peer) = self.delegation_peer.clone() else {
            return Ok(());
        };
        let record = delegation::read(&self.config_dir, id)
            .await
            .map_err(|error| ProjectError::DelegationJournal(Box::new(error)))?
            .ok_or(ProjectError::NotFound)?;
        if record.execution_id != Some(execution_id) || record.phase != DelegationPhase::Running {
            return Ok(());
        }
        let request = CaptureDelegatedTaskInput {
            controller: record.manifest.controller,
            delegation_id: id,
            execution_id,
            ticket_id: input.ticket_id,
            stage_number: input.stage_number,
            task_id: input.task_id,
            paths: input.paths,
            subject: input.subject,
            owners: input.owners,
            completer: input.completer,
        };
        let mut drivers = self
            .capture_drivers
            .lock()
            .map_err(|_| ProjectError::TaskDataInvalid)?;
        let sender = drivers.entry(execution_id).or_insert_with(|| {
            let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel::<CaptureDelegatedTaskInput>();
            let target = record.manifest.executor;
            let drivers = self.capture_drivers.clone();
            tokio::spawn(async move {
                while let Some(request) = receiver.recv().await {
                    let _: Result<TaskCaptureAdmittedOutput, _> = peer
                        .call(target.clone(), "captureDelegatedTask", request)
                        .await;
                    let Ok(mut drivers) = drivers.lock() else { break };
                    if receiver.is_empty() {
                        drivers.remove(&execution_id);
                        break;
                    }
                }
            });
            sender
        });
        let _ = sender.send(request);
        Ok(())
    }

    /// Validate the delegation and bind the executor's ordered capture work.
    pub(in crate::project) async fn admit_remote_capture(
        &self,
        input: CaptureDelegatedTaskInput,
    ) -> Result<(), ProjectError> {
        let record = delegation::read(&self.config_dir, input.delegation_id)
            .await
            .map_err(|error| ProjectError::DelegationJournal(Box::new(error)))?
            .ok_or(ProjectError::NotFound)?;
        let local = dispatch_read_machine_status(&self.context, ReadMachineStatusInput {})
            .await
            .map_err(|_| ProjectError::RemoteUnavailable)?
            .status
            .transport_identity;
        if record.manifest.controller != input.controller
            || record.manifest.executor != local
            || record.phase != DelegationPhase::Running
            || record.execution_id != Some(input.execution_id)
            || record.manifest.purpose != DelegationPurpose::Stage
        {
            return Err(ProjectError::PeerIdentityMismatch);
        }
        let flow_id = record.manifest.flow_id;
        let intent = WorkspaceIntent::load(&self.config_dir, flow_id)
            .await?
            .ok_or(WorkspaceError::IntentNotFound)?;
        if intent.controller.as_deref() != Some(input.controller.to_string().as_str())
            || !matches!(intent.source, super::WorkspaceIntentSource::TransferCommit { .. })
            || intent.project_id.as_ref().map(|id| id.0.as_str()) != Some(record.manifest.project_id.as_str())
            || !intent.owner.as_ref().is_some_and(|owner| {
                owner.kind == super::WorkspaceOwnerKind::TicketStage && owner.reference == flow_id.to_string()
            })
        {
            return Err(ProjectError::PeerIdentityMismatch);
        }
        RootStore::new(&self.config_dir)
            .load_execution(flow_id, input.execution_id)
            .await?
            .ok_or(WorkspaceError::RootRecordNotFound)?;
        let identity = CaptureIdentity {
            ticket_id: input.ticket_id.0,
            stage_number: input.stage_number,
            task_id: input.task_id.0.to_string(),
            subject: input.subject,
            owners: input.owners,
            completer: input.completer,
        };
        self.landing
            .as_ref()
            .ok_or(WorkspaceError::LandingHandoffUnavailable)?
            .send(LandingWork::Capture(CaptureItem {
                flow_id,
                execution_id: input.execution_id,
                paths: input.paths,
                identity,
            }))
            .map_err(|_| WorkspaceError::LandingHandoffUnavailable)?;
        Ok(())
    }
}

/// Internal task attribution, serialized into the capture commit description.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct CaptureIdentity {
    pub(crate) ticket_id: String,
    pub(crate) stage_number: u32,
    pub(crate) task_id: String,
    pub(crate) subject: String,
    pub(crate) owners: Vec<String>,
    pub(crate) completer: Option<CaptureCompleter>,
}

/// Capture request bound to the execution observed at admission.
pub(crate) struct CaptureItem {
    pub(crate) flow_id: FlowId,
    pub(crate) execution_id: FlowExecutionId,
    pub(crate) paths: Vec<PathBuf>,
    pub(crate) identity: CaptureIdentity,
}

/// Whether an ordered capture produced a new commit.
#[derive(Debug, Eq, PartialEq)]
pub(super) enum CaptureOutcome {
    NoCapture,
    Captured(String),
}

/// Processes one ordered work item, discarding it when the execution is closed.
pub(super) async fn process_capture(
    config_dir: &Path,
    settings: &UserSettings,
    item: CaptureItem,
) -> Result<CaptureOutcome, WorkspaceError> {
    let db = open_local_db(config_dir).await?;
    let connection = connect_database(&db).await?;
    let execution = item.execution_id.to_string();
    if read_close(&connection, &execution)
        .await
        .map_err(capture_error)?
        .is_some()
    {
        return Ok(CaptureOutcome::NoCapture);
    }
    let Some(root) = RootStore::new(config_dir)
        .load_execution(item.flow_id, item.execution_id)
        .await?
    else {
        return Ok(CaptureOutcome::NoCapture);
    };
    let previous = read_head(&connection, &execution)
        .await
        .map_err(capture_error)?;
    let settings = settings.clone();
    let identity = item.identity;
    let capture_identity = identity.clone();
    let paths = item.paths;
    let outcome = tokio::task::spawn_blocking(move || {
        capture_files(&settings, &root, previous.as_deref(), &paths, &capture_identity)
    })
    .await
    .map_err(WorkspaceError::JobRecordWorker)??;
    let CaptureOutcome::Captured(commit) = outcome else {
        return Ok(CaptureOutcome::NoCapture);
    };
    let now: i64 = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(capture_error)?
        .as_millis()
        .try_into()
        .map_err(capture_error)?;
    connection
        .execute(
            INSERT,
            (
                identity.task_id.as_str(),
                execution.as_str(),
                identity.ticket_id.as_str(),
                i64::from(identity.stage_number),
                commit.as_str(),
                now,
            ),
        )
        .await
        .map_err(capture_error)?;
    Ok(CaptureOutcome::Captured(commit))
}

/// Called on a blocking worker; never moves or snapshots the working copy.
pub(super) fn capture_files(
    settings: &UserSettings,
    root: &RootAssemblyRecord,
    previous: Option<&str>,
    paths: &[PathBuf],
    identity: &CaptureIdentity,
) -> Result<CaptureOutcome, WorkspaceError> {
    let runtime = Handle::try_current().map_err(capture_error)?;
    runtime.block_on(capture_files_async(settings, root, previous, paths, identity))
}

async fn capture_files_async(
    settings: &UserSettings,
    root: &RootAssemblyRecord,
    previous: Option<&str>,
    paths: &[PathBuf],
    identity: &CaptureIdentity,
) -> Result<CaptureOutcome, WorkspaceError> {
    let parent_id =
        CommitId::try_from_hex(previous.unwrap_or(&root.commit_id)).ok_or(WorkspaceError::RootGitCommitKeyInvalid)?;
    let (_workspace, repo) = load_workspace_for_landing(settings, &root.mount_point).await?;
    let parent = repo
        .store()
        .get_commit_async(&parent_id)
        .await
        .map_err(capture_error)?;
    let mut overlay = MergedTreeBuilder::new(parent.tree());
    let directory = Dir::open_ambient_dir(&root.mount_point, ambient_authority()).map_err(|source| {
        WorkspaceError::WorkspaceIo {
            path: root.mount_point.clone(),
            source,
        }
    })?;
    for path in paths {
        if !safe_capture_path(path) {
            return Err(WorkspaceError::ScopeEscapesProject { path: path.clone() });
        }
        if (!root.scope.is_empty() && !root.scope.iter().any(|scope| path.starts_with(scope)))
            || path.starts_with("workflow")
            || path.starts_with("artifacts")
        {
            continue;
        }
        let repo_path = RepoPathBuf::from_relative_path(path).map_err(capture_error)?;
        let value = match read_confined(&directory, path) {
            Ok((bytes, executable)) => {
                let id = repo
                    .store()
                    .write_file(&repo_path, &mut Cursor::new(bytes))
                    .await
                    .map_err(capture_error)?;
                Some(TreeValue::File {
                    id,
                    executable,
                    copy_id: CopyId::placeholder(),
                })
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(source) => {
                return Err(WorkspaceError::WorkspaceIo {
                    path: root.mount_point.join(path),
                    source,
                });
            }
        };
        overlay.set_or_remove(repo_path, value);
    }
    let tree = overlay.write_tree().await.map_err(capture_error)?;
    if root.phase_branch.is_some() && tree.tree_ids_and_labels() == parent.tree().tree_ids_and_labels() {
        return Ok(CaptureOutcome::NoCapture);
    }
    let description = capture_description(identity)?;
    let mut transaction = repo.start_transaction();
    let commit = transaction
        .repo_mut()
        .new_commit(vec![parent_id], tree)
        .set_description(description)
        .write()
        .await
        .map_err(capture_error)?;
    transaction
        .repo_mut()
        .rebase_descendants()
        .await
        .map_err(capture_error)?;
    transaction
        .commit("task capture")
        .await
        .map_err(capture_error)?;
    Ok(CaptureOutcome::Captured(commit.id().hex()))
}

fn capture_description(identity: &CaptureIdentity) -> Result<String, WorkspaceError> {
    let json = serde_json::to_string(identity).map_err(capture_error)?;
    Ok([CAPTURE_VERSION, &json].concat())
}

fn capture_error(error: impl std::error::Error + Send + Sync + 'static) -> WorkspaceError {
    WorkspaceError::Jj(Box::new(error))
}

fn safe_capture_path(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && path
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
        && path
            .to_str()
            .is_some_and(|value| !value.contains(['\\', ':']))
}

fn read_confined(root: &Dir, path: &Path) -> io::Result<(Vec<u8>, bool)> {
    let mut components = path.components().peekable();
    let mut dir = root.try_clone()?;
    while let Some(Component::Normal(name)) = components.next() {
        if components.peek().is_none() {
            let mut options = OpenOptions::new();
            options.read(true).follow(FollowSymlinks::No);
            let mut file = dir.open_with(name, &options)?;
            let metadata = file.metadata()?;
            if !metadata.is_file() {
                return Err(io::ErrorKind::InvalidData.into());
            }
            #[cfg(unix)]
            let executable = {
                use cap_std::fs::PermissionsExt;
                metadata.permissions().mode() & 0o111 != 0
            };
            #[cfg(not(unix))]
            let executable = false;
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes)?;
            return Ok((bytes, executable));
        }
        dir = dir.open_dir_nofollow(name)?;
    }
    Err(io::ErrorKind::InvalidInput.into())
}

/// One successfully persisted capture, in execution-local order.
#[derive(Debug, Eq, PartialEq)]
pub(in crate::project) struct CaptureRow {
    pub(in crate::project) task_id: String,
    pub(in crate::project) ticket_id: String,
    pub(in crate::project) stage_number: i64,
    pub(in crate::project) capture_index: i64,
    pub(in crate::project) commit_id: String,
    pub(in crate::project) created_at: i64,
}

/// The outer option distinguishes an open execution from a closed empty chain.
pub(in crate::project) async fn read_close(
    connection: &Connection,
    execution_id: &str,
) -> Result<Option<Option<String>>, turso::Error> {
    let mut rows = connection.query(CLOSE_GET, (execution_id,)).await?;
    rows.next().await?.map(|row| row.get(0)).transpose()
}

pub(in crate::project) async fn read_head(
    connection: &Connection,
    execution_id: &str,
) -> Result<Option<String>, turso::Error> {
    let mut rows = connection.query(LAST, (execution_id,)).await?;
    rows.next().await?.map(|row| row.get(0)).transpose()
}

pub(in crate::project) async fn read_chain(
    connection: &Connection,
    execution_id: &str,
) -> Result<Vec<CaptureRow>, turso::Error> {
    let mut rows = connection.query(LIST, (execution_id,)).await?;
    let mut captures = Vec::new();
    while let Some(row) = rows.next().await? {
        captures.push(CaptureRow {
            task_id: row.get(0)?,
            ticket_id: row.get(1)?,
            stage_number: row.get(2)?,
            capture_index: row.get(3)?,
            commit_id: row.get(4)?,
            created_at: row.get(5)?,
        });
    }
    Ok(captures)
}

/// Records the first close, including a close with no captured head.
pub(in crate::project) async fn write_close(
    connection: &Connection,
    execution_id: &str,
    head: Option<&str>,
    closed_at: i64,
) -> Result<(), turso::Error> {
    connection
        .execute(CLOSE_SET, (execution_id, head, closed_at))
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{CLOSE_GET, CLOSE_SET, INSERT, LAST, LIST, read_chain, read_close, read_head, write_close};
    use super::{CaptureIdentity, CaptureOutcome, capture_description, capture_files};
    use super::{CaptureItem, process_capture};
    use crate::project::workspace::LandingWork;
    use crate::project::workspace::RootStore;
    use crate::project::workspace::jj::takeoff;
    use crate::project::{CaptureCompleter, messages::CaptureDelegatedTaskInput};
    use crate::utils::{database::open_local_db, migrations::apply_all_migrations};
    use aves::flow::{FlowExecutionId, FlowId};
    use aves::utils::database::connect_database;
    use jj_lib::backend::CommitId;
    use jj_lib::config::{ConfigLayer, ConfigSource, StackedConfig};
    use jj_lib::settings::UserSettings;
    use std::{fs, path::PathBuf};
    use uuid::Uuid;

    fn fixture_settings() -> UserSettings {
        let mut user = ConfigLayer::empty(ConfigSource::User);
        user.set_value("user.name", "Fixture Author").unwrap();
        user.set_value("user.email", "fixture@example.invalid")
            .unwrap();
        let mut config = StackedConfig::with_defaults();
        config.add_layer(user);
        UserSettings::from_config_and_home_dir(config, None).unwrap()
    }

    fn fixture_identity(task: &str) -> CaptureIdentity {
        CaptureIdentity {
            ticket_id: "ticket".into(),
            stage_number: 1,
            task_id: task.into(),
            subject: "subject".into(),
            owners: vec!["owner".into()],
            completer: None,
        }
    }

    #[test]
    fn description_embeds_verified_completer_as_an_object() {
        let mut identity = fixture_identity("task");
        identity.completer = Some(CaptureCompleter {
            provider: "provider".into(),
            agent_name: "agent".into(),
            session_id: "session".into(),
        });
        let description = capture_description(&identity).unwrap();
        let json: serde_json::Value =
            serde_json::from_str(description.strip_prefix("yach-task-capture-v1\n").unwrap()).unwrap();
        assert_eq!(
            json["completer"],
            serde_json::json!({"provider": "provider", "agent_name": "agent", "session_id": "session"})
        );
        identity.completer = None;
        let description = capture_description(&identity).unwrap();
        let json: serde_json::Value =
            serde_json::from_str(description.strip_prefix("yach-task-capture-v1\n").unwrap()).unwrap();
        assert!(json["completer"].is_null());
    }

    #[test]
    fn delegated_capture_rejects_malformed_completer() {
        let error = serde_json::from_str::<CaptureDelegatedTaskInput>(r#"{"completer":"not an object"}"#).unwrap_err();
        assert!(error.to_string().contains("CaptureCompleter"));
    }

    #[tokio::test]
    async fn queued_capture_after_empty_close_is_discarded() {
        let directory = tempfile::tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let database = open_local_db(directory.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let execution_id = FlowExecutionId(Uuid::new_v4());
        write_close(&connection, &execution_id.to_string(), None, 1)
            .await
            .unwrap();
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        assert!(
            sender
                .send(LandingWork::Capture(CaptureItem {
                    flow_id: FlowId(Uuid::new_v4()),
                    execution_id,
                    paths: vec![PathBuf::from("missing")],
                    identity: fixture_identity("late"),
                }))
                .is_ok()
        );
        let Some(LandingWork::Capture(item)) = receiver.recv().await else {
            panic!("capture not queued")
        };
        process_capture(directory.path(), &fixture_settings(), item)
            .await
            .unwrap();
        assert!(
            read_chain(&connection, &execution_id.to_string())
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            read_close(&connection, &execution_id.to_string())
                .await
                .unwrap(),
            Some(None)
        );
    }

    #[tokio::test]
    async fn captures_chain_named_files_without_unrelated_changes_and_record_deletion() {
        use gix::object::tree::EntryKind;
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project");
        let execution = temp.path().join("execution");
        fs::create_dir_all(&project).unwrap();
        fs::create_dir_all(&execution).unwrap();
        let git = gix::init(&project).unwrap();
        let blob = git.write_blob(b"base").unwrap().detach();
        let outside = git.write_blob(b"outside base").unwrap().detach();
        let mut tree = git
            .edit_tree(gix::ObjectId::empty_tree(git.object_hash()))
            .unwrap();
        tree.upsert("src/file", EntryKind::Blob, blob).unwrap();
        tree.upsert("outside", EntryKind::Blob, outside).unwrap();
        let tree_id = tree.write().unwrap().detach();
        let signature = gix::actor::SignatureRef {
            name: "Fixture".into(),
            email: "fixture@example.invalid".into(),
            time: "1700000000 +0000",
        };
        let base = git
            .commit_as(
                signature,
                signature,
                "HEAD",
                "base",
                tree_id,
                std::iter::empty::<gix::ObjectId>(),
            )
            .unwrap()
            .detach()
            .to_string();
        let flow = FlowId(Uuid::new_v4());
        let execution_id = FlowExecutionId(Uuid::new_v4());
        let root = RootStore::record(
            flow,
            execution_id,
            &project,
            &execution,
            Some(&[PathBuf::from("src")]),
            base.clone(),
            false,
        )
        .unwrap();
        let setup_root = root.clone();
        let parent = CommitId::try_from_hex(&base).unwrap();
        tokio::task::spawn_blocking(move || {
            takeoff(
                &fixture_settings(),
                &setup_root.project_root,
                &setup_root.mount_point,
                parent,
                &setup_root.scope,
            )
        })
        .await
        .unwrap()
        .unwrap();
        fs::write(execution.join("src/file"), b"first").unwrap();
        fs::write(execution.join("unwanted"), b"unwanted").unwrap();
        fs::write(execution.join("outside"), b"changed outside").unwrap();
        let first_root = root.clone();
        let CaptureOutcome::Captured(first) = tokio::task::spawn_blocking(move || {
            capture_files(
                &fixture_settings(),
                &first_root,
                None,
                &[PathBuf::from("src/file"), PathBuf::from("outside")],
                &fixture_identity("one"),
            )
        })
        .await
        .unwrap()
        .unwrap() else {
            panic!("expected first capture")
        };
        fs::write(execution.join("src/file"), b"second").unwrap();
        let second_root = root.clone();
        let parent_first = first.clone();
        let CaptureOutcome::Captured(second) = tokio::task::spawn_blocking(move || {
            capture_files(
                &fixture_settings(),
                &second_root,
                Some(&parent_first),
                &[PathBuf::from("src/file")],
                &fixture_identity("two"),
            )
        })
        .await
        .unwrap()
        .unwrap() else {
            panic!("expected second capture")
        };
        fs::remove_file(execution.join("src/file")).unwrap();
        let deleted_root = root.clone();
        let parent_second = second.clone();
        let CaptureOutcome::Captured(deleted) = tokio::task::spawn_blocking(move || {
            capture_files(
                &fixture_settings(),
                &deleted_root,
                Some(&parent_second),
                &[PathBuf::from("src/file")],
                &fixture_identity("three"),
            )
        })
        .await
        .unwrap()
        .unwrap() else {
            panic!("expected deletion capture")
        };
        let git = gix::open(&project).unwrap();
        let commit = |hex: &str| {
            git.find_commit(gix::ObjectId::from_hex(hex.as_bytes()).unwrap())
                .unwrap()
        };
        assert_eq!(commit(&first).parent_ids().next().unwrap().to_string(), base);
        assert_eq!(commit(&second).parent_ids().next().unwrap().to_string(), first);
        assert_eq!(commit(&deleted).parent_ids().next().unwrap().to_string(), second);
        for (id, expected) in [(&first, b"first".as_slice()), (&second, b"second".as_slice())] {
            let tree = commit(id).tree().unwrap();
            assert_eq!(
                tree.lookup_entry_by_path("src/file")
                    .unwrap()
                    .unwrap()
                    .object()
                    .unwrap()
                    .data,
                expected
            );
            assert!(tree.lookup_entry_by_path("unwanted").unwrap().is_none());
            assert_eq!(
                tree.lookup_entry_by_path("outside")
                    .unwrap()
                    .unwrap()
                    .object()
                    .unwrap()
                    .data,
                b"outside base"
            );
        }
        assert!(
            commit(&deleted)
                .tree()
                .unwrap()
                .lookup_entry_by_path("src/file")
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn eligible_unchanged_capture_preserves_chain_and_legacy_still_captures() {
        use gix::object::tree::EntryKind;
        let temp = tempfile::tempdir().unwrap();
        apply_all_migrations(temp.path()).await.unwrap();
        let project = temp.path().join("project");
        let execution = temp.path().join("execution");
        fs::create_dir_all(&project).unwrap();
        fs::create_dir_all(&execution).unwrap();
        let git = gix::init(&project).unwrap();
        let blob = git.write_blob(b"base").unwrap().detach();
        let mut tree = git
            .edit_tree(gix::ObjectId::empty_tree(git.object_hash()))
            .unwrap();
        tree.upsert("file", EntryKind::Blob, blob).unwrap();
        let tree_id = tree.write().unwrap().detach();
        let signature = gix::actor::SignatureRef {
            name: "Fixture".into(),
            email: "fixture@example.invalid".into(),
            time: "1700000000 +0000",
        };
        let base = git
            .commit_as(
                signature,
                signature,
                "HEAD",
                "base",
                tree_id,
                std::iter::empty::<gix::ObjectId>(),
            )
            .unwrap()
            .detach()
            .to_string();
        let flow = FlowId(Uuid::new_v4());
        let execution_id = FlowExecutionId(Uuid::new_v4());
        let mut root = RootStore::record(flow, execution_id, &project, &execution, None, base.clone(), false).unwrap();
        let setup = root.clone();
        tokio::task::spawn_blocking(move || {
            takeoff(
                &fixture_settings(),
                &setup.project_root,
                &setup.mount_point,
                CommitId::try_from_hex(&setup.commit_id).unwrap(),
                &setup.scope,
            )
        })
        .await
        .unwrap()
        .unwrap();
        let store = RootStore::new(temp.path());
        root.phase_branch = Some("yach/ticket/1".into());
        store.save(&root).await.unwrap();
        let item = |task: &str, path: &str| CaptureItem {
            flow_id: flow,
            execution_id,
            paths: vec![PathBuf::from(path)],
            identity: fixture_identity(task),
        };
        let db = open_local_db(temp.path()).await.unwrap();
        let connection = connect_database(&db).await.unwrap();
        assert_eq!(
            process_capture(temp.path(), &fixture_settings(), item("unchanged", "file"))
                .await
                .unwrap(),
            CaptureOutcome::NoCapture
        );
        assert!(
            read_chain(&connection, &execution_id.to_string())
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            read_head(&connection, &execution_id.to_string())
                .await
                .unwrap(),
            None
        );
        fs::write(execution.join("added"), b"added").unwrap();
        let CaptureOutcome::Captured(first) = process_capture(temp.path(), &fixture_settings(), item("added", "added"))
            .await
            .unwrap()
        else {
            panic!("expected addition")
        };
        assert_eq!(
            process_capture(temp.path(), &fixture_settings(), item("unchanged-again", "added"))
                .await
                .unwrap(),
            CaptureOutcome::NoCapture
        );
        assert_eq!(
            read_head(&connection, &execution_id.to_string())
                .await
                .unwrap()
                .as_deref(),
            Some(first.as_str())
        );
        fs::write(execution.join("added"), b"changed").unwrap();
        let CaptureOutcome::Captured(second) =
            process_capture(temp.path(), &fixture_settings(), item("changed", "added"))
                .await
                .unwrap()
        else {
            panic!("expected change")
        };
        let commit = git
            .find_commit(gix::ObjectId::from_hex(second.as_bytes()).unwrap())
            .unwrap();
        assert_eq!(commit.parent_ids().next().unwrap().to_string(), first);
        assert_eq!(
            read_chain(&connection, &execution_id.to_string())
                .await
                .unwrap()
                .len(),
            2
        );
        fs::remove_file(execution.join("added")).unwrap();
        let CaptureOutcome::Captured(deleted) =
            process_capture(temp.path(), &fixture_settings(), item("deleted", "added"))
                .await
                .unwrap()
        else {
            panic!("expected deletion")
        };
        let commit = git
            .find_commit(gix::ObjectId::from_hex(deleted.as_bytes()).unwrap())
            .unwrap();
        assert_eq!(commit.parent_ids().next().unwrap().to_string(), second);
        root.phase_branch = None;
        store.save(&root).await.unwrap();
        assert!(matches!(
            process_capture(temp.path(), &fixture_settings(), item("legacy", "added"))
                .await
                .unwrap(),
            CaptureOutcome::Captured(_)
        ));
        assert_eq!(
            read_chain(&connection, &execution_id.to_string())
                .await
                .unwrap()
                .len(),
            4
        );
    }

    #[tokio::test]
    async fn captures_are_ordered_and_a_closed_execution_rejects_later_writes() {
        let directory = tempfile::tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let database = open_local_db(directory.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        assert_eq!(
            connection
                .execute(INSERT, ("task-a", "run", "ticket", 1_i64, "first", 1_i64))
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            connection
                .execute(INSERT, ("task-b", "run", "ticket", 1_i64, "second", 2_i64))
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            connection
                .execute(INSERT, ("task-a", "run", "ticket", 1_i64, "duplicate", 3_i64))
                .await
                .unwrap(),
            0
        );
        let mut rows = connection.query(LIST, ("run",)).await.unwrap();
        let first = rows.next().await.unwrap().unwrap();
        assert_eq!(first.get::<String>(0).unwrap(), "task-a");
        assert_eq!(first.get::<i64>(3).unwrap(), 0);
        let second = rows.next().await.unwrap().unwrap();
        assert_eq!(second.get::<String>(0).unwrap(), "task-b");
        assert_eq!(second.get::<i64>(3).unwrap(), 1);
        assert!(rows.next().await.unwrap().is_none());
        drop(rows);
        let mut rows = connection.query(LAST, ("run",)).await.unwrap();
        assert_eq!(
            rows.next()
                .await
                .unwrap()
                .unwrap()
                .get::<String>(0)
                .unwrap(),
            "second"
        );
        drop(rows);
        assert_eq!(
            connection
                .execute(CLOSE_SET, ("run", Some("second"), 4_i64))
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            connection
                .execute(CLOSE_SET, ("run", Some("other"), 5_i64))
                .await
                .unwrap(),
            0
        );
        assert_eq!(
            connection
                .execute(INSERT, ("task-c", "run", "ticket", 1_i64, "third", 6_i64))
                .await
                .unwrap(),
            0
        );
        let mut rows = connection.query(CLOSE_GET, ("run",)).await.unwrap();
        assert_eq!(
            rows.next()
                .await
                .unwrap()
                .unwrap()
                .get::<Option<String>>(0)
                .unwrap()
                .as_deref(),
            Some("second")
        );
    }

    #[tokio::test]
    async fn empty_close_is_distinct_from_an_open_execution() {
        let directory = tempfile::tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let database = open_local_db(directory.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let mut rows = connection.query(CLOSE_GET, ("run",)).await.unwrap();
        assert!(rows.next().await.unwrap().is_none());
        drop(rows);
        connection
            .execute(CLOSE_SET, ("run", None::<String>, 1_i64))
            .await
            .unwrap();
        let mut rows = connection.query(CLOSE_GET, ("run",)).await.unwrap();
        assert_eq!(
            rows.next()
                .await
                .unwrap()
                .unwrap()
                .get::<Option<String>>(0)
                .unwrap(),
            None
        );
        drop(rows);
        assert_eq!(
            connection
                .execute(INSERT, ("task", "run", "ticket", 1_i64, "commit", 2_i64))
                .await
                .unwrap(),
            0
        );
    }

    #[tokio::test]
    async fn helpers_preserve_order_and_first_close_across_connections() {
        let directory = tempfile::tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let database = open_local_db(directory.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        assert_eq!(read_close(&connection, "run").await.unwrap(), None);
        connection
            .execute(INSERT, ("one", "run", "ticket", 2_i64, "abc", 1_i64))
            .await
            .unwrap();
        connection
            .execute(INSERT, ("two", "run", "ticket", 2_i64, "def", 2_i64))
            .await
            .unwrap();
        assert_eq!(read_head(&connection, "run").await.unwrap().as_deref(), Some("def"));
        let chain = read_chain(&connection, "run").await.unwrap();
        assert_eq!(
            chain
                .iter()
                .map(|row| row.task_id.as_str())
                .collect::<Vec<_>>(),
            ["one", "two"]
        );
        write_close(&connection, "run", Some("def"), 3)
            .await
            .unwrap();
        drop(connection);
        let reopened = connect_database(&database).await.unwrap();
        write_close(&reopened, "run", None, 4).await.unwrap();
        assert_eq!(read_close(&reopened, "run").await.unwrap(), Some(Some("def".into())));
    }
}
