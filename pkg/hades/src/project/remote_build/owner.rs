//! Durable owner-side pre-start closure.

use std::collections::{HashMap, hash_map::Entry};
use std::future::Future;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use aves::auth::MachineIssuerId;
use aves::bus::BusRpcContext;
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use cap_fs_ext::{DirExt as _, FollowSymlinks, OpenOptionsFollowExt as _};
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinSet;
use uuid::Uuid;

use crate::project::ProjectError;
use crate::project::actor::Actor;
use crate::project::delegation::client::{DelegationClientError, DelegationPeer};
use crate::project::delegation::{self, DelegationPhase};
use crate::project::messages::{
    AbandonRemoteBuildInput, BeginRemoteBuildStagingInput, CancelRemoteBuildInput, CompleteRemoteBuildStagingInput,
    DelegatedWorkspaceBuildAcceptedOutput, GetProjectInput, ListBuildTargetsInput, ProjectRequest,
    ProjectRequestPayload, ProjectResponse, ReadRemoteBuildInput, ReleaseRemoteBuildInput, RemoteBuildAbandonedOutput,
    RemoteBuildCancelAnsweredOutput, RemoteBuildChunkStagedOutput, RemoteBuildReadOutput, RemoteBuildReleasedOutput,
    RemoteBuildStagingBegunOutput, RemoteBuildStagingCompletedOutput, RemoteBuildStartedOutput,
    RunDelegatedWorkspaceBuildInput, StageRemoteBuildChunkInput, StartRemoteBuildInput, dispatch_get_project,
    dispatch_list_build_targets,
};
use crate::project::workspace::{RootStore, WorkspaceError};
use crate::ticket::{
    AdmissionVerdict, AppendRemoteBuildOutputInput, BuildDispatchRole, BuildFailure, BuildOutputLengths, BuildRun,
    BuildRunState, CancelBuildRunInput, ClaimRemoteBuildRunInput, ConfirmBuildAdmissionInput, FinishRemoteBuildInput,
    PrepareRemoteExecutionInput, RemoteBuildFinish, RemoteBuildPhase, TicketSudoService, UpdateRemoteBuildFactsInput,
};

use super::admission::{AdmissionRecord, AdmissionState, BuildRequester};
use super::capture::{Capture, CaptureRefused, CaptureSummary};
use super::journal::{CancelAnswer, Journal, RemoteBuildState, RemoteOutcome, RemoteRole, eligible_prestart_proof};
use super::recovery::{finalize_mirror, launch_local_outcome_watcher, mark_mirror_uncertain};

const CHUNK_SIZE: usize = 1024 * 1024;

#[derive(Debug)]
enum StageError {
    CaptureRefused(CaptureRefused),
    Other(ProjectError),
}

impl From<ProjectError> for StageError {
    fn from(error: ProjectError) -> Self {
        Self::Other(error)
    }
}

impl From<crate::ticket::TicketError> for StageError {
    fn from(error: crate::ticket::TicketError) -> Self {
        Self::Other(error.into())
    }
}

fn stage_failure(error: &StageError) -> BuildFailure {
    match error {
        StageError::CaptureRefused(CaptureRefused::MountCapabilityUnavailable | CaptureRefused::RootInvalid) => {
            BuildFailure::PreparationFailed
        }
        StageError::Other(ProjectError::RemoteBuildRefused) => BuildFailure::TargetNotAuthorized,
        StageError::Other(_) => BuildFailure::TransferFailed,
    }
}

fn prestart_failure(
    state: RemoteBuildState,
    cause: Option<BuildFailure>,
    intent: Option<BuildFailure>,
) -> BuildFailure {
    if intent == Some(BuildFailure::Cancelled) || cause == Some(BuildFailure::Cancelled) {
        BuildFailure::Cancelled
    } else {
        cause.unwrap_or(if state == RemoteBuildState::Refused {
            BuildFailure::TargetNotAuthorized
        } else {
            BuildFailure::PreparationFailed
        })
    }
}

fn existing_cancel_answer(row: &super::journal::JournalRow) -> Option<CancelAnswer> {
    if row.state == RemoteBuildState::Finished {
        return row
            .outcome
            .clone()
            .map(|outcome| CancelAnswer::AlreadyFinished { outcome });
    }
    if row.state == RemoteBuildState::ClosedBeforeStart {
        return row.cause.map(|failure| {
            if failure == BuildFailure::Cancelled {
                CancelAnswer::AbandonedBeforeStart
            } else {
                CancelAnswer::AlreadyFinished {
                    outcome: RemoteOutcome {
                        state: BuildRunState::Failed,
                        exit_code: None,
                        failure: Some(failure),
                        lengths: BuildOutputLengths { stdout: 0, stderr: 0 },
                    },
                }
            }
        });
    }
    None
}

async fn register_cancel_intent(root: &Path, run_id: Uuid) -> Result<Option<CancelAnswer>, ProjectError> {
    let row = Journal::read(root, run_id, RemoteRole::Owner)
        .await?
        .ok_or(ProjectError::RemoteBuildInvalid)?;
    if let Some(answer) = existing_cancel_answer(&row) {
        return Ok(Some(answer));
    }
    if let Err(error) = Journal::cancel_intent(root, run_id).await {
        let row = Journal::read(root, run_id, RemoteRole::Owner)
            .await?
            .ok_or(ProjectError::RemoteBuildInvalid)?;
        return existing_cancel_answer(&row).map(Some).ok_or(error);
    }
    Ok(None)
}

fn peer_stage_error(error: DelegationClientError) -> ProjectError {
    if matches!(&error, DelegationClientError::Domain(aves::bus::RemoteOperationError::Domain(details))
        if details.get("code").and_then(serde_json::Value::as_str) == Some("remote_build_refused"))
    {
        ProjectError::RemoteBuildRefused
    } else {
        ProjectError::RemoteBuildTransport(Box::new(error))
    }
}

/// Pull until complete or five consecutive reads fail to advance the retained output.
async fn pull_until_stalled<F, Fut>(
    mut held: BuildOutputLengths,
    expected: &BuildOutputLengths,
    mut read: F,
) -> Result<BuildOutputLengths, ProjectError>
where
    F: FnMut(BuildOutputLengths) -> Fut,
    Fut: Future<Output = Result<Option<BuildOutputLengths>, ProjectError>>,
{
    let mut failures = 0;
    while held != *expected && failures < 5 {
        match read(held.clone()).await? {
            Some(next)
                if next.stdout >= held.stdout
                    && next.stderr >= held.stderr
                    && next.stdout <= expected.stdout
                    && next.stderr <= expected.stderr
                    && next != held =>
            {
                held = next;
                failures = 0;
            }
            _ => failures += 1,
        }
    }
    Ok(held)
}

async fn finish_then_release<F, R>(finish: F, release: R) -> Result<(), ProjectError>
where
    F: Future<Output = Result<(), ProjectError>>,
    R: Future<Output = Result<(), ProjectError>>,
{
    finish.await?;
    release.await
}

async fn upload_or_cancel<F>(
    upload: F,
    commands: &mut mpsc::Receiver<OwnerCommand>,
) -> Result<Option<OwnerCommand>, ProjectError>
where
    F: Future<Output = Result<(), ProjectError>>,
{
    tokio::pin!(upload);
    tokio::select! {
        result = &mut upload => { result?; Ok(None) },
        command = commands.recv() => command.map(Some).ok_or(ProjectError::ContextUnavailable),
    }
}

