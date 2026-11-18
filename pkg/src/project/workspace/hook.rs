use std::error::Error as StdError;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use aves::bus::BusRpcContext;
use aves::flow::{
    FlowAppCheckpointContext, FlowAppCheckpointFuture, FlowAppCheckpointResult, FlowAppHookContext, FlowAppHookError,
    FlowAppHookFuture, FlowAppLandingContext, FlowAppRestoreContext, FlowAppRestoreFuture, FlowAppTakeoffContext,
    FlowAppTakeoffFuture, FlowAppTakeoffResult, FlowAppWorkspaceHook, FlowError, FlowExecutionId, FlowExecutionStatus,
    FlowId, FlowWorkspaceFuture, LifecycleCorrelation, ListFlowTriggersInput, UpdateFlowTriggerInput,
    dispatch_list_flow_triggers, dispatch_update_flow_trigger,
};
use aves::machine::messages::{
    ReadMachineStatusInput, UnpinContentInput, dispatch_read_machine_status, dispatch_unpin_content,
};
use aves::runtime::ServiceReader;
use aves::utils::database::connect_database;
use cap_fs_ext::DirExt;
use cap_std::{ambient_authority, fs::Dir};
use jj_lib::backend::{ChangeId, CommitId};
use jj_lib::object_id::ObjectId as _;
use jj_lib::settings::UserSettings;
use tokio::runtime::Handle;
use tokio::sync::{mpsc, oneshot};

#[cfg(test)]
use super::caches::{archive_cache, copy_back_cache, open_authorized_cache};
use super::caches::{
    archive_caches, cache_parent, copy_back_caches, ensure_cache_success, materialize_caches, restore_recorded_cache,
};
use super::jj::{JjLanding, load_workspace_for_landing, takeoff_from_source, validate_cache_destinations};
use super::record::{CaptureAbsentReason, DESCRIPTOR_FORMAT_VERSION, LandingCapture, hex_id};
use super::roots::{CacheLandingStatus, ExecutionCache};
use super::{
    AgentIdentity, DELETE_CHECKPOINT_SQL, JobRecord, JobRecordStore, LOAD_CHECKPOINT_SQL, LOAD_EXECUTION_ROOT_SQL,
    LOAD_FINISHED_EVIDENCE_SQL, NodeCorrelation, RootAssemblyRecord, RootStore, SAVE_CHECKPOINT_SQL, WorkIdentity,
    WorkspaceError, WorkspaceIntent, WorkspaceIntentSource, WorkspaceOwnerKind, WorkspaceSource, archive_landing,
    checkpoint_jj, commit_back, discard_workspace, record_first_terminal_evidence, takeoff_jj,
};
use crate::application_runtime::load_record_retention;
use crate::project::caches::load_mappings;
use crate::project::delegation::launch::publish_terminal_result;
use crate::project::delegation::{
    adopt_terminal, authorized_controllers, read as read_delegation, read_by_flow, terminal_pending,
};
use crate::project::{
    GET_PROJECT_SQL, LandingOutcome, ProjectBroadcast, ProjectSchemaSnapshot, read_active_schema_snapshot,
    scripts::read_resolved_scripts, types::ProjectError,
};
use crate::ticket::{CaptureLandingInput, TicketSudoService};
use crate::utils::database::open_local_db;

const SET_KNOWN_BASE_SQL: &str = include_str!("../queries/upsert_known_base.sql");
const TASK_PLACEMENT_SQL: &str = include_str!("queries/task_placement_by_flow.sql");
const RESULT_ACKNOWLEDGED_SQL: &str = include_str!("../delegation/queries/result_acknowledged.sql");
const RESULT_CLEANUP_DONE_SQL: &str = include_str!("../delegation/queries/result_cleanup_done.sql");

/// One landing decision; Project replies with its typed outcome.
pub(crate) struct ExecutionLandingRequest {
    pub(crate) execution_id: FlowExecutionId,
    pub(crate) decision: LandingOutcome,
    pub(crate) reply: oneshot::Sender<Result<(), WorkspaceError>>,
}

/// Serializes landing decisions off the Project actor while retaining periodic expiry maintenance.
pub(crate) async fn run_landing_worker_with_results(
    hook: Arc<YachWorkspaceHook>,
    mut requests: mpsc::Receiver<ExecutionLandingRequest>,
    mut delegated_results: mpsc::Receiver<uuid::Uuid>,
    mut task_disables: mpsc::Receiver<(FlowId, String)>,
    bus: BusRpcContext,
    config_dir: PathBuf,
    removal: Option<crate::project::removal::RemovalWorker>,
) {
    let mut maintenance = tokio::time::interval(std::time::Duration::from_secs(3600));
    let mut retry = tokio::time::interval(std::time::Duration::from_secs(30));
    maintenance.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            Some((flow_id, trigger_id)) = task_disables.recv() => {
                match dispatch_list_flow_triggers(&bus, ListFlowTriggersInput { flow_id }).await {
                    Ok(output) => {
                        if let Some(mut trigger) = output.triggers.into_iter().find(|trigger| trigger.trigger_id.to_string() == trigger_id) {
                            trigger.enabled = false;
                            if let Err(error) = dispatch_update_flow_trigger(&bus, UpdateFlowTriggerInput { trigger }).await {
                                tracing::warn!(%error, "task trigger disable failed");
                            }
                        } else {
                            tracing::warn!(%flow_id, "task trigger not found for disable");
                        }
                    }
                    Err(error) => tracing::warn!(%error, "task trigger lookup failed"),
                }
            }
            _ = retry.tick() => {
                if let Some(worker) = &removal {
                    if let Err(error) = crate::project::removal::recover(&config_dir, &bus, &worker.enclave, worker.peer.as_ref(), &worker.broadcasts).await {
                        tracing::warn!(%error, "machine removal recovery deferred");
                    }
                    if let Err(error) = crate::project::rotation_delivery::retry_pending(&config_dir, worker.peer.as_ref()).await {
                        tracing::warn!(%error, "certificate rotation delivery deferred");
                    }
                    if let Some(peer) = &worker.peer
                        && let Err(error) = crate::project::task_handoff::retry_pending(&config_dir, &bus, peer).await
                    {
                        tracing::warn!(%error, "task handoff recovery deferred");
                    }
                }
                match terminal_pending(&config_dir).await {
                    Ok(ids) => for id in ids {
                        if let Err(error) = publish_terminal_result(&config_dir, &bus, id).await {
                            tracing::warn!(%id, %error, "delegated result publication deferred");
                        }
                    },
                    Err(error) => tracing::warn!(%error, "delegated result recovery deferred"),
                }
            }
            result = delegated_results.recv() => {
                if let Some(id) = result
                    && let Err(error) = publish_terminal_result(&config_dir, &bus, id).await
                {
                    tracing::warn!(%id, %error, "delegated result publication deferred");
                }
            }
            _ = maintenance.tick() => {
                if let Err(error) = super::sweep_expired_records(&config_dir, &bus).await {
                    tracing::warn!(%error, "discarded record maintenance deferred");
                }
                sweep_recipient_coverage(&config_dir, &bus).await;
            }
            request = requests.recv() => {
                let Some(request) = request else { break };
                let result = hook.decide_landing(&bus, request.execution_id, request.decision).await;
                let landed = result.is_ok();
                let _ = request.reply.send(result);
                if landed { sweep_recipient_coverage(&config_dir, &bus).await; }
            }
        }
    }
}

#[cfg(test)]
async fn run_landing_worker(
    hook: Arc<YachWorkspaceHook>,
    requests: mpsc::Receiver<ExecutionLandingRequest>,
    bus: BusRpcContext,
    config_dir: PathBuf,
) {
    let (_sender, receiver) = mpsc::channel(1);
    let (_disable_sender, disable_receiver) = mpsc::channel(1);
    run_landing_worker_with_results(hook, requests, receiver, disable_receiver, bus, config_dir, None).await;
}

async fn sweep_recipient_coverage(config_dir: &Path, bus: &BusRpcContext) {
    let controllers = match authorized_controllers(config_dir).await {
        Ok(controllers) => controllers,
        Err(error) => {
            tracing::warn!(%error, "record recipient discovery deferred");
            return;
        }
    };
    for controller in controllers {
        match super::recipient::ensure_coverage(config_dir, bus, &controller).await {
            Ok(progress) if progress.pending > 0 => {
                tracing::warn!(
                    pending = progress.pending,
                    issued = progress.issued,
                    "record recipient coverage pending"
                );
            }
            Ok(_) => {}
            Err(error) => tracing::warn!(%error, "record recipient coverage deferred"),
        }
    }
}

pub(crate) struct YachWorkspaceHook {
    pub(super) config_dir: PathBuf,
    settings: UserSettings,
    tickets: OnceLock<ServiceReader<dyn TicketSudoService>>,
    project_broadcasts: OnceLock<mpsc::Sender<ProjectBroadcast>>,
    landing_handoff: OnceLock<mpsc::Sender<ExecutionLandingRequest>>,
    delegated_results: OnceLock<mpsc::Sender<uuid::Uuid>>,
    task_fence: OnceLock<(BusRpcContext, mpsc::Sender<(FlowId, String)>)>,
}

impl YachWorkspaceHook {
    async fn select_execution_root(&self, context: &FlowAppHookContext) -> Result<PathBuf, WorkspaceError> {
        let Some(intent) = WorkspaceIntent::load(&self.config_dir, context.flow_id).await? else {
            return Ok(context.execution_root.clone());
        };
        if intent.is_gate_review() {
            return self.review_root(&intent).await;
        }
        if let Some(root) = RootStore::new(&self.config_dir)
            .load_execution(context.flow_id, context.execution_id)
            .await?
        {
            return Ok(root.mount_point);
        }
        let config = tokio::fs::canonicalize(&self.config_dir)
            .await
            .map_err(|source| WorkspaceError::WorkspaceIo {
                path: self.config_dir.clone(),
                source,
            })?;
        Ok(config
            .join("flows")
            .join("executions")
            .join(context.execution_id.to_string()))
    }

    async fn prepare_execution_directory(&self, context: &FlowAppHookContext) -> Result<(), WorkspaceError> {
        let config = tokio::fs::canonicalize(&self.config_dir)
            .await
            .map_err(|source| WorkspaceError::WorkspaceIo {
                path: self.config_dir.clone(),
                source,
            })?;
        let expected = config
            .join("flows")
            .join("executions")
            .join(context.execution_id.to_string());
        if context.execution_root != expected {
            return Ok(());
        }
        let base = Dir::open_ambient_dir(&self.config_dir, ambient_authority()).map_err(|source| {
            WorkspaceError::WorkspaceIo {
                path: self.config_dir.clone(),
                source,
            }
        })?;
        let parent =
            cache_parent(&base, Path::new("flows/executions"), true).map_err(|source| WorkspaceError::WorkspaceIo {
                path: expected.clone(),
                source,
            })?;
        let name = context.execution_id.to_string();
        match parent.create_dir(&name) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(source) => {
                return Err(WorkspaceError::WorkspaceIo {
                    path: expected.clone(),
                    source,
                });
            }
        }
        parent
            .open_dir_nofollow(&name)
            .map_err(|source| WorkspaceError::WorkspaceIo { path: expected, source })?;
        Ok(())
    }

    pub(crate) fn new(config_dir: PathBuf, settings: UserSettings) -> Self {
        Self {
            config_dir,
            settings,
            tickets: OnceLock::new(),
            project_broadcasts: OnceLock::new(),
            landing_handoff: OnceLock::new(),
            delegated_results: OnceLock::new(),
            task_fence: OnceLock::new(),
        }
    }

    pub(crate) fn set_ticket_reader(&self, tickets: ServiceReader<dyn TicketSudoService>) {
        let _ = self.tickets.set(tickets);
    }

    pub(crate) fn set_delegated_results(&self, sender: mpsc::Sender<uuid::Uuid>) {
        let _ = self.delegated_results.set(sender);
    }

    pub(crate) fn set_task_fence(&self, bus: BusRpcContext, sender: mpsc::Sender<(FlowId, String)>) {
        let _ = self.task_fence.set((bus, sender));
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

    pub(crate) fn set_landing_handoff(&self, handoff: mpsc::Sender<ExecutionLandingRequest>) {
        let _ = self.landing_handoff.set(handoff);
    }

    pub(crate) fn set_project_broadcasts(&self, broadcasts: mpsc::Sender<ProjectBroadcast>) {
        let _ = self.project_broadcasts.set(broadcasts);
    }

    async fn capture_landing(
        &self,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
        ticket_stage: bool,
    ) -> LandingCapture {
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
        match (
            self.capture_project(&capture.project_id).await,
            serde_json::to_value(&capture.ticket),
        ) {
            (Ok((scripts, snapshot)), Ok(ticket_shape)) => LandingCapture::Captured {
                stage_ref: ticket_stage
                    .then(|| ["yach/", &capture.ticket_id.0, "/", &capture.stage_number.to_string()].concat()),
                project_id: Some(capture.project_id.clone()),
                ticket_id: Some(capture.ticket_id.0.clone()),
                stage_number: Some(capture.stage_number),
                schema_version_id: Some(snapshot.version_id),
                ticket_shape: Some(Box::new(ticket_shape)),
                scripts: scripts.map(Box::new),
                schemas: Box::new(snapshot.schemas),
                values: Box::new(serde_json::Value::Object(capture.values.into_iter().collect())),
            },
            _ => LandingCapture::Absent {
                reason: CaptureAbsentReason::ProjectCaptureFailed,
            },
        }
    }

    async fn capture_project(
        &self,
        project_id: &str,
    ) -> Result<(Option<serde_json::Value>, ProjectSchemaSnapshot), ProjectError> {
        let snapshot = read_active_schema_snapshot(&self.config_dir, project_id).await?;
        let scripts = read_resolved_scripts(&self.config_dir, project_id)
            .await?
            .map(serde_json::to_value)
            .transpose()?;
        Ok((scripts, snapshot))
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
        self.fence_task(context.flow_id).await?;
        if context.execution_root.as_os_str().is_empty() {
            context.execution_root = self.select_execution_root(&context).await?;
        }
        self.prepare_execution_directory(&context).await?;
        let roots = RootStore::new(&self.config_dir);
        let (project_root, commit_hex, scope, kind, prior_root) = match intent.source {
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
                    None,
                )
            }
            WorkspaceIntentSource::RecordedRoot { reference } => {
                let prior = roots.load(&reference).await?;
                let scope = intent.scope.clone().unwrap_or_else(|| prior.scope.clone());
                RootStore::ensure_narrower(&prior.scope, &scope)?;
                (
                    prior.project_root.clone(),
                    prior.commit_id.clone(),
                    scope,
                    true,
                    Some(prior),
                )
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
                (project_root, work.state, scope, true, prior)
            }
            WorkspaceIntentSource::GitCommit { root, commit_id } => (
                root.as_path().to_path_buf(),
                commit_id,
                intent.scope.clone().unwrap_or_default(),
                false,
                None,
            ),
            WorkspaceIntentSource::TransferCommit { commit_id } => (
                crate::project::transfer::store_path(&self.config_dir),
                commit_id,
                intent.scope.clone().unwrap_or_default(),
                false,
                None,
            ),
        };
        let commit = CommitId::try_from_hex(&commit_hex).ok_or(WorkspaceError::RootGitCommitKeyInvalid)?;
        let mut record = RootStore::record(
            context.flow_id,
            context.execution_id,
            &project_root,
            &context.execution_root,
            Some(&scope),
            commit_hex,
            kind,
        )?;
        let settings = self.settings.clone();
        let destination = context.execution_root.clone();
        let scope_for_jj = scope.clone();
        let source = if project_root == crate::project::transfer::store_path(&self.config_dir) {
            WorkspaceSource::TransferStore
        } else {
            WorkspaceSource::HandedOver(project_root)
        };
        let config = self.config_dir.clone();
        tokio::task::spawn_blocking(move || {
            takeoff_from_source(&settings, &source, &config, &destination, commit, &scope_for_jj)
        })
        .await
        .map_err(WorkspaceError::JobRecordWorker)??;
        // Team assets go only into this execution root, never the central homebase or the user's project.
        if let Some(team) = intent.team.clone() {
            let leader = corv::AgentId::try_from(team.agent.clone())
                .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
            let root = context.execution_root.clone();
            let library = crate::utils::agents::library();
            tokio::task::spawn_blocking(move || corv::install_team_at_root(&team.provider, library, &root, &leader))
                .await
                .map_err(WorkspaceError::JobRecordWorker)?
                .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
        }
        if let Some(project_id) = &intent.project_id {
            let mappings = load_mappings(&self.config_dir, &project_id.0)
                .await
                .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
            record.caches = mappings
                .into_iter()
                .map(|mapping| ExecutionCache {
                    mapping,
                    applied: false,
                    landing_status: None,
                })
                .collect();
        }
        roots.save(&record).await?;
        let settings = self.settings.clone();
        let root = context.execution_root.clone();
        let destinations = record
            .caches
            .iter()
            .map(|cache| cache.mapping.destination.clone())
            .collect::<Vec<_>>();
        tokio::task::spawn_blocking(move || {
            Handle::current().block_on(validate_cache_destinations(&settings, &root, &destinations))
        })
        .await
        .map_err(WorkspaceError::JobRecordWorker)??;
        for index in 0..record.caches.len() {
            let root = context.execution_root.clone();
            let mapping = record.caches[index].mapping.clone();
            let prior = prior_root.as_ref().and_then(|prior| {
                prior
                    .caches
                    .iter()
                    .find(|cache| cache.mapping.id == mapping.id)
                    .map(|cache| (prior.execution_id, cache.clone()))
            });
            let config = self.config_dir.clone();
            let mut outcomes = tokio::task::spawn_blocking(move || match prior {
                Some((execution_id, cache)) if cache.mapping == mapping => {
                    restore_recorded_cache(&root, &config, execution_id, cache).map(|cache| vec![cache])
                }
                Some(_) => Ok(vec![ExecutionCache {
                    mapping,
                    applied: false,
                    landing_status: Some(CacheLandingStatus::Failed),
                }]),
                None => materialize_caches(&root, vec![mapping]),
            })
            .await
            .map_err(WorkspaceError::JobRecordWorker)??;
            record.caches[index] = outcomes.remove(0);
            roots.save(&record).await?;
        }
        // Start-time notification so project task Running state refreshes when a run begins, not only at landing.
        if let (Some(project_id), Some(broadcasts)) = (intent.project_id, self.project_broadcasts.get()) {
            let _ = broadcasts
                .send(ProjectBroadcast::ProjectChanged {
                    project_id: project_id.0,
                })
                .await;
        }
        Ok(context.execution_root)
    }

    /// Records first terminal evidence per execution, then hands publication and task decisions to Project.
    /// Never archives, discards, copies back, or writes a job record; the landing ceremony belongs to Project.
    async fn landing_inner(&self, context: FlowAppLandingContext) -> Result<(), WorkspaceError> {
        let execution = context.execution;
        let Some(intent) = WorkspaceIntent::load(&self.config_dir, execution.flow_id).await? else {
            return Ok(());
        };
        if intent.is_gate_review() {
            return Ok(());
        }
        let execution_id = execution.execution_id;
        let evidence = record_first_terminal_evidence(
            &self.config_dir,
            execution.flow_id,
            execution_id,
            &context.status,
            &context.correlations,
        )
        .await;
        if matches!(evidence, Err(WorkspaceError::FinishedEvidenceMismatch)) && context.correlations.is_empty() {
            let db = open_local_db(&self.config_dir).await?;
            let connection = connect_database(&db).await?;
            let mut rows = connection
                .query(LOAD_FINISHED_EVIDENCE_SQL, (execution_id.to_string(),))
                .await
                .map_err(evidence_error)?;
            let row = rows
                .next()
                .await
                .map_err(evidence_error)?
                .ok_or(WorkspaceError::FinishedEvidenceMissing)?;
            let status: String = row.get(0).map_err(evidence_error)?;
            let flow: String = row.get(2).map_err(evidence_error)?;
            if status != serde_json::to_string(&context.status).map_err(evidence_error)?
                || flow != execution.flow_id.to_string()
            {
                return Err(WorkspaceError::FinishedEvidenceMismatch);
            }
        } else {
            evidence?;
        }
        super::landing::begin(&self.config_dir, execution.flow_id, execution_id).await?;
        if intent.controller.is_some() {
            let id = read_by_flow(&self.config_dir, execution.flow_id)
                .await
                .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?
                .ok_or(WorkspaceError::FinishedEvidenceMissing)?;
            adopt_terminal(&self.config_dir, id, execution.flow_id, execution_id)
                .await
                .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
            self.delegated_results
                .get()
                .ok_or(WorkspaceError::LandingHandoffUnavailable)?
                .send(id)
                .await
                .map_err(|_| WorkspaceError::LandingHandoffUnavailable)?;
        }
        if intent
            .owner
            .as_ref()
            .is_some_and(|owner| owner.kind.lands_from_hook())
        {
            let decision = match context.status {
                FlowExecutionStatus::Succeeded => LandingOutcome::Accepted,
                _ => LandingOutcome::Discarded,
            };
            self.hand_off_landing(execution_id, decision).await?;
        }
        Ok(())
    }

    /// Sends one decision to Project and waits for its typed reply; a missing or dropped receiver is unavailable, never success.
    async fn hand_off_landing(
        &self,
        execution_id: FlowExecutionId,
        decision: LandingOutcome,
    ) -> Result<(), WorkspaceError> {
        let Some(handoff) = self.landing_handoff.get() else {
            return Err(WorkspaceError::LandingHandoffUnavailable);
        };
        let (reply, response) = oneshot::channel();
        handoff
            .send(ExecutionLandingRequest {
                execution_id,
                decision,
                reply,
            })
            .await
            .map_err(|_| WorkspaceError::LandingHandoffUnavailable)?;
        response
            .await
            .map_err(|_| WorkspaceError::LandingHandoffUnavailable)?
    }

    async fn release_inner(&self, context: FlowAppHookContext) -> Result<(), WorkspaceError> {
        let Some(intent) = WorkspaceIntent::load(&self.config_dir, context.flow_id).await? else {
            return Ok(());
        };
        if intent.is_gate_review() {
            return Ok(());
        }
        let delegated = if intent.controller.is_some() {
            Some(ensure_result_acknowledged(&self.config_dir, context.flow_id, context.execution_id).await?)
        } else {
            None
        };
        let roots = RootStore::new(&self.config_dir);
        let root = roots
            .load_execution(context.flow_id, context.execution_id)
            .await?;
        if let Some(root) = &root {
            validate_release_root(&self.config_dir, &context.execution_root, root).await?;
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
        JobRecordStore::new(&self.config_dir)
            .release_payload(context.flow_id, context.execution_id)
            .await?;
        if let Some((id, result, false)) = delegated {
            let bus = &self
                .task_fence
                .get()
                .ok_or(WorkspaceError::LandingHandoffUnavailable)?
                .0;
            let tag = ["yach-pack-", &id.to_string(), "-", &result.transfer_id.to_string()].concat();
            dispatch_unpin_content(bus, UnpinContentInput { tag })
                .await
                .map_err(|error| WorkspaceError::PublishMachine(Box::new(error)))?;
            let config = self.config_dir.clone();
            let commit = result.commit.clone();
            tokio::task::spawn_blocking(move || {
                crate::project::transfer::unpin_delegation_result(&config, id, &commit)
            })
            .await
            .map_err(WorkspaceError::JobRecordWorker)?
            .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
            let db = open_local_db(&self.config_dir).await?;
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
            remove_execution_root(&root.mount_point).await?;
        }
        let db = open_local_db(&self.config_dir).await?;
        connect_database(&db)
            .await?
            .execute(DELETE_CHECKPOINT_SQL, (context.execution_id.to_string(),))
            .await
            .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
        roots.release_execution(context.execution_id).await?;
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

async fn remove_execution_root(path: &Path) -> Result<(), WorkspaceError> {
    match tokio::fs::remove_dir_all(path).await {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(source) => Err(WorkspaceError::WorkspaceIo {
            path: path.to_path_buf(),
            source,
        }),
    }
}

#[cfg(test)]
mod discard_root_tests {
    #[tokio::test]
    async fn removal_deletes_session_files_and_is_retryable() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("execution");
        std::fs::create_dir_all(root.join("team")).unwrap();
        std::fs::write(root.join("team").join("bundle"), b"private").unwrap();
        std::fs::write(root.join("log"), b"private").unwrap();
        super::remove_execution_root(&root).await.unwrap();
        assert!(!root.exists());
        super::remove_execution_root(&root).await.unwrap();
    }
}

async fn ensure_result_acknowledged(
    config_dir: &Path,
    flow: FlowId,
    execution: FlowExecutionId,
) -> Result<(uuid::Uuid, crate::project::delegation::DelegationResult, bool), WorkspaceError> {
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
    let result = record.result.ok_or(WorkspaceError::ResultNotAcknowledged)?;
    if result.descriptor.delegation_id != id || result.descriptor.transfer_id != result.transfer_id {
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
    let cleaned = match row
        .get::<i64>(1)
        .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?
    {
        0 => false,
        1 => true,
        _ => return Err(WorkspaceError::ResultNotAcknowledged),
    };
    Ok((id, result, cleaned))
}

/// Refuses deletion unless the recorded session is a confined, non-project execution root.
async fn validate_release_root(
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
            self.restore_inner(context.execution)
                .await
                .map_err(hook_error)
        })
    }
    fn takeoff(&self, context: FlowAppTakeoffContext) -> FlowAppTakeoffFuture<'_> {
        Box::pin(async move {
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
        Box::pin(async move { self.landing_inner(context).await.map_err(hook_error) })
    }
    fn release_artifacts(&self, context: FlowAppHookContext) -> FlowAppHookFuture<'_> {
        Box::pin(async move { self.release_inner(context).await.map_err(hook_error) })
    }
}

