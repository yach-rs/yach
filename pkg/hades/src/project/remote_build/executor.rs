//! Executor-side admission of remote builds.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use aves::auth::MachineIssuerId;
use aves::bus::BusRpcContext;
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::sync::watch;
use tokio::task::JoinSet;
use uuid::Uuid;

use crate::project::actor::Actor;
use crate::project::delegation::client::DelegationPeer;
use crate::project::messages::{
    ProjectRequest, ProjectRequestPayload, ProjectResponse, RemoteBuildReportedOutput, ReportRemoteBuildInput,
};
use crate::project::types::ProjectError;

use super::admission::{AdmissionChecks, Confirmation, authorized_machines};
use super::journal::{
    CancelAnswer, Journal, JournalRow, RemoteBuildState, RemoteOutcome, RemoteReportNotice, RemoteRole,
};
use super::receiver::{create_run_root, materialize, remove_run_root, verify_digest};
use super::recovery::read_owner_projection;
use crate::ticket::{
    BuildFailure, BuildOutputChannel, BuildOutputFrame, BuildOutputLengths, BuildRunState, CancelBuildRunInput,
    PrepareRemoteExecutionInput, ReadBuildRunInput, TicketError, TicketSudoService, build_log_paths,
};

type RunLock = tokio::sync::Mutex<()>;
type RunLockRegistry = HashMap<(PathBuf, Uuid), Weak<RunLock>>;

static EXECUTOR_LOCKS: OnceLock<Mutex<RunLockRegistry>> = OnceLock::new();
static LOCAL_ATTEMPTS: OnceLock<Mutex<HashSet<(PathBuf, Uuid)>>> = OnceLock::new();
static REPORT_OWNERS: OnceLock<Mutex<HashMap<PathBuf, Weak<ReportOwner>>>> = OnceLock::new();

/// Owns report cancellation for one backend; dropping it cancels all its work.
pub(in crate::project) struct ReportOwner {
    shutdown: watch::Sender<bool>,
    active: Arc<Mutex<HashSet<Uuid>>>,
}

impl ReportOwner {
    pub(in crate::project) fn register(config: &Path) -> Arc<Self> {
        let (shutdown, _) = watch::channel(false);
        let owner = Arc::new(Self {
            shutdown,
            active: Arc::new(Mutex::new(HashSet::new())),
        });
        if let Ok(mut owners) = REPORT_OWNERS.get_or_init(Default::default).lock() {
            owners.retain(|_, owner| owner.strong_count() > 0);
            owners.insert(config.to_path_buf(), Arc::downgrade(&owner));
        }
        owner
    }
}

impl Drop for ReportOwner {
    fn drop(&mut self) {
        self.shutdown.send_replace(true);
    }
}

struct ReportRegistration {
    active: Arc<Mutex<HashSet<Uuid>>>,
    run_id: Uuid,
}

impl Drop for ReportRegistration {
    fn drop(&mut self) {
        if let Ok(mut active) = self.active.lock() {
            active.remove(&self.run_id);
        }
    }
}

fn spawn_report(config: &Path, run_id: Uuid, work: impl Future<Output = ()> + Send + 'static) {
    let owner = REPORT_OWNERS
        .get_or_init(Default::default)
        .lock()
        .ok()
        .and_then(|owners| owners.get(config).and_then(Weak::upgrade));
    let Some(owner) = owner else { return };
    let active = owner.active.clone();
    if !active.lock().is_ok_and(|mut active| active.insert(run_id)) {
        return;
    }
    let mut shutdown = owner.shutdown.subscribe();
    drop(owner);
    tokio::spawn(async move {
        let _registration = ReportRegistration { active, run_id };
        tokio::select! {
            _ = work => {},
            _ = shutdown.wait_for(|stopped| *stopped) => {},
        }
    });
}

const REPORT_ATTEMPTS: u32 = 6;

fn execution_id(run_id: Uuid) -> Uuid {
    let input = [b"remote-build-executor".as_slice(), run_id.as_bytes()].concat();
    let digest = blake3::hash(&input);
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&digest.as_bytes()[..16]);
    Uuid::from_bytes(bytes)
}

fn retry_delay(failures: u32) -> Duration {
    Duration::from_secs(1_u64 << failures.min(5))
}

struct LocalAttempt((PathBuf, Uuid));

impl LocalAttempt {
    fn new(config: &Path, run_id: Uuid) -> Result<Self, ProjectError> {
        let key = (config.to_path_buf(), run_id);
        LOCAL_ATTEMPTS
            .get_or_init(Default::default)
            .lock()
            .map_err(|_| ProjectError::ContextUnavailable)?
            .insert(key.clone());
        Ok(Self(key))
    }
}

impl Drop for LocalAttempt {
    fn drop(&mut self) {
        if let Ok(mut attempts) = LOCAL_ATTEMPTS.get_or_init(Default::default).lock() {
            attempts.remove(&self.0);
        }
    }
}

fn executor_lock(config: &Path, run_id: Uuid) -> Result<Arc<RunLock>, ProjectError> {
    let mut locks = EXECUTOR_LOCKS
        .get_or_init(Default::default)
        .lock()
        .map_err(|_| ProjectError::ContextUnavailable)?;
    locks.retain(|_, lock| lock.strong_count() > 0);
    let entry = locks.entry((config.to_path_buf(), run_id)).or_default();
    if let Some(lock) = entry.upgrade() {
        return Ok(lock);
    }
    let lock = Arc::new(RunLock::new(()));
    *entry = Arc::downgrade(&lock);
    Ok(lock)
}

fn chunk_offset_response(held: u64, offset: u64) -> Option<ProjectResponse> {
    (held != offset).then_some(ProjectResponse::RemoteBuildChunkStaged { held })
}

fn issuer_matches(authority: &str, issuer: &str) -> bool {
    authority == issuer
}

fn confirmation_terminal(confirmation: Confirmation) -> Option<RemoteBuildState> {
    match confirmation {
        Confirmation::Admitted => None,
        Confirmation::Withdrawn => Some(RemoteBuildState::Refused),
        Confirmation::Unavailable => Some(RemoteBuildState::Unconfirmed),
    }
}

async fn cleanup(config: &Path, row: &JournalRow) -> Result<(), ProjectError> {
    if let Some(root) = &row.resource_path {
        remove_run_root(root).await?;
        Journal::set_resources(config, row.record.run_id, RemoteRole::Executor, None, 0, None).await?;
    }
    Ok(())
}

async fn terminal(
    config: &Path,
    context: &BusRpcContext,
    peer: Option<&DelegationPeer>,
    row: &JournalRow,
    state: RemoteBuildState,
) -> Result<(), ProjectError> {
    let cause = match state {
        RemoteBuildState::Refused => BuildFailure::TargetNotAuthorized,
        RemoteBuildState::Unconfirmed | RemoteBuildState::FailedBeforeStart => BuildFailure::PreparationFailed,
        _ => BuildFailure::TransferFailed,
    };
    terminal_with_cause(config, context, peer, row, state, cause).await
}