fn cancel_terminal(answer: &CancelAnswer) -> Option<(RemoteOutcome, bool)> {
    match answer {
        CancelAnswer::AlreadyFinished { outcome } => Some((outcome.clone(), true)),
        CancelAnswer::AbandonedBeforeStart => Some((
            RemoteOutcome {
                state: BuildRunState::Failed,
                exit_code: None,
                failure: Some(BuildFailure::Cancelled),
                lengths: BuildOutputLengths { stdout: 0, stderr: 0 },
            },
            false,
        )),
        CancelAnswer::CancellationRequested => None,
    }
}

/// Capture exact bytes into a private run root; cancellation waits for the writer to stop.
async fn capture_spool(
    root: PathBuf,
    workspace: PathBuf,
    cancelled: Arc<AtomicBool>,
) -> Result<Result<CaptureSummary, CaptureRefused>, ProjectError> {
    tokio::task::spawn_blocking(move || {
        if cancelled.load(Ordering::Acquire) {
            return Err(ProjectError::ContextUnavailable);
        }
        let parent = root.parent().ok_or(ProjectError::RemoteBuildInvalid)?;
        let name = root.file_name().ok_or(ProjectError::RemoteBuildInvalid)?;
        let dir = Dir::open_ambient_dir(parent, ambient_authority())?.open_dir_nofollow(name)?;
        let mut options = OpenOptions::new();
        options
            .write(true)
            .create_new(true)
            .follow(FollowSymlinks::No);
        let mut spool = dir.open_with("spool", &options)?;
        let mut capture = match Capture::open(&workspace) {
            Ok(capture) => capture,
            Err(refused) => return Ok(Err(refused)),
        };
        loop {
            if cancelled.load(Ordering::Acquire) {
                return Err(ProjectError::ContextUnavailable);
            }
            match capture.next_chunk(CHUNK_SIZE)? {
                Some(bytes) => spool.write_all(&bytes)?,
                None => break,
            }
        }
        if cancelled.load(Ordering::Acquire) {
            return Err(ProjectError::ContextUnavailable);
        }
        spool.flush()?;
        spool.sync_all()?;
        Ok(Ok(capture.finish()))
    })
    .await
    .map_err(|_| ProjectError::ContextUnavailable)?
}

/// Resume an upload using the executor's durable held offset, never fresh capture bytes.
async fn upload_spool(
    peer: &DelegationPeer,
    target: MachineIssuerId,
    requester: &str,
    run_id: Uuid,
    spool: &Path,
    length: u64,
    digest: &str,
) -> Result<(), ProjectError> {
    super::receiver::verify_digest(spool, length, digest).await?;
    let _: RemoteBuildStagingBegunOutput = peer
        .call(
            target.clone(),
            "beginRemoteBuildStaging",
            BeginRemoteBuildStagingInput {
                requester: requester.to_owned(),
                run_id,
            },
        )
        .await
        .map_err(peer_stage_error)?;
    let mut file = tokio::fs::File::open(spool).await?;
    let mut offset = 0;
    let mut buffer = vec![0; CHUNK_SIZE];
    while offset < length {
        file.seek(std::io::SeekFrom::Start(offset)).await?;
        let size =
            usize::try_from((length - offset).min(CHUNK_SIZE as u64)).map_err(|_| ProjectError::RemoteBuildInvalid)?;
        file.read_exact(&mut buffer[..size]).await?;
        let reply: RemoteBuildChunkStagedOutput = peer
            .call(
                target.clone(),
                "stageRemoteBuildChunk",
                StageRemoteBuildChunkInput {
                    requester: requester.to_owned(),
                    run_id,
                    offset,
                    bytes: buffer[..size].to_vec(),
                },
            )
            .await
            .map_err(peer_stage_error)?;
        if reply.held > length || reply.held == offset {
            return Err(ProjectError::RemoteBuildInvalid);
        }
        offset = reply.held;
    }
    let _: RemoteBuildStagingCompletedOutput = peer
        .call(
            target,
            "completeRemoteBuildStaging",
            CompleteRemoteBuildStagingInput {
                requester: requester.to_owned(),
                run_id,
                total_length: length,
                digest: digest.to_owned(),
            },
        )
        .await
        .map_err(peer_stage_error)?;
    Ok(())
}

/// Commands delivered to the single task owning a run.
pub(in crate::project) enum OwnerCommand {
    Cancel {
        reply: oneshot::Sender<Result<CancelAnswer, ProjectError>>,
    },
}

/// Accept cancellation only from the controller recorded for this owner.
pub(super) async fn cancel_owner_for_controller(
    root: &Path,
    context: &BusRpcContext,
    tickets: Option<Arc<dyn TicketSudoService>>,
    peer: Option<DelegationPeer>,
    owners: &Arc<Mutex<HashMap<Uuid, mpsc::Sender<OwnerCommand>>>>,
    requester: &str,
    run_id: Uuid,
) -> Result<CancelAnswer, ProjectError> {
    let row = Journal::read(root, run_id, RemoteRole::Owner)
        .await?
        .ok_or(ProjectError::RemoteBuildRefused)?;
    if row.record.delegation.is_none() || !row.record.authority.eq_ignore_ascii_case(requester) {
        return Err(ProjectError::RemoteBuildRefused);
    }
    let local = dispatch_read_machine_status(context, ReadMachineStatusInput {})
        .await
        .map_err(|_| ProjectError::RemoteUnavailable)?
        .status
        .transport_identity
        .to_string();
    let authorized = dispatch_list_build_targets(context, ListBuildTargetsInput {}).await?;
    if !local.eq_ignore_ascii_case(&row.record.source_machine)
        || !authorized
            .machines
            .iter()
            .any(|machine| machine.machine_id.eq_ignore_ascii_case(requester))
    {
        return Err(ProjectError::RemoteBuildRefused);
    }
    if let Some(answer) = register_cancel_intent(root, run_id).await? {
        return Ok(answer);
    }
    let sender = owners
        .lock()
        .map_err(|_| ProjectError::ContextUnavailable)?
        .get(&run_id)
        .cloned();
    if let Some(sender) = sender {
        let (reply, receive) = oneshot::channel();
        sender
            .send(OwnerCommand::Cancel { reply })
            .await
            .map_err(|_| ProjectError::ContextUnavailable)?;
        return receive
            .await
            .map_err(|_| ProjectError::ContextUnavailable)?;
    }
    if matches!(
        row.state,
        RemoteBuildState::Claimed
            | RemoteBuildState::Staging
            | RemoteBuildState::Prepared
            | RemoteBuildState::ClosedBeforeStart
    ) {
        close_before_start(root, run_id).await?;
        if !row.record.target_machine.eq_ignore_ascii_case(&local) {
            tickets
                .ok_or(ProjectError::TicketServiceUnavailable)?
                .finish_remote_build(FinishRemoteBuildInput {
                    run_id,
                    finish: RemoteBuildFinish {
                        state: BuildRunState::Failed,
                        exit_code: None,
                        failure: Some(BuildFailure::Cancelled),
                        output_complete: false,
                        log_destination: Some(
                            root.join("remote-build-output")
                                .join(run_id.to_string())
                                .to_string_lossy()
                                .into_owned(),
                        ),
                    },
                })
                .await?;
        }
        return Ok(CancelAnswer::AbandonedBeforeStart);
    }
    let tickets = tickets.ok_or(ProjectError::TicketServiceUnavailable)?;
    if row.record.target_machine.eq_ignore_ascii_case(&local) {
        tickets
            .cancel_build_run(CancelBuildRunInput { run_id })
            .await?;
        return Ok(CancelAnswer::CancellationRequested);
    }
    let owner = LocalOwner {
        root: root.to_owned(),
        context: context.clone(),
        tickets,
        peer: peer.ok_or(ProjectError::RemoteUnavailable)?,
        record: row.record,
        workspace: PathBuf::new(),
    };
    owner.cancel_after_start().await
}