impl YachWorkspaceHook {
    async fn checkpoint_inner(&self, context: FlowAppHookContext) -> Result<(), WorkspaceError> {
        let Some(intent) = WorkspaceIntent::load(&self.config_dir, context.flow_id).await? else {
            return Ok(());
        };
        if intent.is_gate_review() {
            return Ok(());
        }
        let caches = RootStore::new(&self.config_dir)
            .load_execution(context.flow_id, context.execution_id)
            .await?
            .ok_or(WorkspaceError::RootRecordNotFound)?
            .caches
            .into_iter()
            .map(|cache| cache.mapping.destination)
            .collect::<Vec<_>>();
        let settings = self.settings.clone();
        let root = context.execution_root.clone();
        let runtime = Handle::current();
        let identity = tokio::task::spawn_blocking(move || runtime.block_on(checkpoint_jj(&settings, &root, &caches)))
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
        context.execution_root = self.select_execution_root(&context).await?;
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
            return Ok(context.execution_root);
        }
        let root = load_execution_root(&self.config_dir, context.execution_id).await?;
        let commit = load_checkpoint(&self.config_dir, context.execution_id)
            .await?
            .map(|id| id.commit_id.hex())
            .unwrap_or(root.commit_id);
        let parent = CommitId::try_from_hex(&commit).ok_or(WorkspaceError::RootGitCommitKeyInvalid)?;
        let scope = intent.scope.unwrap_or(root.scope);
        let project = root.project_root;
        let destination = context.execution_root.clone();
        let settings = self.settings.clone();
        tokio::task::spawn_blocking(move || takeoff_jj(&settings, &project, &destination, parent, &scope))
            .await
            .map_err(WorkspaceError::JobRecordWorker)??;
        Ok(context.execution_root)
    }
}

impl YachWorkspaceHook {
    /// Runs the local landing ceremony, retaining each identity across retries.
    /// The retention setting is read only before the first discard; retries reuse the frozen deadline.
    pub(crate) async fn decide_landing(
        &self,
        bus: &BusRpcContext,
        execution_id: FlowExecutionId,
        decision: LandingOutcome,
    ) -> Result<(), WorkspaceError> {
        let current = super::landing::read_row(&self.config_dir, execution_id)
            .await?
            .ok_or(WorkspaceError::LandingNotBegun)?;
        if current.decision.is_some_and(|fixed| fixed != decision) {
            return Err(WorkspaceError::LandingDecisionFrozen);
        }
        let discard = match decision {
            LandingOutcome::Discarded if current.decision.is_none() => {
                let days = load_record_retention(bus)
                    .await
                    .map_err(|error| WorkspaceError::RetentionSettings(Box::new(error)))?
                    .discarded_record_retention_days;
                Some(super::landing::FrozenDiscard::at_clock(days)?)
            }
            _ => None,
        };
        let row = super::landing::decide(&self.config_dir, execution_id, decision, discard).await?;
        if decision == LandingOutcome::Discarded && row.discard_retention_deadline.is_none() {
            return Err(WorkspaceError::LandingIncomplete);
        }
        let flow_uuid =
            uuid::Uuid::parse_str(&row.flow_id).map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
        let flow_id = FlowId(flow_uuid);
        if row.phase == "done" {
            return match JobRecordStore::new(&self.config_dir)
                .read_landing(flow_id, execution_id)
                .await?
            {
                crate::project::ProjectLandingState::Landed { .. } => Ok(()),
                _ => Err(WorkspaceError::LandingIncomplete),
            };
        }
        let intent = WorkspaceIntent::load(&self.config_dir, flow_id)
            .await?
            .ok_or(WorkspaceError::IntentNotFound)?;
        let ticket_stage = intent
            .owner
            .as_ref()
            .is_some_and(|owner| owner.kind == WorkspaceOwnerKind::TicketStage);
        let frozen = super::landing::frozen_record(&self.config_dir, flow_id, execution_id).await?;
        if frozen.capture.is_none() {
            let capture = self
                .capture_landing(flow_id, execution_id, ticket_stage)
                .await;
            if ticket_stage
                && !(intent.controller.is_some() && decision == LandingOutcome::Discarded)
                && matches!(capture, LandingCapture::Absent { .. })
            {
                return Err(WorkspaceError::LandingIncomplete);
            }
            super::landing::freeze_capture(&self.config_dir, execution_id, &capture).await?;
        }
        let mut root = RootStore::new(&self.config_dir)
            .load_execution(flow_id, execution_id)
            .await?
            .ok_or(WorkspaceError::RootRecordNotFound)?;
        validate_release_root(&self.config_dir, &root.mount_point, &root).await?;
        let identity = if decision == LandingOutcome::Discarded {
            None
        } else {
            Some(match &row.identity {
                Some(json) => super::landing::decode_identity(json)?,
                None => {
                    let settings = self.settings.clone();
                    let mount = root.mount_point.clone();
                    let destinations = root
                        .caches
                        .iter()
                        .map(|cache| cache.mapping.destination.clone())
                        .collect::<Vec<_>>();
                    let runtime = Handle::current();
                    let identity = tokio::task::spawn_blocking(move || {
                        runtime.block_on(checkpoint_jj(&settings, &mount, &destinations))
                    })
                    .await
                    .map_err(WorkspaceError::JobRecordWorker)??;
                    super::landing::set_identity(&self.config_dir, execution_id, &identity).await?;
                    let frozen = super::landing::read_row(&self.config_dir, execution_id)
                        .await?
                        .ok_or(WorkspaceError::LandingNotBegun)?;
                    super::landing::decode_identity(
                        frozen
                            .identity
                            .as_deref()
                            .ok_or(WorkspaceError::LandingIncomplete)?,
                    )?
                }
            })
        };
        if let Some(identity) = &identity
            && row.phase == "decided"
        {
            archive_landing(&root.mount_point, &self.config_dir, &execution_id.to_string(), identity).await?;
            super::landing::record_archive(&self.config_dir, execution_id, identity).await?;
            let archived = super::landing::read_row(&self.config_dir, execution_id)
                .await?
                .ok_or(WorkspaceError::LandingNotBegun)?;
            if archived.phase != "archived" {
                return Err(WorkspaceError::LandingIncomplete);
            }
        }
        let phase = super::landing::read_row(&self.config_dir, execution_id)
            .await?
            .ok_or(WorkspaceError::LandingNotBegun)?
            .phase;
        if decision == LandingOutcome::Accepted && phase != "local_ref_done" {
            let archive = self.config_dir.join("work").join(execution_id.to_string());
            let mount = root.mount_point.clone();
            let caches = root.caches.clone();
            root.caches = tokio::task::spawn_blocking(move || archive_caches(&mount, &archive, caches))
                .await
                .map_err(WorkspaceError::JobRecordWorker)?;
            ensure_cache_success(&root.caches)?;
            RootStore::new(&self.config_dir).save(&root).await?;
        }
        self.prepare_record(bus, flow_id, execution_id, root.clone(), identity.as_ref())
            .await?;
        if phase != "local_ref_done" {
            match decision {
                LandingOutcome::Accepted => {
                    let transfer_store =
                        tokio::fs::canonicalize(crate::project::transfer::store_path(&self.config_dir))
                            .await
                            .ok();
                    let session_only = transfer_store.as_ref() == Some(&root.project_root);
                    if !session_only {
                        let frozen = super::landing::frozen_record(&self.config_dir, flow_id, execution_id).await?;
                        match frozen.capture {
                            Some(LandingCapture::Captured {
                                stage_ref: Some(stage_ref),
                                ..
                            }) => {
                                commit_back(
                                    &self.config_dir,
                                    &self.settings,
                                    &root.project_root,
                                    &[execution_id],
                                    Some(&stage_ref),
                                )
                                .await?;
                            }
                            _ if ticket_stage => return Err(WorkspaceError::LandingIncomplete),
                            _ => {
                                commit_back(
                                    &self.config_dir,
                                    &self.settings,
                                    &root.project_root,
                                    &[execution_id],
                                    None,
                                )
                                .await?;
                            }
                        }
                        let archive = self.config_dir.join("work").join(execution_id.to_string());
                        let caches = root.caches.clone();
                        let copied = tokio::task::spawn_blocking(move || copy_back_caches(&archive, caches))
                            .await
                            .map_err(WorkspaceError::JobRecordWorker)?;
                        ensure_cache_success(&copied)?;
                    }
                }
                LandingOutcome::Discarded => {
                    discard_workspace(&root.mount_point).await?;
                    let db = open_local_db(&self.config_dir).await?;
                    connect_database(&db)
                        .await?
                        .execute(DELETE_CHECKPOINT_SQL, (execution_id.to_string(),))
                        .await
                        .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
                    remove_execution_root(&root.mount_point).await?;
                }
            }
            super::landing::advance(&self.config_dir, execution_id, decision, false).await?;
        }
        let frozen = super::landing::frozen_record(&self.config_dir, flow_id, execution_id).await?;
        let record = frozen.record.ok_or(WorkspaceError::LandingIncomplete)?;
        JobRecordStore::new(&self.config_dir)
            .freeze_landing_result(&record)
            .await?;
        if let (Some(project_id), Some(identity)) = (&intent.project_id, &identity) {
            let db = open_local_db(&self.config_dir).await?;
            connect_database(&db)
                .await?
                .execute(SET_KNOWN_BASE_SQL, (project_id.0.as_str(), identity.commit_id.hex()))
                .await
                .map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
        }
        super::landing::advance(&self.config_dir, execution_id, decision, true).await?;
        if let (Some(project_id), Some(broadcasts)) = (intent.project_id, self.project_broadcasts.get()) {
            let _ = broadcasts
                .send(ProjectBroadcast::ProjectChanged {
                    project_id: project_id.0,
                })
                .await;
        }
        Ok(())
    }

