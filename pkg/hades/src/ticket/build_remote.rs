use std::collections::HashSet;
use std::io::{ErrorKind, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use aves::auth::MachineIssuerId;
use aves::bus::BusRpcContext;
use aves::flow::FlowExecutionId;
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use aves::utils::database::connect_database;
use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use corv::DiscussSessionId;
use std::collections::BTreeMap;
use tokio::{sync::mpsc, task::JoinSet};
use uuid::Uuid;

use crate::project::{
    AdmissionHandoff, AdmissionRecord, BuildRequester, CancelAnswer, GetProjectInput, ListBuildTargetsInput,
    ProjectSudoService, ReadWorkLocationInput, RecordBuildAdmissionInput, RemoteDelegation,
    RequestRemoteBuildCancelInput, dispatch_get_project, dispatch_list_build_targets,
};
use crate::utils::database::open_local_db;

use super::actor::{Actor, OperationCompletion};
use super::build_grants::resolve_build;
use super::build_runs::{BuildExecution, PreparedBuild, available, resolve_build_steps};
use super::build_store;
use super::build_targeting::{
    self, AdmissionVerdict, BuildChoice, BuildDispatchRole, BuildOutputChannel, BuildOutputFrame, BuildOutputLengths,
    BuildTarget, RemoteBuildFinish, RemoteBuildPhase,
};
use super::domain::TicketSudoService;
use super::messages::{
    ClaimRemoteBuildRunInput, FinishRemoteBuildInput, TicketBroadcast, TicketRequest, TicketRequestPayload,
    TicketResponse,
};
use super::shape;
use super::types::{
    BuildFailure, BuildRun, BuildRunState, EntryStatus, SequenceDefinition, TicketError, TicketId, TicketState,
};

const DELEGATED_STAGE: &str = include_str!("queries/build_delegated_stage.sql");
const STAGE_DELEGATION: &str = include_str!("queries/build_stage_delegation.sql");
static OUTPUT_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn remote_dir(root: &Path, run_id: Uuid, create: bool) -> std::io::Result<Dir> {
    let base = Dir::open_ambient_dir(root, ambient_authority())?;
    if create {
        match base.create_dir("remote-build-output") {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    let base = base.open_dir_nofollow("remote-build-output")?;
    let id = run_id.to_string();
    if create {
        match base.create_dir(&id) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    base.open_dir_nofollow(id)
}

fn append_frames(dir: &Dir, run_id: Uuid, frames: &[BuildOutputFrame]) -> std::io::Result<(BuildOutputLengths, bool)> {
    let id = run_id.to_string();
    let mut options = OpenOptions::new();
    options
        .read(true)
        .write(true)
        .create(true)
        .follow(FollowSymlinks::No);
    let mut stdout = dir.open_with([id.as_str(), ".stdout"].concat(), &options)?;
    let mut stderr = dir.open_with([id.as_str(), ".stderr"].concat(), &options)?;
    let mut lengths = BuildOutputLengths {
        stdout: stdout.metadata()?.len(),
        stderr: stderr.metadata()?.len(),
    };
    let mut changed = false;
    for frame in frames {
        let (file, held) = match &frame.channel {
            BuildOutputChannel::Stdout => (&mut stdout, &mut lengths.stdout),
            BuildOutputChannel::Stderr => (&mut stderr, &mut lengths.stderr),
        };
        let end = frame
            .offset
            .checked_add(frame.bytes.len() as u64)
            .ok_or(ErrorKind::InvalidInput)?;
        if frame.offset > *held {
            break;
        }
        if end <= *held {
            continue;
        }
        let skip = (*held - frame.offset) as usize;
        file.seek(SeekFrom::Start(*held))?;
        file.write_all(&frame.bytes[skip..])?;
        *held = end;
        changed = true;
    }
    Ok((lengths, changed))
}

fn held_output(dir: &Dir, run_id: Uuid) -> std::io::Result<BuildOutputLengths> {
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No);
    let length = |suffix: &str| match dir.open_with([run_id.to_string().as_str(), suffix].concat(), &options) {
        Ok(file) => Ok(file.metadata()?.len()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(0),
        Err(error) => Err(error),
    };
    Ok(BuildOutputLengths {
        stdout: length(".stdout")?,
        stderr: length(".stderr")?,
    })
}

async fn append_running_output(
    config: &Path,
    run_id: Uuid,
    frames: &[BuildOutputFrame],
) -> Result<(BuildRun, BuildOutputLengths, bool), TicketError> {
    let run = build_store::get(config, run_id)
        .await?
        .ok_or(TicketError::NotFound)?;
    if run.log_destination.as_deref()
        != config
            .join("remote-build-output")
            .join(run_id.to_string())
            .to_str()
    {
        return Err(TicketError::BuildWorkspaceUnreachable);
    }
    let dir = remote_dir(config, run_id, false).map_err(|_| TicketError::BuildWorkspaceUnreachable)?;
    let (lengths, changed) = if run.state == BuildRunState::Running {
        append_frames(&dir, run_id, frames)
    } else {
        held_output(&dir, run_id).map(|lengths| (lengths, false))
    }
    .map_err(|_| TicketError::BuildWorkspaceUnreachable)?;
    Ok((run, lengths, changed))
}

#[cfg(test)]
mod output_tests {
    use super::{
        BuildOutputChannel, BuildOutputFrame, BuildOutputLengths, BuildRun, BuildRunState, RemoteBuildFinish,
        append_frames, append_running_output, build_store, remote_dir,
    };
    use crate::utils::migrations::apply_all_migrations;
    use uuid::Uuid;

    #[test]
    fn replay_and_gap_keep_the_held_output() {
        let root = tempfile::tempdir().unwrap();
        let id = Uuid::new_v4();
        let dir = remote_dir(root.path(), id, true).unwrap();
        let frame = BuildOutputFrame {
            channel: BuildOutputChannel::Stdout,
            offset: 0,
            bytes: b"hello".to_vec(),
        };
        let (lengths, changed) = append_frames(&dir, id, &[frame.clone()]).unwrap();
        assert!(changed);
        assert_eq!(lengths, BuildOutputLengths { stdout: 5, stderr: 0 });
        let (lengths, changed) = append_frames(&dir, id, &[frame]).unwrap();
        assert!(!changed);
        assert_eq!(lengths.stdout, 5);
        let gap = BuildOutputFrame {
            channel: BuildOutputChannel::Stdout,
            offset: 6,
            bytes: b"x".to_vec(),
        };
        let (lengths, changed) = append_frames(&dir, id, &[gap]).unwrap();
        assert!(!changed);
        assert_eq!(lengths.stdout, 5);
        assert_eq!(
            std::fs::read(
                root.path()
                    .join("remote-build-output")
                    .join(id.to_string())
                    .join([id.to_string(), ".stdout".into()].concat())
            )
            .unwrap(),
            b"hello"
        );
    }

    #[tokio::test]
    async fn terminal_run_refuses_new_frames() {
        let root = tempfile::tempdir().unwrap();
        apply_all_migrations(root.path()).await.unwrap();
        let id = Uuid::new_v4();
        let dir = remote_dir(root.path(), id, true).unwrap();
        let destination = root.path().join("remote-build-output").join(id.to_string());
        let run = BuildRun {
            run_id: id,
            ticket_id: None,
            stage_number: None,
            machine_id: "target".into(),
            workspace_identity: "workspace".into(),
            build_work_item_id: Uuid::new_v4(),
            build_name: "build".into(),
            state: BuildRunState::Running,
            exit_code: None,
            failure_category: None,
            started_at: 0,
            finished_at: None,
            source_machine_id: Some("source".into()),
            dispatch_role: Some(super::BuildDispatchRole::Mirror),
            remote_phase: None,
            log_destination: Some(destination.to_string_lossy().into_owned()),
            output_complete: None,
            omissions: Vec::new(),
        };
        assert!(
            build_store::claim_remote(root.path(), &run, None, &Default::default())
                .await
                .unwrap()
        );
        let first = BuildOutputFrame {
            channel: BuildOutputChannel::Stdout,
            offset: 0,
            bytes: b"hello".to_vec(),
        };
        append_running_output(root.path(), id, &[first])
            .await
            .unwrap();
        build_store::finish_remote(
            root.path(),
            id,
            &RemoteBuildFinish {
                state: BuildRunState::Succeeded,
                failure: None,
                exit_code: Some(0),
                output_complete: true,
                log_destination: run.log_destination.clone(),
            },
        )
        .await
        .unwrap();
        let late = BuildOutputFrame {
            channel: BuildOutputChannel::Stdout,
            offset: 5,
            bytes: b"late".to_vec(),
        };
        let (_, lengths, changed) = append_running_output(root.path(), id, &[late])
            .await
            .unwrap();
        assert_eq!(lengths, BuildOutputLengths { stdout: 5, stderr: 0 });
        assert!(!changed);
        assert_eq!(
            std::fs::read(destination.join([id.to_string(), ".stdout".into()].concat())).unwrap(),
            b"hello"
        );
        drop(dir);
    }
}

async fn confirm_admission(
    config: &Path,
    context: &BusRpcContext,
    project: Option<&dyn ProjectSudoService>,
    record: &AdmissionRecord,
) -> Result<AdmissionVerdict, TicketError> {
    let Some(run) = build_store::get(config, record.run_id).await? else {
        return Ok(AdmissionVerdict::Refused);
    };
    if run.state != BuildRunState::Running
        || run.workspace_identity != record.workspace_identity
        || run.build_work_item_id != record.build_id
        || run.source_machine_id.as_deref() != Some(record.source_machine.as_str())
        || run.machine_id != record.target_machine
        || run.ticket_id != record.ticket_id
        || run.stage_number != record.stage_number
    {
        return Ok(AdmissionVerdict::Refused);
    }
    let (Some(ticket_id), Some(stage_number)) = (&record.ticket_id, record.stage_number) else {
        return Ok(AdmissionVerdict::Refused);
    };
    let ticket = shape::read_ticket(config, ticket_id, &HashSet::new()).await?;
    let Some(entry) = ticket
        .entries
        .iter()
        .find(|entry| entry.stage_number == stage_number)
    else {
        return Ok(AdmissionVerdict::Refused);
    };
    if ticket.state != TicketState::Active
        || ticket.current_stage != stage_number
        || entry.status != EntryStatus::Running
    {
        return Ok(AdmissionVerdict::Refused);
    }
    if let Some(delegated) = &record.delegation
        && entry.execution_id != Some(delegated.execution_id)
    {
        return Ok(AdmissionVerdict::Refused);
    }
    if matches!(record.requester, BuildRequester::Session { .. }) {
        let SequenceDefinition::Stage { stage } = &entry.definition else {
            return Ok(AdmissionVerdict::Refused);
        };
        match super::build_grants::grant_for(config, context, &ticket.project_id, &stage.child, record.build_id).await {
            Ok(()) => {}
            Err(TicketError::BuildGrant(_)) => return Ok(AdmissionVerdict::Refused),
            Err(error) => return Err(error),
        }
        let (_, _, allowed) = build_targeting::read_policy(config, &ticket.project_id.0, record.build_id).await?;
        if record.target_machine != record.source_machine && !allowed.contains(&record.target_machine) {
            return Ok(AdmissionVerdict::Refused);
        }
    }
    let local = dispatch_read_machine_status(context, ReadMachineStatusInput {})
        .await
        .map_err(|_| TicketError::PlacementMachineUnavailable)?
        .status;
    let local = MachineIssuerId::from(local.transport_identity.public_key()).to_string();
    let targets = dispatch_list_build_targets(context, ListBuildTargetsInput {})
        .await
        .map_err(|_| TicketError::PlacementMachineUnavailable)?
        .machines;
    if [&record.source_machine, &record.target_machine]
        .into_iter()
        .any(|id| *id != local && !targets.iter().any(|machine| machine.machine_id == *id))
    {
        return Ok(AdmissionVerdict::Refused);
    }
    if record.delegation.is_some() {
        return Ok(AdmissionVerdict::Holds);
    }
    if record.source_machine != local {
        return Err(TicketError::PlacementMachineUnavailable);
    }
    let path = if entry.definition.user_workspace() {
        let project = dispatch_get_project(
            context,
            GetProjectInput {
                project_id: ticket.project_id.0.clone(),
            },
        )
        .await
        .map_err(|_| TicketError::BuildWorkspaceUnreachable)?
        .project;
        project
            .local_root()
            .map_err(|_| TicketError::BuildWorkspaceUnreachable)?
            .to_path_buf()
    } else {
        let project = project.ok_or(TicketError::BuildWorkspaceUnreachable)?;
        let location = project
            .read_work_location(ReadWorkLocationInput {
                project_id: ticket.project_id.0.clone(),
                flow_id: entry
                    .child_flow_id
                    .ok_or(TicketError::BuildWorkspaceUnreachable)?,
                execution_id: entry
                    .execution_id
                    .ok_or(TicketError::BuildWorkspaceUnreachable)?,
            })
            .await
            .map_err(|_| TicketError::BuildWorkspaceUnreachable)?;
        PathBuf::from(
            location
                .workspace_path
                .ok_or(TicketError::BuildWorkspaceUnreachable)?,
        )
    };
    let path = tokio::fs::canonicalize(path)
        .await
        .map_err(|_| TicketError::BuildWorkspaceUnreachable)?;
    if path.to_str() != Some(record.workspace_identity.as_str()) {
        return Ok(AdmissionVerdict::Refused);
    }
    Ok(AdmissionVerdict::Holds)
}

impl Actor {
    pub(super) fn claim_remote_build_run(&self, request: TicketRequest, operations: &mut JoinSet<OperationCompletion>) {
        let config = self.config_dir.clone();
        let broadcasts = self.broadcasts.clone();
        operations.spawn(async move {
            let result = async {
                let TicketRequestPayload::ClaimRemoteBuildRun {
                    mut run,
                    answers,
                    session,
                } = request.payload
                else {
                    unreachable!()
                };
                let source = run
                    .source_machine_id
                    .clone()
                    .ok_or(TicketError::BuildClaimUnavailable)?;
                let directory =
                    remote_dir(&config, run.run_id, true).map_err(|_| TicketError::BuildWorkspaceUnreachable)?;
                drop(directory);
                run.log_destination = Some(
                    config
                        .join("remote-build-output")
                        .join(run.run_id.to_string())
                        .to_string_lossy()
                        .into_owned(),
                );
                for _ in 0..3 {
                    if build_store::claim_remote(&config, &run, session, &answers).await? {
                        let _ = broadcasts
                            .send(TicketBroadcast::BuildRunChanged {
                                ticket_id: run.ticket_id.clone(),
                                run_id: run.run_id,
                            })
                            .await;
                        return Ok(TicketResponse::RemoteBuildRunClaimed { run, existing: false });
                    }
                    if let Some(existing) =
                        build_store::active_by_source(&config, &source, &run.workspace_identity, run.build_work_item_id)
                            .await?
                    {
                        if existing.failure_category == Some(BuildFailure::OutcomeUnknown) {
                            return Err(TicketError::BuildRunUnresolved);
                        }
                        return Ok(TicketResponse::RemoteBuildRunClaimed {
                            run: existing,
                            existing: true,
                        });
                    }
                }
                Err(TicketError::BuildClaimUnavailable)
            }
            .await;
            let _ = request.reply_to.send(result);
            OperationCompletion::Complete
        });
    }

    pub(super) fn append_remote_build_output(
        &self,
        request: TicketRequest,
        operations: &mut JoinSet<OperationCompletion>,
    ) {
        let config = self.config_dir.clone();
        let broadcasts = self.broadcasts.clone();
        operations.spawn(async move {
            let result = async {
                let TicketRequestPayload::AppendRemoteBuildOutput { run_id, frames } = request.payload else {
                    unreachable!()
                };
                let _guard = OUTPUT_LOCK.lock().await;
                let (run, lengths, changed) = append_running_output(&config, run_id, &frames).await?;
                if changed {
                    let _ = broadcasts
                        .send(TicketBroadcast::BuildRunChanged {
                            ticket_id: run.ticket_id,
                            run_id,
                        })
                        .await;
                }
                Ok(TicketResponse::RemoteBuildOutputAppended { lengths })
            }
            .await;
            let _ = request.reply_to.send(result);
            OperationCompletion::Complete
        });
    }

    pub(super) fn prepare_remote_execution(
        &self,
        request: TicketRequest,
        operations: &mut JoinSet<OperationCompletion>,
    ) {
        let config = self.config_dir.clone();
        let context = self.bus_context.clone();
        let broadcasts = self.broadcasts.clone();
        operations.spawn(async move {
            let result = async {
                let TicketRequestPayload::PrepareRemoteExecution {
                    run_id,
                    build_id,
                    build_name,
                    steps,
                    workspace,
                    log_dir,
                } = request.payload
                else {
                    unreachable!()
                };
                let workspace = tokio::fs::canonicalize(workspace)
                    .await
                    .map_err(|_| TicketError::BuildWorkspaceUnreachable)?;
                let identity = workspace
                    .to_str()
                    .ok_or(TicketError::BuildWorkspaceUnreachable)?
                    .to_owned();
                let status = dispatch_read_machine_status(&context, ReadMachineStatusInput {})
                    .await
                    .map_err(|_| TicketError::PlacementMachineUnavailable)?
                    .status;
                let run = BuildRun {
                    run_id,
                    ticket_id: None,
                    stage_number: None,
                    machine_id: MachineIssuerId::from(status.transport_identity.public_key()).to_string(),
                    workspace_identity: identity,
                    build_work_item_id: build_id,
                    build_name,
                    state: BuildRunState::Running,
                    exit_code: None,
                    failure_category: None,
                    started_at: chrono::Utc::now().timestamp(),
                    finished_at: None,
                    source_machine_id: None,
                    dispatch_role: None,
                    remote_phase: None,
                    log_destination: None,
                    output_complete: None,
                    omissions: Vec::new(),
                };
                if let Some(existing) = build_store::get(&config, run_id).await? {
                    if existing.machine_id != run.machine_id
                        || existing.workspace_identity != run.workspace_identity
                        || existing.build_work_item_id != build_id
                        || existing.dispatch_role.is_some()
                    {
                        return Err(TicketError::BuildClaimUnavailable);
                    }
                    return Ok(PreparedBuild {
                        run: existing,
                        execution: None,
                    });
                }
                if !build_store::claim(&config, &run, None).await? {
                    return Err(TicketError::BuildClaimUnavailable);
                }
                let execution =
                    BuildExecution::for_executor(config, run_id, workspace, steps, log_dir.as_deref(), broadcasts);
                execution.announce().await;
                Ok(PreparedBuild {
                    run,
                    execution: Some(execution),
                })
            }
            .await;
            OperationCompletion::Build(request.reply_to, Box::new(result))
        });
    }

    pub(super) fn cancel_remote_build_run(
        &self,
        request: TicketRequest,
        operations: &mut JoinSet<OperationCompletion>,
    ) {
        let config = self.config_dir.clone();
        let project = self.project.get();
        let broadcasts = self.broadcasts.clone();
        operations.spawn(async move {
            let result = async {
                let TicketRequestPayload::CancelBuildRun { run_id } = request.payload else {
                    unreachable!()
                };
                let run = build_store::get(&config, run_id)
                    .await?
                    .filter(|run| run.dispatch_role.is_some())
                    .ok_or(TicketError::NotFound)?;
                let project = project.ok_or(TicketError::BuildCancelUnconfirmed)?;
                let answer = tokio::time::timeout(
                    Duration::from_secs(15),
                    project.request_remote_build_cancel(RequestRemoteBuildCancelInput { run_id }),
                )
                .await
                .map_err(|_| TicketError::BuildCancelUnconfirmed)?
                .map_err(|_| TicketError::BuildCancelUnconfirmed)?
                .answer;
                let _guard = OUTPUT_LOCK.lock().await;
                let finish = match answer {
                    CancelAnswer::CancellationRequested => None,
                    CancelAnswer::AbandonedBeforeStart => Some(RemoteBuildFinish {
                        state: BuildRunState::Failed,
                        failure: Some(BuildFailure::Cancelled),
                        exit_code: None,
                        output_complete: false,
                        log_destination: run.log_destination.clone(),
                    }),
                    CancelAnswer::AlreadyFinished { outcome } => {
                        // Project reconciles a mirror against its source before answering.
                        if run.dispatch_role == Some(BuildDispatchRole::Mirror) {
                            return Ok(TicketResponse::BuildCancellationRequested { run_id });
                        }
                        let complete = remote_dir(&config, run_id, false)
                            .and_then(|dir| append_frames(&dir, run_id, &[]))
                            .is_ok_and(|(lengths, _)| lengths == outcome.lengths);
                        Some(RemoteBuildFinish {
                            state: outcome.state,
                            failure: outcome.failure,
                            exit_code: outcome.exit_code,
                            output_complete: complete,
                            log_destination: run.log_destination.clone(),
                        })
                    }
                };
                if let Some(finish) = finish
                    && let Some(updated) = build_store::finish_remote(&config, run_id, &finish).await?
                {
                    let _ = broadcasts
                        .send(TicketBroadcast::BuildRunChanged {
                            ticket_id: updated.ticket_id,
                            run_id,
                        })
                        .await;
                }
                Ok(TicketResponse::BuildCancellationRequested { run_id })
            }
            .await;
            let _ = request.reply_to.send(result);
            OperationCompletion::Complete
        });
    }

    pub(super) fn confirm_build_admission(
        &self,
        request: TicketRequest,
        operations: &mut JoinSet<OperationCompletion>,
    ) {
        let config = self.config_dir.clone();
        let context = self.bus_context.clone();
        let project = self.project.get();
        operations.spawn(async move {
            let TicketRequestPayload::ConfirmBuildAdmission { record } = request.payload else {
                unreachable!()
            };
            let verdict = confirm_admission(&config, &context, project.as_deref(), &record)
                .await
                .unwrap_or(AdmissionVerdict::Unavailable);
            let _ = request
                .reply_to
                .send(Ok(TicketResponse::BuildAdmissionConfirmed { verdict }));
            OperationCompletion::Complete
        });
    }
    pub(super) fn update_remote_build_facts(
        &self,
        request: TicketRequest,
        operations: &mut JoinSet<OperationCompletion>,
    ) {
        let config = self.config_dir.clone();
        let broadcasts = self.broadcasts.clone();
        operations.spawn(async move {
            let result = async {
                let TicketRequestPayload::UpdateRemoteBuildFacts {
                    run_id,
                    phase,
                    executor_machine_id,
                    omissions,
                } = request.payload
                else {
                    unreachable!()
                };
                let before = build_store::get(&config, run_id)
                    .await?
                    .ok_or(TicketError::NotFound)?;
                build_store::update_remote_facts(
                    &config,
                    run_id,
                    phase,
                    executor_machine_id.as_deref(),
                    omissions.as_deref(),
                )
                .await?;
                let after = build_store::get(&config, run_id)
                    .await?
                    .ok_or(TicketError::NotFound)?;
                if before.remote_phase != after.remote_phase
                    || before.machine_id != after.machine_id
                    || before.omissions != after.omissions
                {
                    let _ = broadcasts
                        .send(TicketBroadcast::BuildRunChanged {
                            ticket_id: after.ticket_id,
                            run_id,
                        })
                        .await;
                }
                Ok(TicketResponse::RemoteBuildFactsUpdated)
            }
            .await;
            let _ = request.reply_to.send(result);
            OperationCompletion::Complete
        });
    }

    pub(super) fn finish_remote_build(&self, request: TicketRequest, operations: &mut JoinSet<OperationCompletion>) {
        let config = self.config_dir.clone();
        let broadcasts = self.broadcasts.clone();
        operations.spawn(async move {
            let result = async {
                let TicketRequestPayload::FinishRemoteBuild { run_id, finish } = request.payload else {
                    unreachable!()
                };
                let _guard = OUTPUT_LOCK.lock().await;
                if let Some(run) = build_store::finish_remote(&config, run_id, &finish).await? {
                    let _ = broadcasts
                        .send(TicketBroadcast::BuildRunChanged {
                            ticket_id: run.ticket_id,
                            run_id,
                        })
                        .await;
                }
                Ok(TicketResponse::RemoteBuildFinished)
            }
            .await;
            let _ = request.reply_to.send(result);
            OperationCompletion::Complete
        });
    }

    pub(super) fn mark_remote_build_unknown(
        &self,
        request: TicketRequest,
        operations: &mut JoinSet<OperationCompletion>,
    ) {
        let config = self.config_dir.clone();
        let broadcasts = self.broadcasts.clone();
        operations.spawn(async move {
            let result = async {
                let TicketRequestPayload::MarkRemoteBuildUnknown { run_id } = request.payload else {
                    unreachable!()
                };
                let _guard = OUTPUT_LOCK.lock().await;
                if let Some(run) = build_store::mark_unknown(&config, run_id).await? {
                    let _ = broadcasts
                        .send(TicketBroadcast::BuildRunChanged {
                            ticket_id: run.ticket_id,
                            run_id,
                        })
                        .await;
                }
                Ok(TicketResponse::RemoteBuildUnknownMarked)
            }
            .await;
            let _ = request.reply_to.send(result);
            OperationCompletion::Complete
        });
    }

    pub(super) fn authorize_remote_build(&self, request: TicketRequest, operations: &mut JoinSet<OperationCompletion>) {
        let TicketRequestPayload::AuthorizeRemoteBuild {
            delegation_id,
            execution_id,
            build_id,
            build_name,
            session_id,
            answers,
            target,
        } = request.payload
        else {
            unreachable!()
        };
        let config = self.config_dir.clone();
        let context = self.bus_context.clone();
        let project = self.project.get();
        let service = self.service.clone();
        operations.spawn(async move {
            let result = Self::authorize_executor_build(
                &config,
                &context,
                project.as_deref(),
                service,
                ExecutorBuildRequest {
                    delegation_id,
                    execution_id,
                    build_id,
                    build_name,
                    session_id,
                    answers,
                    target,
                },
            )
            .await;
            let _ = request.reply_to.send(result);
            OperationCompletion::Complete
        });
    }

    pub(super) fn start_executor_build_run(
        &self,
        request: TicketRequest,
        operations: &mut JoinSet<OperationCompletion>,
    ) {
        let config = self.config_dir.clone();
        let context = self.bus_context.clone();
        let broadcasts = self.broadcasts.clone();
        operations.spawn(async move {
            let result = Self::prepare_executor(config, context, request.payload, broadcasts).await;
            OperationCompletion::Build(request.reply_to, Box::new(result))
        });
    }
}

async fn current_ticket(
    config: &Path,
    delegation_id: Uuid,
    execution_id: FlowExecutionId,
) -> Result<TicketId, TicketError> {
    let database = open_local_db(config).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(DELEGATED_STAGE, (delegation_id.to_string(), execution_id.to_string()))
        .await?;
    let row = rows
        .next()
        .await?
        .ok_or(TicketError::BuildAttributionDenied)?;
    let id = TicketId(row.get(0)?);
    if rows.next().await?.is_some() {
        return Err(TicketError::BuildAttributionDenied);
    }
    Ok(id)
}

/// Read the delegation binding of the current stage without resolving its remote path.
pub(super) async fn stage_delegation(config: &Path, ticket: &TicketId, stage: u32) -> Result<Uuid, TicketError> {
    let database = open_local_db(config).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(STAGE_DELEGATION, (ticket.0.as_str(), i64::from(stage)))
        .await?;
    let row = rows.next().await?.ok_or(TicketError::BuildPhaseChanged)?;
    let id: Option<String> = row.get(0)?;
    Uuid::parse_str(id.as_deref().ok_or(TicketError::BuildPhaseChanged)?).map_err(|_| TicketError::BuildPhaseChanged)
}

pub(super) enum MirrorClaim {
    Existing(BuildRun),
    Admitted(AdmissionRecord),
}

/// Claim the authority mirror before recording an admission or contacting its target.
pub(super) async fn claim_delegated_mirror(
    project: &dyn ProjectSudoService,
    service: &dyn TicketSudoService,
    record: AdmissionRecord,
) -> Result<MirrorClaim, TicketError> {
    let session = match &record.requester {
        BuildRequester::Session { session_id } => Some(*session_id),
        BuildRequester::User => None,
    };
    let run = BuildRun {
        run_id: record.run_id,
        ticket_id: record.ticket_id.clone(),
        stage_number: record.stage_number,
        machine_id: record.target_machine.clone(),
        workspace_identity: record.workspace_identity.clone(),
        build_work_item_id: record.build_id,
        build_name: record.build_name.clone(),
        state: BuildRunState::Running,
        exit_code: None,
        failure_category: None,
        started_at: chrono::Utc::now().timestamp(),
        finished_at: None,
        source_machine_id: Some(record.source_machine.clone()),
        dispatch_role: Some(BuildDispatchRole::Mirror),
        remote_phase: Some(RemoteBuildPhase::Staging),
        log_destination: None,
        output_complete: None,
        omissions: Vec::new(),
    };
    let claim = service
        .claim_remote_build_run(ClaimRemoteBuildRunInput {
            run,
            answers: record.answers.clone(),
            session,
        })
        .await?;
    if claim.existing {
        return Ok(MirrorClaim::Existing(claim.run));
    }
    let handoff = project
        .record_build_admission(RecordBuildAdmissionInput { record: record.clone() })
        .await
        .map(|result| result.handoff)
        .unwrap_or(AdmissionHandoff::Pending);
    if handoff == AdmissionHandoff::NotWritten {
        service
            .finish_remote_build(FinishRemoteBuildInput {
                run_id: record.run_id,
                finish: RemoteBuildFinish {
                    state: BuildRunState::Failed,
                    failure: Some(BuildFailure::TargetUnavailable),
                    exit_code: None,
                    output_complete: false,
                    log_destination: claim.run.log_destination,
                },
            })
            .await?;
        return Err(TicketError::PlacementMachineUnavailable);
    }
    Ok(MirrorClaim::Admitted(record))
}

struct ExecutorBuildRequest {
    delegation_id: Uuid,
    execution_id: FlowExecutionId,
    build_id: Option<Uuid>,
    build_name: Option<String>,
    session_id: DiscussSessionId,
    answers: BTreeMap<String, String>,
    target: Option<BuildTarget>,
}

impl Actor {
    /// Authorize an executor's build outside the Ticket mailbox.
    async fn authorize_executor_build(
        config: &Path,
        context: &BusRpcContext,
        project: Option<&dyn ProjectSudoService>,
        service: Arc<dyn TicketSudoService>,
        request: ExecutorBuildRequest,
    ) -> Result<TicketResponse, TicketError> {
        let ExecutorBuildRequest {
            delegation_id,
            execution_id,
            build_id,
            build_name,
            session_id,
            answers,
            target,
        } = request;
        let ticket_id = current_ticket(config, delegation_id, execution_id).await?;
        let ticket = shape::read_ticket(config, &ticket_id, &HashSet::new()).await?;
        let entry = ticket
            .entries
            .iter()
            .find(|entry| entry.stage_number == ticket.current_stage)
            .ok_or(TicketError::BuildAttributionDenied)?;
        let SequenceDefinition::Stage { stage } = &entry.definition else {
            return Err(TicketError::BuildAttributionDenied);
        };
        let build_id = resolve_build(
            config,
            context,
            &ticket.project_id,
            &stage.child,
            build_id,
            build_name.as_deref(),
        )
        .await?;
        let build = available(context, &ticket, build_id).await?;
        let source = super::placement::read_placement(config, &ticket_id, entry.stage_number)
            .await?
            .0
            .ok_or(TicketError::BuildAttributionDenied)?
            .to_string();
        let choice = match target {
            None => BuildChoice::Default,
            Some(BuildTarget::Local) => BuildChoice::Local,
            Some(BuildTarget::Machine { machine_id }) => BuildChoice::Machine { machine_id },
        };
        let choice = build_targeting::gate_workspace(entry.definition.user_workspace(), &choice)?;
        let (project_default, build_default, allowed) =
            build_targeting::read_policy(config, &ticket.project_id.0, build_id).await?;
        let target = build_targeting::resolve_build_target(choice, project_default, build_default, &source)?;
        let mut machines: Vec<String> = if matches!(target, BuildTarget::Machine { .. }) {
            dispatch_list_build_targets(context, ListBuildTargetsInput {})
                .await
                .map_err(|_| TicketError::PlacementMachineUnavailable)?
                .machines
                .into_iter()
                .map(|m| m.machine_id)
                .collect()
        } else {
            Vec::new()
        };
        let authority = dispatch_read_machine_status(context, ReadMachineStatusInput {})
            .await
            .map_err(|_| TicketError::PlacementMachineUnavailable)?
            .status
            .transport_identity
            .to_string();
        machines.push(authority.clone());
        build_targeting::authorize_build_target(&target, true, &machines, &allowed)?;
        let steps = resolve_build_steps(build.steps.clone(), &answers)?;
        let (admission, existing_run_id) = if let BuildTarget::Machine { machine_id } = target {
            let project = project.ok_or(TicketError::BuildWorkspaceUnreachable)?;
            let record = AdmissionRecord {
                run_id: Uuid::new_v4(),
                ticket_id: Some(ticket_id),
                stage_number: Some(entry.stage_number),
                build_id,
                build_name: build.name.clone(),
                steps,
                answers,
                requester: BuildRequester::Session { session_id },
                authority,
                source_machine: source,
                workspace_identity: ["delegated:", &execution_id.to_string()].concat(),
                target_machine: machine_id,
                delegation: Some(RemoteDelegation {
                    delegation_id,
                    execution_id,
                }),
            };
            match claim_delegated_mirror(project, service.as_ref(), record).await? {
                MirrorClaim::Admitted(record) => (Some(record), None),
                MirrorClaim::Existing(run) => (None, Some(run.run_id)),
            }
        } else {
            (None, None)
        };
        Ok(TicketResponse::RemoteBuildAuthorized {
            build_id,
            build_name: build.name,
            steps: build.steps,
            admission,
            existing_run_id,
        })
    }

    /// Prepare an executor run outside the Ticket mailbox.
    async fn prepare_executor(
        config: PathBuf,
        context: BusRpcContext,
        payload: TicketRequestPayload,
        broadcasts: mpsc::Sender<TicketBroadcast>,
    ) -> Result<PreparedBuild, TicketError> {
        let TicketRequestPayload::ExecutorRunBuild {
            session_id,
            build_id,
            build_name,
            steps,
            answers,
            workspace,
            log_dir,
        } = payload
        else {
            unreachable!()
        };
        let steps = resolve_build_steps(steps, &answers)?;
        let workspace = tokio::fs::canonicalize(workspace)
            .await
            .map_err(|_| TicketError::BuildWorkspaceUnreachable)?;
        let identity = workspace
            .to_str()
            .ok_or(TicketError::BuildWorkspaceUnreachable)?
            .to_owned();
        let status = dispatch_read_machine_status(&context, ReadMachineStatusInput {})
            .await
            .map_err(|_| TicketError::PlacementMachineUnavailable)?
            .status;
        let run = BuildRun {
            run_id: Uuid::new_v4(),
            ticket_id: None,
            stage_number: None,
            machine_id: MachineIssuerId::from(status.transport_identity.public_key()).to_string(),
            workspace_identity: identity,
            build_work_item_id: build_id,
            build_name,
            state: BuildRunState::Running,
            exit_code: None,
            failure_category: None,
            started_at: chrono::Utc::now().timestamp(),
            finished_at: None,
            source_machine_id: None,
            dispatch_role: None,
            remote_phase: None,
            log_destination: None,
            output_complete: None,
            omissions: Vec::new(),
        };
        for _ in 0..3 {
            if build_store::claim(&config, &run, Some(session_id)).await? {
                let execution =
                    BuildExecution::for_executor(config, run.run_id, workspace, steps, log_dir.as_deref(), broadcasts);
                execution.announce().await;
                return Ok(PreparedBuild {
                    run,
                    execution: Some(execution),
                });
            }
            if let Some(existing) =
                build_store::active(&config, &run.machine_id, &run.workspace_identity, build_id).await?
            {
                return Ok(PreparedBuild {
                    run: existing,
                    execution: None,
                });
            }
        }
        Err(TicketError::BuildClaimUnavailable)
    }
}