/// Executor state delivered by recovery or an authenticated report.
pub(in crate::project) enum ExecutorObservation {
    Pending,
    PreStart(RemoteBuildState, Option<BuildFailure>),
    Finished(RemoteOutcome),
}

pub(super) struct LocalOwner {
    pub(super) root: PathBuf,
    pub(super) context: BusRpcContext,
    pub(super) tickets: Arc<dyn TicketSudoService>,
    pub(super) peer: DelegationPeer,
    pub(super) record: AdmissionRecord,
    pub(super) workspace: PathBuf,
}

pub(super) async fn source_workspace(
    root: &Path,
    context: &BusRpcContext,
    record: &AdmissionRecord,
) -> Result<PathBuf, ProjectError> {
    if let Some(delegated) = &record.delegation {
        let binding = delegation::read(root, delegated.delegation_id)
            .await
            .map_err(|error| ProjectError::DelegationJournal(Box::new(error)))?
            .ok_or(ProjectError::NotFound)?;
        if binding.phase != DelegationPhase::Running
            || binding.execution_id != Some(delegated.execution_id)
            || !binding
                .manifest
                .controller
                .to_string()
                .eq_ignore_ascii_case(&record.authority)
            || !binding
                .manifest
                .executor
                .to_string()
                .eq_ignore_ascii_case(&record.source_machine)
            || record.workspace_identity != ["delegated:", &delegated.execution_id.to_string()].concat()
        {
            return Err(ProjectError::RemoteBuildRefused);
        }
        let project = dispatch_get_project(
            context,
            GetProjectInput {
                project_id: binding.manifest.project_id.clone(),
            },
        )
        .await?
        .project;
        let workspace = RootStore::new(root)
            .load_execution(binding.manifest.flow_id, delegated.execution_id)
            .await?
            .ok_or(WorkspaceError::RootRecordNotFound)?;
        if workspace.project_root != project.local_root()? {
            return Err(WorkspaceError::CommitBackProjectMismatch.into());
        }
        Ok(tokio::fs::canonicalize(workspace.mount_point).await?)
    } else {
        let workspace = tokio::fs::canonicalize(&record.workspace_identity).await?;
        if workspace.to_str() != Some(record.workspace_identity.as_str()) {
            return Err(ProjectError::RemoteBuildRefused);
        }
        Ok(workspace)
    }
}

impl LocalOwner {
    pub(super) async fn apply_observation(
        &self,
        row: &super::journal::JournalRow,
        observed: ExecutorObservation,
    ) -> Result<(), ProjectError> {
        match observed {
            ExecutorObservation::Pending => Ok(()),
            ExecutorObservation::PreStart(state, cause) => {
                if !matches!(
                    state,
                    RemoteBuildState::Refused
                        | RemoteBuildState::Unconfirmed
                        | RemoteBuildState::FailedBeforeStart
                        | RemoteBuildState::Abandoned
                ) {
                    return Err(ProjectError::RemoteBuildInvalid);
                }
                let current = Journal::read(&self.root, self.record.run_id, RemoteRole::Owner)
                    .await?
                    .ok_or(ProjectError::RemoteBuildInvalid)?;
                let failure = prestart_failure(state, cause, current.cause);
                if matches!(
                    row.state,
                    RemoteBuildState::Claimed
                        | RemoteBuildState::Staging
                        | RemoteBuildState::Prepared
                        | RemoteBuildState::ClosedBeforeStart
                ) {
                    self.close(failure).await
                } else {
                    self.terminal(
                        RemoteOutcome {
                            state: BuildRunState::Failed,
                            exit_code: None,
                            failure: Some(failure),
                            lengths: BuildOutputLengths { stdout: 0, stderr: 0 },
                        },
                        false,
                    )
                    .await
                }
            }
            ExecutorObservation::Finished(outcome) => self.terminal(outcome, true).await,
        }
    }
    async fn terminal(&self, outcome: RemoteOutcome, release: bool) -> Result<(), ProjectError> {
        let id = self.record.run_id;
        let target = self
            .record
            .target_machine
            .parse::<MachineIssuerId>()
            .map_err(|_| ProjectError::RemoteBuildInvalid)?;
        let held = self
            .tickets
            .append_remote_build_output(AppendRemoteBuildOutputInput {
                run_id: id,
                frames: Vec::new(),
            })
            .await?
            .lengths;
        let held = pull_until_stalled(held, &outcome.lengths, |held| {
            let target = target.clone();
            async move {
                let response: Result<RemoteBuildReadOutput, _> = self
                    .peer
                    .call(
                        target,
                        "readRemoteBuild",
                        ReadRemoteBuildInput {
                            requester: self.record.source_machine.clone(),
                            run_id: id,
                            stdout_from: held.stdout,
                            stderr_from: held.stderr,
                            limit: 65536,
                        },
                    )
                    .await;
                let Ok(response) = response else {
                    return Ok(None);
                };
                let lengths = self
                    .tickets
                    .append_remote_build_output(AppendRemoteBuildOutputInput {
                        run_id: id,
                        frames: response.frames,
                    })
                    .await?
                    .lengths;
                Ok(Some(lengths))
            }
        })
        .await?;
        let row = Journal::read(&self.root, id, RemoteRole::Owner)
            .await?
            .ok_or(ProjectError::RemoteBuildInvalid)?;
        if row.state == RemoteBuildState::StartSent
            && !Journal::advance(
                &self.root,
                id,
                RemoteRole::Owner,
                RemoteBuildState::StartSent,
                RemoteBuildState::Uncertain,
            )
            .await?
        {
            return Err(ProjectError::RemoteBuildInvalid);
        }
        if release {
            Journal::freeze(&self.root, id, RemoteRole::Owner, &outcome).await?;
        } else {
            Journal::freeze_prestart(&self.root, id, &outcome).await?;
        }
        let outcome = Journal::read(&self.root, id, RemoteRole::Owner)
            .await?
            .and_then(|row| row.outcome)
            .ok_or(ProjectError::RemoteBuildInvalid)?;
        finish_then_release(
            async {
                self.tickets
                    .finish_remote_build(FinishRemoteBuildInput {
                        run_id: id,
                        finish: RemoteBuildFinish {
                            state: outcome.state,
                            exit_code: outcome.exit_code,
                            failure: outcome.failure,
                            output_complete: held == outcome.lengths,
                            log_destination: Some(
                                self.root
                                    .join("remote-build-output")
                                    .join(id.to_string())
                                    .to_string_lossy()
                                    .into_owned(),
                            ),
                        },
                    })
                    .await?;
                Ok(())
            },
            async {
                if release {
                    let _: RemoteBuildReleasedOutput = self
                        .peer
                        .call(
                            target,
                            "releaseRemoteBuild",
                            ReleaseRemoteBuildInput {
                                requester: self.record.source_machine.clone(),
                                run_id: id,
                            },
                        )
                        .await
                        .map_err(|error| ProjectError::RemoteBuildTransport(Box::new(error)))?;
                }
                Ok(())
            },
        )
        .await?;
        if let Some(root) = row.resource_path {
            super::receiver::remove_run_root(&root).await?;
            Journal::set_resources(&self.root, id, RemoteRole::Owner, None, 0, None).await?;
        }
        Ok(())
    }

