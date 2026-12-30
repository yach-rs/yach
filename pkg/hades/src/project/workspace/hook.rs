use std::collections::HashMap;
use std::error::Error as StdError;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use aves::bus::BusRpcContext;
use aves::coordination::{CoordinationExecutionId, CoordinationFlowId, MachineId};
use aves::flow::{
    FlowAppCheckpointContext, FlowAppCheckpointFuture, FlowAppCheckpointResult, FlowAppHookContext, FlowAppHookError,
    FlowAppHookFuture, FlowAppLandingContext, FlowAppRestoreContext, FlowAppRestoreFuture, FlowAppTakeoffContext,
    FlowAppTakeoffFuture, FlowAppTakeoffResult, FlowAppWorkspaceHook, FlowDefinition, FlowError, FlowExecutionId,
    FlowId, FlowRegistrationError, FlowWorkspaceFuture, GraphNode,
};
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use aves::runtime::ServiceReader;
use aves::utils::database::connect_database;
use cap_fs_ext::DirExt;
use cap_std::{ambient_authority, fs::Dir};
use gix::ObjectId as GitObjectId;
use jj_lib::backend::{ChangeId, CommitId};
use jj_lib::object_id::ObjectId as _;
use jj_lib::settings::UserSettings;
use notify::{Config, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher as _};
use tokio::runtime::Handle;
use tokio::sync::{Mutex, Notify, mpsc};

use super::git_link::{
    create_phase_ref, initialize_worktree_index, register_branch_worktree, register_worktree, remove_worktree,
    restore_phase_ref, verify_phase_worktree, worktree_is_registered,
};
use super::hook_release::remove_execution_root;
use super::jj::{JjLanding, load_workspace_for_landing, sparse_keep_paths, takeoff_from_source};
use super::landing_worker::LandingWork;
use super::record::ExecutionEffectKind;
use super::setup::{SetupHook, run_setup};
use super::{
    JobRecordStore, LOAD_CHECKPOINT_SQL, LOAD_EXECUTION_ROOT_SQL, RootAssemblyRecord, RootStore, SAVE_CHECKPOINT_SQL,
    WorkspaceError, WorkspaceIntent, WorkspaceIntentSource, WorkspaceSource, checkpoint_jj, takeoff_jj,
};
use crate::coordination::{ExecutionCreated, SignableMachineRecord, YachCoordinationSudoService};
use crate::enclave::EnclaveManagementService;
use crate::labels::project as labels;
use crate::project::{GET_PROJECT_SQL, ProjectBroadcast};
use crate::ticket::{CaptureLandingInput, ReadWorkbookMessageInput, TicketSudoService};
use crate::utils::database::open_local_db;

const TASK_PLACEMENT_SQL: &str = include_str!("queries/routine_placement_by_flow.sql");
const TICKET_FOR_EXECUTION_SQL: &str = include_str!("queries/ticket_for_execution.sql");
const WATCH_STAGE_TICKET: &str = include_str!("queries/watch_stage_ticket.sql");

/// Returns the canonical content URI carried by an execution landing record.
pub(crate) fn canonical_execution_blob_uri(hash: &[u8; 32]) -> String {
    let hex = blake3::Hash::from_bytes(*hash).to_hex().to_string();
    ["iroh-blob://", hex.as_str()].concat()
}

pub(crate) struct YachWorkspaceHook {
    pub(super) release_lock: Mutex<()>,
    pub(super) cleanup_ready: Notify,
    config_dir: PathBuf,
    managed_execution_parent: OnceLock<PathBuf>,
    settings: UserSettings,
    tickets: OnceLock<ServiceReader<dyn TicketSudoService>>,
    project_broadcasts: OnceLock<mpsc::Sender<ProjectBroadcast>>,
    evidence_watches: Mutex<HashMap<FlowExecutionId, RecommendedWatcher>>,
    landing_handoff: OnceLock<mpsc::UnboundedSender<LandingWork>>,
    task_fence: OnceLock<(BusRpcContext, mpsc::Sender<(FlowId, String)>)>,
    execution_chain: OnceLock<(BusRpcContext, Option<ServiceReader<dyn YachCoordinationSudoService>>)>,
    certificate_anchor: OnceLock<ServiceReader<dyn EnclaveManagementService>>,
}