    async fn prepare_record(
        &self,
        bus: &BusRpcContext,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
        root: RootAssemblyRecord,
        identity: Option<&JjLanding>,
    ) -> Result<(), WorkspaceError> {
        let frozen = super::landing::frozen_record(&self.config_dir, flow_id, execution_id).await?;
        if frozen.record.is_none() {
            let capture = frozen.capture.ok_or(WorkspaceError::LandingIncomplete)?;
            let record = self
                .build_record(flow_id, execution_id, root, identity, capture)
                .await?;
            super::landing::freeze_record(&self.config_dir, execution_id, &record).await?;
        }
        let frozen = super::landing::frozen_record(&self.config_dir, flow_id, execution_id).await?;
        let record = frozen.record.ok_or(WorkspaceError::LandingIncomplete)?;
        if record.flow_id != flow_id || record.execution_id != execution_id {
            return Err(WorkspaceError::JobRecordExecutionMismatch);
        }
        let records = JobRecordStore::new(&self.config_dir);
        records.land(&record).await?;
        if frozen.descriptor.is_none() {
            let filename = [hex_id(&execution_id.to_string()).as_str(), ".parquet"].concat();
            let path = self.config_dir.join("job_records").join(filename);
            // Only the local Machine identity is currently established as an authorized recipient.
            // Peer admission alone is not a same-user authorization decision.
            let recipient = dispatch_read_machine_status(bus, ReadMachineStatusInput {})
                .await
                .map_err(|error| WorkspaceError::PublishMachine(Box::new(error)))?
                .status
                .transport_identity;
            let published = super::publish::publish_prepared_record(
                &self.config_dir,
                bus,
                execution_id,
                DESCRIPTOR_FORMAT_VERSION,
                &path,
                vec![recipient.clone()],
            )
            .await?;
            if !published
                .envelopes
                .iter()
                .any(|envelope| envelope.recipient == recipient)
            {
                return Err(WorkspaceError::JobRecordDescriptorMismatch);
            }
            super::landing::freeze_descriptor(&self.config_dir, execution_id, &published).await?;
            let stored = super::landing::frozen_record(&self.config_dir, flow_id, execution_id).await?;
            if stored.descriptor.as_ref() != Some(&published) {
                return Err(WorkspaceError::JobRecordDescriptorMismatch);
            }
        } else if frozen.descriptor.as_ref().is_some_and(|descriptor| {
            descriptor.execution_id != execution_id || descriptor.format_version != DESCRIPTOR_FORMAT_VERSION
        }) {
            return Err(WorkspaceError::JobRecordDescriptorMismatch);
        }
        Ok(())
    }

    async fn build_record(
        &self,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
        root: RootAssemblyRecord,
        identity: Option<&JjLanding>,
        capture: LandingCapture,
    ) -> Result<JobRecord, WorkspaceError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(LOAD_FINISHED_EVIDENCE_SQL, (execution_id.to_string(),))
            .await
            .map_err(evidence_error)?;
        let row = rows
            .next()
            .await
            .map_err(evidence_error)?
            .ok_or(WorkspaceError::FinishedEvidenceMissing)?;
        if row.get::<String>(2).map_err(evidence_error)? != flow_id.to_string() {
            return Err(WorkspaceError::FinishedEvidenceMismatch);
        }
        let outcome = serde_json::from_str(&row.get::<String>(0).map_err(evidence_error)?).map_err(evidence_error)?;
        let correlations: Vec<LifecycleCorrelation> =
            serde_json::from_str(&row.get::<String>(1).map_err(evidence_error)?).map_err(evidence_error)?;
        if correlations
            .iter()
            .any(|item| item.flow_id != flow_id || item.flow_execution_id != execution_id)
        {
            return Err(WorkspaceError::FinishedEvidenceMismatch);
        }
        let nodes: Vec<NodeCorrelation> = correlations
            .into_iter()
            .map(|item| NodeCorrelation {
                flow_node_id: item.flow_node_id,
                node_execution_id: item.node_execution_id,
            })
            .collect();
        let intent = WorkspaceIntent::load(&self.config_dir, flow_id)
            .await?
            .ok_or(WorkspaceError::IntentNotFound)?;
        let agents = intent
            .agent_identity
            .map(|agent| {
                vec![AgentIdentity {
                    provider: agent.provider,
                    agent: agent.agent,
                    nodes: Vec::new(),
                }]
            })
            .unwrap_or_default();
        let work = identity.map(|identity| WorkIdentity {
            logical: identity.change_id.hex(),
            state: identity.commit_id.hex(),
            physical: execution_id.to_string(),
        });
        Ok(JobRecord {
            execution_id,
            flow_id,
            outcome,
            agent_identity_available: !agents.is_empty(),
            agents,
            node_correlations: nodes,
            scope: root.scope.clone(),
            root,
            work,
            capture,
        })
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
    use tempfile::TempDir;
    use uuid::Uuid;

    use super::super::roots::{CacheLandingStatus, ExecutionCache, RootStore};
    #[cfg(unix)]
    use super::open_authorized_cache;
    use super::{
        YachWorkspaceHook, archive_cache, archive_caches, copy_back_cache, copy_back_caches, enforce_task_owner,
        git_head, load_execution_root, materialize_caches, restore_recorded_cache,
    };
    #[cfg(unix)]
    use crate::project::caches::authorized_source;
    use crate::project::caches::{CacheMapping, CacheMode};
    use crate::project::workspace::{
        HandedOverProjectRoot, WorkspaceCancelMode, WorkspaceError, WorkspaceIntent, WorkspaceIntentSource,
        WorkspaceOwner, WorkspaceOwnerKind, WorkspaceService,
    };
    use crate::project::{LandingOutcome, ProjectBroadcast};
    use crate::ticket::ProjectId;
    use crate::utils::{database::open_local_db, migrations::apply_all_migrations};
    use arrow::array::Array as _;
    use aves::flow::{
        FlowAppCheckpointContext, FlowAppCheckpointResult, FlowAppHookContext, FlowAppLandingContext,
        FlowAppRestoreContext, FlowAppTakeoffContext, FlowAppWorkspaceHook, FlowDefinition, FlowExecutionId,
        FlowExecutionStatus, FlowGraphAst, FlowId, FlowInvocationKind, FlowNodeId, GraphNode, LifecycleCorrelation,
        NodeExecutionId, NodeKind,
    };
    use aves::utils::database::connect_database;
    use gix::config::tree::Committer;
    use gix::object::tree::EntryKind;
    use gix::refs::transaction::PreviousValue;
    use jj_lib::config::{ConfigLayer, ConfigSource, StackedConfig};
    use jj_lib::object_id::ObjectId as _;
    use jj_lib::settings::UserSettings;
    use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;

    #[test]
    fn project_task_owner_fence_refuses_non_owner_and_queues_disable() {
        let flow_id = FlowId(Uuid::new_v4());
        let (sender, mut receiver) = tokio::sync::mpsc::channel(2);
        assert!(matches!(
            enforce_task_owner(flow_id, Some("machine-a"), "machine-b", "trigger".into(), &sender),
            Err(WorkspaceError::TaskNotOwned)
        ));
        let (queued_flow, queued_trigger) = receiver.try_recv().unwrap();
        assert_eq!(queued_flow, flow_id);
        assert_eq!(queued_trigger, "trigger");
        assert!(enforce_task_owner(flow_id, Some("machine-a"), "machine-a", "trigger".into(), &sender).is_ok());
        assert!(receiver.try_recv().is_err());
    }