    async fn cancel_after_start(&self) -> Result<CancelAnswer, ProjectError> {
        let target = self
            .record
            .target_machine
            .parse::<MachineIssuerId>()
            .map_err(|_| ProjectError::RemoteBuildInvalid)?;
        let response: RemoteBuildCancelAnsweredOutput = self
            .peer
            .call(
                target,
                "cancelRemoteBuild",
                CancelRemoteBuildInput {
                    requester: self.record.source_machine.clone(),
                    run_id: self.record.run_id,
                },
            )
            .await
            .map_err(|error| ProjectError::RemoteBuildTransport(Box::new(error)))?;
        if let Some((outcome, release)) = cancel_terminal(&response.answer) {
            if let Err(error) = self.terminal(outcome, release).await {
                let row = Journal::read(&self.root, self.record.run_id, RemoteRole::Owner)
                    .await?
                    .ok_or(ProjectError::RemoteBuildInvalid)?;
                if let Some(answer) = existing_cancel_answer(&row) {
                    return Ok(answer);
                }
                return Err(error);
            }
            let row = Journal::read(&self.root, self.record.run_id, RemoteRole::Owner)
                .await?
                .ok_or(ProjectError::RemoteBuildInvalid)?;
            if let Some(answer) = existing_cancel_answer(&row)
                && matches!(answer, CancelAnswer::AlreadyFinished { .. })
            {
                return Ok(answer);
            }
        }
        Ok(response.answer)
    }
    async fn recheck(&self) -> Result<(), ProjectError> {
        if self.record.delegation.is_none() {
            let answer = self
                .tickets
                .confirm_build_admission(ConfirmBuildAdmissionInput {
                    record: self.record.clone(),
                })
                .await
                .map_err(|_| ProjectError::RemoteUnavailable)?;
            match answer.verdict {
                AdmissionVerdict::Holds => {}
                AdmissionVerdict::Refused => return Err(ProjectError::RemoteBuildRefused),
                AdmissionVerdict::Unavailable => return Err(ProjectError::RemoteUnavailable),
            }
        }
        let targets = dispatch_list_build_targets(&self.context, ListBuildTargetsInput {}).await?;
        if !targets.machines.iter().any(|machine| {
            machine
                .machine_id
                .eq_ignore_ascii_case(&self.record.target_machine)
        }) {
            return Err(ProjectError::RemoteBuildRefused);
        }
        if source_workspace(&self.root, &self.context, &self.record).await? != self.workspace {
            return Err(ProjectError::RemoteBuildRefused);
        }
        Ok(())
    }

    async fn close(&self, failure: BuildFailure) -> Result<(), ProjectError> {
        let id = self.record.run_id;
        if failure == BuildFailure::Cancelled
            && Journal::read(&self.root, id, RemoteRole::Owner)
                .await?
                .is_some_and(|row| {
                    !matches!(
                        row.state,
                        RemoteBuildState::ClosedBeforeStart | RemoteBuildState::Finished
                    )
                })
        {
            Journal::cancel_intent(&self.root, id).await?;
        }
        close_before_start_with_cause(&self.root, id, Some(failure)).await?;
        let cause = Journal::read(&self.root, id, RemoteRole::Owner)
            .await?
            .ok_or(ProjectError::RemoteBuildInvalid)?
            .cause;
        let failure = if cause == Some(BuildFailure::Cancelled) {
            BuildFailure::Cancelled
        } else {
            failure
        };
        if let Ok(target) = self.record.target_machine.parse::<MachineIssuerId>() {
            let _: Result<RemoteBuildAbandonedOutput, _> = self
                .peer
                .call(
                    target,
                    "abandonRemoteBuild",
                    AbandonRemoteBuildInput {
                        requester: self.record.source_machine.clone(),
                        run_id: id,
                    },
                )
                .await;
        }
        self.tickets
            .finish_remote_build(FinishRemoteBuildInput {
                run_id: id,
                finish: RemoteBuildFinish {
                    state: BuildRunState::Failed,
                    exit_code: None,
                    failure: Some(failure),
                    output_complete: false,
                    log_destination: Some(
                        self.root
                            .join("remote-build-output")
                            .join(id.to_string())
                            .to_string_lossy()
                            .into_owned(),
                    ),
                },
            })
            .await?;
        Ok(())
    }

    async fn stage(&self, commands: &mut mpsc::Receiver<OwnerCommand>) -> Result<bool, StageError> {
        let id = self.record.run_id;
        let row = Journal::read(&self.root, id, RemoteRole::Owner)
            .await?
            .ok_or(ProjectError::RemoteBuildInvalid)?;
        if row.state == RemoteBuildState::Prepared {
            let root = row.resource_path.ok_or(ProjectError::RemoteBuildInvalid)?;
            let digest = row.staged_digest.ok_or(ProjectError::RemoteBuildInvalid)?;
            super::receiver::verify_digest(&root.join("spool"), row.staged_length, &digest).await?;
            return Ok(true);
        }
        let (run_root, length, digest) = if row.state == RemoteBuildState::Claimed {
            if !Journal::advance(
                &self.root,
                id,
                RemoteRole::Owner,
                RemoteBuildState::Claimed,
                RemoteBuildState::Staging,
            )
            .await?
            {
                return Err(ProjectError::RemoteBuildInvalid.into());
            }
            let run_root = super::receiver::create_run_root(&self.root, id)?;
            let cancelled = Arc::new(AtomicBool::new(false));
            let capture = capture_spool(run_root.clone(), self.workspace.clone(), cancelled.clone());
            tokio::pin!(capture);
            let summary = tokio::select! {
                result = &mut capture => result?.map_err(StageError::CaptureRefused)?,
                command = commands.recv() => {
                    cancelled.store(true, Ordering::Release);
                    let _ = capture.await;
                    if let Some(OwnerCommand::Cancel { reply }) = command {
                        let result = self.close(BuildFailure::Cancelled).await.map(|()| CancelAnswer::AbandonedBeforeStart);
                        let _ = reply.send(result);
                    }
                    return Ok(false);
                }
            };
            Journal::set_resources(
                &self.root,
                id,
                RemoteRole::Owner,
                Some(&run_root),
                summary.total_length,
                Some(&summary.digest),
            )
            .await?;
            self.tickets
                .update_remote_build_facts(UpdateRemoteBuildFactsInput {
                    run_id: id,
                    phase: None,
                    executor_machine_id: None,
                    omissions: Some(summary.omissions),
                })
                .await?;
            (run_root, summary.total_length, summary.digest)
        } else if row.state == RemoteBuildState::Staging {
            (
                row.resource_path.ok_or(ProjectError::RemoteBuildInvalid)?,
                row.staged_length,
                row.staged_digest.ok_or(ProjectError::RemoteBuildInvalid)?,
            )
        } else {
            return Err(ProjectError::RemoteBuildInvalid.into());
        };
        let target = self
            .record
            .target_machine
            .parse::<MachineIssuerId>()
            .map_err(|_| ProjectError::RemoteBuildRefused)?;
        let spool = run_root.join("spool");
        let interrupted = {
            let upload = upload_spool(
                &self.peer,
                target,
                &self.record.source_machine,
                id,
                &spool,
                length,
                &digest,
            );
            upload_or_cancel(upload, commands).await?
        };
        if let Some(OwnerCommand::Cancel { reply }) = interrupted {
            let result = self
                .close(BuildFailure::Cancelled)
                .await
                .map(|()| CancelAnswer::AbandonedBeforeStart);
            let _ = reply.send(result);
            return Ok(false);
        }
        if !Journal::advance(
            &self.root,
            id,
            RemoteRole::Owner,
            RemoteBuildState::Staging,
            RemoteBuildState::Prepared,
        )
        .await?
        {
            return Err(ProjectError::RemoteBuildInvalid.into());
        }
        Ok(true)
    }