async fn terminal_with_cause(
    config: &Path,
    context: &BusRpcContext,
    peer: Option<&DelegationPeer>,
    row: &JournalRow,
    state: RemoteBuildState,
    cause: BuildFailure,
) -> Result<(), ProjectError> {
    if !Journal::advance_with_cause(
        config,
        row.record.run_id,
        RemoteRole::Executor,
        row.state,
        state,
        Some(cause),
    )
    .await?
    {
        return Err(ProjectError::RemoteBuildInvalid);
    }
    cleanup(config, row).await?;
    if let (Some(peer), Ok(target)) = (peer.cloned(), row.record.source_machine.parse::<MachineIssuerId>()) {
        let context = context.clone();
        let config = config.to_path_buf();
        let report_config = config.clone();
        let reader = row.record.source_machine.clone();
        let run_id = row.record.run_id;
        spawn_report(&config, run_id, async move {
            for attempt_number in 0..REPORT_ATTEMPTS {
                match tokio::time::timeout(Duration::from_secs(10), authorized_machines(&context, &report_config)).await
                {
                    Ok(Ok(machines))
                        if !machines
                            .iter()
                            .any(|machine| machine.machine_id.eq_ignore_ascii_case(&reader)) =>
                    {
                        break;
                    }
                    Err(_) | Ok(Err(_)) => {
                        tokio::time::sleep(retry_delay(attempt_number)).await;
                        continue;
                    }
                    Ok(Ok(_)) => {}
                }
                let attempt = tokio::time::timeout(Duration::from_secs(10), async {
                    if let Ok(status) = dispatch_read_machine_status(&context, ReadMachineStatusInput {}).await {
                        let response: Result<RemoteBuildReportedOutput, _> = peer
                            .call(
                                target.clone(),
                                "reportRemoteBuild",
                                ReportRemoteBuildInput {
                                    requester: status.status.transport_identity.to_string(),
                                    run_id,
                                    frames: Vec::new(),
                                    notice: Some(RemoteReportNotice::PreStartFailure {
                                        state,
                                        cause: Some(cause),
                                    }),
                                },
                            )
                            .await;
                        if response.is_ok() {
                            return true;
                        }
                    }
                    false
                })
                .await;
                if matches!(attempt, Ok(true)) {
                    break;
                }
                tokio::time::sleep(retry_delay(attempt_number)).await;
            }
        });
    }
    Ok(())
}

async fn checked_row(
    config: &Path,
    checks: &AdmissionChecks,
    run_id: Uuid,
    requester: &str,
) -> Result<JournalRow, ProjectError> {
    let row = Journal::read(config, run_id, RemoteRole::Executor)
        .await?
        .ok_or(ProjectError::RemoteBuildRefused)?;
    checks
        .check_admission(&row.record, requester, &row.record.steps)
        .await?;
    Ok(row)
}

async fn confirm_row(
    config: &Path,
    context: &BusRpcContext,
    peer: Option<&DelegationPeer>,
    checks: &AdmissionChecks,
    row: &JournalRow,
) -> Result<(), ProjectError> {
    let confirmation = checks
        .confirm_with_authority(&row.record.authority, row.record.run_id)
        .await;
    let Some(state) = confirmation_terminal(confirmation) else {
        return Ok(());
    };
    terminal(config, context, peer, row, state).await?;
    Err(if state == RemoteBuildState::Refused {
        ProjectError::RemoteBuildRefused
    } else {
        ProjectError::RemoteUnavailable
    })
}

