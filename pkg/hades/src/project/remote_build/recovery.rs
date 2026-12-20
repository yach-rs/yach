//! Recovery and retained-output projection helpers.

use std::collections::HashSet;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use aves::auth::MachineIssuerId;
use aves::bus::RemoteOperationError;
use cap_fs_ext::{DirExt as _, FollowSymlinks, OpenOptionsFollowExt as _};
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use uuid::Uuid;

use crate::project::ProjectError;
use crate::project::actor::Actor;
use crate::project::delegation::client::{DelegationClientError, DelegationPeer};
use crate::project::delegation::{self, DelegationPhase};
use crate::project::messages::{
    AbandonRemoteBuildInput, AdmitRemoteBuildInput, DelegatedWorkspaceBuildAcceptedOutput, ListBuildTargetsInput,
    ProjectRequest, ProjectRequestPayload, ProjectResponse, ReadRemoteBuildInput, ReleaseRemoteBuildInput,
    RemoteBuildAbandonedOutput, RemoteBuildAdmittedOutput, RemoteBuildReadOutput, RemoteBuildReleasedOutput,
    RemoteBuildReportedOutput, ReportRemoteBuildInput, RunDelegatedWorkspaceBuildInput, dispatch_list_build_targets,
};
use crate::ticket::{
    AdmissionVerdict, AppendRemoteBuildOutputInput, BuildFailure, BuildOutputChannel, BuildOutputFrame,
    BuildOutputLengths, BuildRunState, ConfirmBuildAdmissionInput, FinishRemoteBuildInput, MarkRemoteBuildUnknownInput,
    ReadBuildRunInput, RemoteBuildFinish, RemoteBuildPhase, TicketSudoService, UpdateRemoteBuildFactsInput,
    build_log_paths,
};

use super::admission::{AdmissionHandoff, AdmissionRecord, AdmissionState};
use super::journal::{Journal, JournalRow, RemoteBuildState, RemoteOutcome, RemoteReportNotice, RemoteRole};
use super::owner::{ExecutorObservation, LocalOwner, source_workspace};

struct LocalOutcomeRegistration {
    active: Arc<Mutex<HashSet<Uuid>>>,
    run_id: Uuid,
}

impl Drop for LocalOutcomeRegistration {
    fn drop(&mut self) {
        if let Ok(mut active) = self.active.lock() {
            active.remove(&self.run_id);
        }
    }
}

impl LocalOutcomeRegistration {
    fn acquire(active: Arc<Mutex<HashSet<Uuid>>>, run_id: Uuid) -> Option<Self> {
        let mut registrations = active.lock().ok()?;
        if !registrations.insert(run_id) {
            return None;
        }
        drop(registrations);
        Some(Self { active, run_id })
    }
}

/// Register before spawning so simultaneous start and recovery share one watcher.
pub(super) fn launch_local_outcome_watcher(
    active: Arc<Mutex<HashSet<Uuid>>>,
    root: PathBuf,
    tickets: Arc<dyn TicketSudoService>,
    run_id: Uuid,
    workspace: PathBuf,
) {
    let Some(registration) = LocalOutcomeRegistration::acquire(active, run_id) else {
        return;
    };
    tokio::spawn(async move {
        let _registration = registration;
        watch_local_outcome(root, tickets, run_id, workspace).await;
    });
}