    pub(super) async fn run(&self, mut commands: mpsc::Receiver<OwnerCommand>, stage_only: bool) {
        let id = self.record.run_id;
        if let Err(error) = self.recheck().await {
            let failure = if matches!(error, ProjectError::RemoteBuildRefused) {
                BuildFailure::TargetNotAuthorized
            } else {
                BuildFailure::PreparationFailed
            };
            let _ = self.close(failure).await;
            return;
        }
        match self.stage(&mut commands).await {
            Ok(true) => {}
            Ok(false) => return,
            Err(error) => {
                let _ = self.close(stage_failure(&error)).await;
                return;
            }
        }
        if stage_only {
            return;
        }
        let checked = tokio::select! {
            result = self.recheck() => result,
            command = commands.recv() => {
                if let Some(OwnerCommand::Cancel { reply }) = command {
                    let result = self.close(BuildFailure::Cancelled).await.map(|()| CancelAnswer::AbandonedBeforeStart);
                    let _ = reply.send(result);
                }
                return;
            }
        };
        if let Err(error) = checked {
            let failure = if matches!(error, ProjectError::RemoteBuildRefused) {
                BuildFailure::TargetNotAuthorized
            } else {
                BuildFailure::PreparationFailed
            };
            let _ = self.close(failure).await;
            return;
        }
        if !matches!(
            Journal::advance(
                &self.root,
                id,
                RemoteRole::Owner,
                RemoteBuildState::Prepared,
                RemoteBuildState::StartSent
            )
            .await,
            Ok(true)
        ) {
            return;
        }
        let target = match self.record.target_machine.parse::<MachineIssuerId>() {
            Ok(target) => target,
            Err(_) => return,
        };
        let started = {
            let start = self.peer.call::<_, RemoteBuildStartedOutput>(
                target,
                "startRemoteBuild",
                StartRemoteBuildInput {
                    requester: self.record.source_machine.clone(),
                    run_id: id,
                },
            );
            tokio::pin!(start);
            tokio::select! {
                result = &mut start => Some(result),
                command = commands.recv() => {
                    if let Some(OwnerCommand::Cancel { reply }) = command {
                        let _ = Journal::advance(&self.root, id, RemoteRole::Owner, RemoteBuildState::StartSent, RemoteBuildState::Uncertain).await;
                        let _ = reply.send(self.cancel_after_start().await);
                    }
                    None
                }
            }
        };
        let Some(started) = started else {
            return;
        };
        let state = if started.is_ok() {
            RemoteBuildState::Executing
        } else {
            RemoteBuildState::Uncertain
        };
        let _ = Journal::advance(&self.root, id, RemoteRole::Owner, RemoteBuildState::StartSent, state).await;
        let phase = if started.is_ok() {
            crate::ticket::RemoteBuildPhase::Executing
        } else {
            crate::ticket::RemoteBuildPhase::Uncertain
        };
        let _ = self
            .tickets
            .update_remote_build_facts(UpdateRemoteBuildFactsInput {
                run_id: id,
                phase: Some(phase),
                executor_machine_id: None,
                omissions: None,
            })
            .await;
    }
}

impl Actor {
    /// Accept a delegated run only for this source's running delegation.
    pub(in crate::project) async fn spawn_run_delegated_workspace_build(
        &self,
        request: ProjectRequest,
        reads: &mut JoinSet<()>,
    ) {
        let root = self.config_dir.clone();
        let context = self.context.clone();
        let tickets = self.tickets.clone();
        let peer = self.delegation_peer.clone();
        let owners = self.remote_owners.clone();
        let local_outcome_watchers = self.local_outcome_watchers.clone();
        reads.spawn(async move {
            let result = async {
                let ProjectRequestPayload::RunDelegatedWorkspaceBuild { requester, record } = request.payload else {
                    unreachable!()
                };
                let local = dispatch_read_machine_status(&context, ReadMachineStatusInput {})
                    .await
                    .map_err(|_| ProjectError::RemoteUnavailable)?
                    .status
                    .transport_identity
                    .to_string();
                if record.delegation.is_none()
                    || !requester.eq_ignore_ascii_case(&record.authority)
                    || !local.eq_ignore_ascii_case(&record.source_machine)
                {
                    return Err(ProjectError::RemoteBuildRefused);
                }
                let workspace = source_workspace(&root, &context, &record).await?;
                let tickets = tickets
                    .get()
                    .ok_or(ProjectError::TicketServiceUnavailable)?;
                let peer = peer.ok_or(ProjectError::RemoteUnavailable)?;
                let id = record.run_id;
                Journal::create(&root, RemoteRole::Owner, &record).await?;
                let row = Journal::read(&root, id, RemoteRole::Owner)
                    .await?
                    .ok_or(ProjectError::RemoteBuildInvalid)?;
                if row.record != record {
                    return Err(ProjectError::RemoteBuildRefused);
                }
                if record.target_machine.eq_ignore_ascii_case(&local) {
                    if row.state == RemoteBuildState::Claimed {
                        if !Journal::advance(
                            &root,
                            id,
                            RemoteRole::Owner,
                            RemoteBuildState::Claimed,
                            RemoteBuildState::Staging,
                        )
                        .await?
                            || !Journal::advance(
                                &root,
                                id,
                                RemoteRole::Owner,
                                RemoteBuildState::Staging,
                                RemoteBuildState::Prepared,
                            )
                            .await?
                            || !Journal::advance(
                                &root,
                                id,
                                RemoteRole::Owner,
                                RemoteBuildState::Prepared,
                                RemoteBuildState::StartSent,
                            )
                            .await?
                        {
                            return Err(ProjectError::RemoteBuildInvalid);
                        }
                        let result = tickets
                            .prepare_remote_execution(PrepareRemoteExecutionInput {
                                run_id: id,
                                build_id: record.build_id,
                                build_name: record.build_name.clone(),
                                steps: record.steps.clone(),
                                workspace: workspace.clone(),
                                log_dir: None,
                            })
                            .await;
                        let state = if result.is_ok() {
                            RemoteBuildState::Executing
                        } else {
                            RemoteBuildState::Uncertain
                        };
                        Journal::advance(&root, id, RemoteRole::Owner, RemoteBuildState::StartSent, state).await?;
                    }
                    if row.state == RemoteBuildState::ClosedBeforeStart {
                        return Ok(ProjectResponse::DelegatedWorkspaceBuildAccepted);
                    }
                    launch_local_outcome_watcher(local_outcome_watchers, root.clone(), tickets.clone(), id, workspace);
                    Actor::launch_reporter(root, context, Some(peer), Some(tickets), id, record.authority);
                    return Ok(ProjectResponse::DelegatedWorkspaceBuildAccepted);
                }
                let run = BuildRun {
                    run_id: id,
                    ticket_id: None,
                    stage_number: None,
                    machine_id: record.target_machine.clone(),
                    workspace_identity: workspace
                        .to_str()
                        .ok_or(ProjectError::RemoteBuildInvalid)?
                        .to_owned(),
                    build_work_item_id: record.build_id,
                    build_name: record.build_name.clone(),
                    state: BuildRunState::Running,
                    exit_code: None,
                    failure_category: None,
                    started_at: chrono::Utc::now().timestamp(),
                    finished_at: None,
                    source_machine_id: Some(record.source_machine.clone()),
                    dispatch_role: Some(BuildDispatchRole::Owner),
                    remote_phase: Some(RemoteBuildPhase::Staging),
                    log_destination: None,
                    output_complete: None,
                    omissions: Vec::new(),
                };
                let session = match &record.requester {
                    BuildRequester::User => None,
                    BuildRequester::Session { session_id } => Some(*session_id),
                };
                let claimed = tickets
                    .claim_remote_build_run(ClaimRemoteBuildRunInput {
                        run,
                        answers: record.answers.clone(),
                        session,
                    })
                    .await?;
                if claimed.run.run_id != id {
                    return Err(ProjectError::RemoteBuildRefused);
                }
                if matches!(
                    row.state,
                    RemoteBuildState::Claimed | RemoteBuildState::Staging | RemoteBuildState::Prepared
                ) {
                    let (sender, receiver) = mpsc::channel(8);
                    let inserted = {
                        let mut active = owners
                            .lock()
                            .map_err(|_| ProjectError::ContextUnavailable)?;
                        if let Entry::Vacant(entry) = active.entry(id) {
                            entry.insert(sender);
                            true
                        } else {
                            false
                        }
                    };
                    if inserted {
                        let owner = LocalOwner {
                            root,
                            context,
                            tickets,
                            peer,
                            record,
                            workspace,
                        };
                        tokio::spawn(async move {
                            owner.run(receiver, false).await;
                            if let Ok(mut active) = owners.lock() {
                                active.remove(&id);
                            }
                        });
                    }
                }
                Ok(ProjectResponse::DelegatedWorkspaceBuildAccepted)
            }
            .await;
            let _ = request.reply_to.send(result);
        });
    }