impl YachWorkspaceHook {
    /// Sets the boot-selected managed parent once before the runtime starts.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub(crate) fn set_managed_execution_parent(&self, parent: PathBuf) -> Result<(), WorkspaceError> {
        self.managed_execution_parent
            .set(parent)
            .map_err(|_| WorkspaceError::JobRecordPathInvalid)
    }

    fn boot_parent_path(&self) -> Result<PathBuf, WorkspaceError> {
        if let Some(parent) = self.managed_execution_parent.get() {
            return Ok(parent.clone());
        }
        let data = std::fs::canonicalize(&self.config_dir).map_err(|source| WorkspaceError::WorkspaceIo {
            path: self.config_dir.clone(),
            source,
        })?;
        Ok(data.join("flows/executions"))
    }

    /// Resolves the boot parent, creating the default through no-follow directory handles.
    pub(in crate::project) fn managed_parent(&self) -> Result<PathBuf, WorkspaceError> {
        if let Some(parent) = self.managed_execution_parent.get() {
            return Ok(parent.clone());
        }
        let base = Dir::open_ambient_dir(&self.config_dir, ambient_authority()).map_err(|source| {
            WorkspaceError::WorkspaceIo {
                path: self.config_dir.clone(),
                source,
            }
        })?;
        confined_dir(&base, Path::new("flows/executions")).map_err(|source| WorkspaceError::WorkspaceIo {
            path: self.config_dir.join("flows/executions"),
            source,
        })?;
        std::fs::canonicalize(self.config_dir.join("flows/executions")).map_err(|source| WorkspaceError::WorkspaceIo {
            path: self.config_dir.join("flows/executions"),
            source,
        })
    }

    /// Authorizes exactly one UUID child of a canonical parent, optionally creating it.
    pub(in crate::project) fn managed_root(
        parent: &Path,
        execution_id: FlowExecutionId,
        path: &Path,
        project: Option<&Path>,
        create: bool,
    ) -> Result<PathBuf, WorkspaceError> {
        let canonical_parent = std::fs::canonicalize(parent).map_err(|source| WorkspaceError::WorkspaceIo {
            path: parent.to_path_buf(),
            source,
        })?;
        let expected = canonical_parent.join(execution_id.to_string());
        if canonical_parent != parent
            || path != expected
            || project.is_some_and(|root| expected.starts_with(root) || root.starts_with(&expected))
        {
            return Err(WorkspaceError::JobRecordPathInvalid);
        }
        let dir = Dir::open_ambient_dir(parent, ambient_authority()).map_err(|source| WorkspaceError::WorkspaceIo {
            path: parent.to_path_buf(),
            source,
        })?;
        let name = execution_id.to_string();
        if create {
            match dir.create_dir(&name) {
                Ok(()) => {}
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(source) => return Err(WorkspaceError::WorkspaceIo { path: expected, source }),
            }
        }
        match dir.open_dir_nofollow(&name) {
            Ok(_) => {
                let canonical = std::fs::canonicalize(&expected).map_err(|source| WorkspaceError::WorkspaceIo {
                    path: expected.clone(),
                    source,
                })?;
                if canonical != expected {
                    return Err(WorkspaceError::JobRecordPathInvalid);
                }
            }
            Err(error) if !create && error.kind() == ErrorKind::NotFound => {}
            Err(source) => return Err(WorkspaceError::WorkspaceIo { path: expected, source }),
        }
        Ok(expected)
    }

    async fn effective_parent(
        &self,
        context: &FlowAppHookContext,
        destructive: bool,
    ) -> Result<PathBuf, WorkspaceError> {
        if let Some(record) = RootStore::new(&self.config_dir)
            .load_execution(context.flow_id, context.execution_id)
            .await?
        {
            if let Some(parent) = record.managed_parent {
                return Ok(parent);
            }
            if destructive {
                return Err(WorkspaceError::JobRecordPathInvalid);
            }
        }
        self.managed_parent()
    }
    pub(super) fn config_dir(&self) -> &PathBuf {
        &self.config_dir
    }

    pub(super) fn settings(&self) -> &UserSettings {
        &self.settings
    }

    pub(super) fn tickets(&self) -> Option<&ServiceReader<dyn TicketSudoService>> {
        self.tickets.get()
    }

    pub(super) fn project_broadcasts(&self) -> Option<&mpsc::Sender<ProjectBroadcast>> {
        self.project_broadcasts.get()
    }

    pub(super) async fn notify_ticket_evidence(&self, ticket_id: &str) {
        if let Some(broadcasts) = self.project_broadcasts() {
            let _ = broadcasts
                .send(ProjectBroadcast::TicketEvidenceChanged {
                    ticket_id: ticket_id.to_owned(),
                })
                .await;
        }
    }

    /// Keep file events off the workspace lifecycle path and coalesce bursts into one ticket invalidation.
    async fn watch_evidence(&self, root: &RootAssemblyRecord) {
        let Some(sender) = self.project_broadcasts().cloned() else {
            return;
        };
        let Some(parent) = root.managed_parent.as_deref() else {
            return;
        };
        let Ok(path) = Self::managed_root(
            parent,
            root.execution_id,
            &root.mount_point,
            Some(&root.project_root),
            false,
        ) else {
            return;
        };
        let ticket = async {
            let db = open_local_db(&self.config_dir).await.ok()?;
            let connection = connect_database(&db).await.ok()?;
            let mut rows = connection
                .query(
                    WATCH_STAGE_TICKET,
                    (root.flow_id.to_string(), root.execution_id.to_string()),
                )
                .await
                .ok()?;
            rows.next().await.ok()??.get::<String>(0).ok()
        }
        .await;
        let Some(ticket_id) = ticket else { return };
        let (changed, mut events) = mpsc::channel(1);
        let worker = tokio::task::spawn_blocking(move || {
            let directory = path.clone();
            let mut watcher = RecommendedWatcher::new(
                move |event: notify::Result<Event>| {
                    if event.is_ok_and(|event| {
                        !matches!(event.kind, EventKind::Access(_))
                            && event.paths.iter().any(|path| {
                                path.strip_prefix(&directory).is_ok_and(|relative| {
                                    ![".git", ".jj", "workflow", "artifacts", ".tmp/build"]
                                        .iter()
                                        .any(|prefix| relative.starts_with(prefix))
                                })
                            })
                    }) {
                        let _ = changed.try_send(());
                    }
                },
                Config::default().with_follow_symlinks(false),
            )?;
            watcher.watch(&path, RecursiveMode::Recursive)?;
            Ok::<_, notify::Error>(watcher)
        })
        .await;
        let Ok(Ok(watcher)) = worker else {
            tracing::warn!(%ticket_id, "Failed to watch execution files");
            return;
        };
        self.evidence_watches
            .lock()
            .await
            .insert(root.execution_id, watcher);
        tokio::spawn(async move {
            while events.recv().await.is_some() {
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                let _ = events.try_recv();
                if sender
                    .send(ProjectBroadcast::TicketEvidenceChanged {
                        ticket_id: ticket_id.clone(),
                    })
                    .await
                    .is_err()
                {
                    break;
                }
            }
        });
    }

    pub(super) fn landing_handoff(&self) -> Option<&mpsc::UnboundedSender<LandingWork>> {
        self.landing_handoff.get()
    }

    pub(super) fn task_fence(&self) -> Option<&(BusRpcContext, mpsc::Sender<(FlowId, String)>)> {
        self.task_fence.get()
    }

    pub(super) fn execution_chain(
        &self,
    ) -> &OnceLock<(BusRpcContext, Option<ServiceReader<dyn YachCoordinationSudoService>>)> {
        &self.execution_chain
    }

    pub(super) fn certificate_anchor(&self) -> &OnceLock<ServiceReader<dyn EnclaveManagementService>> {
        &self.certificate_anchor
    }

    async fn select_execution_root(&self, context: &FlowAppHookContext) -> Result<PathBuf, WorkspaceError> {
        let Some(intent) = WorkspaceIntent::load(&self.config_dir, context.flow_id).await? else {
            return Ok(context.execution_root.clone());
        };
        if intent.is_gate_review() {
            return self.review_root(&intent).await;
        }
        if let Some(folder) = intent.user_folder() {
            return Ok(folder);
        }
        if let Some(root) = RootStore::new(&self.config_dir)
            .load_execution(context.flow_id, context.execution_id)
            .await?
        {
            return Ok(root.mount_point);
        }
        Ok(self
            .boot_parent_path()?
            .join(context.execution_id.to_string()))
    }

    async fn prepare_execution_directory(&self, context: &FlowAppHookContext) -> Result<(), WorkspaceError> {
        let parent = self.effective_parent(context, false).await?;
        let expected = parent.join(context.execution_id.to_string());
        if context.execution_root != expected {
            return Err(WorkspaceError::JobRecordPathInvalid);
        }
        Self::managed_root(&parent, context.execution_id, &expected, None, true)?;
        Ok(())
    }

    /// Only clear a destination that contains work or has a Git registration.
    async fn prepare_fresh_takeoff(
        &self,
        context: &FlowAppHookContext,
        project_root: &Path,
        source_root: &Path,
    ) -> Result<(), WorkspaceError> {
        let root = context.execution_root.clone();
        let source = source_root.to_path_buf();
        let registered = tokio::task::spawn_blocking(move || worktree_is_registered(&source, &root))
            .await
            .map_err(WorkspaceError::JobRecordWorker)??;
        let mut entries = tokio::fs::read_dir(&context.execution_root)
            .await
            .map_err(|source| WorkspaceError::WorkspaceIo {
                path: context.execution_root.clone(),
                source,
            })?;
        let nonempty = entries
            .next_entry()
            .await
            .map_err(|source| WorkspaceError::WorkspaceIo {
                path: context.execution_root.clone(),
                source,
            })?
            .is_some();
        if registered || nonempty {
            return self
                .clear_incomplete_takeoff(context, project_root, source_root)
                .await;
        }
        let destination = tokio::fs::canonicalize(&context.execution_root)
            .await
            .map_err(|source| WorkspaceError::WorkspaceIo {
                path: context.execution_root.clone(),
                source,
            })?;
        if destination.starts_with(project_root) || project_root.starts_with(&destination) {
            return Err(WorkspaceError::JobRecordPathInvalid);
        }
        Ok(())
    }

    /// Clears an incomplete takeoff only within the canonical execution directory.
    async fn clear_incomplete_takeoff(
        &self,
        context: &FlowAppHookContext,
        project_root: &Path,
        source_root: &Path,
    ) -> Result<(), WorkspaceError> {
        let destination = self.confined_takeoff_root(context, project_root).await?;
        let source = source_root.to_path_buf();
        let root = destination.clone();
        tokio::task::spawn_blocking(move || remove_worktree(&source, &root))
            .await
            .map_err(WorkspaceError::JobRecordWorker)??;
        remove_execution_root(&destination).await?;
        self.prepare_execution_directory(context).await
    }

    /// Verify the execution path before removing a failed workspace.
    async fn confined_takeoff_root(
        &self,
        context: &FlowAppHookContext,
        project_root: &Path,
    ) -> Result<PathBuf, WorkspaceError> {
        let parent = self.effective_parent(context, true).await?;
        Self::managed_root(
            &parent,
            context.execution_id,
            &context.execution_root,
            Some(project_root),
            false,
        )
    }

    /// Undoes a failed fresh takeoff: the worktree registration and directory, the root record, and the phase ref.
    async fn rollback_takeoff(
        &self,
        context: &FlowAppHookContext,
        record: &RootAssemblyRecord,
        source_root: &Path,
        created_ref: Option<(String, Option<GitObjectId>)>,
    ) {
        let workspace = async {
            let destination = self
                .confined_takeoff_root(context, &record.project_root)
                .await?;
            let (source, root) = (source_root.to_path_buf(), destination.clone());
            let deregistered = tokio::task::spawn_blocking(move || remove_worktree(&source, &root))
                .await
                .map_err(WorkspaceError::JobRecordWorker)
                .and_then(|result| result);
            deregistered.and(remove_execution_root(&destination).await)
        }
        .await;
        let released = RootStore::new(&self.config_dir)
            .release_execution(context.execution_id)
            .await;
        let restored = match created_ref {
            Some((branch, previous)) => {
                let (source, parent, settings) = (
                    source_root.to_path_buf(),
                    record.commit_id.clone(),
                    self.settings.clone(),
                );
                tokio::task::spawn_blocking(move || restore_phase_ref(&source, &branch, &parent, previous, &settings))
                    .await
                    .map_err(WorkspaceError::JobRecordWorker)
                    .and_then(|result| result)
            }
            None => Ok(()),
        };
        for error in [workspace, released, restored]
            .into_iter()
            .filter_map(Result::err)
        {
            tracing::warn!(execution_id = %context.execution_id, %error, "Failed to roll back takeoff");
        }
    }

    pub(crate) fn new(config_dir: PathBuf, settings: UserSettings) -> Self {
        Self {
            release_lock: Default::default(),
            cleanup_ready: Default::default(),
            config_dir,
            managed_execution_parent: OnceLock::new(),
            settings,
            tickets: OnceLock::new(),
            project_broadcasts: OnceLock::new(),
            evidence_watches: Mutex::default(),
            landing_handoff: OnceLock::new(),
            task_fence: OnceLock::new(),
            execution_chain: OnceLock::new(),
            certificate_anchor: OnceLock::new(),
        }
    }

    /// Resolves a landing override, Git-first workbook message, or mechanical ticket-phase message.
    pub(super) async fn commit_message(
        &self,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
        override_message: Option<String>,
        git_first: bool,
    ) -> Option<String> {
        if override_message.is_some() {
            return override_message;
        }
        let service = self.tickets()?.get()?;
        if git_first
            && let Ok(output) = service
                .read_workbook_message(ReadWorkbookMessageInput { flow_id, execution_id })
                .await
            && let Some(message) = output.message.filter(|message| !message.trim().is_empty())
        {
            return Some(message);
        }
        let capture = service
            .capture_landing(CaptureLandingInput { flow_id, execution_id })
            .await
            .ok()?
            .capture?;
        let phase = capture
            .ticket
            .entries
            .iter()
            .find(|entry| entry.stage_number == capture.stage_number)?
            .definition
            .step_name(capture.stage_number);
        Some(mechanical_commit_message(&capture.ticket.title, &phase))
    }

    pub(crate) fn set_ticket_reader(&self, tickets: ServiceReader<dyn TicketSudoService>) {
        let _ = self.tickets.set(tickets);
    }

    pub(crate) fn set_task_fence(&self, bus: BusRpcContext, sender: mpsc::Sender<(FlowId, String)>) {
        let _ = self.task_fence.set((bus, sender));
    }

    pub(crate) fn set_execution_chain(
        &self,
        bus: BusRpcContext,
        signer: ServiceReader<dyn YachCoordinationSudoService>,
        anchor: ServiceReader<dyn EnclaveManagementService>,
    ) {
        let _ = self.execution_chain.set((bus, Some(signer)));
        let _ = self.certificate_anchor.set(anchor);
    }

    async fn fence_task(&self, flow_id: FlowId) -> Result<(), WorkspaceError> {
        let db = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&db).await?;
        let mut rows = connection
            .query(TASK_PLACEMENT_SQL, (flow_id.to_string(),))
            .await
            .map_err(evidence_error)?;
        let Some(row) = rows.next().await.map_err(evidence_error)? else {
            return Ok(());
        };
        if row.get::<i64>(2).map_err(evidence_error)? != 0 {
            return Err(WorkspaceError::ProjectArchived);
        }
        let owner: Option<String> = row.get(0).map_err(evidence_error)?;
        let trigger_id: String = row.get(1).map_err(evidence_error)?;
        let (bus, sender) = self
            .task_fence
            .get()
            .ok_or(WorkspaceError::LandingHandoffUnavailable)?;
        let local = dispatch_read_machine_status(bus, ReadMachineStatusInput {})
            .await
            .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?
            .status
            .transport_identity
            .to_string();
        enforce_task_owner(flow_id, owner.as_deref(), &local, trigger_id, sender)
    }

    pub(crate) fn set_landing_handoff(&self, handoff: mpsc::UnboundedSender<LandingWork>) {
        let _ = self.landing_handoff.set(handoff);
    }

    pub(crate) fn set_project_broadcasts(&self, broadcasts: mpsc::Sender<ProjectBroadcast>) {
        let _ = self.project_broadcasts.set(broadcasts);
    }

    /// Confines and prepares the managed root before recording it.
    async fn prepare_takeoff_root(
        &self,
        context: &FlowAppHookContext,
        project_root: &Path,
        previous: Option<&RootAssemblyRecord>,
    ) -> Result<(), WorkspaceError> {
        let canonical_project = std::fs::canonicalize(project_root).map_err(|source| WorkspaceError::WorkspaceIo {
            path: project_root.to_path_buf(),
            source,
        })?;
        let authorized_parent = match previous.and_then(|root| root.managed_parent.as_ref()) {
            Some(parent) => parent.clone(),
            None => self.boot_parent_path()?,
        };
        let expected = authorized_parent.join(context.execution_id.to_string());
        if expected.starts_with(&canonical_project) || canonical_project.starts_with(&expected) {
            return Err(WorkspaceError::JobRecordPathInvalid);
        }
        let parent = self.effective_parent(context, false).await?;
        Self::managed_root(
            &parent,
            context.execution_id,
            &context.execution_root,
            Some(&canonical_project),
            false,
        )?;
        self.prepare_execution_directory(context).await
    }

    /// Retains the original root identity and managed parent on retry.
    fn takeoff_record(
        &self,
        context: &FlowAppHookContext,
        project_root: &Path,
        scope: &[PathBuf],
        commit_hex: String,
        kind: bool,
        previous: Option<RootAssemblyRecord>,
    ) -> Result<RootAssemblyRecord, WorkspaceError> {
        let mut record = RootStore::record(
            context.flow_id,
            context.execution_id,
            project_root,
            &context.execution_root,
            Some(scope),
            commit_hex,
            kind,
        )?;
        record.managed_parent = if let Some(existing) = previous {
            if existing.phase_branch.is_some() {
                if existing.project_root != record.project_root || existing.mount_point != record.mount_point {
                    return Err(WorkspaceError::CommitBackIdentityMismatch);
                }
                record.commit_id = existing.commit_id;
                record.scope = existing.scope;
            }
            record.root_id = existing.root_id;
            record.phase_branch = existing.phase_branch;
            existing.managed_parent
        } else {
            let parent = self.managed_parent()?;
            (context.execution_root == parent.join(context.execution_id.to_string())).then_some(parent)
        };
        Ok(record)
    }

    /// Without an intent the application workspace is not claimed: the Flow-supplied root is returned unchanged.
    pub(in crate::project) async fn takeoff_inner(
        &self,
        mut context: FlowAppHookContext,
    ) -> Result<PathBuf, WorkspaceError> {
        let Some(intent) = WorkspaceIntent::load(&self.config_dir, context.flow_id).await? else {
            return Ok(context.execution_root);
        };
        if intent.is_gate_review() {
            return self.review_root(&intent).await;
        }
        if let Some(folder) = intent.user_folder() {
            return Ok(folder);
        }
        self.fence_task(context.flow_id).await?;
        if context.execution_root.as_os_str().is_empty() {
            context.execution_root = self.select_execution_root(&context).await?;
        }
        let roots = RootStore::new(&self.config_dir);
        let previous = roots
            .load_execution(context.flow_id, context.execution_id)
            .await?;
        let fresh = previous.is_none() || !context.execution_root.join(".jj").exists();
        let first_phase = previous.is_none()
            && intent.phase_branch.is_some()
            && intent.controller.is_none()
            && !matches!(intent.source, WorkspaceIntentSource::TransferCommit { .. });
        if previous
            .as_ref()
            .is_some_and(|root| root.phase_branch.is_some())
            && fresh
        {
            return Err(WorkspaceError::CommitBackIdentityMismatch);
        }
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
                (prior.project_root.clone(), prior.commit_id.clone(), scope, true)
            }
            WorkspaceIntentSource::RecordedLanding { flow_id, execution_id } => {
                let landing = JobRecordStore::new(&self.config_dir)
                    .read_landing(flow_id, execution_id)
                    .await?;
                let crate::project::ProjectLandingState::Landed { landing } = landing else {
                    return Err(WorkspaceError::RootRecordNotFound);
                };
                let work = landing.work.ok_or(WorkspaceError::RootRecordNotFound)?;
                let prior = match roots.load(&landing.root_id).await {
                    Ok(prior) => {
                        if prior.execution_id != execution_id || prior.flow_id != flow_id {
                            return Err(WorkspaceError::JobRecordExecutionMismatch);
                        }
                        Some(prior)
                    }
                    Err(WorkspaceError::RootRecordNotFound) => None,
                    Err(error) => return Err(error),
                };
                let (project_root, recorded_scope) = match work.restart {
                    Some(restart) => (restart.project_root, restart.scope),
                    None => {
                        let retained = super::landing::frozen_record(&self.config_dir, flow_id, execution_id).await?;
                        if retained.record.as_ref().is_some_and(|record| {
                            record
                                .work
                                .as_ref()
                                .is_none_or(|identity| identity.state != work.state)
                        }) {
                            return Err(WorkspaceError::CommitBackIdentityMismatch);
                        }
                        let frozen_root = retained.record.as_ref().map(|record| &record.root);
                        let root = prior
                            .as_ref()
                            .or(frozen_root)
                            .ok_or(WorkspaceError::RootRecordNotFound)?;
                        if root.execution_id != execution_id || root.flow_id != flow_id {
                            return Err(WorkspaceError::JobRecordExecutionMismatch);
                        }
                        (root.project_root.clone(), root.scope.clone())
                    }
                };
                if let Some(project_id) = &intent.project_id {
                    let db = open_local_db(&self.config_dir).await?;
                    let connection = connect_database(&db).await?;
                    let mut rows = connection
                        .query(GET_PROJECT_SQL, (project_id.0.as_str(),))
                        .await
                        .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
                    let row = rows
                        .next()
                        .await
                        .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?
                        .ok_or(WorkspaceError::RootRecordNotFound)?;
                    let configured: Option<String> = row
                        .get(2)
                        .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
                    let configured = configured
                        .map(PathBuf::from)
                        .unwrap_or_else(|| crate::project::transfer::store_path(&self.config_dir));
                    let configured = tokio::fs::canonicalize(&configured)
                        .await
                        .map_err(|source| WorkspaceError::WorkspaceIo {
                            path: configured,
                            source,
                        })?;
                    if configured != project_root {
                        return Err(WorkspaceError::CommitBackProjectMismatch);
                    }
                }
                let scope = intent
                    .scope
                    .clone()
                    .unwrap_or_else(|| recorded_scope.clone());
                RootStore::ensure_narrower(&recorded_scope, &scope)?;
                (project_root, work.state, scope, true)
            }
            WorkspaceIntentSource::GitCommit { root, commit_id } => (
                root.as_path().to_path_buf(),
                commit_id,
                intent.scope.clone().unwrap_or_default(),
                false,
            ),
            WorkspaceIntentSource::TransferCommit { commit_id } => (
                crate::project::transfer::store_path(&self.config_dir),
                commit_id,
                intent.scope.clone().unwrap_or_default(),
                false,
            ),
            WorkspaceIntentSource::UserFolder { root } => return Ok(root.as_path().to_path_buf()),
        };
        self.prepare_takeoff_root(&context, &project_root, previous.as_ref())
            .await?;
        let commit = CommitId::try_from_hex(&commit_hex).ok_or(WorkspaceError::RootGitCommitKeyInvalid)?;
        let mut record = self.takeoff_record(&context, &project_root, &scope, commit_hex, kind, previous)?;
        if first_phase {
            record.phase_branch = intent.phase_branch.clone();
        }
        let settings = self.settings.clone();
        let destination = context.execution_root.clone();
        let scope_for_jj = scope.clone();
        let source = if project_root == crate::project::transfer::store_path(&self.config_dir) {
            WorkspaceSource::TransferStore
        } else {
            WorkspaceSource::HandedOver(project_root)
        };
        let config = self.config_dir.clone();
        let source_root = match &source {
            WorkspaceSource::HandedOver(root) => root.clone(),
            WorkspaceSource::TransferStore => crate::project::transfer::store_path(&config),
        };
        if fresh && first_phase {
            let source = source_root.clone();
            let root = context.execution_root.clone();
            if tokio::task::spawn_blocking(move || worktree_is_registered(&source, &root))
                .await
                .map_err(WorkspaceError::JobRecordWorker)??
            {
                return Err(WorkspaceError::CommitBackIdentityMismatch);
            }
            let mut entries = tokio::fs::read_dir(&context.execution_root)
                .await
                .map_err(|source| WorkspaceError::WorkspaceIo {
                    path: context.execution_root.clone(),
                    source,
                })?;
            if entries
                .next_entry()
                .await
                .map_err(|source| WorkspaceError::WorkspaceIo {
                    path: context.execution_root.clone(),
                    source,
                })?
                .is_some()
            {
                return Err(WorkspaceError::CommitBackIdentityMismatch);
            }
        }
        // Everything a fresh takeoff creates is undone if any step fails, so a retry starts clean.
        let mut created_ref = None;
        let assembled = async {
            if fresh {
                self.prepare_fresh_takeoff(&context, &record.project_root, &source_root)
                    .await?;
            }
            let parent_hex = record.commit_id.clone();
            let branch = record.phase_branch.clone();
            if let (Some(branch), true) = (branch.clone(), first_phase) {
                let (root, name, parent, settings) = (
                    source_root.clone(),
                    branch.clone(),
                    parent_hex.clone(),
                    settings.clone(),
                );
                let previous = tokio::task::spawn_blocking(move || create_phase_ref(&root, &name, &parent, &settings))
                    .await
                    .map_err(WorkspaceError::JobRecordWorker)??;
                created_ref = Some((branch, previous));
            }
            let source_repo = source_root.clone();
            tokio::task::spawn_blocking(move || {
                if let Some(branch) = branch.as_deref() {
                    if first_phase {
                        register_branch_worktree(&source_repo, &destination, branch)?;
                    } else {
                        verify_phase_worktree(&source_repo, &destination, branch)?;
                        return Ok(());
                    }
                }
                if fresh && branch.is_none() {
                    register_worktree(&source_repo, &destination, &parent_hex, &settings)?;
                }
                takeoff_from_source(&settings, &source, &config, &destination, commit, &scope_for_jj)?;
                if fresh {
                    initialize_worktree_index(&destination, &parent_hex, &sparse_keep_paths(&scope_for_jj)?)?;
                }
                Ok::<(), WorkspaceError>(())
            })
            .await
            .map_err(WorkspaceError::JobRecordWorker)??;
            // Team assets go only into this execution root, never the central homebase or the user's project.
            if let Some(team) = intent.team.clone() {
                let leader = corv::AgentId::try_from(team.agent.clone())
                    .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
                let root = context.execution_root.clone();
                let library = crate::utils::agents::library();
                tokio::task::spawn_blocking(move || {
                    corv::install_team_at_root(&team.provider, library, &root, &leader)
                })
                .await
                .map_err(WorkspaceError::JobRecordWorker)?
                .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
            }
            roots.save(&record).await?;
            // The project's setup runs once, in the fresh workspace, before the flow's first node.
            if fresh && let Some(project_id) = &intent.project_id {
                run_setup(
                    &self.config_dir,
                    &project_id.0,
                    &record.project_root,
                    &context.execution_root,
                    SetupHook::Takeoff,
                )
                .await?;
            }
            Ok::<(), WorkspaceError>(())
        }
        .await;
        if let Err(error) = assembled {
            if fresh {
                self.rollback_takeoff(&context, &record, &source_root, created_ref)
                    .await;
            }
            return Err(error);
        }
        // Start-time notification so project task Running state refreshes when a run begins, not only at landing.
        if let (Some(project_id), Some(broadcasts)) = (&intent.project_id, self.project_broadcasts.get()) {
            let _ = broadcasts
                .send(ProjectBroadcast::ProjectChanged {
                    project_id: project_id.0.clone(),
                })
                .await;
        }
        if intent.controller.is_none() {
            match self.local_machine_id().await {
                Ok(machine) => {
                    let created = ExecutionCreated {
                        execution_id: CoordinationExecutionId(context.execution_id),
                        flow_id: CoordinationFlowId(context.flow_id),
                        machine,
                    };
                    if let Err(error) = self
                        .sign_and_submit_effect(
                            context.execution_id,
                            ExecutionEffectKind::Created,
                            SignableMachineRecord::ExecutionCreated(created),
                        )
                        .await
                    {
                        tracing::warn!(%error, "execution-created chain effect deferred");
                    }
                }
                Err(error) => tracing::warn!(%error, "execution-created chain effect deferred"),
            }
        }
        self.watch_evidence(&record).await;
        if fresh && let Some(project_id) = intent.project_id {
            let data_dir = self.config_dir.clone();
            let workspace = context.execution_root.clone();
            let project_root = record.project_root;
            tokio::spawn(async move {
                if let Err(error) = run_setup(
                    &data_dir,
                    &project_id.0,
                    &project_root,
                    &workspace,
                    SetupHook::Background,
                )
                .await
                {
                    tracing::warn!(project_id = %project_id.0, %error, "Background workspace setup failed");
                }
            });
        }
        Ok(context.execution_root)
    }

    pub(super) async fn local_machine_id(&self) -> Result<MachineId, WorkspaceError> {
        let (bus, _) = self
            .execution_chain
            .get()
            .ok_or(WorkspaceError::LandingHandoffUnavailable)?;
        let status = dispatch_read_machine_status(bus, ReadMachineStatusInput {})
            .await
            .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
        Ok(MachineId(*status.status.transport_identity.public_key().as_bytes()))
    }
}