/// Preserve the local runner's terminal result even while the controller is unreachable.
async fn watch_local_outcome(root: PathBuf, tickets: Arc<dyn TicketSudoService>, run_id: Uuid, workspace: PathBuf) {
    loop {
        let result = async {
            let run = tickets
                .read_build_run(ReadBuildRunInput { run_id })
                .await?
                .run;
            if run.state == BuildRunState::Running {
                return Ok(false);
            }
            let (stdout, stderr) = build_log_paths(&workspace, None, run_id);
            async fn length(path: PathBuf) -> Result<u64, ProjectError> {
                match tokio::fs::metadata(path).await {
                    Ok(metadata) => Ok(metadata.len()),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(0),
                    Err(error) => Err(error.into()),
                }
            }
            let outcome = RemoteOutcome {
                state: run.state,
                exit_code: run.exit_code,
                failure: run.failure_category,
                lengths: BuildOutputLengths {
                    stdout: length(stdout).await?,
                    stderr: length(stderr).await?,
                },
            };
            let row = Journal::read(&root, run_id, RemoteRole::Owner)
                .await?
                .ok_or(ProjectError::RemoteBuildInvalid)?;
            if row.state == RemoteBuildState::StartSent
                && !Journal::advance(
                    &root,
                    run_id,
                    RemoteRole::Owner,
                    RemoteBuildState::StartSent,
                    RemoteBuildState::Uncertain,
                )
                .await?
            {
                return Err(ProjectError::RemoteBuildInvalid);
            }
            Journal::freeze(&root, run_id, RemoteRole::Owner, &outcome).await?;
            Ok::<bool, ProjectError>(true)
        }
        .await;
        if matches!(result, Ok(true)) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PeerAnswer {
    NotRead,
    Unreachable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum NextAction {
    ResumeOwner,
    ReadMirror,
    Apply,
    ReconcileFinished,
    Wait,
}

/// Select one next operation; an unavailable peer cannot establish a terminal result.
fn next_action(row: &JournalRow, role: RemoteRole, peer: PeerAnswer, ticket_pending: bool) -> NextAction {
    match (role, row.state, peer, ticket_pending) {
        (RemoteRole::Owner, RemoteBuildState::Finished, _, true) => NextAction::Apply,
        (RemoteRole::Owner, RemoteBuildState::Finished, _, false) => NextAction::ReconcileFinished,
        (RemoteRole::Mirror, _, PeerAnswer::Unreachable, _) => NextAction::Wait,
        (RemoteRole::Mirror, _, _, _) => NextAction::ReadMirror,
        (RemoteRole::Owner, _, _, _) => NextAction::ResumeOwner,
        _ => NextAction::Wait,
    }
}

async fn remove_received_output(root: PathBuf, run_id: Uuid) -> Result<bool, ProjectError> {
    tokio::task::spawn_blocking(move || -> Result<bool, ProjectError> {
        let base = Dir::open_ambient_dir(root, ambient_authority())?;
        let output = match base.open_dir_nofollow("remote-build-output") {
            Ok(output) => output,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error.into()),
        };
        let name = run_id.to_string();
        match output.open_dir_nofollow(&name) {
            Ok(_) => {
                output.remove_dir_all(&name)?;
                Ok(true)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error.into()),
        }
    })
    .await
    .map_err(|_| ProjectError::ContextUnavailable)?
}

/// Serve the source's retained output only to its recorded controller.
pub(super) async fn read_owner_projection(
    root: PathBuf,
    _peer: Option<DelegationPeer>,
    tickets: Option<Arc<dyn TicketSudoService>>,
    request: ProjectRequest,
) {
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
        let row = Journal::read(&root, run_id, RemoteRole::Owner)
            .await?
            .ok_or(ProjectError::RemoteBuildRefused)?;
        if row.record.delegation.is_none() || !row.record.authority.eq_ignore_ascii_case(&requester) {
            return Err(ProjectError::RemoteBuildRefused);
        }
        let run = tickets
            .ok_or(ProjectError::TicketServiceUnavailable)?
            .read_build_run(ReadBuildRunInput { run_id })
            .await?
            .run;
        let local_paths = row
            .record
            .source_machine
            .eq_ignore_ascii_case(&row.record.target_machine)
            .then(|| {
                build_log_paths(
                    Path::new(&run.workspace_identity),
                    run.log_destination.as_deref(),
                    run_id,
                )
            });
        let (frames, lengths) = tokio::task::spawn_blocking(move || -> Result<_, ProjectError> {
            let mut frames = Vec::new();
            let mut lengths = BuildOutputLengths { stdout: 0, stderr: 0 };
            if let Some((stdout, stderr)) = local_paths {
                for (path, offset, channel, held) in [
                    (stdout, stdout_from, BuildOutputChannel::Stdout, &mut lengths.stdout),
                    (stderr, stderr_from, BuildOutputChannel::Stderr, &mut lengths.stderr),
                ] {
                    let mut file = match std::fs::File::open(path) {
                        Ok(file) => file,
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                        Err(error) => return Err(error.into()),
                    };
                    *held = file.metadata()?.len();
                    if offset < *held && limit > 0 {
                        file.seek(SeekFrom::Start(offset))?;
                        let mut bytes = vec![0; (*held - offset).min(u64::from(limit).min(65536)) as usize];
                        let count = file.read(&mut bytes)?;
                        bytes.truncate(count);
                        frames.push(BuildOutputFrame { channel, offset, bytes });
                    }
                }
                return Ok((frames, lengths));
            }
            let base = Dir::open_ambient_dir(&root, ambient_authority())?;
            let dir = match base
                .open_dir_nofollow("remote-build-output")
                .and_then(|base| base.open_dir_nofollow(run_id.to_string()))
            {
                Ok(dir) => dir,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok((frames, lengths)),
                Err(error) => return Err(error.into()),
            };
            for (suffix, offset, channel, held) in [
                (".stdout", stdout_from, BuildOutputChannel::Stdout, &mut lengths.stdout),
                (".stderr", stderr_from, BuildOutputChannel::Stderr, &mut lengths.stderr),
            ] {
                let mut options = OpenOptions::new();
                options.read(true).follow(FollowSymlinks::No);
                let mut file = match dir.open_with([run_id.to_string().as_str(), suffix].concat(), &options) {
                    Ok(file) => file,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(error) => return Err(error.into()),
                };
                *held = file.metadata()?.len();
                if offset < *held && limit > 0 {
                    file.seek(SeekFrom::Start(offset))?;
                    let mut bytes = vec![0; (*held - offset).min(u64::from(limit).min(65536)) as usize];
                    let count = file.read(&mut bytes)?;
                    bytes.truncate(count);
                    frames.push(BuildOutputFrame { channel, offset, bytes });
                }
            }
            Ok((frames, lengths))
        })
        .await
        .map_err(|_| ProjectError::ContextUnavailable)??;
        let outcome = row.outcome.or_else(|| {
            (row.state == RemoteBuildState::ClosedBeforeStart && run.state != BuildRunState::Running).then(|| {
                RemoteOutcome {
                    state: run.state,
                    exit_code: run.exit_code,
                    failure: run.failure_category,
                    lengths: lengths.clone(),
                }
            })
        });
        Ok(ProjectResponse::RemoteBuildRead {
            state: row.state,
            outcome,
            frames,
            lengths,
            output_complete: run.output_complete,
            omissions: run.omissions,
        })
    }
    .await;
    let _ = request.reply_to.send(result);
}

pub(super) async fn mark_mirror_uncertain(
    root: &Path,
    tickets: &dyn TicketSudoService,
    run_id: Uuid,
) -> Result<(), ProjectError> {
    let row = Journal::read(root, run_id, RemoteRole::Mirror)
        .await?
        .ok_or(ProjectError::RemoteBuildInvalid)?;
    if matches!(
        row.state,
        RemoteBuildState::Claimed | RemoteBuildState::Staging | RemoteBuildState::Executing
    ) {
        Journal::advance(root, run_id, RemoteRole::Mirror, row.state, RemoteBuildState::Uncertain).await?;
    }
    tickets
        .update_remote_build_facts(UpdateRemoteBuildFactsInput {
            run_id,
            phase: Some(RemoteBuildPhase::Uncertain),
            executor_machine_id: None,
            omissions: None,
        })
        .await?;
    Ok(())
}

/// Reconcile from the source's retained projection, never from the relayed notice.
pub(super) async fn finalize_mirror(
    root: &Path,
    tickets: &dyn TicketSudoService,
    peer: &DelegationPeer,
    record: &AdmissionRecord,
) -> Result<(), ProjectError> {
    let target = record
        .source_machine
        .parse::<MachineIssuerId>()
        .map_err(|_| ProjectError::RemoteBuildInvalid)?;
    let run_id = record.run_id;
    let mut held = tickets
        .append_remote_build_output(AppendRemoteBuildOutputInput {
            run_id,
            frames: Vec::new(),
        })
        .await?
        .lengths;
    loop {
        let projection: RemoteBuildReadOutput = peer
            .call(
                target.clone(),
                "readRemoteBuild",
                ReadRemoteBuildInput {
                    requester: record.authority.clone(),
                    run_id,
                    stdout_from: held.stdout,
                    stderr_from: held.stderr,
                    limit: 65536,
                },
            )
            .await
            .map_err(|error| ProjectError::RemoteBuildTransport(Box::new(error)))?;
        let previous = held.clone();
        held = tickets
            .append_remote_build_output(AppendRemoteBuildOutputInput {
                run_id,
                frames: projection.frames,
            })
            .await?
            .lengths;
        if held.stdout < projection.lengths.stdout || held.stderr < projection.lengths.stderr {
            if held == previous {
                return Err(ProjectError::RemoteUnavailable);
            }
            continue;
        }
        let outcome = projection.outcome.ok_or(ProjectError::RemoteUnavailable)?;
        let complete = match projection.output_complete {
            Some(complete) => complete && held == outcome.lengths,
            None if record
                .source_machine
                .eq_ignore_ascii_case(&record.target_machine) =>
            {
                held == outcome.lengths
            }
            None => return Err(ProjectError::RemoteUnavailable),
        };
        tickets
            .update_remote_build_facts(UpdateRemoteBuildFactsInput {
                run_id,
                phase: None,
                executor_machine_id: None,
                omissions: Some(projection.omissions),
            })
            .await?;
        Journal::freeze(root, run_id, RemoteRole::Mirror, &outcome).await?;
        tickets
            .finish_remote_build(FinishRemoteBuildInput {
                run_id,
                finish: RemoteBuildFinish {
                    state: outcome.state,
                    exit_code: outcome.exit_code,
                    failure: outcome.failure,
                    output_complete: complete,
                    log_destination: Some(
                        root.join("remote-build-output")
                            .join(run_id.to_string())
                            .to_string_lossy()
                            .into_owned(),
                    ),
                },
            })
            .await?;
        return Ok(());
    }
}

impl Actor {
    /// Apply a recovery observation without retrying a sent start.
    pub(in crate::project) async fn apply_executor_report(
        &self,
        run_id: Uuid,
        observed: ExecutorObservation,
    ) -> Result<(), ProjectError> {
        let row = Journal::read(&self.config_dir, run_id, RemoteRole::Owner)
            .await?
            .ok_or(ProjectError::RemoteBuildInvalid)?;
        let owner = self.owner_for(row.record.clone()).await?;
        owner.apply_observation(&row, observed).await
    }

    /// Reconcile an existing owner without issuing a second start.
    pub(in crate::project) async fn resume_owner(&self, run_id: Uuid) -> Result<(), ProjectError> {
        let row = Journal::read(&self.config_dir, run_id, RemoteRole::Owner)
            .await?
            .ok_or(ProjectError::RemoteBuildInvalid)?;
        if row.record.delegation.is_some()
            && row
                .record
                .source_machine
                .eq_ignore_ascii_case(&row.record.target_machine)
        {
            if matches!(
                row.state,
                RemoteBuildState::Executing | RemoteBuildState::StartSent | RemoteBuildState::Uncertain
            ) {
                let tickets = self
                    .tickets
                    .get()
                    .ok_or(ProjectError::TicketServiceUnavailable)?;
                let run = tickets
                    .read_build_run(ReadBuildRunInput { run_id })
                    .await?
                    .run;
                launch_local_outcome_watcher(
                    self.local_outcome_watchers.clone(),
                    self.config_dir.clone(),
                    tickets,
                    run_id,
                    PathBuf::from(run.workspace_identity),
                );
                self.start_reporter(run_id, row.record.authority);
            }
            return Ok(());
        }
        if matches!(
            row.state,
            RemoteBuildState::Claimed | RemoteBuildState::Staging | RemoteBuildState::Prepared
        ) {
            let stage_only = row.state != RemoteBuildState::Prepared;
            let owner = self.owner_for(row.record).await?;
            let (sender, receiver) = mpsc::channel(8);
            {
                let mut active = self
                    .remote_owners
                    .lock()
                    .map_err(|_| ProjectError::ContextUnavailable)?;
                if active.contains_key(&run_id) {
                    return Ok(());
                }
                active.insert(run_id, sender);
            }
            let active = self.remote_owners.clone();
            tokio::spawn(async move {
                owner.run(receiver, stage_only).await;
                if let Ok(mut active) = active.lock() {
                    active.remove(&run_id);
                }
            });
            return Ok(());
        }
        let owner = self.owner_for(row.record.clone()).await?;
        if row.state == RemoteBuildState::ClosedBeforeStart && row.cause.is_some() {
            return owner
                .apply_observation(
                    &row,
                    ExecutorObservation::PreStart(RemoteBuildState::Abandoned, row.cause),
                )
                .await;
        }
        let target = owner
            .record
            .target_machine
            .parse::<MachineIssuerId>()
            .map_err(|_| ProjectError::RemoteBuildInvalid)?;
        let response: Result<RemoteBuildReadOutput, _> = owner
            .peer
            .call(
                target.clone(),
                "readRemoteBuild",
                ReadRemoteBuildInput {
                    requester: owner.record.source_machine.clone(),
                    run_id,
                    stdout_from: 0,
                    stderr_from: 0,
                    limit: 1,
                },
            )
            .await;
        let response = match response {
            Ok(response) => response,
            Err(DelegationClientError::Domain(RemoteOperationError::Domain(details)))
                if details.get("code").and_then(serde_json::Value::as_str) == Some("remote_build_refused") =>
            {
                let _: RemoteBuildAbandonedOutput = owner
                    .peer
                    .call(
                        target,
                        "abandonRemoteBuild",
                        AbandonRemoteBuildInput {
                            requester: owner.record.source_machine.clone(),
                            run_id,
                        },
                    )
                    .await
                    .map_err(|error| ProjectError::RemoteBuildTransport(Box::new(error)))?;
                return owner
                    .apply_observation(
                        &row,
                        ExecutorObservation::PreStart(
                            RemoteBuildState::Abandoned,
                            Some(BuildFailure::TargetNotAuthorized),
                        ),
                    )
                    .await;
            }
            Err(error) => return Err(ProjectError::RemoteBuildTransport(Box::new(error))),
        };
        let observed = if matches!(
            response.state,
            RemoteBuildState::Refused
                | RemoteBuildState::Unconfirmed
                | RemoteBuildState::FailedBeforeStart
                | RemoteBuildState::Abandoned
        ) {
            ExecutorObservation::PreStart(response.state, response.outcome.and_then(|outcome| outcome.failure))
        } else if let Some(outcome) = response.outcome {
            ExecutorObservation::Finished(outcome)
        } else {
            ExecutorObservation::Pending
        };
        self.apply_executor_report(run_id, observed).await
    }

    /// Close claims from before this process only when no journal identity exists.
    pub(in crate::project) async fn recover_startup_orphans(&self, boot: i64) -> Result<(), ProjectError> {
        let tickets = self
            .tickets
            .get()
            .ok_or(ProjectError::TicketServiceUnavailable)?;
        for run_id in Journal::list_orphan_runs(&self.config_dir, boot).await? {
            let run = tickets
                .read_build_run(ReadBuildRunInput { run_id })
                .await?
                .run;
            tickets
                .finish_remote_build(FinishRemoteBuildInput {
                    run_id,
                    finish: RemoteBuildFinish {
                        state: BuildRunState::Failed,
                        exit_code: None,
                        failure: Some(BuildFailure::PreparationFailed),
                        output_complete: false,
                        log_destination: run.log_destination,
                    },
                })
                .await?;
        }
        Ok(())
    }
    /// Retry durable admission and idempotent delegated source handoff separately.
    async fn recover_authority(&self, run_id: Uuid, tickets: &dyn TicketSudoService) -> Result<(), ProjectError> {
        let row = Journal::read(&self.config_dir, run_id, RemoteRole::Authority)
            .await?
            .ok_or(ProjectError::RemoteBuildInvalid)?;
        if row.admission_state != Some(AdmissionState::Admitted) {
            return Ok(());
        }
        let record = row.record;
        if record.delegation.is_some()
            && !record
                .source_machine
                .eq_ignore_ascii_case(&record.authority)
            && Journal::read(&self.config_dir, run_id, RemoteRole::Mirror)
                .await?
                .is_none()
        {
            Journal::create(&self.config_dir, RemoteRole::Mirror, &record).await?;
            return Ok(());
        }
        if tickets
            .confirm_build_admission(ConfirmBuildAdmissionInput { record: record.clone() })
            .await?
            .verdict
            != AdmissionVerdict::Holds
        {
            return Ok(());
        }
        let peer = self
            .delegation_peer
            .as_ref()
            .ok_or(ProjectError::RemoteUnavailable)?;
        if row.handoff != Some(AdmissionHandoff::Delivered) {
            if row.handoff == Some(AdmissionHandoff::NotWritten) {
                Journal::set_handoff(&self.config_dir, run_id, AdmissionHandoff::Pending).await?;
            }
            let target = record
                .target_machine
                .parse::<MachineIssuerId>()
                .map_err(|_| ProjectError::RemoteBuildInvalid)?;
            let _: RemoteBuildAdmittedOutput = peer
                .call(
                    target,
                    "admitRemoteBuild",
                    AdmitRemoteBuildInput {
                        requester: record.authority.clone(),
                        record,
                    },
                )
                .await
                .map_err(|error| ProjectError::RemoteBuildTransport(Box::new(error)))?;
            Journal::set_handoff(&self.config_dir, run_id, AdmissionHandoff::Delivered).await?;
        } else if record.delegation.is_some()
            && !record
                .source_machine
                .eq_ignore_ascii_case(&record.authority)
        {
            let mirror = Journal::read(&self.config_dir, run_id, RemoteRole::Mirror)
                .await?
                .ok_or(ProjectError::RemoteBuildInvalid)?;
            if mirror.state == RemoteBuildState::Uncertain {
                return Ok(());
            }
            let target = record
                .source_machine
                .parse::<MachineIssuerId>()
                .map_err(|_| ProjectError::RemoteBuildInvalid)?;
            let response: Result<DelegatedWorkspaceBuildAcceptedOutput, _> = peer
                .call(
                    target,
                    "runDelegatedWorkspaceBuild",
                    RunDelegatedWorkspaceBuildInput {
                        requester: record.authority.clone(),
                        record,
                    },
                )
                .await;
            if let Err(error) = response {
                mark_mirror_uncertain(&self.config_dir, tickets, run_id).await?;
                return Err(ProjectError::RemoteBuildTransport(Box::new(error)));
            }
        }
        Ok(())
    }

    /// Repair the Ticket transition before retrying executor resource release.
    async fn recover_finished_owner(&self, run_id: Uuid, tickets: &dyn TicketSudoService) -> Result<(), ProjectError> {
        let row = Journal::read(&self.config_dir, run_id, RemoteRole::Owner)
            .await?
            .ok_or(ProjectError::RemoteBuildInvalid)?;
        let run = tickets
            .read_build_run(ReadBuildRunInput { run_id })
            .await?
            .run;
        if run.state != BuildRunState::Running
            && let Some(binding) = &row.record.delegation
        {
            let delegation = delegation::read(&self.config_dir, binding.delegation_id)
                .await
                .map_err(|error| ProjectError::DelegationJournal(Box::new(error)))?;
            if delegation
                .as_ref()
                .is_some_and(|record| record.phase != DelegationPhase::Running)
            {
                let removed = remove_received_output(self.config_dir.clone(), run_id).await?;
                if removed {
                    return Ok(());
                }
            }
        }
        if row
            .record
            .target_machine
            .eq_ignore_ascii_case(&row.record.source_machine)
        {
            if row.record.delegation.is_some() {
                self.start_reporter(run_id, row.record.authority);
            }
            return Ok(());
        }
        let action = next_action(
            &row,
            RemoteRole::Owner,
            PeerAnswer::NotRead,
            run.state == BuildRunState::Running || run.failure_category == Some(BuildFailure::OutcomeUnknown),
        );
        let outcome = row.outcome.ok_or(ProjectError::RemoteBuildInvalid)?;
        if action == NextAction::Apply {
            let held = tickets
                .append_remote_build_output(AppendRemoteBuildOutputInput {
                    run_id,
                    frames: Vec::new(),
                })
                .await?
                .lengths;
            tickets
                .finish_remote_build(FinishRemoteBuildInput {
                    run_id,
                    finish: RemoteBuildFinish {
                        state: outcome.state,
                        exit_code: outcome.exit_code,
                        failure: outcome.failure,
                        output_complete: held == outcome.lengths,
                        log_destination: Some(
                            self.config_dir
                                .join("remote-build-output")
                                .join(run_id.to_string())
                                .to_string_lossy()
                                .into_owned(),
                        ),
                    },
                })
                .await?;
            return Ok(());
        }
        if let Some(resource) = row.resource_path {
            let peer = self
                .delegation_peer
                .as_ref()
                .ok_or(ProjectError::RemoteUnavailable)?;
            let target = row
                .record
                .target_machine
                .parse::<MachineIssuerId>()
                .map_err(|_| ProjectError::RemoteBuildInvalid)?;
            let _: RemoteBuildReleasedOutput = peer
                .call(
                    target,
                    "releaseRemoteBuild",
                    ReleaseRemoteBuildInput {
                        requester: row.record.source_machine,
                        run_id,
                    },
                )
                .await
                .map_err(|error| ProjectError::RemoteBuildTransport(Box::new(error)))?;
            super::receiver::remove_run_root(&resource).await?;
            Journal::set_resources(&self.config_dir, run_id, RemoteRole::Owner, None, 0, None).await?;
        }
        Ok(())
    }

    /// Visit each recoverable owner and mirror once; unavailable peers remain pending.
    pub(in crate::project) async fn run_recovery(&self) -> Result<(), ProjectError> {
        let tickets = self
            .tickets
            .get()
            .ok_or(ProjectError::TicketServiceUnavailable)?;
        let local = self.local_identity().await?;
        let finished_owners = Journal::list_finished_owners(&self.config_dir).await?;
        for run_id in Journal::list_nonterminal(&self.config_dir, RemoteRole::Authority).await? {
            if let Err(error) = self.recover_authority(run_id, tickets.as_ref()).await {
                tracing::debug!(%run_id, %error, "remote build authority recovery deferred");
            }
        }
        for role in [RemoteRole::Owner, RemoteRole::Mirror] {
            for run_id in Journal::list_nonterminal(&self.config_dir, role).await? {
                let Some(row) = Journal::read(&self.config_dir, run_id, role).await? else {
                    continue;
                };
                let owner_active = self
                    .remote_owners
                    .lock()
                    .map_err(|_| ProjectError::ContextUnavailable)?
                    .contains_key(&run_id);
                if role == RemoteRole::Owner
                    && matches!(
                        row.state,
                        RemoteBuildState::Claimed | RemoteBuildState::Staging | RemoteBuildState::Prepared
                    )
                    && let Some(binding) = &row.record.delegation
                    && !owner_active
                {
                    let delegation = delegation::read(&self.config_dir, binding.delegation_id)
                        .await
                        .map_err(|error| ProjectError::DelegationJournal(Box::new(error)))?;
                    if delegation
                        .as_ref()
                        .is_some_and(|record| record.phase != DelegationPhase::Running)
                        && remove_received_output(self.config_dir.clone(), run_id).await?
                    {
                        continue;
                    }
                }
                let target = if role == RemoteRole::Owner {
                    &row.record.target_machine
                } else {
                    &row.record.source_machine
                };
                if row.state == RemoteBuildState::Uncertain
                    && !target.eq_ignore_ascii_case(&local)
                    && !self.is_authorized_machine(target).await?
                {
                    if let Err(error) = tickets
                        .mark_remote_build_unknown(MarkRemoteBuildUnknownInput { run_id })
                        .await
                    {
                        tracing::warn!(%run_id, %error, "remote build unknown state deferred");
                    }
                    continue;
                }
                let peer_answer = if self.delegation_peer.is_some() {
                    PeerAnswer::NotRead
                } else {
                    PeerAnswer::Unreachable
                };
                let result = match next_action(&row, role, peer_answer, false) {
                    NextAction::ResumeOwner => self.resume_owner(run_id).await,
                    NextAction::ReadMirror => match self.delegation_peer.as_ref() {
                        Some(peer) => finalize_mirror(&self.config_dir, tickets.as_ref(), peer, &row.record).await,
                        None => Err(ProjectError::RemoteUnavailable),
                    },
                    NextAction::Wait => Ok(()),
                    NextAction::Apply | NextAction::ReconcileFinished => Err(ProjectError::RemoteBuildInvalid),
                };
                if let Err(error) = result {
                    tracing::debug!(%run_id, %error, "remote build recovery deferred");
                }
            }
        }
        for run_id in finished_owners {
            if let Err(error) = self.recover_finished_owner(run_id, tickets.as_ref()).await {
                tracing::debug!(%run_id, %error, "finished remote build recovery deferred");
            }
        }
        Ok(())
    }

    /// Apply authenticated frames locally before forwarding a delegated report.
    pub(in crate::project) async fn spawn_report_remote_build(&self, request: ProjectRequest, reads: &mut JoinSet<()>) {
        let root = self.config_dir.clone();
        let context = self.context.clone();
        let tickets = self.tickets.clone();
        let peer = self.delegation_peer.clone();
        reads.spawn(async move {
            let result = async {
                let ProjectRequestPayload::ReportRemoteBuild {
                    requester,
                    run_id,
                    frames,
                    notice,
                } = request.payload
                else {
                    unreachable!()
                };
                let (role, row) = if let Some(row) = Journal::read(&root, run_id, RemoteRole::Owner).await? {
                    (RemoteRole::Owner, row)
                } else {
                    (
                        RemoteRole::Mirror,
                        Journal::read(&root, run_id, RemoteRole::Mirror)
                            .await?
                            .ok_or(ProjectError::RemoteBuildRefused)?,
                    )
                };
                let expected = if role == RemoteRole::Owner {
                    &row.record.target_machine
                } else {
                    &row.record.source_machine
                };
                if !requester.eq_ignore_ascii_case(expected) {
                    return Err(ProjectError::RemoteBuildRefused);
                }
                let targets = dispatch_list_build_targets(&context, ListBuildTargetsInput {}).await?;
                if !targets
                    .machines
                    .iter()
                    .any(|machine| machine.machine_id.eq_ignore_ascii_case(&requester))
                {
                    return Err(ProjectError::RemoteBuildRefused);
                }
                let tickets = tickets
                    .get()
                    .ok_or(ProjectError::TicketServiceUnavailable)?;
                let held = tickets
                    .append_remote_build_output(AppendRemoteBuildOutputInput {
                        run_id,
                        frames: frames.clone(),
                    })
                    .await?
                    .lengths;
                match notice.clone() {
                    Some(RemoteReportNotice::Started) => {
                        if matches!(
                            row.state,
                            RemoteBuildState::Claimed
                                | RemoteBuildState::Staging
                                | RemoteBuildState::StartSent
                                | RemoteBuildState::Uncertain
                        ) {
                            Journal::advance(&root, run_id, role, row.state, RemoteBuildState::Executing).await?;
                        }
                        tickets
                            .update_remote_build_facts(UpdateRemoteBuildFactsInput {
                                run_id,
                                phase: Some(RemoteBuildPhase::Executing),
                                executor_machine_id: None,
                                omissions: None,
                            })
                            .await?;
                    }
                    Some(RemoteReportNotice::Finished { .. }) if role == RemoteRole::Mirror => {
                        finalize_mirror(
                            &root,
                            tickets.as_ref(),
                            peer.as_ref().ok_or(ProjectError::RemoteUnavailable)?,
                            &row.record,
                        )
                        .await?;
                    }
                    Some(RemoteReportNotice::Finished { outcome }) => {
                        let workspace = source_workspace(&root, &context, &row.record).await?;
                        let owner = LocalOwner {
                            root: root.clone(),
                            context: context.clone(),
                            tickets: tickets.clone(),
                            peer: peer.clone().ok_or(ProjectError::RemoteUnavailable)?,
                            record: row.record.clone(),
                            workspace,
                        };
                        owner
                            .apply_observation(&row, ExecutorObservation::Finished(outcome))
                            .await?;
                    }
                    Some(RemoteReportNotice::PreStartFailure { state, cause }) if role == RemoteRole::Owner => {
                        let workspace = source_workspace(&root, &context, &row.record).await?;
                        let owner = LocalOwner {
                            root: root.clone(),
                            context: context.clone(),
                            tickets: tickets.clone(),
                            peer: peer.clone().ok_or(ProjectError::RemoteUnavailable)?,
                            record: row.record.clone(),
                            workspace,
                        };
                        owner
                            .apply_observation(&row, ExecutorObservation::PreStart(state, cause))
                            .await?;
                    }
                    Some(RemoteReportNotice::PreStartFailure { .. }) if role == RemoteRole::Mirror => {
                        finalize_mirror(
                            &root,
                            tickets.as_ref(),
                            peer.as_ref().ok_or(ProjectError::RemoteUnavailable)?,
                            &row.record,
                        )
                        .await?;
                    }
                    Some(RemoteReportNotice::CancelRequested) => {
                        tracing::debug!(%run_id, "remote build cancellation requested")
                    }
                    Some(RemoteReportNotice::PreStartFailure { .. }) | None => {}
                }
                if role == RemoteRole::Owner && row.record.delegation.is_some() {
                    let peer = peer.as_ref().ok_or(ProjectError::RemoteUnavailable)?;
                    let target = row
                        .record
                        .authority
                        .parse::<MachineIssuerId>()
                        .map_err(|_| ProjectError::RemoteBuildInvalid)?;
                    let _: RemoteBuildReportedOutput = peer
                        .call(
                            target,
                            "reportRemoteBuild",
                            ReportRemoteBuildInput {
                                requester: row.record.source_machine.clone(),
                                run_id,
                                frames,
                                notice,
                            },
                        )
                        .await
                        .map_err(|error| ProjectError::RemoteBuildTransport(Box::new(error)))?;
                }
                Ok(ProjectResponse::RemoteBuildReported { held })
            }
            .await;
            let _ = request.reply_to.send(result);
        });
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashSet};
    use std::sync::{Arc, Mutex};

    use uuid::Uuid;

    use super::{LocalOutcomeRegistration, NextAction, PeerAnswer, next_action, remove_received_output};
    use crate::project::remote_build::admission::{AdmissionRecord, BuildRequester};
    use crate::project::remote_build::journal::{Journal, RemoteBuildState, RemoteRole};
    use crate::utils::migrations::apply_all_migrations;

    #[test]
    fn local_outcome_registration_deduplicates_and_allows_recovery_after_exit() {
        let active = Arc::new(Mutex::new(HashSet::new()));
        let run_id = Uuid::new_v4();
        let registration = LocalOutcomeRegistration::acquire(active.clone(), run_id).unwrap();
        for _ in 0..10 {
            assert!(LocalOutcomeRegistration::acquire(active.clone(), run_id).is_none());
        }
        assert_eq!(active.lock().unwrap().len(), 1);
        drop(registration);
        assert!(LocalOutcomeRegistration::acquire(active.clone(), run_id).is_some());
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
    async fn recovery_selects_one_action_and_never_closes_an_unreachable_mirror() {
        use crate::project::remote_build::journal::RemoteOutcome;
        use crate::ticket::{BuildOutputLengths, BuildRunState};

        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let owner = record();
        Journal::create(dir.path(), RemoteRole::Owner, &owner)
            .await
            .unwrap();
        for (from, to) in [
            (RemoteBuildState::Claimed, RemoteBuildState::Staging),
            (RemoteBuildState::Staging, RemoteBuildState::Prepared),
            (RemoteBuildState::Prepared, RemoteBuildState::StartSent),
            (RemoteBuildState::StartSent, RemoteBuildState::Uncertain),
        ] {
            assert!(
                Journal::advance(dir.path(), owner.run_id, RemoteRole::Owner, from, to)
                    .await
                    .unwrap()
            );
        }
        let outcome = RemoteOutcome {
            state: BuildRunState::Succeeded,
            exit_code: Some(0),
            failure: None,
            lengths: BuildOutputLengths { stdout: 0, stderr: 0 },
        };
        Journal::freeze(dir.path(), owner.run_id, RemoteRole::Owner, &outcome)
            .await
            .unwrap();
        let owner_row = Journal::read(dir.path(), owner.run_id, RemoteRole::Owner)
            .await
            .unwrap()
            .unwrap();
        let mirror = record();
        Journal::create(dir.path(), RemoteRole::Mirror, &mirror)
            .await
            .unwrap();
        assert!(
            Journal::advance(
                dir.path(),
                mirror.run_id,
                RemoteRole::Mirror,
                RemoteBuildState::Claimed,
                RemoteBuildState::Uncertain
            )
            .await
            .unwrap()
        );
        let mirror_row = Journal::read(dir.path(), mirror.run_id, RemoteRole::Mirror)
            .await
            .unwrap()
            .unwrap();
        let actions = [
            next_action(&owner_row, RemoteRole::Owner, PeerAnswer::NotRead, true),
            next_action(&mirror_row, RemoteRole::Mirror, PeerAnswer::Unreachable, false),
        ];
        assert_eq!(actions, [NextAction::Apply, NextAction::Wait]);
        assert_eq!(
            Journal::read(dir.path(), mirror.run_id, RemoteRole::Mirror)
                .await
                .unwrap()
                .unwrap()
                .state,
            RemoteBuildState::Uncertain
        );
    }

    #[tokio::test]
    async fn cleanup_removes_only_the_selected_received_output() {
        let directory = tempfile::tempdir().unwrap();
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        let root = directory.path().join("remote-build-output");
        std::fs::create_dir_all(root.join(first.to_string())).unwrap();
        std::fs::create_dir_all(root.join(second.to_string())).unwrap();
        assert!(
            remove_received_output(directory.path().to_owned(), first)
                .await
                .unwrap()
        );
        assert!(!root.join(first.to_string()).exists());
        assert!(root.join(second.to_string()).exists());
        assert!(
            !remove_received_output(directory.path().to_owned(), first)
                .await
                .unwrap()
        );
    }
}