    pub(super) async fn owner_for(&self, record: AdmissionRecord) -> Result<LocalOwner, ProjectError> {
        let workspace = source_workspace(&self.config_dir, &self.context, &record).await?;
        Ok(LocalOwner {
            root: self.config_dir.clone(),
            context: self.context.clone(),
            tickets: self
                .tickets
                .get()
                .ok_or(ProjectError::TicketServiceUnavailable)?,
            peer: self
                .delegation_peer
                .clone()
                .ok_or(ProjectError::RemoteUnavailable)?,
            record,
            workspace,
        })
    }

    /// The controller sends a delegated run to the source named by its admission.
    pub(in crate::project) async fn spawn_dispatch_remote_build(
        &self,
        request: ProjectRequest,
        reads: &mut JoinSet<()>,
    ) {
        let data_root = self.config_dir.clone();
        let context = self.context.clone();
        let peer = self.delegation_peer.clone();
        let tickets = self.tickets.clone();
        let owners = self.remote_owners.clone();
        reads.spawn(async move {
            let result = async {
                let ProjectRequestPayload::DispatchRemoteBuild { run_id, record } = request.payload else {
                    unreachable!()
                };
                let local = dispatch_read_machine_status(&context, ReadMachineStatusInput {})
                    .await
                    .map_err(|_| ProjectError::RemoteUnavailable)?
                    .status
                    .transport_identity
                    .to_string();
                let record = match record {
                    Some(record) => {
                        if record.run_id != run_id
                            || record.delegation.is_none()
                            || !record.source_machine.eq_ignore_ascii_case(&local)
                        {
                            return Err(ProjectError::RemoteBuildRefused);
                        }
                        source_workspace(&data_root, &context, &record).await?;
                        record
                    }
                    None => {
                        let row = Journal::read(&data_root, run_id, RemoteRole::Authority)
                            .await?
                            .ok_or(ProjectError::RemoteBuildInvalid)?;
                        if row.admission_state != Some(AdmissionState::Admitted)
                            || !row.record.authority.eq_ignore_ascii_case(&local)
                        {
                            return Err(ProjectError::RemoteBuildRefused);
                        }
                        row.record
                    }
                };
                if record.source_machine.eq_ignore_ascii_case(&local) {
                    let peer = peer.ok_or(ProjectError::RemoteUnavailable)?;
                    let tickets = tickets
                        .get()
                        .ok_or(ProjectError::TicketServiceUnavailable)?;
                    let workspace = source_workspace(&data_root, &context, &record).await?;
                    Journal::create(&data_root, RemoteRole::Owner, &record).await?;
                    let owner_row = Journal::read(&data_root, run_id, RemoteRole::Owner)
                        .await?
                        .ok_or(ProjectError::RemoteBuildInvalid)?;
                    if owner_row.record != record {
                        return Err(ProjectError::RemoteBuildRefused);
                    }
                    if !matches!(
                        owner_row.state,
                        RemoteBuildState::Claimed | RemoteBuildState::Staging | RemoteBuildState::Prepared
                    ) {
                        return Ok(ProjectResponse::RemoteBuildDispatched);
                    }
                    let (sender, receiver) = mpsc::channel(8);
                    {
                        let mut active = owners
                            .lock()
                            .map_err(|_| ProjectError::ContextUnavailable)?;
                        if active.contains_key(&run_id) {
                            return Ok(ProjectResponse::RemoteBuildDispatched);
                        }
                        active.insert(run_id, sender);
                    }
                    let worker = LocalOwner {
                        root: data_root,
                        context,
                        tickets,
                        peer,
                        record,
                        workspace,
                    };
                    tokio::spawn(async move {
                        worker.run(receiver, false).await;
                        if let Ok(mut active) = owners.lock() {
                            active.remove(&run_id);
                        }
                    });
                    return Ok(ProjectResponse::RemoteBuildDispatched);
                }
                let target = record
                    .source_machine
                    .parse::<MachineIssuerId>()
                    .map_err(|_| ProjectError::RemoteBuildInvalid)?;
                let peer = peer.ok_or(ProjectError::RemoteUnavailable)?;
                let response: Result<DelegatedWorkspaceBuildAcceptedOutput, _> = peer
                    .call(
                        target,
                        "runDelegatedWorkspaceBuild",
                        RunDelegatedWorkspaceBuildInput {
                            requester: local,
                            record,
                        },
                    )
                    .await;
                if let Err(error) = response {
                    let tickets = tickets
                        .get()
                        .ok_or(ProjectError::TicketServiceUnavailable)?;
                    mark_mirror_uncertain(&data_root, tickets.as_ref(), run_id).await?;
                    return Err(ProjectError::RemoteBuildTransport(Box::new(error)));
                }
                Ok(ProjectResponse::RemoteBuildDispatched)
            }
            .await;
            let _ = request.reply_to.send(result);
        });
    }