fn mechanical_commit_message(title: &str, phase: &str) -> String {
    [title, " | ", phase].concat()
}

/// Opens `path` under `root`, creating each component and never following a symlinked one.
pub(in crate::project) fn confined_dir(root: &Dir, path: &Path) -> std::io::Result<Dir> {
    let mut dir = root.try_clone()?;
    for component in path.components() {
        let std::path::Component::Normal(name) = component else {
            return Err(ErrorKind::InvalidInput.into());
        };
        match dir.create_dir(name) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        dir = dir.open_dir_nofollow(name)?;
    }
    Ok(dir)
}

fn enforce_task_owner(
    flow_id: FlowId,
    owner: Option<&str>,
    local: &str,
    trigger_id: String,
    sender: &mpsc::Sender<(FlowId, String)>,
) -> Result<(), WorkspaceError> {
    if owner == Some(local) {
        return Ok(());
    }
    if let Err(error) = sender.try_send((flow_id, trigger_id)) {
        tracing::warn!(%flow_id, %error, "task trigger disable handoff unavailable");
    }
    Err(WorkspaceError::TaskNotOwned)
}

impl FlowAppWorkspaceHook for YachWorkspaceHook {
    fn execution_root(&self, context: FlowAppHookContext) -> FlowWorkspaceFuture<'_, PathBuf> {
        Box::pin(async move {
            self.select_execution_root(&context)
                .await
                .map_err(|error| FlowError::AppWorkspaceTakeoff {
                    source: hook_error(error),
                })
        })
    }

    fn checkpoint(&self, context: FlowAppCheckpointContext) -> FlowAppCheckpointFuture<'_> {
        // Yach's jj identity is app-owned and stored in its own table; no Aves checkpoint root is exported.
        Box::pin(async move {
            self.checkpoint_inner(context.execution)
                .await
                .map(|()| FlowAppCheckpointResult::default())
                .map_err(hook_error)
        })
    }
    fn restore(&self, context: FlowAppRestoreContext) -> FlowAppRestoreFuture<'_> {
        Box::pin(async move {
            refuse_standard_debate(&context.definition)?;
            self.restore_inner(context.execution)
                .await
                .map_err(hook_error)
        })
    }
    fn takeoff(&self, context: FlowAppTakeoffContext) -> FlowAppTakeoffFuture<'_> {
        Box::pin(async move {
            refuse_standard_debate(&context.definition)?;
            self.takeoff_inner(context.execution)
                .await
                .map(|execution_root| FlowAppTakeoffResult {
                    execution_root,
                    imported_workspace_root: None,
                })
                .map_err(hook_error)
        })
    }
    fn landing(&self, context: FlowAppLandingContext) -> FlowAppHookFuture<'_> {
        Box::pin(async move {
            let id = context.execution.execution_id;
            self.landing_inner(context).await.map_err(hook_error)?;
            self.evidence_watches.lock().await.remove(&id);
            Ok(())
        })
    }
    fn release_artifacts(&self, context: FlowAppHookContext) -> FlowAppHookFuture<'_> {
        Box::pin(async move { self.release_inner(context).await.map_err(hook_error) })
    }
}