impl Actor {
    pub(in crate::project) fn report_owner(config: &Path) -> impl Send + 'static {
        ReportOwner::register(config)
    }

    /// Recover executor claims left by an earlier process.
    async fn recover_executor_at_startup(&self) -> Result<(), ProjectError> {
        let tickets = self.tickets.get().ok_or(ProjectError::RemoteUnavailable)?;
        for run_id in Journal::list_nonterminal(&self.config_dir, RemoteRole::Executor).await? {
            let lock = executor_lock(&self.config_dir, run_id)?;
            let _guard = lock.lock().await;
            let Some(row) = Journal::read(&self.config_dir, run_id, RemoteRole::Executor).await? else {
                continue;
            };
            if !matches!(
                row.state,
                RemoteBuildState::StartAttempted | RemoteBuildState::Executing
            ) {
                continue;
            }
            if row.state == RemoteBuildState::StartAttempted
                && LOCAL_ATTEMPTS
                    .get_or_init(Default::default)
                    .lock()
                    .map_err(|_| ProjectError::ContextUnavailable)?
                    .contains(&(self.config_dir.clone(), run_id))
            {
                continue;
            }
            let result = tickets
                .read_build_run(ReadBuildRunInput {
                    run_id: execution_id(run_id),
                })
                .await;
            if !matches!(&result, Ok(_) | Err(TicketError::NotFound)) {
                return Err(ProjectError::RemoteUnavailable);
            }
            if matches!(&result, Err(TicketError::NotFound)) && row.state != RemoteBuildState::StartAttempted {
                return Err(ProjectError::RemoteUnavailable);
            }
            match result {
                Ok(output) => {
                    if row.state == RemoteBuildState::StartAttempted {
                        Journal::advance(
                            &self.config_dir,
                            run_id,
                            RemoteRole::Executor,
                            RemoteBuildState::StartAttempted,
                            RemoteBuildState::Executing,
                        )
                        .await?;
                    }
                    if output.run.state != BuildRunState::Running {
                        let workspace = Path::new(&output.run.workspace_identity);
                        let log_dir = row
                            .resource_path
                            .as_ref()
                            .and_then(|path| path.to_str())
                            .or(output.run.log_destination.as_deref());
                        let (stdout, stderr) = build_log_paths(workspace, log_dir, execution_id(run_id));
                        let length = |path: PathBuf| async move {
                            match tokio::fs::metadata(path).await {
                                Ok(metadata) => Ok(metadata.len()),
                                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(0),
                                Err(error) => Err(ProjectError::from(error)),
                            }
                        };
                        let outcome = RemoteOutcome {
                            state: output.run.state,
                            exit_code: output.run.exit_code,
                            failure: output.run.failure_category,
                            lengths: BuildOutputLengths {
                                stdout: length(stdout).await?,
                                stderr: length(stderr).await?,
                            },
                        };
                        Journal::freeze(&self.config_dir, run_id, RemoteRole::Executor, &outcome).await?;
                    }
                    self.start_reporter(run_id, row.record.source_machine);
                }
                Err(TicketError::NotFound) if row.state == RemoteBuildState::StartAttempted => {
                    terminal(
                        &self.config_dir,
                        &self.context,
                        self.delegation_peer.as_ref(),
                        &row,
                        RemoteBuildState::FailedBeforeStart,
                    )
                    .await?;
                }
                Err(_) => return Err(ProjectError::RemoteUnavailable),
            }
        }
        for run_id in Journal::list_prestart_resources(&self.config_dir).await? {
            let lock = executor_lock(&self.config_dir, run_id)?;
            let _guard = lock.lock().await;
            if let Some(row) = Journal::read(&self.config_dir, run_id, RemoteRole::Executor).await?
                && matches!(
                    row.state,
                    RemoteBuildState::Refused
                        | RemoteBuildState::Unconfirmed
                        | RemoteBuildState::FailedBeforeStart
                        | RemoteBuildState::Abandoned
                )
            {
                cleanup(&self.config_dir, &row).await?;
            }
        }
        Ok(())
    }

    /// Reap stale staging and expired completed executor resources.
    pub(in crate::project) async fn sweep_executor(&self) -> Result<(), ProjectError> {
        self.recover_executor_at_startup().await?;
        let now = chrono::Utc::now().timestamp();
        for run_id in Journal::list_stale_staging(&self.config_dir, now - 3600).await? {
            let lock = executor_lock(&self.config_dir, run_id)?;
            let _guard = lock.lock().await;
            if let Some(row) = Journal::read(&self.config_dir, run_id, RemoteRole::Executor).await?
                && matches!(row.state, RemoteBuildState::Staging | RemoteBuildState::Prepared)
                && row.progress_at < now - 3600
            {
                terminal(
                    &self.config_dir,
                    &self.context,
                    self.delegation_peer.as_ref(),
                    &row,
                    RemoteBuildState::Abandoned,
                )
                .await?;
            }
        }
        for run_id in Journal::list_unreleased_finished(&self.config_dir, now - 86400).await? {
            let lock = executor_lock(&self.config_dir, run_id)?;
            let _guard = lock.lock().await;
            if let Some(row) = Journal::read(&self.config_dir, run_id, RemoteRole::Executor).await?
                && row.state == RemoteBuildState::Finished
            {
                cleanup(&self.config_dir, &row).await?;
            }
        }
        Ok(())
    }

    /// Resume delivery from the lengths acknowledged by the reader.
    pub(super) fn start_reporter(&self, run_id: Uuid, reader_machine: String) {
        Self::launch_reporter(
            self.config_dir.clone(),
            self.context.clone(),
            self.delegation_peer.clone(),
            self.tickets.get(),
            run_id,
            reader_machine,
        );
    }

    pub(super) fn launch_reporter(
        config: PathBuf,
        context: BusRpcContext,
        peer: Option<DelegationPeer>,
        tickets: Option<Arc<dyn TicketSudoService>>,
        run_id: Uuid,
        reader_machine: String,
    ) {
        let report_config = config.clone();
        spawn_report(&config, run_id, async move {
            let (Some(tickets), Ok(target)) = (tickets, reader_machine.parse::<MachineIssuerId>()) else {
                return;
            };
            let config = report_config;
            let local_run_id = match Journal::read(&config, run_id, RemoteRole::Executor).await {
                Ok(Some(_)) => execution_id(run_id),
                Ok(None) => run_id,
                Err(_) => return,
            };
            let mut held = None;
            let mut failures = 0;
            let mut local_failures = 0;
            loop {
                // Persist a terminal result before any network operation, even if the reader is offline.
                let run = match tickets
                    .read_build_run(ReadBuildRunInput { run_id: local_run_id })
                    .await
                {
                    Ok(output) => output.run,
                    Err(_) => {
                        local_failures += 1;
                        if local_failures >= REPORT_ATTEMPTS {
                            break;
                        }
                        tokio::time::sleep(retry_delay(local_failures - 1)).await;
                        continue;
                    }
                };
                let terminal = run.state != BuildRunState::Running;
                if terminal {
                    let row = match Journal::read(&config, run_id, RemoteRole::Executor).await {
                        Ok(row) => row,
                        Err(_) => {
                            local_failures += 1;
                            if local_failures >= REPORT_ATTEMPTS {
                                break;
                            }
                            tokio::time::sleep(retry_delay(local_failures - 1)).await;
                            continue;
                        }
                    };
                    if let Some(row) = row
                        && row.state != RemoteBuildState::Finished
                    {
                        let log_dir = row
                            .resource_path
                            .as_ref()
                            .and_then(|path| path.to_str())
                            .or(run.log_destination.as_deref());
                        let (stdout, stderr) =
                            build_log_paths(Path::new(&run.workspace_identity), log_dir, local_run_id);
                        let mut lengths = BuildOutputLengths { stdout: 0, stderr: 0 };
                        let mut valid = true;
                        for (path, length) in [(stdout, &mut lengths.stdout), (stderr, &mut lengths.stderr)] {
                            match tokio::fs::metadata(path).await {
                                Ok(metadata) => *length = metadata.len(),
                                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                                Err(_) => valid = false,
                            }
                        }
                        let outcome = RemoteOutcome {
                            state: run.state,
                            exit_code: run.exit_code,
                            failure: run.failure_category,
                            lengths,
                        };
                        if !valid
                            || Journal::freeze(&config, run_id, RemoteRole::Executor, &outcome)
                                .await
                                .is_err()
                        {
                            local_failures += 1;
                            if local_failures >= REPORT_ATTEMPTS {
                                break;
                            }
                            tokio::time::sleep(retry_delay(local_failures - 1)).await;
                            continue;
                        }
                    }
                }
                local_failures = 0;
                match tokio::time::timeout(Duration::from_secs(10), authorized_machines(&context, &config)).await {
                    Ok(Ok(machines))
                        if !machines
                            .iter()
                            .any(|machine| machine.machine_id.eq_ignore_ascii_case(&reader_machine)) =>
                    {
                        // Keep watching a running local execution until its result is durable.
                        if terminal {
                            break;
                        }
                        tokio::time::sleep(Duration::from_secs(5)).await;
                        continue;
                    }
                    Err(_) | Ok(Err(_)) => {
                        failures += 1;
                        if terminal && failures >= REPORT_ATTEMPTS {
                            break;
                        }
                        tokio::time::sleep(retry_delay(failures - 1)).await;
                        continue;
                    }
                    Ok(Ok(_)) => {}
                }
                let previous_held = held.clone();
                let attempt = tokio::time::timeout(Duration::from_secs(10), async {
                    let peer = peer.as_ref().ok_or(ProjectError::RemoteUnavailable)?;
                    let local = dispatch_read_machine_status(&context, ReadMachineStatusInput {})
                        .await
                        .map_err(|_| ProjectError::RemoteUnavailable)?
                        .status
                        .transport_identity
                        .to_string();
                    if held.is_none() {
                        let reply: RemoteBuildReportedOutput = peer
                            .call(
                                target.clone(),
                                "reportRemoteBuild",
                                ReportRemoteBuildInput {
                                    requester: local.clone(),
                                    run_id,
                                    frames: Vec::new(),
                                    notice: None,
                                },
                            )
                            .await
                            .map_err(|_| ProjectError::RemoteUnavailable)?;
                        held = Some(reply.held);
                    }
                    let row = Journal::read(&config, run_id, RemoteRole::Executor).await?;
                    let workspace = Path::new(&run.workspace_identity);
                    let log_dir = row
                        .as_ref()
                        .and_then(|row| row.resource_path.as_ref())
                        .and_then(|path| path.to_str())
                        .or(run.log_destination.as_deref());
                    let (stdout, stderr) = build_log_paths(workspace, log_dir, local_run_id);
                    let offsets = held.as_ref().ok_or(ProjectError::RemoteBuildInvalid)?;
                    let mut frames = Vec::new();
                    let mut lengths = BuildOutputLengths { stdout: 0, stderr: 0 };
                    for (path, offset, channel, length) in [
                        (stdout, offsets.stdout, BuildOutputChannel::Stdout, &mut lengths.stdout),
                        (stderr, offsets.stderr, BuildOutputChannel::Stderr, &mut lengths.stderr),
                    ] {
                        match tokio::fs::File::open(path).await {
                            Ok(mut file) => {
                                *length = file.metadata().await?.len();
                                if offset < *length {
                                    file.seek(std::io::SeekFrom::Start(offset)).await?;
                                    let mut bytes = vec![0; (*length - offset).min(65536) as usize];
                                    let count = file.read(&mut bytes).await?;
                                    bytes.truncate(count);
                                    frames.push(BuildOutputFrame { channel, offset, bytes });
                                }
                            }
                            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                            Err(error) => return Err(error.into()),
                        }
                    }
                    let complete = run.state != BuildRunState::Running
                        && offsets.stdout == lengths.stdout
                        && offsets.stderr == lengths.stderr;
                    let notice = if complete {
                        let outcome = RemoteOutcome {
                            state: run.state,
                            exit_code: run.exit_code,
                            failure: run.failure_category,
                            lengths,
                        };
                        Some(RemoteReportNotice::Finished { outcome })
                    } else {
                        None
                    };
                    let reply: RemoteBuildReportedOutput = peer
                        .call(
                            target.clone(),
                            "reportRemoteBuild",
                            ReportRemoteBuildInput {
                                requester: local,
                                run_id,
                                frames,
                                notice,
                            },
                        )
                        .await
                        .map_err(|_| ProjectError::RemoteUnavailable)?;
                    held = Some(reply.held);
                    Ok::<bool, ProjectError>(complete)
                })
                .await;
                if matches!(attempt, Ok(Ok(true))) {
                    break;
                }
                if !matches!(attempt, Ok(Ok(_))) || (terminal && held == previous_held) {
                    failures += 1;
                    if terminal && failures >= REPORT_ATTEMPTS {
                        break;
                    }
                } else {
                    failures = 0;
                }
                tokio::time::sleep(if failures == 0 {
                    Duration::from_secs(1)
                } else {
                    retry_delay(failures - 1)
                })
                .await;
            }
        });
    }
    pub(in crate::project) async fn spawn_begin_remote_build_staging(
        &self,
        request: ProjectRequest,
        reads: &mut JoinSet<()>,
    ) {
        let checks = AdmissionChecks::new(self);
        let config = self.config_dir.clone();
        let context = self.context.clone();
        let peer = self.delegation_peer.clone();
        reads.spawn(async move {
            let result = async {
                let ProjectRequestPayload::BeginRemoteBuildStaging { requester, run_id } = request.payload else {
                    unreachable!()
                };
                let lock = executor_lock(&config, run_id)?;
                let _guard = lock.lock().await;
                let row = checked_row(&config, &checks, run_id, &requester).await?;
                if row.state == RemoteBuildState::Prepared
                    || (row.state == RemoteBuildState::Staging && row.resource_path.is_some())
                {
                    return Ok(ProjectResponse::RemoteBuildStagingBegun);
                }
                if row.state != RemoteBuildState::Staging {
                    return Err(ProjectError::RemoteBuildInvalid);
                }
                confirm_row(&config, &context, peer.as_ref(), &checks, &row).await?;
                let root = create_run_root(&config, run_id)?;
                if let Err(error) =
                    Journal::set_resources(&config, run_id, RemoteRole::Executor, Some(&root), 0, None).await
                {
                    remove_run_root(&root).await?;
                    return Err(error);
                }
                tokio::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(root.join("staged"))
                    .await?;
                Ok(ProjectResponse::RemoteBuildStagingBegun)
            }
            .await;
            let _ = request.reply_to.send(result);
        });
    }

    pub(in crate::project) async fn spawn_stage_remote_build_chunk(
        &self,
        request: ProjectRequest,
        reads: &mut JoinSet<()>,
    ) {
        let checks = AdmissionChecks::new(self);
        let config = self.config_dir.clone();
        reads.spawn(async move {
            let result = async {
                let ProjectRequestPayload::StageRemoteBuildChunk {
                    requester,
                    run_id,
                    offset,
                    bytes,
                } = request.payload
                else {
                    unreachable!()
                };
                let lock = executor_lock(&config, run_id)?;
                let _guard = lock.lock().await;
                let row = Journal::read(&config, run_id, RemoteRole::Executor)
                    .await?
                    .ok_or(ProjectError::RemoteBuildRefused)?;
                checks
                    .check_admission(&row.record, &requester, &row.record.steps)
                    .await?;
                if row.state != RemoteBuildState::Staging {
                    return Err(ProjectError::RemoteBuildInvalid);
                }
                if let Some(response) = chunk_offset_response(row.staged_length, offset) {
                    return Ok(response);
                }
                let root = row
                    .resource_path
                    .as_ref()
                    .ok_or(ProjectError::RemoteBuildInvalid)?;
                let mut file = tokio::fs::OpenOptions::new()
                    .append(true)
                    .open(root.join("staged"))
                    .await?;
                if file.metadata().await?.len() != offset {
                    return Err(ProjectError::RemoteBuildInvalid);
                }
                file.write_all(&bytes).await?;
                file.sync_data().await?;
                let held = offset
                    .checked_add(bytes.len() as u64)
                    .ok_or(ProjectError::RemoteBuildInvalid)?;
                Journal::set_resources(&config, run_id, RemoteRole::Executor, Some(root), held, None).await?;
                Ok(ProjectResponse::RemoteBuildChunkStaged { held })
            }
            .await;
            let _ = request.reply_to.send(result);
        });
    }

    pub(in crate::project) async fn spawn_complete_remote_build_staging(
        &self,
        request: ProjectRequest,
        reads: &mut JoinSet<()>,
    ) {
        let checks = AdmissionChecks::new(self);
        let config = self.config_dir.clone();
        let context = self.context.clone();
        let peer = self.delegation_peer.clone();
        reads.spawn(async move {
            let result = async {
                let ProjectRequestPayload::CompleteRemoteBuildStaging {
                    requester,
                    run_id,
                    total_length,
                    digest,
                } = request.payload
                else {
                    unreachable!()
                };
                let lock = executor_lock(&config, run_id)?;
                let _guard = lock.lock().await;
                let row = checked_row(&config, &checks, run_id, &requester).await?;
                let root = row
                    .resource_path
                    .as_ref()
                    .ok_or(ProjectError::RemoteBuildInvalid)?;
                let workspace = root.join("workspace");
                if row.state == RemoteBuildState::Prepared
                    && row.staged_length == total_length
                    && row.staged_digest.as_deref() == Some(&digest)
                {
                    return Ok(ProjectResponse::RemoteBuildStagingCompleted {
                        workspace_identity: workspace.to_string_lossy().into_owned(),
                    });
                }
                if row.state != RemoteBuildState::Staging || row.staged_length != total_length {
                    return Err(ProjectError::RemoteBuildInvalid);
                }
                let prepared = async {
                    verify_digest(&root.join("staged"), total_length, &digest).await?;
                    crate::workshop::validate_build(&crate::workshop::BuildPayload {
                        payload_version: crate::workshop::ROOM_PAYLOAD_VERSION,
                        name: row.record.build_name.clone(),
                        steps: row.record.steps.clone(),
                    })
                    .map_err(|_| ProjectError::RemoteBuildInvalid)?;
                    materialize(&root.join("staged"), &workspace).await?;
                    Journal::set_resources(
                        &config,
                        run_id,
                        RemoteRole::Executor,
                        Some(root),
                        total_length,
                        Some(&digest),
                    )
                    .await?;
                    if !Journal::advance(
                        &config,
                        run_id,
                        RemoteRole::Executor,
                        RemoteBuildState::Staging,
                        RemoteBuildState::Prepared,
                    )
                    .await?
                    {
                        return Err(ProjectError::RemoteBuildInvalid);
                    }
                    Ok(ProjectResponse::RemoteBuildStagingCompleted {
                        workspace_identity: workspace.to_string_lossy().into_owned(),
                    })
                }
                .await;
                if prepared.is_err() {
                    terminal(&config, &context, peer.as_ref(), &row, RemoteBuildState::Abandoned).await?;
                }
                prepared
            }
            .await;
            let _ = request.reply_to.send(result);
        });
    }

    pub(in crate::project) async fn spawn_start_remote_build(&self, request: ProjectRequest, reads: &mut JoinSet<()>) {
        let checks = AdmissionChecks::new(self);
        let config = self.config_dir.clone();
        let context = self.context.clone();
        let peer = self.delegation_peer.clone();
        let tickets = self.tickets.get();
        reads.spawn(async move {
            let result = async {
                let ProjectRequestPayload::StartRemoteBuild { requester, run_id } = request.payload else {
                    unreachable!()
                };
                let lock = executor_lock(&config, run_id)?;
                let _guard = lock.lock().await;
                let row = checked_row(&config, &checks, run_id, &requester).await?;
                if matches!(
                    row.state,
                    RemoteBuildState::StartAttempted | RemoteBuildState::Executing | RemoteBuildState::Finished
                ) {
                    let tickets = tickets.as_ref().ok_or(ProjectError::RemoteUnavailable)?;
                    tickets
                        .read_build_run(ReadBuildRunInput {
                            run_id: execution_id(run_id),
                        })
                        .await
                        .map_err(|_| ProjectError::RemoteUnavailable)?;
                    if row.state == RemoteBuildState::StartAttempted {
                        Journal::advance(
                            &config,
                            run_id,
                            RemoteRole::Executor,
                            RemoteBuildState::StartAttempted,
                            RemoteBuildState::Executing,
                        )
                        .await?;
                    }
                    return Ok(ProjectResponse::RemoteBuildStarted);
                }
                if row.state != RemoteBuildState::Prepared {
                    return Err(ProjectError::RemoteBuildInvalid);
                }
                confirm_row(&config, &context, peer.as_ref(), &checks, &row).await?;
                let attempt = LocalAttempt::new(&config, run_id)?;
                if !Journal::advance(
                    &config,
                    run_id,
                    RemoteRole::Executor,
                    RemoteBuildState::Prepared,
                    RemoteBuildState::StartAttempted,
                )
                .await?
                {
                    return Err(ProjectError::RemoteBuildInvalid);
                }
                let attempted = Journal::read(&config, run_id, RemoteRole::Executor)
                    .await?
                    .ok_or(ProjectError::RemoteBuildInvalid)?;
                if checked_row(&config, &checks, run_id, &requester)
                    .await
                    .is_err()
                {
                    terminal_with_cause(
                        &config,
                        &context,
                        peer.as_ref(),
                        &attempted,
                        RemoteBuildState::FailedBeforeStart,
                        BuildFailure::TargetNotAuthorized,
                    )
                    .await?;
                    return Err(ProjectError::RemoteBuildRefused);
                }
                let root = attempted
                    .resource_path
                    .as_ref()
                    .ok_or(ProjectError::RemoteBuildInvalid)?;
                let tickets = tickets.as_ref().ok_or(ProjectError::RemoteUnavailable)?;
                let service = tickets.clone();
                let input = PrepareRemoteExecutionInput {
                    run_id: execution_id(run_id),
                    build_id: attempted.record.build_id,
                    build_name: attempted.record.build_name.clone(),
                    steps: attempted.record.steps.clone(),
                    workspace: root.join("workspace"),
                    log_dir: Some(root.to_string_lossy().into_owned()),
                };
                // Ticket owns its operation after dispatch; keep the marker alive if this request is cancelled.
                let output = tokio::spawn(async move {
                    let _attempt = attempt;
                    service.prepare_remote_execution(input).await
                })
                .await
                .map_err(|_| ProjectError::RemoteUnavailable)?;
                if output.is_err() {
                    match tickets
                        .read_build_run(ReadBuildRunInput {
                            run_id: execution_id(run_id),
                        })
                        .await
                    {
                        Ok(_) => {}
                        Err(TicketError::NotFound) => {
                            terminal(
                                &config,
                                &context,
                                peer.as_ref(),
                                &attempted,
                                RemoteBuildState::FailedBeforeStart,
                            )
                            .await?;
                            return Err(ProjectError::RemoteUnavailable);
                        }
                        Err(_) => return Err(ProjectError::RemoteUnavailable),
                    }
                }
                if !Journal::advance(
                    &config,
                    run_id,
                    RemoteRole::Executor,
                    RemoteBuildState::StartAttempted,
                    RemoteBuildState::Executing,
                )
                .await?
                {
                    return Err(ProjectError::RemoteBuildInvalid);
                }
                Actor::launch_reporter(
                    config.clone(),
                    context.clone(),
                    peer.clone(),
                    Some(tickets.clone()),
                    run_id,
                    attempted.record.source_machine.clone(),
                );
                Ok(ProjectResponse::RemoteBuildStarted)
            }
            .await;
            let _ = request.reply_to.send(result);
        });
    }

    pub(in crate::project) async fn spawn_abandon_remote_build(
        &self,
        request: ProjectRequest,
        reads: &mut JoinSet<()>,
    ) {
        let checks = AdmissionChecks::new(self);
        let config = self.config_dir.clone();
        let context = self.context.clone();
        let peer = self.delegation_peer.clone();
        reads.spawn(async move {
            let result = async {
                let ProjectRequestPayload::AbandonRemoteBuild { requester, run_id } = request.payload else {
                    unreachable!()
                };
                let lock = executor_lock(&config, run_id)?;
                let _guard = lock.lock().await;
                if Journal::read(&config, run_id, RemoteRole::Executor)
                    .await?
                    .is_none()
                {
                    if !authorized_machines(&context, &config)
                        .await?
                        .iter()
                        .any(|machine| machine.machine_id.eq_ignore_ascii_case(&requester))
                    {
                        return Err(ProjectError::RemoteBuildRefused);
                    }
                    let local = dispatch_read_machine_status(&context, ReadMachineStatusInput {})
                        .await
                        .map_err(|_| ProjectError::RemoteUnavailable)?
                        .status
                        .transport_identity
                        .to_string();
                    if Journal::abandon_missing(&config, run_id, &requester, &local).await? {
                        return Ok(ProjectResponse::RemoteBuildAbandoned);
                    }
                }
                let row = checked_row(&config, &checks, run_id, &requester).await?;
                if row.state != RemoteBuildState::Abandoned {
                    terminal(&config, &context, peer.as_ref(), &row, RemoteBuildState::Abandoned).await?;
                }
                Ok(ProjectResponse::RemoteBuildAbandoned)
            }
            .await;
            let _ = request.reply_to.send(result);
        });
    }

    pub(in crate::project) async fn spawn_cancel_remote_build(&self, request: ProjectRequest, reads: &mut JoinSet<()>) {
        let config = self.config_dir.clone();
        let context = self.context.clone();
        let tickets = self.tickets.get();
        let peer = self.delegation_peer.clone();
        let owners = self.remote_owners.clone();
        reads.spawn(async move {
            let result = async {
                let ProjectRequestPayload::CancelRemoteBuild { requester, run_id } = request.payload else {
                    unreachable!()
                };
                let lock = executor_lock(&config, run_id)?;
                let _guard = lock.lock().await;
                let Some(row) = Journal::read(&config, run_id, RemoteRole::Executor).await? else {
                    drop(_guard);
                    let answer = super::owner::cancel_owner_for_controller(
                        &config,
                        &context,
                        tickets.clone(),
                        peer.clone(),
                        &owners,
                        &requester,
                        run_id,
                    )
                    .await?;
                    return Ok(ProjectResponse::RemoteBuildCancelAnswered { answer });
                };
                if !requester.eq_ignore_ascii_case(&row.record.source_machine)
                    && !requester.eq_ignore_ascii_case(&row.record.authority)
                {
                    return Err(ProjectError::RemoteBuildRefused);
                }
                let local = dispatch_read_machine_status(&context, ReadMachineStatusInput {})
                    .await
                    .map_err(|_| ProjectError::RemoteUnavailable)?
                    .status
                    .transport_identity
                    .to_string();
                if !authorized_machines(&context, &config)
                    .await?
                    .iter()
                    .any(|machine| machine.machine_id.eq_ignore_ascii_case(&requester))
                    || !row.record.target_machine.eq_ignore_ascii_case(&local)
                {
                    return Err(ProjectError::RemoteBuildRefused);
                }
                let answer = match row.state {
                    RemoteBuildState::Staging | RemoteBuildState::Prepared => {
                        terminal_with_cause(
                            &config,
                            &context,
                            peer.as_ref(),
                            &row,
                            RemoteBuildState::Abandoned,
                            BuildFailure::Cancelled,
                        )
                        .await?;
                        CancelAnswer::AbandonedBeforeStart
                    }
                    RemoteBuildState::Abandoned => CancelAnswer::AbandonedBeforeStart,
                    RemoteBuildState::Finished => CancelAnswer::AlreadyFinished {
                        outcome: row.outcome.ok_or(ProjectError::RemoteBuildInvalid)?,
                    },
                    RemoteBuildState::Executing => {
                        tickets
                            .ok_or(ProjectError::RemoteUnavailable)?
                            .cancel_build_run(CancelBuildRunInput {
                                run_id: execution_id(run_id),
                            })
                            .await
                            .map_err(|_| ProjectError::RemoteUnavailable)?;
                        CancelAnswer::CancellationRequested
                    }
                    _ => return Err(ProjectError::RemoteBuildInvalid),
                };
                Ok(ProjectResponse::RemoteBuildCancelAnswered { answer })
            }
            .await;
            let _ = request.reply_to.send(result);
        });
    }

    pub(in crate::project) async fn spawn_release_remote_build(
        &self,
        request: ProjectRequest,
        reads: &mut JoinSet<()>,
    ) {
        let checks = AdmissionChecks::new(self);
        let config = self.config_dir.clone();
        reads.spawn(async move {
            let result = async {
                let ProjectRequestPayload::ReleaseRemoteBuild { requester, run_id } = request.payload else {
                    unreachable!()
                };
                let lock = executor_lock(&config, run_id)?;
                let _guard = lock.lock().await;
                let row = checked_row(&config, &checks, run_id, &requester).await?;
                if row.state != RemoteBuildState::Finished {
                    return Err(ProjectError::RemoteBuildInvalid);
                }
                cleanup(&config, &row).await?;
                Ok(ProjectResponse::RemoteBuildReleased)
            }
            .await;
            let _ = request.reply_to.send(result);
        });
    }

    pub(in crate::project) async fn spawn_read_remote_build(&self, request: ProjectRequest, reads: &mut JoinSet<()>) {
        let checks = AdmissionChecks::new(self);
        let config = self.config_dir.clone();
        let peer = self.delegation_peer.clone();
        let tickets = self.tickets.get();
        reads.spawn(async move {
            let ProjectRequestPayload::ReadRemoteBuild { run_id, .. } = &request.payload else {
                unreachable!()
            };
            match Journal::read(&config, *run_id, RemoteRole::Executor).await {
                Ok(None) => {
                    read_owner_projection(config, peer, tickets, request).await;
                    return;
                }
                Err(error) => {
                    let _ = request.reply_to.send(Err(error));
                    return;
                }
                Ok(Some(_)) => {}
            }
            let result = async {
                let ProjectRequestPayload::ReadRemoteBuild {
                    requester,
                    run_id,
                    stdout_from,
                    stderr_from,
                    limit,
                } = request.payload
                else {
                    unreachable!()
                };
                let row = checked_row(&config, &checks, run_id, &requester).await?;
                let mut frames = Vec::new();
                let mut lengths = BuildOutputLengths { stdout: 0, stderr: 0 };
                if let Some(root) = &row.resource_path {
                    let (stdout, stderr) =
                        build_log_paths(&root.join("workspace"), root.to_str(), execution_id(run_id));
                    for (path, offset, channel, held) in [
                        (stdout, stdout_from, BuildOutputChannel::Stdout, &mut lengths.stdout),
                        (stderr, stderr_from, BuildOutputChannel::Stderr, &mut lengths.stderr),
                    ] {
                        match tokio::fs::File::open(path).await {
                            Ok(mut file) => {
                                *held = file.metadata().await?.len();
                                if offset < *held {
                                    file.seek(std::io::SeekFrom::Start(offset)).await?;
                                    let mut bytes = vec![0; (*held - offset).min(u64::from(limit).min(65536)) as usize];
                                    let count = file.read(&mut bytes).await?;
                                    bytes.truncate(count);
                                    frames.push(BuildOutputFrame { channel, offset, bytes });
                                }
                            }
                            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                            Err(error) => return Err(error.into()),
                        }
                    }
                } else if let Some(outcome) = &row.outcome {
                    lengths = outcome.lengths.clone();
                }
                let outcome = row.outcome.or_else(|| {
                    row.cause.map(|failure| RemoteOutcome {
                        state: BuildRunState::Failed,
                        exit_code: None,
                        failure: Some(failure),
                        lengths: BuildOutputLengths { stdout: 0, stderr: 0 },
                    })
                });
                Ok(ProjectResponse::RemoteBuildRead {
                    state: row.state,
                    outcome,
                    frames,
                    lengths,
                    output_complete: None,
                    omissions: Vec::new(),
                })
            }
            .await;
            let _ = request.reply_to.send(result);
        });
    }
    /// Bind the handed record to the authenticated, authorized controller.
    pub(in crate::project) async fn spawn_admit_remote_build(&self, request: ProjectRequest, reads: &mut JoinSet<()>) {
        let ProjectRequestPayload::AdmitRemoteBuild { requester, record } = request.payload else {
            unreachable!()
        };
        let config = self.config_dir.clone();
        let context = self.context.clone();
        reads.spawn(async move {
            let result = async {
                let status = dispatch_read_machine_status(&context, ReadMachineStatusInput {})
                    .await
                    .map_err(|_| ProjectError::RemoteUnavailable)?
                    .status;
                let local = status.transport_identity.to_string();
                if !issuer_matches(&record.authority, &requester)
                    || !record.target_machine.eq_ignore_ascii_case(&local)
                    || !authorized_machines(&context, &config)
                        .await?
                        .iter()
                        .any(|machine| machine.machine_id.eq_ignore_ascii_case(&requester))
                {
                    return Err(ProjectError::RemoteBuildRefused);
                }
                let lock = executor_lock(&config, record.run_id)?;
                let _guard = lock.lock().await;
                let created = Journal::create(&config, RemoteRole::Executor, &record).await?;
                let existing = Journal::read(&config, record.run_id, RemoteRole::Executor)
                    .await?
                    .ok_or(ProjectError::RemoteBuildInvalid)?;
                if existing.record != record {
                    return Err(ProjectError::RemoteBuildRefused);
                }
                if created {
                    Journal::append_ledger(&config, record.run_id, RemoteRole::Executor, "admitted", &requester)
                        .await?;
                }
                Ok(ProjectResponse::RemoteBuildAdmitted)
            }
            .await;
            let _ = request.reply_to.send(result);
        });
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use uuid::Uuid;

    #[test]
    fn executor_execution_identity_is_stable_and_distinct() {
        let run = Uuid::nil();
        assert_ne!(super::execution_id(run), run);
        assert_eq!(super::execution_id(run), super::execution_id(run));
        assert_ne!(super::execution_id(run), super::execution_id(Uuid::from_u128(1)));
    }

    use super::{
        Confirmation, Journal, LOCAL_ATTEMPTS, LocalAttempt, RemoteBuildState, RemoteRole, ReportOwner,
        chunk_offset_response, cleanup, confirmation_terminal, create_run_root, executor_lock, issuer_matches,
        retry_delay, spawn_report, verify_digest,
    };
    use crate::project::messages::ProjectResponse;
    use crate::project::remote_build::admission::{AdmissionRecord, BuildRequester};
    use crate::project::remote_build::journal::eligible_prestart_proof;
    use crate::utils::migrations::apply_all_migrations;

    #[tokio::test]
    async fn report_owner_cancels_and_deduplicates_work() {
        let dir = tempfile::tempdir().unwrap();
        let owner = ReportOwner::register(dir.path());
        let id = Uuid::new_v4();
        let (started, ready) = tokio::sync::oneshot::channel();
        let (guard, cancelled) = tokio::sync::oneshot::channel::<()>();
        spawn_report(dir.path(), id, async move {
            let _guard = guard;
            let _ = started.send(());
            std::future::pending::<()>().await;
        });
        ready.await.unwrap();
        let (duplicate, duplicate_rx) = tokio::sync::oneshot::channel();
        spawn_report(dir.path(), id, async move {
            let _ = duplicate.send(());
        });
        assert!(duplicate_rx.await.is_err());
        drop(owner);
        assert!(cancelled.await.is_err());
    }

    #[test]
    fn report_backoff_is_bounded() {
        assert_eq!(retry_delay(0).as_secs(), 1);
        assert_eq!(retry_delay(5).as_secs(), 32);
        assert_eq!(retry_delay(100).as_secs(), 32);
    }

    #[tokio::test]
    async fn detached_preparation_keeps_marker_until_it_settles() {
        let dir = tempfile::tempdir().unwrap();
        let run = Uuid::new_v4();
        let key = (dir.path().to_path_buf(), run);
        let attempt = LocalAttempt::new(dir.path(), run).unwrap();
        let (release, waiting) = tokio::sync::oneshot::channel::<()>();
        let (finished, completion) = tokio::sync::oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            let _ = waiting.await;
            drop(attempt);
            let _ = finished.send(());
        });
        drop(task);
        assert!(LOCAL_ATTEMPTS.get().unwrap().lock().unwrap().contains(&key));
        release.send(()).unwrap();
        completion.await.unwrap();
        assert!(!LOCAL_ATTEMPTS.get().unwrap().lock().unwrap().contains(&key));
    }

    #[test]
    fn attempt_marker_is_removed_on_drop() {
        let dir = tempfile::tempdir().unwrap();
        let run = Uuid::new_v4();
        let key = (dir.path().to_path_buf(), run);
        let attempt = LocalAttempt::new(dir.path(), run).unwrap();
        assert!(LOCAL_ATTEMPTS.get().unwrap().lock().unwrap().contains(&key));
        drop(attempt);
        assert!(!LOCAL_ATTEMPTS.get().unwrap().lock().unwrap().contains(&key));
    }

    #[tokio::test]
    async fn run_locks_are_independent_and_same_run_is_exclusive() {
        let dir = tempfile::tempdir().unwrap();
        let run = Uuid::new_v4();
        let first = executor_lock(dir.path(), run).unwrap();
        let same = executor_lock(dir.path(), run).unwrap();
        let other = executor_lock(dir.path(), Uuid::new_v4()).unwrap();
        let guard = first.lock().await;
        assert!(same.try_lock().is_err());
        assert!(other.try_lock().is_ok());
        drop(guard);
        assert!(same.try_lock().is_ok());
    }

    fn record() -> AdmissionRecord {
        AdmissionRecord {
            run_id: Uuid::new_v4(),
            ticket_id: None,
            stage_number: None,
            build_id: Uuid::new_v4(),
            build_name: "build".into(),
            steps: Vec::new(),
            answers: BTreeMap::new(),
            requester: BuildRequester::User,
            authority: "controller".into(),
            source_machine: "source".into(),
            workspace_identity: "source-workspace".into(),
            target_machine: "executor".into(),
            delegation: None,
        }
    }

    #[test]
    fn mismatched_chunk_returns_held_offset() {
        assert!(matches!(
            chunk_offset_response(10, 4),
            Some(ProjectResponse::RemoteBuildChunkStaged { held: 10 })
        ));
        assert!(matches!(
            chunk_offset_response(10, 11),
            Some(ProjectResponse::RemoteBuildChunkStaged { held: 10 })
        ));
        assert!(chunk_offset_response(10, 10).is_none());
    }

    #[test]
    fn admission_requires_the_recorded_controller() {
        let record = record();
        assert!(issuer_matches(&record.authority, "controller"));
        assert!(!issuer_matches(&record.authority, "source"));
    }

    #[tokio::test]
    async fn start_attempt_is_single_use_and_excludes_abandon() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let record = record();
        Journal::create(dir.path(), RemoteRole::Executor, &record)
            .await
            .unwrap();
        assert!(
            Journal::advance(
                dir.path(),
                record.run_id,
                RemoteRole::Executor,
                RemoteBuildState::Staging,
                RemoteBuildState::Prepared
            )
            .await
            .unwrap()
        );
        assert!(
            Journal::advance(
                dir.path(),
                record.run_id,
                RemoteRole::Executor,
                RemoteBuildState::Prepared,
                RemoteBuildState::StartAttempted
            )
            .await
            .unwrap()
        );
        assert!(
            !Journal::advance(
                dir.path(),
                record.run_id,
                RemoteRole::Executor,
                RemoteBuildState::Prepared,
                RemoteBuildState::StartAttempted
            )
            .await
            .unwrap()
        );
        assert!(
            !Journal::advance(
                dir.path(),
                record.run_id,
                RemoteRole::Executor,
                RemoteBuildState::Prepared,
                RemoteBuildState::Abandoned
            )
            .await
            .unwrap()
        );
        assert_eq!(
            Journal::read(dir.path(), record.run_id, RemoteRole::Executor)
                .await
                .unwrap()
                .unwrap()
                .state,
            RemoteBuildState::StartAttempted
        );
    }

    #[tokio::test]
    async fn unavailable_confirmation_freezes_unconfirmed_not_refused() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let record = record();
        Journal::create(dir.path(), RemoteRole::Executor, &record)
            .await
            .unwrap();
        let state = confirmation_terminal(Confirmation::Unavailable).unwrap();
        assert_eq!(state, RemoteBuildState::Unconfirmed);
        assert!(
            Journal::advance(
                dir.path(),
                record.run_id,
                RemoteRole::Executor,
                RemoteBuildState::Staging,
                state
            )
            .await
            .unwrap()
        );
        let row = Journal::read(dir.path(), record.run_id, RemoteRole::Executor)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.state, RemoteBuildState::Unconfirmed);
        assert!(eligible_prestart_proof(&row, RemoteRole::Executor));
        assert!(
            !Journal::advance(
                dir.path(),
                record.run_id,
                RemoteRole::Executor,
                RemoteBuildState::Unconfirmed,
                RemoteBuildState::Refused
            )
            .await
            .unwrap()
        );
    }

    #[tokio::test]
    async fn startup_cleanup_keeps_frozen_identity() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let record = record();
        Journal::create(dir.path(), RemoteRole::Executor, &record)
            .await
            .unwrap();
        let root = create_run_root(dir.path(), record.run_id).unwrap();
        Journal::set_resources(dir.path(), record.run_id, RemoteRole::Executor, Some(&root), 0, None)
            .await
            .unwrap();
        assert!(
            Journal::advance(
                dir.path(),
                record.run_id,
                RemoteRole::Executor,
                RemoteBuildState::Staging,
                RemoteBuildState::Unconfirmed
            )
            .await
            .unwrap()
        );
        assert_eq!(
            Journal::list_prestart_resources(dir.path()).await.unwrap(),
            vec![record.run_id]
        );
        let row = Journal::read(dir.path(), record.run_id, RemoteRole::Executor)
            .await
            .unwrap()
            .unwrap();
        cleanup(dir.path(), &row).await.unwrap();
        assert!(!root.exists());
        assert!(
            Journal::list_prestart_resources(dir.path())
                .await
                .unwrap()
                .is_empty()
        );
        let row = Journal::read(dir.path(), record.run_id, RemoteRole::Executor)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.record, record);
        assert_eq!(row.state, RemoteBuildState::Unconfirmed);
        assert!(eligible_prestart_proof(&row, RemoteRole::Executor));
    }

    #[tokio::test]
    async fn cleanup_of_abandoned_prepared_run_keeps_identity() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let record = record();
        Journal::create(dir.path(), RemoteRole::Executor, &record)
            .await
            .unwrap();
        let root = create_run_root(dir.path(), record.run_id).unwrap();
        std::fs::create_dir(root.join("workspace")).unwrap();
        std::fs::write(root.join("staged"), b"data").unwrap();
        Journal::set_resources(dir.path(), record.run_id, RemoteRole::Executor, Some(&root), 4, None)
            .await
            .unwrap();
        assert!(
            Journal::advance(
                dir.path(),
                record.run_id,
                RemoteRole::Executor,
                RemoteBuildState::Staging,
                RemoteBuildState::Prepared
            )
            .await
            .unwrap()
        );
        assert!(
            Journal::advance(
                dir.path(),
                record.run_id,
                RemoteRole::Executor,
                RemoteBuildState::Prepared,
                RemoteBuildState::Abandoned
            )
            .await
            .unwrap()
        );
        let row = Journal::read(dir.path(), record.run_id, RemoteRole::Executor)
            .await
            .unwrap()
            .unwrap();
        cleanup(dir.path(), &row).await.unwrap();
        assert!(!root.exists());
        let row = Journal::read(dir.path(), record.run_id, RemoteRole::Executor)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.state, RemoteBuildState::Abandoned);
        assert_eq!(row.record, record);
        assert!(row.resource_path.is_none());
    }

    #[tokio::test]
    async fn wrong_staging_digest_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("staged");
        std::fs::write(&path, b"data").unwrap();
        assert!(
            verify_digest(&path, 4, &blake3::hash(b"other").to_hex().to_string())
                .await
                .is_err()
        );
    }
}