    /// Forward cancellation to the run owner, never waiting on the actor mailbox.
    pub(in crate::project) async fn spawn_request_remote_build_cancel(
        &self,
        request: ProjectRequest,
        reads: &mut JoinSet<()>,
    ) {
        let owners = self.remote_owners.clone();
        let data_root = self.config_dir.clone();
        let context = self.context.clone();
        let tickets = self.tickets.clone();
        let peer = self.delegation_peer.clone();
        reads.spawn(async move {
            let result = async {
                let ProjectRequestPayload::RequestRemoteBuildCancel { run_id } = request.payload else {
                    unreachable!()
                };
                let sender = owners
                    .lock()
                    .map_err(|_| ProjectError::ContextUnavailable)?
                    .get(&run_id)
                    .cloned();
                if Journal::read(&data_root, run_id, RemoteRole::Owner)
                    .await?
                    .is_some()
                    && let Some(answer) = register_cancel_intent(&data_root, run_id).await?
                {
                    return Ok(ProjectResponse::RemoteBuildCancelRequested { answer });
                }
                let answer = if let Some(sender) = sender {
                    let (reply, response) = oneshot::channel();
                    sender
                        .send(OwnerCommand::Cancel { reply })
                        .await
                        .map_err(|_| ProjectError::ContextUnavailable)?;
                    response
                        .await
                        .map_err(|_| ProjectError::ContextUnavailable)??
                } else {
                    let row = Journal::read(&data_root, run_id, RemoteRole::Owner).await?;
                    if row.is_none() {
                        let mirror = Journal::read(&data_root, run_id, RemoteRole::Mirror)
                            .await?
                            .ok_or(ProjectError::RemoteBuildInvalid)?;
                        let target = mirror
                            .record
                            .source_machine
                            .parse::<MachineIssuerId>()
                            .map_err(|_| ProjectError::RemoteBuildInvalid)?;
                        let peer = peer.ok_or(ProjectError::RemoteUnavailable)?;
                        let answer: RemoteBuildCancelAnsweredOutput = peer
                            .call(
                                target,
                                "cancelRemoteBuild",
                                CancelRemoteBuildInput {
                                    requester: mirror.record.authority.clone(),
                                    run_id,
                                },
                            )
                            .await
                            .map_err(|error| ProjectError::RemoteBuildTransport(Box::new(error)))?;
                        if matches!(&answer.answer, CancelAnswer::AlreadyFinished { .. }) {
                            let tickets = tickets
                                .get()
                                .ok_or(ProjectError::TicketServiceUnavailable)?;
                            finalize_mirror(&data_root, tickets.as_ref(), &peer, &mirror.record).await?;
                        }
                        return Ok(ProjectResponse::RemoteBuildCancelRequested { answer: answer.answer });
                    }
                    let row = row.ok_or(ProjectError::RemoteBuildInvalid)?;
                    if matches!(
                        row.state,
                        RemoteBuildState::Claimed
                            | RemoteBuildState::Staging
                            | RemoteBuildState::Prepared
                            | RemoteBuildState::ClosedBeforeStart
                    ) {
                        close_before_start(&data_root, run_id).await?;
                        CancelAnswer::AbandonedBeforeStart
                    } else if row
                        .record
                        .target_machine
                        .eq_ignore_ascii_case(&row.record.source_machine)
                    {
                        tickets
                            .get()
                            .ok_or(ProjectError::TicketServiceUnavailable)?
                            .cancel_build_run(CancelBuildRunInput { run_id })
                            .await?;
                        CancelAnswer::CancellationRequested
                    } else {
                        let workspace = source_workspace(&data_root, &context, &row.record).await?;
                        let worker = LocalOwner {
                            root: data_root,
                            context,
                            tickets: tickets
                                .get()
                                .ok_or(ProjectError::TicketServiceUnavailable)?,
                            peer: peer.ok_or(ProjectError::RemoteUnavailable)?,
                            record: row.record,
                            workspace,
                        };
                        worker.cancel_after_start().await?
                    }
                };
                Ok(ProjectResponse::RemoteBuildCancelRequested { answer })
            }
            .await;
            let _ = request.reply_to.send(result);
        });
    }
}

/// Close only an owner that has never sent start, and verify the durable proof.
async fn close_before_start(data_root: &Path, run_id: Uuid) -> Result<(), ProjectError> {
    close_before_start_with_cause(data_root, run_id, None).await
}