fn refuse_standard_debate(definition: &FlowDefinition) -> Result<(), FlowAppHookError> {
    let mut pending = vec![&definition.graph.root];
    while let Some(node) = pending.pop() {
        match node {
            GraphNode::AlwaysSucceed { child } => pending.push(child),
            GraphNode::Sequence { children }
            | GraphNode::Selector { children }
            | GraphNode::Fallback { children }
            | GraphNode::Parallel { children, .. } => pending.extend(children),
            GraphNode::Leaf { node } if node.node_kind.as_str() == "DebateNode" => {
                return Err(Box::new(FlowRegistrationError::Configuration {
                    message: labels::STANDARD_DEBATE_FORBIDDEN.into(),
                }));
            }
            GraphNode::Leaf { .. } => {}
        }
    }
    Ok(())
}

impl YachWorkspaceHook {
    async fn checkpoint_inner(&self, context: FlowAppHookContext) -> Result<(), WorkspaceError> {
        let Some(intent) = WorkspaceIntent::load(&self.config_dir, context.flow_id).await? else {
            return Ok(());
        };
        if intent.is_gate_review() || intent.user_folder().is_some() {
            return Ok(());
        }
        RootStore::new(&self.config_dir)
            .load_execution(context.flow_id, context.execution_id)
            .await?
            .ok_or(WorkspaceError::RootRecordNotFound)?;
        let settings = self.settings.clone();
        let root = context.execution_root.clone();
        let message = self
            .commit_message(context.flow_id, context.execution_id, None, false)
            .await;
        let runtime = Handle::current();
        let identity =
            tokio::task::spawn_blocking(move || runtime.block_on(checkpoint_jj(&settings, &root, message.as_deref())))
                .await
                .map_err(WorkspaceError::JobRecordWorker)??;
        let JjLanding::Jj { change_id, commit_id } = identity else {
            return Err(WorkspaceError::CommitBackIdentityMismatch);
        };
        let db = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&db).await?;
        connection
            .execute(
                SAVE_CHECKPOINT_SQL,
                (context.execution_id.to_string(), change_id.hex(), commit_id.hex()),
            )
            .await
            .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
        let ticket = async {
            let mut rows = connection
                .query(TICKET_FOR_EXECUTION_SQL, (context.execution_id.to_string(),))
                .await?;
            rows.next()
                .await?
                .map(|row| row.get::<String>(0))
                .transpose()
        }
        .await;
        match ticket {
            Ok(Some(ticket_id)) => self.notify_ticket_evidence(&ticket_id).await,
            Ok(None) => {}
            Err(error) => tracing::debug!(%error, "checkpoint ticket lookup failed"),
        }
        Ok(())
    }

    /// Without an intent the application workspace is not claimed: the Flow-supplied root is returned unchanged.
    /// A root whose workspace survived the restart is kept as-is, preserving uncheckpointed work;
    /// only a missing workspace is rebuilt from the latest checkpoint.
    async fn restore_inner(&self, mut context: FlowAppHookContext) -> Result<PathBuf, WorkspaceError> {
        let Some(intent) = WorkspaceIntent::load(&self.config_dir, context.flow_id).await? else {
            return Ok(context.execution_root);
        };
        if intent.is_gate_review() {
            return self.review_root(&intent).await;
        }
        if let Some(folder) = intent.user_folder() {
            return Ok(folder);
        }
        context.execution_root = self.select_execution_root(&context).await?;
        let recorded = RootStore::new(&self.config_dir)
            .load_execution(context.flow_id, context.execution_id)
            .await?;
        if let Some(root) = &recorded {
            let parent = self.effective_parent(&context, false).await?;
            Self::managed_root(
                &parent,
                context.execution_id,
                &context.execution_root,
                Some(&root.project_root),
                false,
            )?;
        }
        self.prepare_execution_directory(&context).await?;
        let workspace = context.execution_root.join(".jj");
        if tokio::fs::try_exists(&workspace)
            .await
            .map_err(|source| WorkspaceError::WorkspaceIo {
                path: workspace.clone(),
                source,
            })?
        {
            let settings = self.settings.clone();
            let root = context.execution_root.clone();
            let runtime = Handle::current();
            tokio::task::spawn_blocking(move || {
                runtime
                    .block_on(load_workspace_for_landing(&settings, &root))
                    .map(|_| ())
            })
            .await
            .map_err(WorkspaceError::JobRecordWorker)??;
            if let Some(record) = &recorded {
                self.watch_evidence(record).await;
            }
            return Ok(context.execution_root);
        }
        let root = load_execution_root(&self.config_dir, context.execution_id).await?;
        let commit = load_checkpoint(&self.config_dir, context.execution_id)
            .await?
            .map(|id| id.commit_id().hex())
            .unwrap_or(root.commit_id);
        let parent = CommitId::try_from_hex(&commit).ok_or(WorkspaceError::RootGitCommitKeyInvalid)?;
        let scope = intent.scope.unwrap_or(root.scope);
        let project = root.project_root;
        let destination = context.execution_root.clone();
        let settings = self.settings.clone();
        tokio::task::spawn_blocking(move || takeoff_jj(&settings, &project, &destination, parent, &scope))
            .await
            .map_err(WorkspaceError::JobRecordWorker)??;
        if let Some(record) = &recorded {
            self.watch_evidence(record).await;
        }
        Ok(context.execution_root)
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
    Ok(Some(JjLanding::Jj { change_id, commit_id }))
}

fn hook_error(error: WorkspaceError) -> FlowAppHookError {
    Box::new(error)
}

pub(super) fn evidence_error(error: impl StdError + Send + Sync + 'static) -> WorkspaceError {
    WorkspaceError::RootRecord(Box::new(error))
}

pub(crate) fn git_head(root: &Path) -> Option<String> {
    gix::open(root)
        .ok()?
        .head_id()
        .ok()
        .map(|id| id.to_string())
}

pub(super) async fn load_execution_root(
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
mod tests;