    #[tokio::test]
    async fn landing_worker_startup_covers_authorized_controller_with_machine() {
        use std::sync::Arc;
        use std::time::Duration;

        use aves::auth::{Jwt, MachineIssuerId};
        use aves::bus::BusRpcContext;
        use aves::machine::messages::{MachineRequest, MachineRequestPayload, MachineResponse};
        use aves::machine::{
            ContentEnvelope, ContentHash, ContentRoot, MachineDomain, MachineInventory, MachineRecord, MachineStatus,
            OnlineState, PeerAvailability,
        };
        use aves::utils::test_support::MockBus;
        use serde_json::json;

        use super::super::publish::PublishedRecord;
        use crate::project::delegation::DelegationManifest;

        let temp = TempDir::new().unwrap();
        apply_all_migrations(temp.path()).await.unwrap();
        let flow = FlowId(Uuid::new_v4());
        let execution = FlowExecutionId(Uuid::new_v4());
        let controller = MachineIssuerId::from(iroh::SecretKey::from_bytes(&[1; 32]).public());
        let executor = MachineIssuerId::from(iroh::SecretKey::from_bytes(&[2; 32]).public());
        let graph = json!({"version": 1, "root": {"type": "Leaf", "node": {
            "node_kind": "EchoNode", "id": Uuid::new_v4(), "label": "echo",
            "constraints": {"runtime": {}, "capabilities": []},
            "data_space": {"code_paths": [], "state_paths": []},
            "configuration": {}, "inputs": [], "outputs": []
        }}});
        let manifest = DelegationManifest {
            project_id: "project".into(),
            controller: controller.clone(),
            executor: executor.clone(),
            flow_id: flow,
            base_commit: "a".repeat(40),
            definition: FlowDefinition {
                flow_id: flow,
                name: "flow".into(),
                revision: 1,
                graph: serde_json::from_value(graph).unwrap(),
                blackboard_defaults: json!({}),
                editor_metadata: json!({}),
                automatic_enabled: true,
                workspace_mappings: Vec::new(),
            },
            interactive_launch: None,
            interactive_subject: None,
            session_name: None,
            transfer_grants: Vec::new(),
        };
        let ciphertext = b"ciphertext".to_vec();
        let hash = blake3::hash(&ciphertext).into();
        let producer = ContentEnvelope {
            signer: executor.clone(),
            recipient: executor.clone(),
            ciphertext_hash: ContentHash(hash),
            encapsulated_key: [0; 32],
            wrapped_key: vec![0; 48],
            signature: [0; 64],
        };
        let descriptor = PublishedRecord {
            root: ContentRoot::Raw(hash),
            execution_id: execution,
            format_version: 6,
            envelopes: vec![producer],
        };
        let db = open_local_db(temp.path()).await.unwrap();
        let connection = connect_database(&db).await.unwrap();
        connection.execute("INSERT INTO job_records (execution_id, flow_id, record_location, landing_marker, landing_phase, captured_project_id, publication_descriptor_json) VALUES (?1, ?2, '', 1, 'done', 'project', ?3)",
            (execution.to_string(), flow.to_string(), serde_json::to_string(&descriptor).unwrap())).await.unwrap();
        connection
            .execute(
                "INSERT INTO project_delegations (id, manifest, phase, execution_id) VALUES (?1, ?2, 'landed', ?3)",
                (
                    Uuid::new_v4().to_string(),
                    serde_json::to_string(&manifest).unwrap(),
                    serde_json::to_string(&execution).unwrap(),
                ),
            )
            .await
            .unwrap();
        let status = MachineStatus {
            inventory: MachineInventory {
                local: MachineRecord {
                    machine_key: executor.to_string(),
                    name: "executor".into(),
                },
            },
            transport_identity: executor.clone(),
            peers: PeerAvailability {
                admitted_remote_machines: vec![controller.to_string()],
                online: OnlineState::Unavailable,
            },
        };
        let (sender, mut bus) = MockBus::new(4);
        let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("fixture".into()));
        let (tx, rx) = tokio::sync::mpsc::channel(1);
        let hook = Arc::new(YachWorkspaceHook::new(temp.path().to_path_buf(), settings()));
        let worker = tokio::spawn(super::run_landing_worker(hook, rx, context, temp.path().to_path_buf()));
        let wait = Duration::from_secs(5);
        let request = bus
            .expect_request::<MachineDomain, MachineRequest>(wait)
            .await;
        assert!(matches!(request.payload, MachineRequestPayload::ReadMachineStatus {}));
        request
            .reply_to
            .send(Ok(MachineResponse::MachineStatus { status: status.clone() }))
            .unwrap();
        let request = bus
            .expect_request::<MachineDomain, MachineRequest>(wait)
            .await;
        assert!(matches!(request.payload, MachineRequestPayload::ReadContent { .. }));
        request
            .reply_to
            .send(Ok(MachineResponse::ContentBytes { bytes: ciphertext }))
            .unwrap();
        let request = bus
            .expect_request::<MachineDomain, MachineRequest>(wait)
            .await;
        let MachineRequestPayload::AddContentRecipient { mut content, recipient } = request.payload else {
            panic!("expected recipient addition")
        };
        assert_eq!(recipient, controller);
        content.envelopes.push(ContentEnvelope {
            signer: executor.clone(),
            recipient: controller.clone(),
            ciphertext_hash: ContentHash(hash),
            encapsulated_key: [1; 32],
            wrapped_key: vec![1; 48],
            signature: [1; 64],
        });
        request
            .reply_to
            .send(Ok(MachineResponse::ContentEncrypted { content }))
            .unwrap();
        let request = bus
            .expect_request::<MachineDomain, MachineRequest>(wait)
            .await;
        assert!(matches!(
            request.payload,
            MachineRequestPayload::ReadContentRecipients { .. }
        ));
        request
            .reply_to
            .send(Ok(MachineResponse::ContentRecipients {
                recipients: vec![executor.clone(), controller.clone()],
            }))
            .unwrap();
        let request = bus
            .expect_request::<MachineDomain, MachineRequest>(wait)
            .await;
        assert!(matches!(request.payload, MachineRequestPayload::ReadMachineStatus {}));
        request
            .reply_to
            .send(Ok(MachineResponse::MachineStatus { status }))
            .unwrap();
        drop(tx);
        tokio::time::timeout(wait, worker).await.unwrap().unwrap();
        let mut rows = connection
            .query(
                "SELECT issued FROM job_record_coverage WHERE execution_id = ?1 AND recipient = ?2",
                (execution.to_string(), controller.to_string()),
            )
            .await
            .unwrap();
        assert_eq!(rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(), 1);
    }

    struct CacheFixture {
        temp: TempDir,
        source: PathBuf,
        root: PathBuf,
        archive: PathBuf,
        execution: FlowExecutionId,
        cache: ExecutionCache,
    }

    impl CacheFixture {
        fn new() -> Self {
            let temp = TempDir::new().unwrap();
            let source = temp.path().join("source");
            let root = temp.path().join("root");
            fs::create_dir(&source).unwrap();
            fs::create_dir(&root).unwrap();
            fs::write(source.join("existing"), b"original").unwrap();
            let execution = FlowExecutionId(Uuid::new_v4());
            let archive = temp.path().join("work").join(execution.to_string());
            fs::create_dir_all(&archive).unwrap();
            let mapping = CacheMapping {
                id: "cache-one".into(),
                label: "cache".into(),
                source: source.to_str().unwrap().into(),
                authorized_source: source.canonicalize().unwrap().to_str().unwrap().into(),
                destination: "build/cache".into(),
                mode: CacheMode::Copy,
            };
            let cache = materialize_caches(&root, vec![mapping]).unwrap().remove(0);
            Self {
                temp,
                source,
                root,
                archive,
                execution,
                cache,
            }
        }

        fn archive(&self) -> ExecutionCache {
            let mut cache = self.cache.clone();
            archive_cache(&self.root, &self.archive, &cache).unwrap();
            cache.landing_status = Some(CacheLandingStatus::Archived);
            cache
        }
    }

    #[test]
    fn copy_back_with_authorized_source_succeeds() {
        let fixture = CacheFixture::new();
        fs::write(fixture.root.join("build/cache/existing"), b"updated").unwrap();
        let archived = fixture.archive();
        assert_eq!(
            copy_back_cache(&fixture.archive, &archived).unwrap(),
            CacheLandingStatus::Mapped
        );
        assert_eq!(fs::read(fixture.source.join("existing")).unwrap(), b"updated");
    }

    #[test]
    fn landing_copies_modified_file_back_to_source() {
        let fixture = CacheFixture::new();
        fs::write(fixture.root.join("build/cache/existing"), b"updated").unwrap();
        let archived = fixture.archive();
        let result = copy_back_caches(&fixture.archive, vec![archived]).remove(0);
        assert_eq!(result.landing_status, Some(CacheLandingStatus::Mapped));
        assert_eq!(fs::read(fixture.source.join("existing")).unwrap(), b"updated");
        assert_eq!(
            fs::read(fixture.archive.join("caches/cache-one/existing")).unwrap(),
            b"updated"
        );
    }

    #[test]
    fn landing_overwrites_changed_source_from_archive() {
        let fixture = CacheFixture::new();
        fs::write(fixture.root.join("build/cache/existing"), b"workspace").unwrap();
        let archived = fixture.archive();
        fs::write(fixture.source.join("existing"), b"user change").unwrap();
        let result = copy_back_caches(&fixture.archive, vec![archived]).remove(0);
        assert_eq!(result.landing_status, Some(CacheLandingStatus::Mapped));
        assert_eq!(fs::read(fixture.source.join("existing")).unwrap(), b"workspace");
        assert_eq!(
            fs::read(fixture.archive.join("caches/cache-one/existing")).unwrap(),
            b"workspace"
        );
        let manifest: Vec<ExecutionCache> =
            serde_json::from_slice(&fs::read(fixture.archive.join("caches.json")).unwrap()).unwrap();
        assert_eq!(manifest[0].landing_status, Some(CacheLandingStatus::Mapped));
    }

    #[test]
    fn landing_records_a_missing_source_directory() {
        let fixture = CacheFixture::new();
        let archived = fixture.archive();
        fs::remove_dir_all(&fixture.source).unwrap();
        let result = copy_back_caches(&fixture.archive, vec![archived]).remove(0);
        assert_eq!(result.landing_status, Some(CacheLandingStatus::SourceGone));
        assert_eq!(
            fs::read(fixture.archive.join("caches/cache-one/existing")).unwrap(),
            b"original"
        );
    }

    #[test]
    fn landing_publishes_new_files_and_overwrites_collisions() {
        let fixture = CacheFixture::new();
        fs::write(fixture.root.join("build/cache/new"), b"generated").unwrap();
        let archived = fixture.archive();
        let result = copy_back_caches(&fixture.archive, vec![archived]).remove(0);
        assert_eq!(result.landing_status, Some(CacheLandingStatus::Mapped));
        assert_eq!(fs::read(fixture.source.join("new")).unwrap(), b"generated");

        let other = CacheFixture::new();
        fs::write(other.root.join("build/cache/new"), b"generated").unwrap();
        let archived = other.archive();
        fs::write(other.source.join("new"), b"user file").unwrap();
        let result = copy_back_caches(&other.archive, vec![archived]).remove(0);
        assert_eq!(result.landing_status, Some(CacheLandingStatus::Mapped));
        assert_eq!(fs::read(other.source.join("new")).unwrap(), b"generated");
    }

    #[test]
    fn copied_back_cache_restores_from_recorded_archive() {
        let fixture = CacheFixture::new();
        fs::write(fixture.root.join("build/cache/existing"), b"updated").unwrap();
        fs::write(fixture.root.join("build/cache/new"), b"new bytes").unwrap();
        let archived = fixture.archive();
        let result = copy_back_caches(&fixture.archive, vec![archived]).remove(0);
        assert_eq!(result.landing_status, Some(CacheLandingStatus::Mapped));
        assert_eq!(fs::read(fixture.source.join("existing")).unwrap(), b"updated");
        assert_eq!(fs::read(fixture.source.join("new")).unwrap(), b"new bytes");

        let restored_root = fixture.temp.path().join("restored");
        fs::create_dir(&restored_root).unwrap();
        let restored = restore_recorded_cache(
            &restored_root,
            fixture.temp.path(),
            fixture.execution,
            fixture.cache.clone(),
        )
        .unwrap();
        assert!(restored.applied);
        assert_eq!(
            fs::read(restored_root.join("build/cache/existing")).unwrap(),
            b"updated"
        );
        assert_eq!(fs::read(restored_root.join("build/cache/new")).unwrap(), b"new bytes");
    }

    #[test]
    fn changed_mapping_does_not_restore_another_mapping_archive() {
        let fixture = CacheFixture::new();
        fixture.archive();
        let root = fixture.temp.path().join("changed-root");
        fs::create_dir(&root).unwrap();
        let mut cache = fixture.cache.clone();
        cache.mapping.destination = "different".into();
        let result = restore_recorded_cache(&root, fixture.temp.path(), fixture.execution, cache).unwrap();
        assert!(!result.applied);
        assert_eq!(result.landing_status, Some(CacheLandingStatus::Failed));
        assert!(!root.join("different").exists());
    }

    #[tokio::test]
    async fn recorded_takeoff_does_not_restore_removed_or_changed_mappings() {
        let (temp, project_root, context, hook, _) = workspace_fixture().await;
        let source = temp.path().join("cache-source");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("file"), b"cache data").unwrap();
        let mapping = CacheMapping {
            id: "changed".into(),
            label: "cache".into(),
            source: source.to_str().unwrap().into(),
            authorized_source: source.canonicalize().unwrap().to_str().unwrap().into(),
            destination: "changed-cache".into(),
            mode: CacheMode::Copy,
        };
        let mut removed = mapping.clone();
        removed.id = "removed".into();
        removed.destination = "removed-cache".into();
        let prior_caches = materialize_caches(&context.execution_root, vec![mapping.clone(), removed]).unwrap();
        let roots = RootStore::new(temp.path());
        let mut prior = load_execution_root(temp.path(), context.execution_id)
            .await
            .unwrap();
        prior.caches = prior_caches.clone();
        roots.save(&prior).await.unwrap();
        let archive = temp
            .path()
            .join("work")
            .join(context.execution_id.to_string());
        fs::create_dir_all(&archive).unwrap();
        let archived = archive_caches(&context.execution_root, &archive, prior_caches);
        assert!(
            archived
                .iter()
                .all(|cache| cache.landing_status == Some(CacheLandingStatus::Archived))
        );

        let db = open_local_db(temp.path()).await.unwrap();
        let connection = connect_database(&db).await.unwrap();
        connection
            .execute(
                "INSERT INTO projects (id, name, created_at) VALUES (?1, ?2, ?3)",
                ("project-test", "Project", 1_i64),
            )
            .await
            .unwrap();
        connection
            .execute(
                "INSERT INTO project_local_bindings (project_id, root_path) VALUES (?1, ?2)",
                ("project-test", project_root.to_str().unwrap()),
            )
            .await
            .unwrap();
        connection.execute(
            "INSERT INTO project_caches (id, project_id, label, source, authorized_source, destination, mode) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            ("changed", "project-test", "cache", mapping.source.as_str(), mapping.authorized_source.as_str(), "new-destination", "copy"),
        ).await.unwrap();
        let next = FlowAppHookContext {
            execution_id: FlowExecutionId(Uuid::new_v4()),
            flow_id: FlowId(Uuid::new_v4()),
            definition_revision: 1,
            execution_root: temp.path().join("next-root"),
            invocation_kind: FlowInvocationKind::Manual,
        };
        fs::create_dir(&next.execution_root).unwrap();
        WorkspaceIntent::save(
            temp.path(),
            WorkspaceIntent {
                flow_id: next.flow_id,
                project_id: Some(ProjectId("project-test".into())),
                source: WorkspaceIntentSource::RecordedRoot {
                    reference: prior.root_id,
                },
                scope: None,
                agent_identity: None,
                team: None,
                cancel_mode: WorkspaceCancelMode::Discard,
                owner: None,
                controller: None,
                review_parent: None,
            },
        )
        .await
        .unwrap();
        hook.takeoff(takeoff_context(&next)).await.unwrap();
        let result = load_execution_root(temp.path(), next.execution_id)
            .await
            .unwrap();
        assert_eq!(result.caches.len(), 1);
        assert_eq!(result.caches[0].mapping.id, "changed");
        assert!(!result.caches[0].applied);
        assert_eq!(result.caches[0].landing_status, Some(CacheLandingStatus::Failed));
        assert!(!next.execution_root.join("changed-cache").exists());
        assert!(!next.execution_root.join("new-destination").exists());
        assert!(!next.execution_root.join("removed-cache").exists());
        assert_eq!(fs::read(archive.join("caches/removed/file")).unwrap(), b"cache data");
    }

    #[test]
    fn copy_cache_materializes_files_and_records_missing_source() {
        let temp = TempDir::new().unwrap();
        let source = temp.path().join("source");
        let root = temp.path().join("root");
        fs::create_dir_all(source.join("nested")).unwrap();
        fs::create_dir(&root).unwrap();
        fs::write(source.join("nested/file"), b"cache content").unwrap();
        let mapping = CacheMapping {
            id: "one".into(),
            label: "cache".into(),
            source: source.to_str().unwrap().into(),
            authorized_source: source.canonicalize().unwrap().to_str().unwrap().into(),
            destination: "build/cache".into(),
            mode: CacheMode::Copy,
        };
        let result = materialize_caches(&root, vec![mapping.clone()]).unwrap();
        assert!(result[0].applied);
        assert_eq!(
            fs::read(root.join("build/cache/nested/file")).unwrap(),
            b"cache content"
        );
        fs::remove_dir_all(source).unwrap();
        let cold = materialize_caches(&root, vec![mapping]).unwrap();
        assert!(!cold[0].applied);
    }

    #[cfg(unix)]
    #[test]
    fn copy_cache_rejects_symlinks() {
        let temp = TempDir::new().unwrap();
        let source = temp.path().join("source");
        let root = temp.path().join("root");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&root).unwrap();
        symlink("/etc", source.join("escape")).unwrap();
        let mapping = CacheMapping {
            id: "one".into(),
            label: "cache".into(),
            source: source.to_str().unwrap().into(),
            authorized_source: source.canonicalize().unwrap().to_str().unwrap().into(),
            destination: "cache".into(),
            mode: CacheMode::Copy,
        };
        assert!(materialize_caches(&root, vec![mapping]).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn copy_source_acquisition_rejects_replaced_root_and_ancestor() {
        let temp = TempDir::new().unwrap();
        let parent = temp.path().join("parent");
        let source = parent.join("source");
        let outside = temp.path().join("outside");
        fs::create_dir_all(&source).unwrap();
        fs::create_dir(&outside).unwrap();
        let mapping = CacheMapping {
            id: "one".into(),
            label: "cache".into(),
            source: source.to_str().unwrap().into(),
            authorized_source: source.canonicalize().unwrap().to_str().unwrap().into(),
            destination: "cache".into(),
            mode: CacheMode::Copy,
        };
        let authorized = authorized_source(&mapping).unwrap().unwrap();
        fs::rename(&source, parent.join("original")).unwrap();
        symlink(&outside, &source).unwrap();
        assert!(open_authorized_cache(&authorized).is_err());
        fs::remove_file(&source).unwrap();
        fs::rename(parent.join("original"), &source).unwrap();
        fs::rename(&parent, temp.path().join("original-parent")).unwrap();
        symlink(&outside, &parent).unwrap();
        assert!(open_authorized_cache(&authorized).is_err());
    }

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

    async fn respond_machine_status(bus: &mut aves::utils::test_support::MockBus) -> aves::auth::MachineIssuerId {
        use aves::machine::messages::{MachineRequest, MachineRequestPayload, MachineResponse};
        use aves::machine::{
            MachineDomain, MachineInventory, MachineRecord, MachineStatus, OnlineState, PeerAvailability,
        };

        let machine = aves::auth::MachineIssuerId::from(iroh::SecretKey::from_bytes(&[7; 32]).public());
        let request = bus
            .expect_request::<MachineDomain, MachineRequest>(std::time::Duration::from_secs(5))
            .await;
        assert!(matches!(request.payload, MachineRequestPayload::ReadMachineStatus {}));
        request
            .reply_to
            .send(Ok(MachineResponse::MachineStatus {
                status: MachineStatus {
                    inventory: MachineInventory {
                        local: MachineRecord {
                            machine_key: machine.to_string(),
                            name: "fixture".into(),
                        },
                    },
                    transport_identity: machine.clone(),
                    peers: PeerAvailability {
                        admitted_remote_machines: Vec::new(),
                        online: OnlineState::Unavailable,
                    },
                },
            }))
            .unwrap();
        machine
    }

    fn producer_envelope(machine: aves::auth::MachineIssuerId, ciphertext: &[u8]) -> aves::machine::ContentEnvelope {
        aves::machine::ContentEnvelope {
            signer: machine.clone(),
            recipient: machine,
            ciphertext_hash: aves::machine::ContentHash(blake3::hash(ciphertext).into()),
            encapsulated_key: [0; 32],
            wrapped_key: vec![0; 48],
            signature: [0; 64],
        }
    }

    async fn respond_failed_publication(
        bus: &mut aves::utils::test_support::MockBus,
        execution: FlowExecutionId,
        ciphertext: &[u8],
        check_import: bool,
    ) {
        use aves::machine::messages::{MachineRequest, MachineRequestPayload, MachineResponse};
        use aves::machine::{EncryptedContent, MachineDomain, MachineError};
        use std::time::Duration;

        let recipient = respond_machine_status(bus).await;
        let request = bus
            .expect_request::<MachineDomain, MachineRequest>(Duration::from_secs(5))
            .await;
        assert!(
            matches!(&request.payload, MachineRequestPayload::EncryptContent { recipients, .. } if recipients == &vec![recipient.clone()])
        );
        request
            .reply_to
            .send(Ok(MachineResponse::ContentEncrypted {
                content: EncryptedContent {
                    execution_id: execution.to_string(),
                    format_version: 6,
                    ciphertext: ciphertext.to_vec(),
                    envelopes: vec![producer_envelope(recipient, ciphertext)],
                },
            }))
            .unwrap();
        let request = bus
            .expect_request::<MachineDomain, MachineRequest>(Duration::from_secs(5))
            .await;
        if check_import {
            assert!(matches!(request.payload, MachineRequestPayload::ImportContent { .. }));
        }
        request
            .reply_to
            .send(Err(MachineError::ContentUnavailable))
            .unwrap();
    }

    async fn respond_prepared_import(bus: &mut aves::utils::test_support::MockBus, ciphertext: &[u8], message: &str) {
        use aves::machine::messages::{MachineRequest, MachineRequestPayload, MachineResponse};
        use aves::machine::{ContentRoot, MachineDomain};
        use std::time::Duration;

        respond_machine_status(bus).await;
        let request = bus
            .expect_request::<MachineDomain, MachineRequest>(Duration::from_secs(5))
            .await;
        match request.payload {
            MachineRequestPayload::ImportContent { bytes, .. } => assert_eq!(bytes, ciphertext),
            _ => panic!("{message}"),
        }
        request
            .reply_to
            .send(Ok(MachineResponse::ContentImported {
                root: ContentRoot::Raw(blake3::hash(ciphertext).into()),
            }))
            .unwrap();
    }

    fn start_test_landing_worker(
        hook: std::sync::Arc<YachWorkspaceHook>,
        config_dir: &Path,
    ) -> (aves::utils::test_support::MockBus, tokio::task::JoinHandle<()>) {
        use aves::auth::Jwt;
        use aves::bus::BusRpcContext;
        use aves::utils::test_support::MockBus;

        let (sender, receiver) = tokio::sync::mpsc::channel(4);
        hook.set_landing_handoff(sender);
        let (sender, bus) = MockBus::new(4);
        let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("fixture".into()));
        let worker = tokio::spawn(super::run_landing_worker(
            hook,
            receiver,
            context,
            config_dir.to_path_buf(),
        ));
        (bus, worker)
    }

    #[tokio::test]
    async fn landing_refuses_a_recorded_project_root_before_discard() {
        use super::super::landing::{self, FrozenDiscard};
        use super::super::record::{CaptureAbsentReason, LandingCapture};
        use super::super::roots::{RootAssemblyRecord, RootKind};

        let temp = TempDir::new().unwrap();
        apply_all_migrations(temp.path()).await.unwrap();
        let project_root = temp.path().join("project");
        fs::create_dir(&project_root).unwrap();
        fs::create_dir(project_root.join(".jj")).unwrap();
        let flow = FlowId(Uuid::new_v4());
        let execution = FlowExecutionId(Uuid::new_v4());
        WorkspaceIntent::save(
            temp.path(),
            WorkspaceIntent {
                flow_id: flow,
                project_id: None,
                source: WorkspaceIntentSource::Project {
                    root: HandedOverProjectRoot::new(&project_root).unwrap(),
                },
                scope: None,
                agent_identity: None,
                team: None,
                cancel_mode: WorkspaceCancelMode::Discard,
                owner: None,
                controller: None,
                review_parent: None,
            },
        )
        .await
        .unwrap();
        RootStore::new(temp.path())
            .save(&RootAssemblyRecord {
                root_id: "root".into(),
                execution_id: execution,
                flow_id: flow,
                kind: RootKind::FreshCheckout,
                project_root: project_root.clone(),
                mount_point: project_root.clone(),
                commit_id: "commit".into(),
                scope: Vec::new(),
                caches: Vec::new(),
            })
            .await
            .unwrap();
        landing::begin(temp.path(), flow, execution).await.unwrap();
        landing::decide(
            temp.path(),
            execution,
            LandingOutcome::Discarded,
            Some(FrozenDiscard {
                discarded_at: 100,
                deadline: i64::MAX,
            }),
        )
        .await
        .unwrap();
        landing::freeze_capture(
            temp.path(),
            execution,
            &LandingCapture::Absent {
                reason: CaptureAbsentReason::NoTicketAssociation,
            },
        )
        .await
        .unwrap();
        let hook = YachWorkspaceHook::new(temp.path().to_path_buf(), settings());
        assert!(matches!(
            hook.decide_landing(
                &aves::bus::BusRpcContext::unavailable(),
                execution,
                LandingOutcome::Discarded
            )
            .await,
            Err(WorkspaceError::JobRecordPathInvalid)
        ));
        assert!(project_root.join(".jj").is_dir());
    }

    async fn discarded_landing_fixture() -> (TempDir, FlowId, FlowExecutionId, PathBuf) {
        use super::super::landing::{self, FrozenDiscard};
        use super::super::roots::{RootAssemblyRecord, RootKind};
        use serde_json::json;

        let temp = TempDir::new().unwrap();
        apply_all_migrations(temp.path()).await.unwrap();
        let flow = FlowId(Uuid::new_v4());
        let execution = FlowExecutionId(Uuid::new_v4());
        let project_root = temp.path().join("project");
        let execution_root = temp.path().join("run");
        fs::create_dir(&project_root).unwrap();
        fs::create_dir(&execution_root).unwrap();
        WorkspaceIntent::save(
            temp.path(),
            WorkspaceIntent {
                flow_id: flow,
                project_id: None,
                source: WorkspaceIntentSource::RecordedRoot {
                    reference: "fixture".into(),
                },
                scope: None,
                agent_identity: None,
                team: None,
                cancel_mode: WorkspaceCancelMode::Discard,
                owner: None,
                controller: None,
                review_parent: None,
            },
        )
        .await
        .unwrap();
        RootStore::new(temp.path())
            .save(&RootAssemblyRecord {
                root_id: "root".into(),
                execution_id: execution,
                flow_id: flow,
                kind: RootKind::FreshCheckout,
                project_root,
                mount_point: execution_root.clone(),
                commit_id: "commit".into(),
                scope: Vec::new(),
                caches: Vec::new(),
            })
            .await
            .unwrap();
        fs::create_dir(execution_root.join(".jj")).unwrap();
        landing::begin(temp.path(), flow, execution).await.unwrap();
        landing::decide(
            temp.path(),
            execution,
            LandingOutcome::Discarded,
            Some(FrozenDiscard {
                discarded_at: 100,
                deadline: i64::MAX,
            }),
        )
        .await
        .unwrap();
        let db = open_local_db(temp.path()).await.unwrap();
        let connection = connect_database(&db).await.unwrap();
        connection.execute(
            "INSERT INTO workspace_finished_evidence (execution_id, flow_id, status_json, correlations_json) VALUES (?1, ?2, ?3, ?4)",
            (execution.to_string(), flow.to_string(), serde_json::to_string(&FlowExecutionStatus::Failed).unwrap(), "[]"),
        ).await.unwrap();
        connection
            .execute(
                "INSERT INTO projects (id, name, created_at) VALUES ('project-1', 'Project', 1)",
                (),
            )
            .await
            .unwrap();
        connection
            .execute(
                "INSERT INTO project_local_bindings (project_id, root_path) VALUES ('project-1', '.')",
                (),
            )
            .await
            .unwrap();
        connection.execute(
            "INSERT INTO project_slot_definitions (project_id, name, schema_json) VALUES ('project-1', 'issue', ?1)",
            (json!({"type": "string"}).to_string(),),
        ).await.unwrap();
        let tab = json!({"page": "original", "flyover": null});
        let scripts = json!({"version": 3, "flows": tab, "river": tab, "context": tab});
        connection
            .execute(
                "INSERT INTO project_canvas_scripts (owner_key, scripts_json) VALUES ('project-1', ?1)",
                (scripts.to_string(),),
            )
            .await
            .unwrap();
        (temp, flow, execution, execution_root)
    }

    fn assert_discarded_parquet(parquet: &Path) {
        use super::super::record::read_columns;
        use serde_json::json;

        let columns = read_columns(parquet, "yach.job_record.schema_version").unwrap();
        assert_eq!(columns.columns["outcome"], vec![Some("Failed".into())]);
        assert_eq!(columns.columns["project_schema_version"], vec![Some("2".into())]);
        let schemas: serde_json::Value =
            serde_json::from_str(columns.columns["slot_schemas"][0].as_ref().unwrap()).unwrap();
        assert_eq!(schemas, json!({"issue": {"type": "string"}}));
        assert_eq!(
            columns.columns["ticket_values"],
            vec![Some("{\"issue\":\"original\"}".into())]
        );
        let saved_scripts: serde_json::Value =
            serde_json::from_str(columns.columns["canvas_scripts"][0].as_ref().unwrap()).unwrap();
        assert_eq!(saved_scripts["flows"]["page"], "original");
        assert_eq!(
            columns.columns["slot_schemas"],
            vec![Some("{\"issue\":{\"type\":\"string\"}}".into())]
        );
        assert_eq!(columns.columns["work_state_id"], vec![None]);
    }

    #[tokio::test]
    async fn discarded_worker_prepares_frozen_record_and_reuses_ciphertext_after_import_failure() {
        use super::super::landing;
        use super::super::record::{LandingCapture, hex_id};
        use crate::ticket::{TicketRequestPayload, TicketResponse, test_service_channel};
        use aves::runtime::ServiceReader;
        use serde_json::json;
        use std::time::Duration;

        let (temp, flow, execution, execution_root) = discarded_landing_fixture().await;
        let db = open_local_db(temp.path()).await.unwrap();
        let connection = connect_database(&db).await.unwrap();
        let hook = std::sync::Arc::new(YachWorkspaceHook::new(temp.path().to_path_buf(), settings()));
        let (ticket_service, mut ticket_requests) = test_service_channel();
        hook.set_ticket_reader(ServiceReader::from_published_test_service(ticket_service));
        let (mut bus, worker) = start_test_landing_worker(hook.clone(), temp.path());
        let first = hook.hand_off_landing(execution, LandingOutcome::Discarded);
        let ciphertext = b"immutable-ciphertext".to_vec();
        let respond = async {
            let request = tokio::time::timeout(Duration::from_secs(5), ticket_requests.recv())
                .await
                .unwrap()
                .unwrap();
            assert!(
                matches!(request.payload, TicketRequestPayload::CaptureLanding { flow_id, execution_id } if flow_id == flow && execution_id == execution)
            );
            request.reply_to.send(Ok(TicketResponse::LandingCaptured {
                capture: Some(serde_json::from_value(json!({
                    "ticket_id": "ticket-1", "project_id": "project-1", "stage_number": 1, "values": {"issue": "original"},
                    "ticket": {"id":"ticket-1", "projectId":"project-1", "title":"Fixture", "state":"active", "currentStage":1, "entries":[]}
                })).unwrap()),
            })).unwrap();
            respond_failed_publication(&mut bus, execution, &ciphertext, true).await;
        };
        let (result, ()) = tokio::time::timeout(Duration::from_secs(10), async { tokio::join!(first, respond) })
            .await
            .unwrap();
        assert!(matches!(result, Err(WorkspaceError::PublishMachine(_))));
        assert!(execution_root.join(".jj").is_dir());
        let frozen_first = landing::frozen_record(temp.path(), flow, execution)
            .await
            .unwrap();
        let actual_scripts = match frozen_first.capture.as_ref().unwrap() {
            LandingCapture::Captured {
                scripts: Some(scripts), ..
            } => (**scripts).clone(),
            _ => panic!("landing must capture the project scripts"),
        };
        let capture = LandingCapture::Captured {
            stage_ref: None,
            project_id: Some("project-1".into()),
            ticket_id: Some("ticket-1".into()),
            stage_number: Some(1),
            schema_version_id: Some(2),
            ticket_shape: match frozen_first.capture.as_ref().unwrap() {
                LandingCapture::Captured { ticket_shape, .. } => ticket_shape.clone(),
                _ => None,
            },
            scripts: Some(Box::new(actual_scripts)),
            schemas: Box::new(json!({"issue": {"type": "string"}})),
            values: Box::new(json!({"issue": "original"})),
        };
        assert_eq!(frozen_first.capture.as_ref(), Some(&capture));
        connection.execute("UPDATE project_slot_definitions SET schema_json = '{\"type\":\"number\"}' WHERE project_id = 'project-1'", ()).await.unwrap();
        connection
            .execute("DELETE FROM project_canvas_scripts WHERE owner_key = 'project-1'", ())
            .await
            .unwrap();
        let retry = hook.hand_off_landing(execution, LandingOutcome::Discarded);
        let respond = respond_prepared_import(
            &mut bus,
            &ciphertext,
            "retry must import the prepared ciphertext without encrypting",
        );
        let (result, ()) = tokio::time::timeout(Duration::from_secs(10), async { tokio::join!(retry, respond) })
            .await
            .unwrap();
        assert!(result.is_ok());
        assert!(!execution_root.join(".jj").exists());
        let frozen = landing::frozen_record(temp.path(), flow, execution)
            .await
            .unwrap();
        assert_eq!(frozen.capture, Some(capture));
        let descriptor = frozen.descriptor.unwrap();
        assert!(frozen.record.unwrap().work.is_none());
        assert!(ticket_requests.try_recv().is_err());
        let parquet = temp
            .path()
            .join("job_records")
            .join([hex_id(&execution.to_string()).as_str(), ".parquet"].concat());
        let prepared = fs::read(parquet.with_extension("prepared.json")).unwrap();
        assert_discarded_parquet(&parquet);
        assert!(
            tokio::time::timeout(
                Duration::from_secs(5),
                hook.hand_off_landing(execution, LandingOutcome::Discarded)
            )
            .await
            .unwrap()
            .is_ok()
        );
        assert!(ticket_requests.try_recv().is_err());
        assert_eq!(fs::read(parquet.with_extension("prepared.json")).unwrap(), prepared);
        assert_eq!(
            landing::frozen_record(temp.path(), flow, execution)
                .await
                .unwrap()
                .descriptor,
            Some(descriptor)
        );
        let mut rows = connection.query("SELECT landing_phase, landing_result_json, publication_descriptor_json FROM job_records WHERE execution_id = ?1", (execution.to_string(),)).await.unwrap();
        let row = rows.next().await.unwrap().unwrap();
        assert_eq!(row.get::<String>(0).unwrap(), "done");
        let result: serde_json::Value = serde_json::from_str(&row.get::<String>(1).unwrap()).unwrap();
        assert_eq!(result["execution_id"], execution.to_string());
        assert!(row.get::<Option<String>>(2).unwrap().is_some());
        drop(rows);
        connection.execute("UPDATE job_records SET landing_capture_json = NULL, landing_record_json = NULL, publication_descriptor_json = NULL, record_location = '', discard_retention_deadline = 1 WHERE execution_id = ?1", (execution.to_string(),)).await.unwrap();
        assert!(
            hook.hand_off_landing(execution, LandingOutcome::Discarded)
                .await
                .is_ok()
        );
        assert!(matches!(
            hook.hand_off_landing(execution, LandingOutcome::Accepted)
                .await,
            Err(WorkspaceError::LandingDecisionFrozen)
        ));
        let expired = landing::frozen_record(temp.path(), flow, execution)
            .await
            .unwrap();
        assert!(expired.capture.is_none() && expired.record.is_none() && expired.descriptor.is_none());
        worker.abort();
        assert!(worker.await.unwrap_err().is_cancelled());
    }

    async fn prepare_accepted_landing(
        temp: &TempDir,
        context: &FlowAppHookContext,
        hook: &YachWorkspaceHook,
    ) -> PathBuf {
        use super::super::landing;
        use super::super::record::LandingCapture;
        use serde_json::json;
        let mut intent = WorkspaceIntent::load(temp.path(), context.flow_id)
            .await
            .unwrap()
            .unwrap();
        intent.owner = Some(WorkspaceOwner {
            kind: WorkspaceOwnerKind::TicketStage,
            reference: context.flow_id.to_string(),
        });
        WorkspaceIntent::save(temp.path(), intent).await.unwrap();
        fs::write(context.execution_root.join("src/main.rs"), "accepted work\n").unwrap();
        let cache_source = temp.path().join("authorized-cache");
        fs::create_dir(&cache_source).unwrap();
        fs::write(cache_source.join("item"), "old").unwrap();
        fs::create_dir(context.execution_root.join("cache")).unwrap();
        fs::write(context.execution_root.join("cache/item"), "new").unwrap();
        let store = RootStore::new(temp.path());
        let mut root = store
            .load_execution(context.flow_id, context.execution_id)
            .await
            .unwrap()
            .unwrap();
        root.caches.push(ExecutionCache {
            mapping: CacheMapping {
                id: "cache1".into(),
                label: "fixture".into(),
                source: cache_source.to_str().unwrap().into(),
                authorized_source: cache_source.to_str().unwrap().into(),
                destination: "cache".into(),
                mode: CacheMode::Copy,
            },
            applied: true,
            landing_status: None,
        });
        store.save(&root).await.unwrap();
        hook.landing(landing_context(context, FlowExecutionStatus::Succeeded, Vec::new()))
            .await
            .unwrap();
        landing::freeze_capture(
            temp.path(),
            context.execution_id,
            &LandingCapture::Captured {
                stage_ref: Some("yach/ticket-1/1".into()),
                scripts: None,
                project_id: None,
                ticket_id: None,
                stage_number: None,
                schema_version_id: None,
                ticket_shape: None,
                schemas: Box::new(json!({})),
                values: Box::new(json!({})),
            },
        )
        .await
        .unwrap();
        cache_source
    }

    #[tokio::test]
    async fn accepted_worker_creates_stage_ref_and_copies_cache_after_publication_retry() {
        use super::super::landing;
        use std::time::Duration;

        let (temp, project_root, context, hook, initial_commit) = workspace_fixture().await;
        let original_index = fs::read(project_root.join(".git/index")).unwrap();
        let cache_source = prepare_accepted_landing(&temp, &context, &hook).await;
        let store = RootStore::new(temp.path());
        let hook = std::sync::Arc::new(hook);
        let (mut bus, worker) = start_test_landing_worker(hook.clone(), temp.path());
        let ciphertext = b"accepted-ciphertext".to_vec();
        let first = hook.hand_off_landing(context.execution_id, LandingOutcome::Accepted);
        let respond = respond_failed_publication(&mut bus, context.execution_id, &ciphertext, false);
        let (result, ()) = tokio::time::timeout(Duration::from_secs(10), async { tokio::join!(first, respond) })
            .await
            .unwrap();
        assert!(matches!(result, Err(WorkspaceError::PublishMachine(_))));
        assert_eq!(fs::read(cache_source.join("item")).unwrap(), b"old");
        assert!(
            gix::open(&project_root)
                .unwrap()
                .try_find_reference("refs/heads/yach/ticket-1/1")
                .unwrap()
                .is_none()
        );
        fs::remove_dir_all(&cache_source).unwrap();
        let retry = hook.hand_off_landing(context.execution_id, LandingOutcome::Accepted);
        let respond = respond_prepared_import(&mut bus, &ciphertext, "retry must reuse prepared ciphertext");
        let (result, ()) = tokio::time::timeout(Duration::from_secs(10), async { tokio::join!(retry, respond) })
            .await
            .unwrap();
        assert!(matches!(result, Err(WorkspaceError::WorkspaceIo { .. })));
        let repo = gix::open(&project_root).unwrap();
        assert!(
            repo.try_find_reference("refs/heads/yach/ticket-1/1")
                .unwrap()
                .is_some()
        );
        fs::create_dir(&cache_source).unwrap();
        assert!(
            tokio::time::timeout(
                Duration::from_secs(10),
                hook.hand_off_landing(context.execution_id, LandingOutcome::Accepted)
            )
            .await
            .unwrap()
            .is_ok()
        );
        assert_eq!(fs::read(cache_source.join("item")).unwrap(), b"new");
        let reference = repo.find_reference("refs/heads/yach/ticket-1/1").unwrap();
        let frozen = landing::frozen_record(temp.path(), context.flow_id, context.execution_id)
            .await
            .unwrap();
        let record = frozen.record.unwrap();
        assert_eq!(reference.id().detach().to_string(), record.work.unwrap().state);
        assert_eq!(git_head(&project_root).unwrap(), initial_commit);
        assert_eq!(fs::read(project_root.join("src/main.rs")).unwrap(), b"committed\n");
        assert_eq!(fs::read(project_root.join(".git/index")).unwrap(), original_index);
        assert!(
            hook.hand_off_landing(context.execution_id, LandingOutcome::Accepted)
                .await
                .is_ok()
        );
        assert!(matches!(
            hook.hand_off_landing(context.execution_id, LandingOutcome::Discarded)
                .await,
            Err(WorkspaceError::LandingDecisionFrozen)
        ));
        hook.release_artifacts(context.clone()).await.unwrap();
        assert!(
            store
                .load_execution(context.flow_id, context.execution_id)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            !temp
                .path()
                .join("work")
                .join(context.execution_id.to_string())
                .exists()
        );
        let db = open_local_db(temp.path()).await.unwrap();
        let connection = connect_database(&db).await.unwrap();
        connection
            .execute(
                "INSERT INTO projects (id, name, created_at) VALUES (?1, ?2, ?3)",
                ("successor-project", "Project", 1_i64),
            )
            .await
            .unwrap();
        connection
            .execute(
                "INSERT INTO project_local_bindings (project_id, root_path) VALUES (?1, ?2)",
                ("successor-project", project_root.to_str().unwrap()),
            )
            .await
            .unwrap();
        connection.execute("INSERT INTO project_caches (id, project_id, label, source, authorized_source, destination, mode) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            ("cache1", "successor-project", "fixture", cache_source.to_str().unwrap(), cache_source.to_str().unwrap(), "cache", "copy")).await.unwrap();
        fs::write(cache_source.join("item"), "source after release").unwrap();
        let next = FlowAppHookContext {
            execution_id: FlowExecutionId(Uuid::new_v4()),
            flow_id: FlowId(Uuid::new_v4()),
            definition_revision: 1,
            execution_root: temp.path().join("next-run"),
            invocation_kind: FlowInvocationKind::Manual,
        };
        fs::create_dir(&next.execution_root).unwrap();
        WorkspaceIntent::save(
            temp.path(),
            WorkspaceIntent {
                flow_id: next.flow_id,
                project_id: Some(ProjectId("successor-project".into())),
                source: WorkspaceIntentSource::RecordedLanding {
                    flow_id: context.flow_id,
                    execution_id: context.execution_id,
                },
                scope: None,
                agent_identity: None,
                team: None,
                cancel_mode: WorkspaceCancelMode::Discard,
                owner: None,
                controller: None,
                review_parent: None,
            },
        )
        .await
        .unwrap();
        hook.takeoff(takeoff_context(&next)).await.unwrap();
        assert_eq!(
            fs::read(next.execution_root.join("src/main.rs")).unwrap(),
            b"accepted work\n"
        );
        assert_eq!(
            fs::read(next.execution_root.join("cache/item")).unwrap(),
            b"source after release"
        );
        assert_eq!(git_head(&project_root).unwrap(), initial_commit);
        assert_eq!(fs::read(project_root.join(".git/index")).unwrap(), original_index);
        worker.abort();
        assert!(worker.await.unwrap_err().is_cancelled());
    }

    #[tokio::test]
    async fn accepted_non_ticket_work_keeps_execution_ref_after_release() {
        use super::super::landing;
        use super::super::record::{CaptureAbsentReason, LandingCapture, hex_id};
        use aves::auth::Jwt;
        use aves::bus::BusRpcContext;
        use aves::machine::messages::{MachineRequest, MachineRequestPayload, MachineResponse};
        use aves::machine::{ContentRoot, EncryptedContent, MachineDomain};
        use aves::utils::test_support::MockBus;
        use std::sync::Arc;
        use std::time::Duration;

        let (temp, project_root, context, hook, initial_commit) = workspace_fixture().await;
        fs::write(context.execution_root.join("src/main.rs"), "task work\n").unwrap();
        hook.landing(landing_context(&context, FlowExecutionStatus::Succeeded, Vec::new()))
            .await
            .unwrap();
        landing::freeze_capture(
            temp.path(),
            context.execution_id,
            &LandingCapture::Absent {
                reason: CaptureAbsentReason::NoTicketAssociation,
            },
        )
        .await
        .unwrap();
        let hook = Arc::new(hook);
        let (tx, rx) = tokio::sync::mpsc::channel(4);
        hook.set_landing_handoff(tx);
        let (sender, mut bus) = MockBus::new(4);
        let bus_context = BusRpcContext::authenticated(sender, Jwt::from_opaque("fixture".into()));
        let worker = tokio::spawn(super::run_landing_worker(
            hook.clone(),
            rx,
            bus_context,
            temp.path().to_path_buf(),
        ));
        let ciphertext = b"task-ciphertext".to_vec();
        let landing = hook.hand_off_landing(context.execution_id, LandingOutcome::Accepted);
        let respond = async {
            let recipient = respond_machine_status(&mut bus).await;
            let request = bus
                .expect_request::<MachineDomain, MachineRequest>(Duration::from_secs(5))
                .await;
            assert!(
                matches!(&request.payload, MachineRequestPayload::EncryptContent { recipients, .. } if recipients == &vec![recipient.clone()])
            );
            request
                .reply_to
                .send(Ok(MachineResponse::ContentEncrypted {
                    content: EncryptedContent {
                        execution_id: context.execution_id.to_string(),
                        format_version: super::DESCRIPTOR_FORMAT_VERSION,
                        ciphertext: ciphertext.clone(),
                        envelopes: vec![producer_envelope(recipient, &ciphertext)],
                    },
                }))
                .unwrap();
            let request = bus
                .expect_request::<MachineDomain, MachineRequest>(Duration::from_secs(5))
                .await;
            request
                .reply_to
                .send(Ok(MachineResponse::ContentImported {
                    root: ContentRoot::Raw(blake3::hash(&ciphertext).into()),
                }))
                .unwrap();
        };
        let (result, ()) = tokio::time::timeout(Duration::from_secs(10), async { tokio::join!(landing, respond) })
            .await
            .unwrap();
        assert!(result.is_ok());
        let record = landing::frozen_record(temp.path(), context.flow_id, context.execution_id)
            .await
            .unwrap()
            .record
            .unwrap();
        let expected = record.work.unwrap().state;
        hook.release_artifacts(context.clone()).await.unwrap();
        let reference = [
            "refs/heads/yach/commit-back/",
            &hex_id(&context.execution_id.to_string()),
        ]
        .concat();
        let repo = gix::open(&project_root).unwrap();
        assert_eq!(
            repo.find_reference(reference.as_str())
                .unwrap()
                .id()
                .detach()
                .to_string(),
            expected
        );
        assert_eq!(git_head(&project_root).unwrap(), initial_commit);
        assert!(
            !temp
                .path()
                .join("work")
                .join(context.execution_id.to_string())
                .exists()
        );
        worker.abort();
    }

    fn test_definition(flow_id: FlowId) -> FlowDefinition {
        FlowDefinition {
            flow_id,
            name: "workspace-test".to_owned(),
            revision: 1,
            graph: FlowGraphAst {
                version: 1,
                root: GraphNode::Sequence { children: Vec::new() },
            },
            blackboard_defaults: serde_json::json!({}),
            editor_metadata: serde_json::json!({}),
            automatic_enabled: false,
            workspace_mappings: Vec::new(),
        }
    }

    fn takeoff_context(context: &FlowAppHookContext) -> FlowAppTakeoffContext {
        FlowAppTakeoffContext {
            execution: context.clone(),
            definition: test_definition(context.flow_id),
            pulse: serde_json::json!({}),
        }
    }

    fn checkpoint_context(context: &FlowAppHookContext) -> FlowAppCheckpointContext {
        FlowAppCheckpointContext {
            execution: context.clone(),
            previous_entries: Default::default(),
            sequence: 1,
        }
    }

    fn restore_context(context: &FlowAppHookContext) -> FlowAppRestoreContext {
        FlowAppRestoreContext {
            execution: context.clone(),
            definition: test_definition(context.flow_id),
            workspace_checkpoint: None,
            workspace_entries: Default::default(),
            imported_workspace_root: None,
        }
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
                project_id: None,
                source: WorkspaceIntentSource::Project {
                    root: HandedOverProjectRoot::new(&project_root).unwrap(),
                },
                scope: None,
                agent_identity: None,
                team: None,
                cancel_mode: WorkspaceCancelMode::Discard,
                owner: None,
                controller: None,
                review_parent: None,
            },
        )
        .await
        .unwrap();
        let hook = YachWorkspaceHook::new(temp.path().to_path_buf(), settings());
        hook.takeoff(takeoff_context(&context)).await.unwrap();
        (temp, project_root, context, hook, project_commit)
    }

    struct LandingWorkerFixture {
        hook: std::sync::Arc<YachWorkspaceHook>,
        bus: aves::utils::test_support::MockBus,
        worker: tokio::task::JoinHandle<()>,
    }

    impl LandingWorkerFixture {
        fn new(hook: YachWorkspaceHook, config_dir: &Path) -> Self {
            use aves::auth::Jwt;
            use aves::bus::BusRpcContext;
            use aves::utils::test_support::MockBus;

            let hook = std::sync::Arc::new(hook);
            let (sender, receiver) = tokio::sync::mpsc::channel(4);
            hook.set_landing_handoff(sender);
            let (sender, bus) = MockBus::new(4);
            let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("fixture".into()));
            let worker = tokio::spawn(super::run_landing_worker(
                hook.clone(),
                receiver,
                context,
                config_dir.to_path_buf(),
            ));
            Self { hook, bus, worker }
        }

        async fn decide(
            &mut self,
            execution: FlowExecutionId,
            decision: LandingOutcome,
            first: bool,
            fail_import: bool,
        ) -> Result<(), WorkspaceError> {
            use aves::machine::messages::{MachineRequest, MachineRequestPayload, MachineResponse};
            use aves::machine::{ContentRoot, EncryptedContent, MachineDomain, MachineError};
            use std::time::Duration;

            let ciphertext = b"landing-fixture-ciphertext".to_vec();
            let decision_future = self.hook.hand_off_landing(execution, decision);
            let respond = async {
                if first && decision == LandingOutcome::Discarded {
                    use aves::config::{ConfigDomain, ConfigRequest, ConfigRequestPayload, ConfigResponse};

                    let request = self
                        .bus
                        .expect_request::<ConfigDomain, ConfigRequest>(Duration::from_secs(5))
                        .await;
                    assert!(matches!(request.payload, ConfigRequestPayload::GetConfigSection { .. }));
                    request
                        .reply_to
                        .send(Ok(ConfigResponse::ConfigSection {
                            value: serde_json::json!({"discarded_record_retention_days": 7}),
                        }))
                        .unwrap();
                }
                let recipient = respond_machine_status(&mut self.bus).await;
                if first {
                    let request = self
                        .bus
                        .expect_request::<MachineDomain, MachineRequest>(Duration::from_secs(5))
                        .await;
                    assert!(
                        matches!(&request.payload, MachineRequestPayload::EncryptContent { recipients, .. } if recipients == &vec![recipient.clone()])
                    );
                    request
                        .reply_to
                        .send(Ok(MachineResponse::ContentEncrypted {
                            content: EncryptedContent {
                                execution_id: execution.to_string(),
                                format_version: super::DESCRIPTOR_FORMAT_VERSION,
                                ciphertext: ciphertext.clone(),
                                envelopes: vec![producer_envelope(recipient, &ciphertext)],
                            },
                        }))
                        .unwrap();
                }
                let request = self
                    .bus
                    .expect_request::<MachineDomain, MachineRequest>(Duration::from_secs(5))
                    .await;
                match request.payload {
                    MachineRequestPayload::ImportContent { bytes, .. } => assert_eq!(bytes, ciphertext),
                    _ => panic!("landing must import the prepared ciphertext"),
                }
                let result = if fail_import {
                    Err(MachineError::ContentUnavailable)
                } else {
                    Ok(MachineResponse::ContentImported {
                        root: ContentRoot::Raw(blake3::hash(&ciphertext).into()),
                    })
                };
                request.reply_to.send(result).unwrap();
            };
            let (result, ()) = tokio::time::timeout(Duration::from_secs(10), async {
                tokio::join!(decision_future, respond)
            })
            .await
            .unwrap();
            result
        }
    }

    impl Drop for LandingWorkerFixture {
        fn drop(&mut self) {
            self.worker.abort();
        }
    }

    #[tokio::test]
    async fn trait_selects_and_reuses_confined_root_from_empty_context() {
        let temp = TempDir::new().unwrap();
        apply_all_migrations(temp.path()).await.unwrap();
        let project_root = temp.path().join("project");
        fs::create_dir_all(&project_root).unwrap();
        project(&project_root);
        let hook = YachWorkspaceHook::new(temp.path().to_path_buf(), settings());
        let mut context = FlowAppHookContext {
            execution_id: FlowExecutionId(Uuid::new_v4()),
            flow_id: FlowId(Uuid::new_v4()),
            definition_revision: 1,
            execution_root: PathBuf::new(),
            invocation_kind: FlowInvocationKind::Manual,
        };
        assert!(
            hook.execution_root(context.clone())
                .await
                .unwrap()
                .as_os_str()
                .is_empty()
        );
        WorkspaceIntent::save(
            temp.path(),
            WorkspaceIntent {
                flow_id: context.flow_id,
                project_id: None,
                source: WorkspaceIntentSource::Project {
                    root: HandedOverProjectRoot::new(&project_root).unwrap(),
                },
                scope: None,
                agent_identity: None,
                team: None,
                cancel_mode: WorkspaceCancelMode::Discard,
                owner: None,
                controller: None,
                review_parent: None,
            },
        )
        .await
        .unwrap();
        let selected = hook.execution_root(context.clone()).await.unwrap();
        assert_eq!(
            selected,
            temp.path()
                .canonicalize()
                .unwrap()
                .join("flows/executions")
                .join(context.execution_id.to_string())
        );
        assert!(!selected.exists());
        context.execution_root = selected.clone();
        assert_eq!(
            hook.takeoff(takeoff_context(&context))
                .await
                .unwrap()
                .execution_root,
            selected
        );
        let mut empty = context.clone();
        empty.execution_root = PathBuf::new();
        assert_eq!(hook.execution_root(empty).await.unwrap(), selected);
        hook.checkpoint(checkpoint_context(&context)).await.unwrap();
        fs::remove_dir_all(&selected).unwrap();
        assert_eq!(hook.restore(restore_context(&context)).await.unwrap(), selected);
        assert!(selected.join(".jj").exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn selected_root_rejects_symlinked_execution_parent() {
        let temp = TempDir::new().unwrap();
        let outside = TempDir::new().unwrap();
        apply_all_migrations(temp.path()).await.unwrap();
        let project_root = temp.path().join("project");
        fs::create_dir_all(&project_root).unwrap();
        project(&project_root);
        fs::create_dir(temp.path().join("flows")).unwrap();
        symlink(outside.path(), temp.path().join("flows/executions")).unwrap();
        let hook = YachWorkspaceHook::new(temp.path().to_path_buf(), settings());
        let mut context = FlowAppHookContext {
            execution_id: FlowExecutionId(Uuid::new_v4()),
            flow_id: FlowId(Uuid::new_v4()),
            definition_revision: 1,
            execution_root: PathBuf::new(),
            invocation_kind: FlowInvocationKind::Manual,
        };
        WorkspaceIntent::save(
            temp.path(),
            WorkspaceIntent {
                flow_id: context.flow_id,
                project_id: None,
                source: WorkspaceIntentSource::Project {
                    root: HandedOverProjectRoot::new(&project_root).unwrap(),
                },
                scope: None,
                agent_identity: None,
                team: None,
                cancel_mode: WorkspaceCancelMode::Discard,
                owner: None,
                controller: None,
                review_parent: None,
            },
        )
        .await
        .unwrap();
        context.execution_root = hook.execution_root(context.clone()).await.unwrap();
        assert!(hook.takeoff(takeoff_context(&context)).await.is_err());
        assert!(fs::read_dir(outside.path()).unwrap().next().is_none());
    }

    #[tokio::test]
    async fn landing_notifies_project_only_after_record_is_durable() {
        let (temp, project_root, context, hook, _) = workspace_fixture().await;
        let database = open_local_db(temp.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        connection
            .execute(
                "INSERT INTO projects (id, name, created_at) VALUES ('project-1', 'Project', 1)",
                (),
            )
            .await
            .unwrap();
        WorkspaceIntent::save(
            temp.path(),
            WorkspaceIntent {
                flow_id: context.flow_id,
                project_id: Some(ProjectId("project-1".to_owned())),
                source: WorkspaceIntentSource::Project {
                    root: HandedOverProjectRoot::new(&project_root).unwrap(),
                },
                scope: None,
                agent_identity: None,
                team: None,
                cancel_mode: WorkspaceCancelMode::Discard,
                owner: None,
                controller: None,
                review_parent: None,
            },
        )
        .await
        .unwrap();
        let (sender, mut receiver) = tokio::sync::mpsc::channel(2);
        hook.set_project_broadcasts(sender);
        fs::write(context.execution_root.join("src/main.rs"), "notification work\n").unwrap();
        hook.checkpoint(checkpoint_context(&context)).await.unwrap();
        hook.landing(FlowAppLandingContext {
            execution: context.clone(),
            status: FlowExecutionStatus::Succeeded,
            correlations: Vec::new(),
            workspace_mappings: Vec::new(),
            imported_workspace_root: None,
        })
        .await
        .unwrap();
        let mut worker = LandingWorkerFixture::new(hook, temp.path());
        assert!(matches!(
            worker
                .decide(context.execution_id, LandingOutcome::Accepted, true, true)
                .await,
            Err(WorkspaceError::PublishMachine(_))
        ));
        assert!(receiver.try_recv().is_err());
        let row = super::super::landing::read_row(temp.path(), context.execution_id)
            .await
            .unwrap()
            .unwrap();
        assert_ne!(row.phase, "done");
        worker
            .decide(context.execution_id, LandingOutcome::Accepted, false, false)
            .await
            .unwrap();
        let row = super::super::landing::read_row(temp.path(), context.execution_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.phase, "done");
        assert!(
            matches!(receiver.try_recv(), Ok(ProjectBroadcast::ProjectChanged { project_id }) if project_id == "project-1")
        );
        worker
            .hook
            .hand_off_landing(context.execution_id, LandingOutcome::Accepted)
            .await
            .unwrap();
        assert!(receiver.try_recv().is_err());
        let database = open_local_db(temp.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let mut rows = connection
            .query(
                "SELECT landing_marker FROM job_records WHERE execution_id = ?1",
                (context.execution_id.to_string(),),
            )
            .await
            .unwrap();
        assert_eq!(rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(), 1);
    }

    #[tokio::test]
    async fn takeoff_notifies_project_after_root_is_durable() {
        let temp = TempDir::new().unwrap();
        apply_all_migrations(temp.path()).await.unwrap();
        let project_root = temp.path().join("project");
        let execution_root = temp.path().join("run");
        fs::create_dir_all(&project_root).unwrap();
        fs::create_dir_all(&execution_root).unwrap();
        project(&project_root);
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
                project_id: Some(ProjectId("project-1".to_owned())),
                source: WorkspaceIntentSource::Project {
                    root: HandedOverProjectRoot::new(&project_root).unwrap(),
                },
                scope: None,
                agent_identity: None,
                team: None,
                cancel_mode: WorkspaceCancelMode::Discard,
                owner: None,
                controller: None,
                review_parent: None,
            },
        )
        .await
        .unwrap();
        let hook = YachWorkspaceHook::new(temp.path().to_path_buf(), settings());
        let (sender, mut receiver) = tokio::sync::mpsc::channel(2);
        hook.set_project_broadcasts(sender);
        hook.takeoff(takeoff_context(&context)).await.unwrap();
        assert!(
            matches!(receiver.try_recv(), Ok(ProjectBroadcast::ProjectChanged { project_id }) if project_id == "project-1")
        );
        assert!(
            RootStore::new(temp.path())
                .load_execution(context.flow_id, context.execution_id)
                .await
                .unwrap()
                .is_some()
        );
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
        hook.takeoff(takeoff_context(&context)).await.unwrap();
        hook.landing(FlowAppLandingContext {
            execution: context.clone(),
            status: FlowExecutionStatus::Succeeded,
            correlations: Vec::new(),
            workspace_mappings: Vec::new(),
            imported_workspace_root: None,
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
                project_id: None,
                source: WorkspaceIntentSource::Project {
                    root: HandedOverProjectRoot::new(&project_root).unwrap(),
                },
                scope: None,
                agent_identity: None,
                team: None,
                cancel_mode: WorkspaceCancelMode::Discard,
                owner: None,
                controller: None,
                review_parent: None,
            },
        )
        .await
        .unwrap();
        let hook = YachWorkspaceHook::new(temp.path().to_path_buf(), settings());
        hook.takeoff(takeoff_context(&context)).await.unwrap();
        assert!(!execution_root.join(".git").exists());
        assert!(!project_root.join(".jj").exists());
        fs::write(execution_root.join("src/main.rs"), "agent edit\n").unwrap();
        assert_eq!(
            hook.checkpoint(checkpoint_context(&context)).await.unwrap(),
            FlowAppCheckpointResult::default()
        );
        hook.landing(FlowAppLandingContext {
            execution: context.clone(),
            status: FlowExecutionStatus::Succeeded,
            correlations: Vec::new(),
            workspace_mappings: Vec::new(),
            imported_workspace_root: None,
        })
        .await
        .unwrap();
        let mut worker = LandingWorkerFixture::new(hook, temp.path());
        worker
            .decide(execution_id, LandingOutcome::Accepted, true, false)
            .await
            .unwrap();
        let archive = temp.path().join("work").join(execution_id.to_string());
        assert!(archive.is_dir());
        assert!(!archive.join(".git").exists());
        let record_file = temp.path().join("job_records").join(
            [
                super::super::record::hex_id(&execution_id.to_string()).as_str(),
                ".parquet",
            ]
            .concat(),
        );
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
        assert_eq!(parents, std::slice::from_ref(&project_commit));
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
        worker
            .hook
            .landing(FlowAppLandingContext {
                execution: context.clone(),
                status: FlowExecutionStatus::Succeeded,
                correlations: Vec::new(),
                workspace_mappings: Vec::new(),
                imported_workspace_root: None,
            })
            .await
            .unwrap();
        let root = load_execution_root(temp.path(), execution_id)
            .await
            .unwrap();
        assert_eq!(root.commit_id, project_commit);
        worker
            .hook
            .release_artifacts(context.clone())
            .await
            .unwrap();
        worker.hook.release_artifacts(context).await.unwrap();
        assert!(!archive.exists());
        assert!(
            gix::open(&project_root)
                .unwrap()
                .find_commit(landed_ref.id().detach())
                .is_ok()
        );
        let database = open_local_db(temp.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        // Release retains the durable projection for landing reads after payload removal.
        let mut record_rows = connection
            .query("SELECT execution_id, landing_result_json FROM job_records", ())
            .await
            .unwrap();
        let record_row = record_rows.next().await.unwrap().unwrap();
        assert_eq!(record_row.get::<String>(0).unwrap(), execution_id.to_string());
        assert!(record_row.get::<Option<String>>(1).unwrap().is_some());
        assert!(record_rows.next().await.unwrap().is_none());
        let mut root_rows = connection
            .query("SELECT execution_id FROM workspace_roots", ())
            .await
            .unwrap();
        assert!(root_rows.next().await.unwrap().is_none());
        assert!(!execution_root.exists());
        assert!(!record_file.exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn checkpoint_commits_symlink_and_skips_ignored_file() {
        let (temp, project_root, context, hook, _) = workspace_fixture().await;
        symlink("src/main.rs", context.execution_root.join("source-link")).unwrap();
        fs::write(context.execution_root.join("ignored.txt"), "must not land\n").unwrap();

        assert_eq!(
            hook.checkpoint(checkpoint_context(&context)).await.unwrap(),
            FlowAppCheckpointResult::default()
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
        hook.checkpoint(checkpoint_context(&context)).await.unwrap();
        fs::remove_dir_all(&context.execution_root).unwrap();
        fs::create_dir_all(&context.execution_root).unwrap();

        hook.restore(restore_context(&context)).await.unwrap();

        assert_eq!(
            fs::read(context.execution_root.join("src/main.rs")).unwrap(),
            b"checkpointed\n"
        );
        assert!(context.execution_root.join(".jj").is_dir());
    }

    #[tokio::test]
    async fn release_before_landing_refuses_and_keeps_every_artifact() {
        let (temp, _project_root, context, hook, _) = workspace_fixture().await;
        hook.checkpoint(checkpoint_context(&context)).await.unwrap();
        let archive = temp
            .path()
            .join("work")
            .join(context.execution_id.to_string());
        fs::create_dir_all(&archive).unwrap();
        fs::write(archive.join("marker"), b"retained").unwrap();

        let error = hook.release_artifacts(context.clone()).await.unwrap_err();
        assert!(matches!(
            error.downcast_ref::<WorkspaceError>(),
            Some(WorkspaceError::LandingIncomplete)
        ));

        assert!(context.execution_root.join(".jj").is_dir());
        assert_eq!(fs::read(archive.join("marker")).unwrap(), b"retained");
        assert!(
            RootStore::new(temp.path())
                .load_execution(context.flow_id, context.execution_id)
                .await
                .unwrap()
                .is_some()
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
        assert!(rows.next().await.unwrap().is_some());
        let records = temp.path().join("job_records");
        assert!(!records.exists() || fs::read_dir(&records).unwrap().next().is_none());
    }

    #[tokio::test]
    async fn release_rejects_project_or_unconfined_session_roots() {
        let (temp, project, context, _hook, _) = workspace_fixture().await;
        let mut root = load_execution_root(temp.path(), context.execution_id)
            .await
            .unwrap();
        root.mount_point = project.canonicalize().unwrap();
        assert!(
            super::validate_release_root(temp.path(), &project, &root)
                .await
                .is_err()
        );
        let outside = TempDir::new().unwrap();
        root.mount_point = outside.path().canonicalize().unwrap();
        assert!(
            super::validate_release_root(temp.path(), outside.path(), &root)
                .await
                .is_err()
        );
        assert!(project.join("src/main.rs").exists());
    }

    #[tokio::test]
    async fn delegated_release_waits_for_ack_then_unpins_once() {
        use super::super::publish::PublishedRecord;
        use super::super::record::hex_id;
        use crate::project::delegation::DelegationManifest;
        use crate::project::transfer::{PublishedRepositoryPack, pin_delegation_result, store_path};
        use aves::auth::{Jwt, MachineIssuerId};
        use aves::bus::BusRpcContext;
        use aves::machine::messages::{MachineRequest, MachineRequestPayload, MachineResponse};
        use aves::machine::{ContentRoot, MachineDomain};
        use aves::utils::test_support::MockBus;
        use serde_json::json;

        let (temp, _, context, hook, _) = workspace_fixture().await;
        let id = Uuid::new_v4();
        let transfer = Uuid::new_v4();
        let controller = MachineIssuerId::from(iroh::SecretKey::from_bytes(&[1; 32]).public());
        let executor = MachineIssuerId::from(iroh::SecretKey::from_bytes(&[2; 32]).public());
        let mut intent = WorkspaceIntent::load(temp.path(), context.flow_id)
            .await
            .unwrap()
            .unwrap();
        intent.controller = Some(controller.to_string());
        WorkspaceIntent::save(temp.path(), intent).await.unwrap();
        let store = store_path(temp.path());
        fs::create_dir_all(&store).unwrap();
        let repo = gix::init_bare(&store).unwrap();
        let sig = gix::actor::SignatureRef {
            name: "Fixture".into(),
            email: "fixture@example.invalid".into(),
            time: "0 +0000",
        };
        let commit = repo
            .commit_as(
                sig,
                sig,
                "refs/heads/fixture",
                "result",
                gix::ObjectId::empty_tree(repo.object_hash()),
                std::iter::empty::<gix::ObjectId>(),
            )
            .unwrap()
            .detach()
            .to_string();
        pin_delegation_result(temp.path(), id, &commit).unwrap();
        let reference = ["refs/heads/yach/delegation-results/", &id.to_string()].concat();
        let graph = json!({"version": 1, "root": {"type":"Leaf", "node": {
            "node_kind":"EchoNode", "id":Uuid::new_v4(), "label":"echo",
            "constraints":{"runtime":{},"capabilities":[]}, "data_space":{"code_paths":[],"state_paths":[]},
            "configuration":{}, "inputs":[], "outputs":[]
        }}});
        let manifest = DelegationManifest {
            project_id: "project".into(),
            controller,
            executor,
            flow_id: context.flow_id,
            base_commit: commit.clone(),
            definition: FlowDefinition {
                flow_id: context.flow_id,
                name: "flow".into(),
                revision: 1,
                graph: serde_json::from_value(graph).unwrap(),
                blackboard_defaults: json!({}),
                editor_metadata: json!({}),
                automatic_enabled: true,
                workspace_mappings: Vec::new(),
            },
            interactive_launch: None,
            interactive_subject: None,
            session_name: None,
            transfer_grants: Vec::new(),
        };
        let pack = PublishedRepositoryPack {
            delegation_id: id,
            transfer_id: transfer,
            root: ContentRoot::Raw(blake3::hash(b"pack").into()),
            format_version: 1,
            envelopes: Vec::new(),
        };
        let directory = temp.path().join("job_records");
        fs::create_dir_all(&directory).unwrap();
        let parquet = directory.join([hex_id(&context.execution_id.to_string()).as_str(), ".parquet"].concat());
        fs::write(&parquet, b"record").unwrap();
        let descriptor = PublishedRecord {
            root: ContentRoot::Raw(blake3::hash(b"record").into()),
            execution_id: context.execution_id,
            format_version: super::DESCRIPTOR_FORMAT_VERSION,
            envelopes: Vec::new(),
        };
        let landing = crate::project::types::ProjectLanding {
            flow_id: context.flow_id,
            execution_id: context.execution_id,
            record_location: parquet.to_str().unwrap().into(),
            root_id: "fixture".into(),
            workspace_path: context.execution_root.clone(),
            work: None,
        };
        let db = open_local_db(temp.path()).await.unwrap();
        let conn = connect_database(&db).await.unwrap();
        conn.execute("INSERT INTO project_delegations (id, manifest, phase, execution_id, result_commit, result_transfer_id, result_descriptor_json) VALUES (?1, ?2, 'finished', ?3, ?4, ?5, ?6)",
            (id.to_string(), serde_json::to_string(&manifest).unwrap(), serde_json::to_string(&context.execution_id).unwrap(), commit, transfer.to_string(), serde_json::to_string(&pack).unwrap())).await.unwrap();
        conn.execute("INSERT INTO job_records (execution_id, flow_id, record_location, landing_marker, landing_phase, landing_decision, discard_retention_deadline, publication_descriptor_json, landing_result_json) VALUES (?1, ?2, ?3, 1, 'done', 'discarded', 9999999999, ?4, ?5)",
            (context.execution_id.to_string(), context.flow_id.to_string(), parquet.to_str().unwrap(), serde_json::to_string(&descriptor).unwrap(), serde_json::to_string(&landing).unwrap())).await.unwrap();
        assert!(matches!(
            hook.release_inner(context.clone()).await,
            Err(super::WorkspaceError::ResultNotAcknowledged)
        ));
        assert!(
            repo.try_find_reference(reference.as_str())
                .unwrap()
                .is_some()
        );
        conn.execute(
            "UPDATE project_delegations SET result_acknowledged = 1 WHERE id = ?1",
            (id.to_string(),),
        )
        .await
        .unwrap();
        let (sender, mut bus) = MockBus::new(4);
        let bus_context = BusRpcContext::authenticated(sender, Jwt::from_opaque("fixture".into()));
        let (disable, _receiver) = tokio::sync::mpsc::channel(1);
        hook.set_task_fence(bus_context, disable);
        let responder = async {
            let request = bus
                .expect_request::<MachineDomain, MachineRequest>(std::time::Duration::from_secs(5))
                .await;
            assert!(
                matches!(request.payload, MachineRequestPayload::UnpinContent { tag } if tag == ["yach-pack-", &id.to_string(), "-", &transfer.to_string()].concat())
            );
            request.reply_to.send(Ok(MachineResponse::Success)).unwrap();
        };
        let (released, ()) = tokio::join!(hook.release_inner(context.clone()), responder);
        released.unwrap();
        assert!(
            repo.try_find_reference(reference.as_str())
                .unwrap()
                .is_none()
        );
        hook.release_inner(context).await.unwrap();
    }

    #[tokio::test]
    async fn release_preserves_discard_descriptor_and_deadline_across_retries() {
        use super::super::publish::PublishedRecord;
        use super::super::record::hex_id;
        use aves::machine::ContentRoot;

        let (temp, project_root, context, hook, _) = workspace_fixture().await;
        let execution = context.execution_id.to_string();
        fs::write(context.execution_root.join("session-secret"), b"discarded work").unwrap();
        let dir = temp.path().join("job_records");
        fs::create_dir_all(&dir).unwrap();
        let parquet = dir.join([hex_id(&execution).as_str(), ".parquet"].concat());
        let prepared = parquet.with_extension("prepared.json");
        let temporary = dir.join([".", hex_id(&execution).as_str(), ".partial.tmp"].concat());
        fs::write(&parquet, b"plaintext").unwrap();
        fs::write(&prepared, b"ciphertext preparation").unwrap();
        fs::write(&temporary, b"partial record").unwrap();
        let archive = temp.path().join("work").join(&execution);
        fs::create_dir_all(&archive).unwrap();
        fs::write(archive.join("auxiliary"), b"work").unwrap();
        let descriptor = PublishedRecord {
            root: ContentRoot::Raw(blake3::hash(b"ciphertext").into()),
            execution_id: context.execution_id,
            format_version: super::DESCRIPTOR_FORMAT_VERSION,
            envelopes: Vec::new(),
        };
        let json = serde_json::to_string(&descriptor).unwrap();
        let result = serde_json::to_string(&crate::project::types::ProjectLanding {
            flow_id: context.flow_id,
            execution_id: context.execution_id,
            record_location: parquet.to_str().unwrap().into(),
            root_id: "discard-root".into(),
            workspace_path: context.execution_root.clone(),
            work: None,
        })
        .unwrap();
        let database = open_local_db(temp.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        connection.execute(
            "INSERT INTO job_records (execution_id, flow_id, record_location, landing_marker, landing_phase, landing_decision, publication_descriptor_json, discard_retention_deadline, landing_result_json, landing_capture_json, landing_record_json) VALUES (?1, ?2, ?3, 1, 'chain_submitted', 'discarded', ?4, 123456, ?5, 'capture', 'record')",
            (execution.as_str(), context.flow_id.to_string(), parquet.to_str().unwrap(), json.as_str(), result.as_str()),
        ).await.unwrap();
        assert!(hook.release_inner(context.clone()).await.is_err());
        assert!(parquet.exists() && prepared.exists() && temporary.exists() && archive.exists());
        assert!(context.execution_root.join("session-secret").exists());
        connection
            .execute(
                "UPDATE job_records SET landing_phase = 'done' WHERE execution_id = ?1",
                (execution.as_str(),),
            )
            .await
            .unwrap();
        connection
            .execute(
                "UPDATE job_records SET publication_descriptor_json = NULL WHERE execution_id = ?1",
                (execution.as_str(),),
            )
            .await
            .unwrap();
        assert!(hook.release_inner(context.clone()).await.is_err());
        assert!(parquet.exists() && prepared.exists() && temporary.exists() && archive.exists());
        assert!(context.execution_root.join("session-secret").exists());
        connection
            .execute(
                "UPDATE job_records SET publication_descriptor_json = ?2 WHERE execution_id = ?1",
                (execution.as_str(), json.as_str()),
            )
            .await
            .unwrap();
        hook.release_inner(context.clone()).await.unwrap();
        hook.release_inner(context.clone()).await.unwrap();
        assert!(!parquet.exists() && !prepared.exists() && !temporary.exists() && !archive.exists());
        assert!(!context.execution_root.exists());
        assert!(project_root.join("src/main.rs").exists());
        assert!(matches!(
            super::super::record::JobRecordStore::new(temp.path())
                .read_landing(context.flow_id, context.execution_id)
                .await
                .unwrap(),
            crate::project::ProjectLandingState::Landed { .. }
        ));
        let mut rows = connection.query("SELECT publication_descriptor_json, discard_retention_deadline, landing_result_json, landing_capture_json, landing_record_json FROM job_records WHERE execution_id = ?1", (execution.as_str(),)).await.unwrap();
        let row = rows.next().await.unwrap().unwrap();
        assert_eq!(row.get::<String>(0).unwrap(), json);
        assert_eq!(row.get::<i64>(1).unwrap(), 123456);
        assert_eq!(row.get::<String>(2).unwrap(), result);
        assert!(row.get::<Option<String>>(3).unwrap().is_none());
        assert!(row.get::<Option<String>>(4).unwrap().is_none());
        drop(rows);
        connection.execute("UPDATE job_records SET publication_descriptor_json = NULL, record_location = '' WHERE execution_id = ?1", (execution.as_str(),)).await.unwrap();
        hook.release_inner(context).await.unwrap();
    }

    #[tokio::test]
    async fn accepted_release_keeps_publication_and_result_identity() {
        use super::super::publish::PublishedRecord;
        use super::super::record::hex_id;
        use aves::machine::ContentRoot;

        let (temp, _project_root, context, hook, _) = workspace_fixture().await;
        let execution = context.execution_id.to_string();
        let directory = temp.path().join("job_records");
        fs::create_dir_all(&directory).unwrap();
        let parquet = directory.join([hex_id(&execution).as_str(), ".parquet"].concat());
        fs::write(&parquet, b"plaintext").unwrap();
        let json = serde_json::to_string(&PublishedRecord {
            root: ContentRoot::Raw(blake3::hash(b"accepted ciphertext").into()),
            execution_id: context.execution_id,
            format_version: super::DESCRIPTOR_FORMAT_VERSION,
            envelopes: Vec::new(),
        })
        .unwrap();
        let result = serde_json::to_string(&crate::project::types::ProjectLanding {
            flow_id: context.flow_id,
            execution_id: context.execution_id,
            record_location: parquet.to_str().unwrap().into(),
            root_id: "accepted-root".into(),
            workspace_path: context.execution_root.clone(),
            work: Some(crate::project::types::ProjectWorkIdentity {
                logical: "change".into(),
                state: "commit".into(),
                physical: "workspace".into(),
                restart: None,
            }),
        })
        .unwrap();
        let database = open_local_db(temp.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        connection.execute(
            "INSERT INTO job_records (execution_id, flow_id, record_location, landing_marker, landing_phase, landing_decision, publication_descriptor_json, landing_result_json) VALUES (?1, ?2, ?3, 1, 'done', 'accepted', ?4, ?5)",
            (execution.as_str(), context.flow_id.to_string(), parquet.to_str().unwrap(), json.as_str(), result.as_str()),
        ).await.unwrap();
        let store = super::super::record::JobRecordStore::new(temp.path());
        connection
            .execute(
                "UPDATE job_records SET landing_result_json = NULL WHERE execution_id = ?1",
                (execution.as_str(),),
            )
            .await
            .unwrap();
        assert!(matches!(
            store
                .read_landing(context.flow_id, context.execution_id)
                .await,
            Err(WorkspaceError::LandingIncomplete)
        ));
        assert!(hook.release_inner(context.clone()).await.is_err());
        assert!(parquet.exists());
        connection
            .execute(
                "UPDATE job_records SET landing_result_json = 'not-json' WHERE execution_id = ?1",
                (execution.as_str(),),
            )
            .await
            .unwrap();
        assert!(matches!(
            store
                .read_landing(context.flow_id, context.execution_id)
                .await,
            Err(WorkspaceError::CommitBackRecordInvalid)
        ));
        assert!(hook.release_inner(context.clone()).await.is_err());
        let mut wrong: crate::project::types::ProjectLanding = serde_json::from_str(&result).unwrap();
        wrong.execution_id = FlowExecutionId(Uuid::new_v4());
        let wrong = serde_json::to_string(&wrong).unwrap();
        connection
            .execute(
                "UPDATE job_records SET landing_result_json = ?2 WHERE execution_id = ?1",
                (execution.as_str(), wrong.as_str()),
            )
            .await
            .unwrap();
        assert!(matches!(
            store
                .read_landing(context.flow_id, context.execution_id)
                .await,
            Err(WorkspaceError::JobRecordExecutionMismatch)
        ));
        assert!(hook.release_inner(context.clone()).await.is_err());
        assert!(matches!(
            store
                .read_landing(FlowId(Uuid::new_v4()), context.execution_id)
                .await,
            Err(WorkspaceError::JobRecordExecutionMismatch)
        ));
        connection
            .execute(
                "UPDATE job_records SET landing_result_json = ?2 WHERE execution_id = ?1",
                (execution.as_str(), result.as_str()),
            )
            .await
            .unwrap();
        hook.release_inner(context.clone()).await.unwrap();
        hook.release_inner(context.clone()).await.unwrap();
        assert!(!parquet.exists());
        let state = store
            .read_landing(context.flow_id, context.execution_id)
            .await
            .unwrap();
        let crate::project::ProjectLandingState::Landed { landing } = state else {
            panic!("expected landed")
        };
        assert_eq!(landing.flow_id, context.flow_id);
        assert_eq!(landing.execution_id, context.execution_id);
        assert_eq!(landing.root_id, "accepted-root");
        assert_eq!(landing.workspace_path, context.execution_root);
        assert_eq!(landing.record_location, parquet.to_str().unwrap());
        let work = landing.work.unwrap();
        assert_eq!(
            (work.logical.as_str(), work.state.as_str(), work.physical.as_str()),
            ("change", "commit", "workspace")
        );
        let mut rows = connection
            .query(
                "SELECT publication_descriptor_json, landing_result_json FROM job_records WHERE execution_id = ?1",
                (execution.as_str(),),
            )
            .await
            .unwrap();
        let row = rows.next().await.unwrap().unwrap();
        assert_eq!(row.get::<String>(0).unwrap(), json);
        assert_eq!(row.get::<String>(1).unwrap(), result);
    }

    #[tokio::test]
    async fn landed_record_survives_release_and_repeated_release() {
        use super::super::landing;
        use super::super::publish::PublishedRecord;
        use super::super::record::{CaptureAbsentReason, JobRecord, JobRecordStore, LandingCapture, WorkIdentity};
        use aves::machine::ContentRoot;

        let (temp, _project, context, hook, _) = workspace_fixture().await;
        landing::begin(temp.path(), context.flow_id, context.execution_id)
            .await
            .unwrap();
        landing::decide(temp.path(), context.execution_id, LandingOutcome::Accepted, None)
            .await
            .unwrap();
        let root = load_execution_root(temp.path(), context.execution_id)
            .await
            .unwrap();
        let record = JobRecord {
            execution_id: context.execution_id,
            flow_id: context.flow_id,
            outcome: FlowExecutionStatus::Succeeded,
            agents: Vec::new(),
            agent_identity_available: false,
            node_correlations: Vec::new(),
            scope: root.scope.clone(),
            root,
            work: Some(WorkIdentity {
                logical: "change".into(),
                state: "commit".into(),
                physical: "workspace".into(),
            }),
            capture: LandingCapture::Absent {
                reason: CaptureAbsentReason::NoTicketAssociation,
            },
        };
        landing::freeze_record(temp.path(), context.execution_id, &record)
            .await
            .unwrap();
        let store = JobRecordStore::new(temp.path());
        store.land(&record).await.unwrap();
        store.freeze_landing_result(&record).await.unwrap();
        store.freeze_landing_result(&record).await.unwrap();
        let descriptor = PublishedRecord {
            root: ContentRoot::Raw(blake3::hash(b"ciphertext").into()),
            execution_id: context.execution_id,
            format_version: super::DESCRIPTOR_FORMAT_VERSION,
            envelopes: Vec::new(),
        };
        landing::freeze_descriptor(temp.path(), context.execution_id, &descriptor)
            .await
            .unwrap();
        assert!(hook.release_inner(context.clone()).await.is_err());
        let db = open_local_db(temp.path()).await.unwrap();
        let connection = connect_database(&db).await.unwrap();
        connection
            .execute(
                "UPDATE job_records SET landing_phase = 'done' WHERE execution_id = ?1",
                (context.execution_id.to_string(),),
            )
            .await
            .unwrap();
        hook.release_inner(context.clone()).await.unwrap();
        let state = store
            .read_landing(context.flow_id, context.execution_id)
            .await
            .unwrap();
        let crate::project::ProjectLandingState::Landed { landing } = state else {
            panic!("expected landed")
        };
        assert_eq!(landing.root_id, record.root.root_id);
        assert_eq!(landing.workspace_path, record.root.mount_point);
        assert_eq!(landing.work.unwrap().state, "commit");
        assert!(!Path::new(&landing.record_location).exists());
        hook.release_inner(context.clone()).await.unwrap();
        assert!(matches!(
            store
                .read_landing(context.flow_id, context.execution_id)
                .await
                .unwrap(),
            crate::project::ProjectLandingState::Landed { .. }
        ));
    }

    #[tokio::test]
    async fn success_landing_records_last_checkpoint_without_extra_commit() {
        let (temp, project_root, context, hook, _) = workspace_fixture().await;
        fs::write(context.execution_root.join("src/main.rs"), "landed state\n").unwrap();
        hook.checkpoint(checkpoint_context(&context)).await.unwrap();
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
            workspace_mappings: Vec::new(),
            imported_workspace_root: None,
        })
        .await
        .unwrap();

        let mut worker = LandingWorkerFixture::new(hook, temp.path());
        worker
            .decide(context.execution_id, LandingOutcome::Accepted, true, false)
            .await
            .unwrap();

        let archive = temp
            .path()
            .join("work")
            .join(context.execution_id.to_string());
        let landing = super::super::jj::load_landing(&archive.join("landing.json")).unwrap();
        assert_eq!(landing.commit_id.hex(), checkpoint_id);
        let record = temp.path().join("job_records").join(
            [
                super::super::record::hex_id(&context.execution_id.to_string()).as_str(),
                ".parquet",
            ]
            .concat(),
        );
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
            workspace_mappings: Vec::new(),
            imported_workspace_root: None,
        })
        .await
        .unwrap();

        let mut worker = LandingWorkerFixture::new(hook, temp.path());
        worker
            .decide(context.execution_id, LandingOutcome::Discarded, true, false)
            .await
            .unwrap();

        assert!(!context.execution_root.join(".jj").exists());
        assert!(!context.execution_root.exists());
        let archive = temp
            .path()
            .join("work")
            .join(context.execution_id.to_string());
        assert!(!archive.exists());
        let record = temp.path().join("job_records").join(
            [
                super::super::record::hex_id(&context.execution_id.to_string()).as_str(),
                ".parquet",
            ]
            .concat(),
        );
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

    #[tokio::test]
    async fn landing_keeps_first_evidence_and_rejects_status_mismatch() {
        let (temp, _project_root, context, hook, _) = workspace_fixture().await;
        let first = vec![lifecycle(&context)];
        hook.landing(FlowAppLandingContext {
            execution: context.clone(),
            status: FlowExecutionStatus::Succeeded,
            correlations: first.clone(),
            workspace_mappings: Vec::new(),
            imported_workspace_root: None,
        })
        .await
        .unwrap();
        hook.landing(FlowAppLandingContext {
            execution: context.clone(),
            status: FlowExecutionStatus::Succeeded,
            correlations: Vec::new(),
            workspace_mappings: Vec::new(),
            imported_workspace_root: None,
        })
        .await
        .unwrap();
        let mismatch = hook
            .landing(FlowAppLandingContext {
                execution: context.clone(),
                status: FlowExecutionStatus::Aborted,
                correlations: Vec::new(),
                workspace_mappings: Vec::new(),
                imported_workspace_root: None,
            })
            .await;
        assert!(mismatch.is_err());
        assert_eq!(
            evidence_rows(temp.path(), context.execution_id).await,
            vec![("\"succeeded\"".to_owned(), serde_json::to_string(&first).unwrap())]
        );
        let database = open_local_db(temp.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let mut rows = connection
            .query(
                "SELECT status_json FROM workspace_finished_evidence WHERE execution_id = ?1",
                (context.execution_id.to_string(),),
            )
            .await
            .unwrap();
        assert_eq!(
            rows.next()
                .await
                .unwrap()
                .unwrap()
                .get::<String>(0)
                .unwrap(),
            "\"succeeded\""
        );
    }

    fn landing_context(
        context: &FlowAppHookContext,
        status: FlowExecutionStatus,
        correlations: Vec<LifecycleCorrelation>,
    ) -> FlowAppLandingContext {
        FlowAppLandingContext {
            execution: context.clone(),
            status,
            correlations,
            workspace_mappings: Vec::new(),
            imported_workspace_root: None,
        }
    }

    fn lifecycle(context: &FlowAppHookContext) -> LifecycleCorrelation {
        LifecycleCorrelation {
            node_kind: NodeKind::parse("AgentNode").unwrap(),
            flow_id: context.flow_id,
            flow_node_id: FlowNodeId(Uuid::new_v4()),
            flow_execution_id: context.execution_id,
            node_execution_id: NodeExecutionId(Uuid::new_v4()),
        }
    }

    #[tokio::test]
    async fn correlated_finish_allows_empty_cleanup_replay_then_release() {
        use super::super::landing::{self, FrozenDiscard};
        use super::super::publish::PublishedRecord;
        use super::super::record::hex_id;
        use aves::machine::ContentRoot;

        let (temp, _, context, hook, _) = workspace_fixture().await;
        let correlations = vec![lifecycle(&context)];
        hook.landing(landing_context(
            &context,
            FlowExecutionStatus::Succeeded,
            correlations.clone(),
        ))
        .await
        .unwrap();
        let before = evidence_rows(temp.path(), context.execution_id).await;
        hook.landing(landing_context(&context, FlowExecutionStatus::Succeeded, Vec::new()))
            .await
            .unwrap();
        assert_eq!(evidence_rows(temp.path(), context.execution_id).await, before);
        assert!(
            hook.landing(landing_context(
                &context,
                FlowExecutionStatus::Succeeded,
                vec![lifecycle(&context)]
            ))
            .await
            .is_err()
        );
        assert!(
            hook.landing(landing_context(&context, FlowExecutionStatus::Failed, Vec::new()))
                .await
                .is_err()
        );
        assert_eq!(evidence_rows(temp.path(), context.execution_id).await, before);
        landing::decide(
            temp.path(),
            context.execution_id,
            LandingOutcome::Discarded,
            Some(FrozenDiscard {
                discarded_at: 1,
                deadline: i64::MAX,
            }),
        )
        .await
        .unwrap();
        let directory = temp.path().join("job_records");
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join([hex_id(&context.execution_id.to_string()).as_str(), ".parquet"].concat());
        fs::write(&path, b"local record").unwrap();
        let descriptor = PublishedRecord {
            root: ContentRoot::Raw(blake3::hash(b"ciphertext").into()),
            execution_id: context.execution_id,
            format_version: super::DESCRIPTOR_FORMAT_VERSION,
            envelopes: Vec::new(),
        };
        let result = crate::project::types::ProjectLanding {
            flow_id: context.flow_id,
            execution_id: context.execution_id,
            record_location: path.to_str().unwrap().to_owned(),
            root_id: "root".into(),
            workspace_path: context.execution_root.clone(),
            work: None,
        };
        let db = open_local_db(temp.path()).await.unwrap();
        let connection = connect_database(&db).await.unwrap();
        connection.execute("UPDATE job_records SET record_location = ?2, landing_marker = 1, landing_phase = 'done', publication_descriptor_json = ?3, landing_result_json = ?4 WHERE execution_id = ?1",
            (context.execution_id.to_string(), path.to_str().unwrap(), serde_json::to_string(&descriptor).unwrap(), serde_json::to_string(&result).unwrap())).await.unwrap();
        hook.landing(landing_context(&context, FlowExecutionStatus::Succeeded, Vec::new()))
            .await
            .unwrap();
        hook.release_artifacts(context.clone()).await.unwrap();
        hook.release_artifacts(context.clone()).await.unwrap();
        assert!(!context.execution_root.exists());
        assert_eq!(evidence_rows(temp.path(), context.execution_id).await, before);
        assert!(matches!(
            super::super::record::JobRecordStore::new(temp.path())
                .read_landing(context.flow_id, context.execution_id)
                .await
                .unwrap(),
            crate::project::ProjectLandingState::Landed { .. }
        ));
    }

    /// Replaces the saved intent with one that carries an execution owner, keeping the fixture's source.
    async fn own_execution(
        config: &Path,
        context: &FlowAppHookContext,
        project_root: &Path,
        owner: WorkspaceOwner,
        cancel_mode: WorkspaceCancelMode,
    ) {
        WorkspaceIntent::save(
            config,
            WorkspaceIntent {
                flow_id: context.flow_id,
                project_id: None,
                source: WorkspaceIntentSource::Project {
                    root: HandedOverProjectRoot::new(project_root).unwrap(),
                },
                scope: None,
                agent_identity: None,
                team: None,
                cancel_mode,
                owner: Some(owner),
                controller: None,
                review_parent: None,
            },
        )
        .await
        .unwrap();
    }

    async fn evidence_rows(config: &Path, execution_id: FlowExecutionId) -> Vec<(String, String)> {
        let database = open_local_db(config).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let mut rows = connection
            .query(
                "SELECT status_json, correlations_json FROM workspace_finished_evidence WHERE execution_id = ?1",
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

    fn files_with_extension(directory: &Path, extension: &str, found: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                files_with_extension(&path, extension, found);
            } else if path.extension().and_then(|value| value.to_str()) == Some(extension) {
                found.push(path);
            }
        }
    }

    #[tokio::test]
    async fn first_terminal_evidence_wins_over_later_live_finish() {
        let (temp, _project_root, context, hook, _) = workspace_fixture().await;
        let first = vec![lifecycle(&context)];
        hook.landing(landing_context(&context, FlowExecutionStatus::Succeeded, first.clone()))
            .await
            .unwrap();
        hook.landing(landing_context(
            &context,
            FlowExecutionStatus::Aborted,
            vec![lifecycle(&context)],
        ))
        .await
        .unwrap_err();
        assert_eq!(
            evidence_rows(temp.path(), context.execution_id).await,
            vec![("\"succeeded\"".to_owned(), serde_json::to_string(&first).unwrap())]
        );
    }

    #[tokio::test]
    async fn repeated_landing_preserves_recorded_correlations() {
        let (temp, _project_root, context, hook, _) = workspace_fixture().await;
        let recorded = vec![lifecycle(&context), lifecycle(&context)];
        hook.landing(landing_context(
            &context,
            FlowExecutionStatus::Succeeded,
            recorded.clone(),
        ))
        .await
        .unwrap();
        hook.landing(landing_context(&context, FlowExecutionStatus::Succeeded, Vec::new()))
            .await
            .unwrap();
        assert_eq!(
            evidence_rows(temp.path(), context.execution_id).await,
            vec![("\"succeeded\"".to_owned(), serde_json::to_string(&recorded).unwrap())]
        );
    }

    #[tokio::test]
    async fn first_landing_with_empty_correlations_records_evidence() {
        let (temp, _project_root, context, hook, _) = workspace_fixture().await;
        hook.landing(landing_context(&context, FlowExecutionStatus::Succeeded, Vec::new()))
            .await
            .unwrap();
        assert_eq!(
            evidence_rows(temp.path(), context.execution_id).await,
            vec![("\"succeeded\"".to_owned(), "[]".to_owned())]
        );
    }

    #[tokio::test]
    async fn mismatched_status_fails_closed_and_keeps_first_evidence() {
        let (temp, project_root, context, hook, _) = workspace_fixture().await;
        hook.landing(landing_context(&context, FlowExecutionStatus::Succeeded, Vec::new()))
            .await
            .unwrap();
        own_execution(
            temp.path(),
            &context,
            &project_root,
            WorkspaceOwner {
                kind: WorkspaceOwnerKind::Publication,
                reference: "publish-1".into(),
            },
            WorkspaceCancelMode::Discard,
        )
        .await;
        let (handoff, mut requests) = tokio::sync::mpsc::channel(1);
        hook.set_landing_handoff(handoff);
        let error = hook
            .landing(landing_context(&context, FlowExecutionStatus::Aborted, Vec::new()))
            .await
            .unwrap_err();
        assert!(matches!(
            error.downcast_ref::<WorkspaceError>(),
            Some(WorkspaceError::FinishedEvidenceMismatch)
        ));
        assert!(requests.try_recv().is_err());
        assert_eq!(
            evidence_rows(temp.path(), context.execution_id).await,
            vec![("\"succeeded\"".to_owned(), "[]".to_owned())]
        );
    }

    #[tokio::test]
    async fn finished_defers_archive_discard_refs_and_parquet_until_gate_decision() {
        let (temp, project_root, context, hook, _) = workspace_fixture().await;
        own_execution(
            temp.path(),
            &context,
            &project_root,
            WorkspaceOwner {
                kind: WorkspaceOwnerKind::TicketStage,
                reference: "stage-1".into(),
            },
            WorkspaceCancelMode::Archive,
        )
        .await;
        let head_before = git_head(&project_root);
        let (broadcasts, mut receiver) = tokio::sync::mpsc::channel(2);
        hook.set_project_broadcasts(broadcasts);
        let (handoff, mut requests) = tokio::sync::mpsc::channel(1);
        hook.set_landing_handoff(handoff);
        hook.landing(landing_context(
            &context,
            FlowExecutionStatus::Aborted,
            vec![lifecycle(&context)],
        ))
        .await
        .unwrap();
        assert!(requests.try_recv().is_err());
        assert!(receiver.try_recv().is_err());
        assert_eq!(git_head(&project_root), head_before);
        assert!(context.execution_root.exists());
        assert!(!temp.path().join("work").exists());
        assert!(!temp.path().join("job_records").exists());
        let mut parquet = Vec::new();
        files_with_extension(temp.path(), "parquet", &mut parquet);
        assert!(parquet.is_empty());
        assert_eq!(evidence_rows(temp.path(), context.execution_id).await.len(), 1);
    }

    /// Runs one publication execution and returns whether Project received an accepted decision.
    /// The observer checks that no archive exists at the moment the decision request arrives.
    async fn publication_decision(status: FlowExecutionStatus) -> bool {
        let (temp, project_root, context, hook, _) = workspace_fixture().await;
        own_execution(
            temp.path(),
            &context,
            &project_root,
            WorkspaceOwner {
                kind: WorkspaceOwnerKind::Publication,
                reference: "publish-1".into(),
            },
            WorkspaceCancelMode::Archive,
        )
        .await;
        let (handoff, mut requests) = tokio::sync::mpsc::channel(1);
        hook.set_landing_handoff(handoff);
        let archive = temp
            .path()
            .join("work")
            .join(context.execution_id.to_string());
        let observer = tokio::spawn(async move {
            let request = requests.recv().await.expect("landing request");
            assert!(!archive.exists());
            let accepted = matches!(request.decision, LandingOutcome::Accepted);
            let _ = request.reply.send(Ok(()));
            accepted
        });
        hook.landing(landing_context(&context, status, vec![lifecycle(&context)]))
            .await
            .unwrap();
        observer.await.unwrap()
    }

    #[tokio::test]
    async fn succeeded_publication_is_accepted_only_at_handoff() {
        assert!(publication_decision(FlowExecutionStatus::Succeeded).await);
    }

    #[tokio::test]
    async fn aborted_publication_is_discarded_at_handoff() {
        assert!(!publication_decision(FlowExecutionStatus::Aborted).await);
    }
}