async fn close_before_start_with_cause(
    data_root: &Path,
    run_id: Uuid,
    cause: Option<BuildFailure>,
) -> Result<(), ProjectError> {
    let row = Journal::read(data_root, run_id, RemoteRole::Owner)
        .await?
        .ok_or(ProjectError::RemoteBuildInvalid)?;
    if !eligible_prestart_proof(&row, RemoteRole::Owner)
        && !Journal::advance_with_cause(
            data_root,
            run_id,
            RemoteRole::Owner,
            row.state,
            RemoteBuildState::ClosedBeforeStart,
            cause,
        )
        .await?
    {
        return Err(ProjectError::RemoteBuildInvalid);
    }
    let closed = Journal::read(data_root, run_id, RemoteRole::Owner)
        .await?
        .ok_or(ProjectError::RemoteBuildInvalid)?;
    if !eligible_prestart_proof(&closed, RemoteRole::Owner) {
        return Err(ProjectError::RemoteBuildInvalid);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::{Arc, atomic::AtomicBool};

    use uuid::Uuid;

    use super::{
        OwnerCommand, StageError, cancel_terminal, capture_spool, close_before_start, finish_then_release,
        prestart_failure, pull_until_stalled, stage_failure, upload_or_cancel,
    };
    use crate::project::ProjectError;
    use crate::project::remote_build::admission::{AdmissionRecord, BuildRequester};
    use crate::project::remote_build::capture::CaptureRefused;
    use crate::project::remote_build::journal::{Journal, RemoteBuildState, RemoteRole, eligible_prestart_proof};
    use crate::ticket::BuildFailure;
    use crate::ticket::BuildOutputLengths;
    use crate::utils::migrations::apply_all_migrations;

    #[test]
    fn prestart_causes_and_cancel_intent_are_preserved() {
        assert_eq!(
            stage_failure(&StageError::CaptureRefused(CaptureRefused::MountCapabilityUnavailable)),
            BuildFailure::PreparationFailed
        );
        assert_eq!(
            stage_failure(&StageError::CaptureRefused(CaptureRefused::RootInvalid)),
            BuildFailure::PreparationFailed
        );
        assert_eq!(
            stage_failure(&StageError::Other(ProjectError::RemoteBuildRefused)),
            BuildFailure::TargetNotAuthorized
        );
        assert_eq!(
            stage_failure(&StageError::Other(ProjectError::RemoteBuildInvalid)),
            BuildFailure::TransferFailed
        );
        assert_eq!(
            prestart_failure(RemoteBuildState::Refused, None, None),
            BuildFailure::TargetNotAuthorized
        );
        assert_eq!(
            prestart_failure(RemoteBuildState::Unconfirmed, None, None),
            BuildFailure::PreparationFailed
        );
        assert_eq!(
            prestart_failure(RemoteBuildState::Abandoned, Some(BuildFailure::TransferFailed), None),
            BuildFailure::TransferFailed
        );
        assert_eq!(
            prestart_failure(RemoteBuildState::Abandoned, Some(BuildFailure::Cancelled), None),
            BuildFailure::Cancelled
        );
        assert_eq!(
            prestart_failure(RemoteBuildState::Refused, None, Some(BuildFailure::Cancelled)),
            BuildFailure::Cancelled
        );
    }

    #[tokio::test]
    async fn terminal_pull_continues_after_five_progressing_reads() {
        let held = BuildOutputLengths { stdout: 0, stderr: 0 };
        let expected = BuildOutputLengths { stdout: 8, stderr: 0 };
        let result = pull_until_stalled(held, &expected, |mut held| async move {
            held.stdout += 1;
            Ok(Some(held))
        })
        .await
        .unwrap();
        assert_eq!(result, expected);
    }

    #[tokio::test]
    async fn terminal_pull_stops_after_five_consecutive_stalls() {
        let held = BuildOutputLengths { stdout: 0, stderr: 0 };
        let expected = BuildOutputLengths { stdout: 8, stderr: 0 };
        let mut calls = 0;
        let result = pull_until_stalled(held, &expected, |held| {
            calls += 1;
            async move { Ok(Some(held)) }
        })
        .await
        .unwrap();
        assert_eq!(calls, 5);
        assert_eq!(result.stdout, 0);
    }

    #[tokio::test]
    async fn terminal_pull_resets_stall_budget_after_progress() {
        let held = BuildOutputLengths { stdout: 0, stderr: 0 };
        let expected = BuildOutputLengths { stdout: 2, stderr: 0 };
        let mut calls = 0;
        let result = pull_until_stalled(held, &expected, |mut held| {
            calls += 1;
            let progress = calls == 5 || calls == 10;
            async move {
                if progress {
                    held.stdout += 1;
                }
                Ok(Some(held))
            }
        })
        .await
        .unwrap();
        assert_eq!(calls, 10);
        assert_eq!(result, expected);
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
            authority: "authority".into(),
            source_machine: "source".into(),
            workspace_identity: "workspace".into(),
            target_machine: "target".into(),
            delegation: None,
        }
    }

    #[tokio::test]
    async fn close_is_durable_idempotent_and_excludes_start() {
        let directory = tempfile::tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let record = record();
        Journal::create(directory.path(), RemoteRole::Owner, &record)
            .await
            .unwrap();
        close_before_start(directory.path(), record.run_id)
            .await
            .unwrap();
        close_before_start(directory.path(), record.run_id)
            .await
            .unwrap();
        let row = Journal::read(directory.path(), record.run_id, RemoteRole::Owner)
            .await
            .unwrap()
            .unwrap();
        assert!(eligible_prestart_proof(&row, RemoteRole::Owner));
        assert!(
            !Journal::advance(
                directory.path(),
                record.run_id,
                RemoteRole::Owner,
                RemoteBuildState::Prepared,
                RemoteBuildState::StartSent
            )
            .await
            .unwrap()
        );
    }

    #[tokio::test]
    async fn close_refuses_after_start_has_been_sent() {
        let directory = tempfile::tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let record = record();
        Journal::create(directory.path(), RemoteRole::Owner, &record)
            .await
            .unwrap();
        for (from, to) in [
            (RemoteBuildState::Claimed, RemoteBuildState::Staging),
            (RemoteBuildState::Staging, RemoteBuildState::Prepared),
            (RemoteBuildState::Prepared, RemoteBuildState::StartSent),
        ] {
            assert!(
                Journal::advance(directory.path(), record.run_id, RemoteRole::Owner, from, to)
                    .await
                    .unwrap()
            );
        }
        assert!(
            close_before_start(directory.path(), record.run_id)
                .await
                .is_err()
        );
        let row = Journal::read(directory.path(), record.run_id, RemoteRole::Owner)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.state, RemoteBuildState::StartSent);
    }

    #[tokio::test]
    async fn cancelled_capture_does_not_create_a_spool() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("run");
        std::fs::create_dir(&root).unwrap();
        let result = capture_spool(
            root.clone(),
            directory.path().to_owned(),
            Arc::new(AtomicBool::new(true)),
        )
        .await;
        assert!(result.is_err());
        assert!(!root.join("spool").exists());
    }

    #[tokio::test]
    async fn changed_retained_spool_cannot_be_verified_before_closure() {
        let directory = tempfile::tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let record = record();
        Journal::create(directory.path(), RemoteRole::Owner, &record)
            .await
            .unwrap();
        assert!(
            Journal::advance(
                directory.path(),
                record.run_id,
                RemoteRole::Owner,
                RemoteBuildState::Claimed,
                RemoteBuildState::Staging
            )
            .await
            .unwrap()
        );
        let spool = directory.path().join("spool");
        std::fs::write(&spool, b"original").unwrap();
        let digest = blake3::hash(b"original").to_hex().to_string();
        std::fs::write(&spool, b"modified").unwrap();
        assert!(
            super::super::receiver::verify_digest(&spool, 8, &digest)
                .await
                .is_err()
        );
        close_before_start(directory.path(), record.run_id)
            .await
            .unwrap();
        let row = Journal::read(directory.path(), record.run_id, RemoteRole::Owner)
            .await
            .unwrap()
            .unwrap();
        assert!(eligible_prestart_proof(&row, RemoteRole::Owner));
    }

    #[tokio::test]
    async fn release_runs_only_after_successful_terminal_transition() {
        use crate::project::ProjectError;
        use std::cell::RefCell;
        let events = RefCell::new(Vec::new());
        finish_then_release(
            async {
                events.borrow_mut().push("finish");
                Ok(())
            },
            async {
                events.borrow_mut().push("release");
                Ok(())
            },
        )
        .await
        .unwrap();
        assert_eq!(*events.borrow(), ["finish", "release"]);
        events.borrow_mut().clear();
        let result = finish_then_release(
            async {
                events.borrow_mut().push("finish");
                Err(ProjectError::ContextUnavailable)
            },
            async {
                events.borrow_mut().push("release");
                Ok(())
            },
        )
        .await;
        assert!(result.is_err());
        assert_eq!(*events.borrow(), ["finish"]);
    }

    #[tokio::test]
    async fn cancellation_drops_upload_before_caller_can_close() {
        use std::sync::atomic::Ordering;
        use tokio::sync::{mpsc, oneshot};
        struct UploadGuard(Arc<AtomicBool>);
        impl Drop for UploadGuard {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }
        let dropped = Arc::new(AtomicBool::new(false));
        let guard = UploadGuard(dropped.clone());
        let upload = async move {
            let _guard = guard;
            std::future::pending::<Result<(), crate::project::ProjectError>>().await
        };
        let (send, mut commands) = mpsc::channel(1);
        let (reply, _response) = oneshot::channel();
        send.send(OwnerCommand::Cancel { reply }).await.unwrap();
        assert!(matches!(
            upload_or_cancel(upload, &mut commands).await.unwrap(),
            Some(OwnerCommand::Cancel { .. })
        ));
        assert!(dropped.load(Ordering::SeqCst));
    }

    #[test]
    fn already_finished_preserves_the_executor_outcome() {
        use super::super::journal::{CancelAnswer, RemoteOutcome};
        use crate::ticket::{BuildFailure, BuildOutputLengths, BuildRunState};
        let outcome = RemoteOutcome {
            state: BuildRunState::Failed,
            exit_code: Some(7),
            failure: Some(BuildFailure::NonZeroExit),
            lengths: BuildOutputLengths { stdout: 13, stderr: 4 },
        };
        assert_eq!(
            cancel_terminal(&CancelAnswer::AlreadyFinished {
                outcome: outcome.clone()
            }),
            Some((outcome, true))
        );
        assert!(cancel_terminal(&CancelAnswer::CancellationRequested).is_none());
    }
}
