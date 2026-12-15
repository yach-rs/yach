use std::collections::{BTreeMap, HashSet};
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use aves::auth::MachineIssuerId;
use aves::bus::BusRpcContext;
use aves::flow::{FlowExecutionId, FlowId};
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use aves::tasks::{ShellOutputFiles, ShellRunSpec, ShellTerminalCause, run_shell};
use cap_fs_ext::DirExt;
use cap_std::{ambient_authority, fs::Dir};
use chrono::Utc;
use corv::DiscussSessionId;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinSet;
use uuid::Uuid;

use crate::project::{GetProjectInput, ProjectSudoService, ReadWorkLocationInput, dispatch_get_project};
use crate::workshop::{
    BuildStep, ListProjectBuildsInput, ProjectBuild, build_placeholders, build_questions, dispatch_list_project_builds,
};

use super::actor::{Actor, OperationCompletion};
use super::build_grants::{BuildGrantDeny, grant_for};
use super::build_store;
use super::messages::{TicketBroadcast, TicketRequest, TicketRequestPayload, TicketResponse};
use super::placement;
use super::shape;
use super::types::{
    BuildFailure, BuildResult, BuildRun, BuildRunState, ChildSource, EntryStatus, ProjectId, SequenceDefinition,
    Ticket, TicketError, TicketId, TicketState, build_log_paths,
};

/// How long `awaitBuildResult` waits before answering that a run is still going; under the shortest provider
/// tool-call limit (Antigravity, 180 s) so the agent never sees a timeout while the build continues.
const BUILD_RESULT_WAIT: Duration = Duration::from_secs(150);

/// Admission policy for a direct build.
pub(super) enum BuildAdmission {
    User,
    Agent {
        session_id: DiscussSessionId,
        stage_number: u32,
        project_id: ProjectId,
        child: Box<ChildSource>,
        flow_id: Option<FlowId>,
        execution_id: Option<FlowExecutionId>,
    },
}

/// The requested ticket and named build, independently of the admission policy.
pub(super) struct BuildRunRequest {
    pub(super) ticket_id: TicketId,
    pub(super) build_id: Uuid,
    pub(super) run_id: Uuid,
    pub(super) answers: BTreeMap<String, String>,
    pub(super) admission: BuildAdmission,
}

pub(super) struct BuildExecution {
    config_dir: PathBuf,
    run_id: Uuid,
    ticket_id: Option<TicketId>,
    broadcasts: mpsc::Sender<TicketBroadcast>,
    workspace: PathBuf,
    output: ShellOutputFiles,
    steps: Vec<BuildStep>,
}

pub(super) struct PreparedBuild {
    pub(super) run: BuildRun,
    pub(super) execution: Option<BuildExecution>,
}

impl Actor {
    pub(super) fn start_build_run(&self, request: TicketRequest, operations: &mut JoinSet<OperationCompletion>) {
        let TicketRequestPayload::RunBuildAsUser {
            ticket_id,
            build_id,
            answers,
        } = request.payload
        else {
            unreachable!()
        };
        let Some(project) = self.project.get() else {
            let _ = request
                .reply_to
                .send(Err(TicketError::BuildWorkspaceUnreachable));
            return;
        };
        let input = BuildRunRequest {
            ticket_id,
            build_id,
            run_id: Uuid::new_v4(),
            answers,
            admission: BuildAdmission::User,
        };
        let config = self.config_dir.clone();
        let context = self.bus_context.clone();
        let broadcasts = self.broadcasts.clone();
        operations.spawn(async move {
            let result = Actor::prepare_build_run(config, context, project, input, broadcasts).await;
            OperationCompletion::Build(request.reply_to, Box::new(result))
        });
    }

    /// Wait off the mailbox for a run in the caller's own phase to finish, bounded by `BUILD_RESULT_WAIT`.
    pub(super) fn await_build_result(&self, request: TicketRequest, operations: &mut JoinSet<OperationCompletion>) {
        let TicketRequestPayload::AttributedAwaitBuildResult {
            run_id,
            ticket_id,
            stage_number,
        } = request.payload
        else {
            unreachable!()
        };
        let config = self.config_dir.clone();
        let context = self.bus_context.clone();
        operations.spawn(async move {
            let result = async {
                let deadline = tokio::time::Instant::now() + BUILD_RESULT_WAIT;
                let run = loop {
                    let finished = build_store::RUN_FINISHED.notified();
                    tokio::pin!(finished);
                    finished.as_mut().enable();
                    let run = build_store::get(&config, run_id)
                        .await?
                        .filter(|run| {
                            run.ticket_id.as_ref() == Some(&ticket_id) && run.stage_number == Some(stage_number)
                        })
                        .ok_or(TicketError::NotFound)?;
                    if run.state != BuildRunState::Running || tokio::time::timeout_at(deadline, finished).await.is_err()
                    {
                        break run;
                    }
                };
                let ticket = shape::read_ticket(&config, &ticket_id, &HashSet::new()).await?;
                let log_dir = dispatch_get_project(
                    &context,
                    GetProjectInput {
                        project_id: ticket.project_id.0,
                    },
                )
                .await
                .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?
                .project
                .build_log_dir;
                let (stdout_path, stderr_path) =
                    build_log_paths(Path::new(&run.workspace_identity), log_dir.as_deref(), run.run_id);
                Ok(TicketResponse::BuildResultAwaited {
                    result: BuildResult {
                        state: run.state,
                        exit_code: run.exit_code,
                        failure_category: run.failure_category,
                        stdout_path,
                        stderr_path,
                    },
                })
            }
            .await;
            let _ = request.reply_to.send(result);
            OperationCompletion::Complete
        });
    }

    pub(super) fn read_build_runs(&self, request: TicketRequest, operations: &mut JoinSet<OperationCompletion>) {
        let config = self.config_dir.clone();
        operations.spawn(async move {
            let result = Actor::read_runs(&config, request.payload).await;
            let _ = request.reply_to.send(result);
            OperationCompletion::Complete
        });
    }
}

pub(super) async fn available(context: &BusRpcContext, ticket: &Ticket, id: Uuid) -> Result<ProjectBuild, TicketError> {
    let builds = dispatch_list_project_builds(
        context,
        ListProjectBuildsInput {
            project_id: ticket.project_id.0.clone(),
        },
    )
    .await
    .map_err(|error| TicketError::BuildGrantLookup(Box::new(error)))?
    .builds;
    builds
        .into_iter()
        .find(|build| build.work_item_id == id.to_string())
        .ok_or_else(|| BuildGrantDeny::BuildUnavailable.into())
}

/// Resolve input before claiming a run; pass answers as shell data, not command source.
pub(super) fn resolve_build_steps(
    mut steps: Vec<BuildStep>,
    answers: &BTreeMap<String, String>,
) -> Result<Vec<BuildStep>, TicketError> {
    let questions = build_questions(&steps);
    let missing = questions
        .iter()
        .filter(|question| !answers.contains_key(*question))
        .cloned()
        .collect::<Vec<_>>();
    if !missing.is_empty() {
        return Err(TicketError::BuildAnswersMissing(missing));
    }
    if answers.len() != questions.len()
        || answers
            .values()
            .any(|value| value.len() > 4096 || value.contains('\0'))
    {
        return Err(TicketError::BuildAnswersInvalid);
    }
    for step in &mut steps {
        let mut placeholders = build_placeholders(&step.command).peekable();
        if placeholders.peek().is_none() {
            continue;
        }
        if !matches!(step.interpreter.as_str(), "sh" | "bash" | "dash" | "zsh" | "ksh") {
            return Err(TicketError::BuildParametersUnsupported);
        }
        let mut prelude = String::new();
        let mut script = String::new();
        let mut offset = 0;
        for (index, (start, end, question)) in placeholders.enumerate() {
            let variable = ["__yach_build_input_", &index.to_string()].concat();
            prelude.push_str(&variable);
            prelude.push_str("='");
            prelude.push_str(&answers[question].replace('\'', "'\\''"));
            prelude.push_str("'\n");
            script.push_str(&step.command[offset..start]);
            script.push_str("\"${");
            script.push_str(&variable);
            script.push_str("}\"");
            offset = end;
        }
        script.push_str(&step.command[offset..]);
        prelude.push_str(&script);
        step.command = prelude;
    }
    Ok(steps)
}

impl Actor {
    async fn ticket(config: &Path, id: &TicketId) -> Result<Ticket, TicketError> {
        shape::read_ticket(config, id, &HashSet::new()).await
    }

    async fn authorize(
        config: &Path,
        context: &BusRpcContext,
        ticket: &Ticket,
        id: Uuid,
        admission: &BuildAdmission,
    ) -> Result<(), TicketError> {
        let BuildAdmission::Agent {
            stage_number,
            project_id,
            child,
            flow_id,
            execution_id,
            ..
        } = admission
        else {
            return Ok(());
        };
        let entry = ticket
            .entries
            .iter()
            .find(|entry| entry.stage_number == *stage_number)
            .filter(|entry| {
                ticket.state == TicketState::Active
                    && ticket.current_stage == *stage_number
                    && ticket.project_id == *project_id
                    && entry.status == EntryStatus::Running
                    && entry.child_flow_id == *flow_id
                    && entry.execution_id == *execution_id
            })
            .ok_or(TicketError::BuildPhaseChanged)?;
        let SequenceDefinition::Stage { stage } = &entry.definition else {
            return Err(TicketError::BuildPhaseChanged);
        };
        if serde_json::to_value(&stage.child)? != serde_json::to_value(child)? {
            return Err(TicketError::BuildPhaseChanged);
        }
        grant_for(config, context, project_id, &stage.child, id).await
    }

    async fn resolve(
        context: &BusRpcContext,
        project: &dyn ProjectSudoService,
        ticket: &Ticket,
    ) -> Result<PathBuf, TicketError> {
        let entry = ticket
            .entries
            .iter()
            .find(|entry| entry.stage_number == ticket.current_stage)
            .filter(|entry| {
                ticket.state == TicketState::Active
                    && entry.status == EntryStatus::Running
                    && matches!(&entry.definition, SequenceDefinition::Stage { .. })
            })
            .ok_or(TicketError::BuildNoRunContext)?;
        let path = if entry.definition.user_workspace() {
            let project = dispatch_get_project(
                context,
                GetProjectInput {
                    project_id: ticket.project_id.0.clone(),
                },
            )
            .await
            .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?
            .project;
            project
                .local_root()
                .map_err(|_| TicketError::BuildWorkspaceUnreachable)?
                .to_path_buf()
        } else {
            let flow_id = entry
                .child_flow_id
                .ok_or(TicketError::BuildWorkspaceUnreachable)?;
            let execution_id = entry
                .execution_id
                .ok_or(TicketError::BuildWorkspaceUnreachable)?;
            let location = project
                .read_work_location(ReadWorkLocationInput {
                    project_id: ticket.project_id.0.clone(),
                    flow_id,
                    execution_id,
                })
                .await
                .map_err(|_| TicketError::BuildWorkspaceUnreachable)?;
            PathBuf::from(
                location
                    .workspace_path
                    .ok_or(TicketError::BuildWorkspaceUnreachable)?,
            )
        };
        tokio::fs::canonicalize(path)
            .await
            .map_err(|_| TicketError::BuildWorkspaceUnreachable)
    }

    fn same_phase(before: &Ticket, after: &Ticket) -> Result<bool, TicketError> {
        let Some(a) = before
            .entries
            .iter()
            .find(|entry| entry.stage_number == before.current_stage)
        else {
            return Ok(false);
        };
        let Some(b) = after
            .entries
            .iter()
            .find(|entry| entry.stage_number == after.current_stage)
        else {
            return Ok(false);
        };
        Ok(before.project_id == after.project_id
            && before.current_stage == after.current_stage
            && after.state == TicketState::Active
            && b.status == EntryStatus::Running
            && a.child_flow_id == b.child_flow_id
            && a.execution_id == b.execution_id
            && serde_json::to_value(&a.definition)? == serde_json::to_value(&b.definition)?)
    }

    /// Resolve, claim and recheck a direct run without entering the Ticket mailbox.
    pub(super) async fn prepare_build_run(
        config: PathBuf,
        context: BusRpcContext,
        project: Arc<dyn ProjectSudoService>,
        request: BuildRunRequest,
        broadcasts: mpsc::Sender<TicketBroadcast>,
    ) -> Result<PreparedBuild, TicketError> {
        let before = Self::ticket(&config, &request.ticket_id).await?;
        let entry = before
            .entries
            .iter()
            .find(|entry| entry.stage_number == before.current_stage)
            .filter(|entry| {
                before.state == TicketState::Active
                    && entry.status == EntryStatus::Running
                    && matches!(&entry.definition, SequenceDefinition::Stage { .. })
            })
            .ok_or(TicketError::BuildNoRunContext)?;
        if placement::read_placement(&config, &before.id, entry.stage_number)
            .await?
            .0
            .is_some()
        {
            return Err(TicketError::BuildPhaseRemote);
        }
        Self::authorize(&config, &context, &before, request.build_id, &request.admission).await?;
        let workspace = Self::resolve(&context, project.as_ref(), &before).await?;
        let project_record = dispatch_get_project(
            &context,
            GetProjectInput {
                project_id: before.project_id.0.clone(),
            },
        )
        .await
        .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?
        .project;
        let build = available(&context, &before, request.build_id).await?;
        let steps = resolve_build_steps(build.steps.clone(), &request.answers)?;
        let status = dispatch_read_machine_status(&context, ReadMachineStatusInput {})
            .await
            .map_err(|_| TicketError::PlacementMachineUnavailable)?
            .status;
        let machine = MachineIssuerId::from(status.transport_identity.public_key()).to_string();
        let identity = workspace
            .to_str()
            .ok_or(TicketError::BuildWorkspaceUnreachable)?
            .to_owned();
        let run = BuildRun {
            run_id: request.run_id,
            ticket_id: Some(before.id.clone()),
            stage_number: Some(before.current_stage),
            machine_id: machine,
            workspace_identity: identity,
            build_work_item_id: request.build_id,
            build_name: build.name,
            state: BuildRunState::Running,
            exit_code: None,
            failure_category: None,
            started_at: Utc::now().timestamp(),
            finished_at: None,
        };
        if let Some(existing) = build_store::get(&config, request.run_id).await? {
            if existing.ticket_id == run.ticket_id
                && existing.stage_number == run.stage_number
                && existing.machine_id == run.machine_id
                && existing.workspace_identity == run.workspace_identity
                && existing.build_work_item_id == run.build_work_item_id
            {
                return Ok(PreparedBuild {
                    run: existing,
                    execution: None,
                });
            }
            return Err(TicketError::BuildClaimUnavailable);
        }
        let session = match &request.admission {
            BuildAdmission::User => None,
            BuildAdmission::Agent { session_id, .. } => Some(*session_id),
        };
        let mut claimed = false;
        for _ in 0..3 {
            if build_store::claim(&config, &run, session).await? {
                claimed = true;
                break;
            }
            if let Some(existing) =
                build_store::active(&config, &run.machine_id, &run.workspace_identity, request.build_id).await?
            {
                return Ok(PreparedBuild {
                    run: existing,
                    execution: None,
                });
            }
        }
        if !claimed {
            return Err(TicketError::BuildClaimUnavailable);
        }
        let _ = broadcasts
            .send(TicketBroadcast::BuildRunChanged {
                ticket_id: Some(before.id.clone()),
                run_id: run.run_id,
            })
            .await;
        let checked = async {
            let after = Self::ticket(&config, &request.ticket_id).await?;
            if !Self::same_phase(&before, &after)?
                || Self::resolve(&context, project.as_ref(), &after).await? != workspace
            {
                return Err(TicketError::BuildPhaseChanged);
            }
            Self::authorize(&config, &context, &after, request.build_id, &request.admission).await?;
            if available(&context, &after, request.build_id).await?.steps != build.steps {
                return Err(TicketError::BuildPhaseChanged);
            }
            Ok(())
        }
        .await;
        match checked {
            Ok(()) => Ok(PreparedBuild {
                run: run.clone(),
                execution: Some(BuildExecution {
                    config_dir: config,
                    run_id: run.run_id,
                    ticket_id: run.ticket_id.clone(),
                    broadcasts,
                    output: {
                        let (stdout, stderr) =
                            build_log_paths(&workspace, project_record.build_log_dir.as_deref(), run.run_id);
                        ShellOutputFiles { stdout, stderr }
                    },
                    workspace,
                    steps,
                }),
            }),
            Err(error) => {
                let category = if matches!(error, TicketError::BuildWorkspaceUnreachable) {
                    BuildFailure::UnreachableWorkspace
                } else {
                    BuildFailure::PhaseChanged
                };
                let (stdout, stderr) = build_log_paths(&workspace, project_record.build_log_dir.as_deref(), run.run_id);
                build_store::finish_with_logs(
                    &config,
                    run.run_id,
                    BuildRunState::Failed,
                    Some(category),
                    None,
                    Utc::now().timestamp(),
                    build_store::BuildLogPaths {
                        stdout: &stdout,
                        stderr: &stderr,
                    },
                )
                .await?;
                let _ = broadcasts
                    .send(TicketBroadcast::BuildRunChanged {
                        ticket_id: Some(before.id.clone()),
                        run_id: run.run_id,
                    })
                    .await;
                Err(error)
            }
        }
    }

    async fn read_runs(config: &Path, payload: TicketRequestPayload) -> Result<TicketResponse, TicketError> {
        match payload {
            TicketRequestPayload::ListRunningBuilds => Ok(TicketResponse::RunningBuildsListed {
                sessions: build_store::running(config).await?,
            }),
            TicketRequestPayload::ListBuildRuns { ticket_id } => {
                let runs = build_store::list(config, &ticket_id).await?;
                Ok(TicketResponse::BuildRunsListed { runs })
            }
            TicketRequestPayload::ReadBuildRun { run_id } => {
                let run = build_store::get(config, run_id)
                    .await?
                    .ok_or(TicketError::NotFound)?;
                Ok(TicketResponse::BuildRunRead { run })
            }
            _ => unreachable!(),
        }
    }
}

fn build_step_directory(root: &Path, path: &Path) -> std::io::Result<PathBuf> {
    if path.is_absolute() {
        return if path.metadata()?.is_dir() {
            Ok(path.to_path_buf())
        } else {
            Err(ErrorKind::NotADirectory.into())
        };
    }
    let mut dir = Dir::open_ambient_dir(root, ambient_authority())?;
    for component in path.components() {
        if component == Component::CurDir {
            continue;
        }
        let Component::Normal(name) = component else {
            return Err(ErrorKind::InvalidInput.into());
        };
        dir = dir.open_dir_nofollow(name)?;
    }
    Ok(root.join(path))
}

#[cfg(test)]
mod step_directory_tests {
    use super::build_step_directory;
    use std::path::Path;

    #[test]
    fn absolute_directory_does_not_use_workspace() {
        let workspace = tempfile::tempdir().unwrap();
        let external = tempfile::tempdir().unwrap();
        assert_eq!(
            build_step_directory(workspace.path(), external.path()).unwrap(),
            external.path()
        );
    }

    #[test]
    fn relative_directory_stays_within_workspace() {
        let workspace = tempfile::tempdir().unwrap();
        let child = workspace.path().join("build");
        std::fs::create_dir(&child).unwrap();
        assert_eq!(
            build_step_directory(workspace.path(), Path::new("build")).unwrap(),
            child
        );
        assert!(build_step_directory(workspace.path(), Path::new("..")).is_err());
    }
}

#[cfg(test)]
mod build_input_tests {
    use std::collections::BTreeMap;
    use std::process::Command;

    use super::{BuildStep, TicketError, build_questions, resolve_build_steps};

    fn step(command: &str) -> BuildStep {
        BuildStep {
            interpreter: "sh".into(),
            command: command.into(),
            cwd: None,
            timeout_secs: None,
        }
    }

    #[test]
    fn missing_questions_are_deduplicated_in_step_order() {
        let steps = vec![
            step("echo {{ Version? }} {{ Target? }}"),
            step("echo {{Version?}} {{ Name? }}"),
        ];
        assert_eq!(build_questions(&steps), ["Version?", "Target?", "Name?"]);
        let answers = BTreeMap::from([("Target?".into(), "desktop".into())]);
        assert!(
            matches!(resolve_build_steps(steps, &answers), Err(TicketError::BuildAnswersMissing(questions)) if questions == ["Version?", "Name?"])
        );
    }

    #[cfg(unix)]
    #[test]
    fn shell_receives_answers_literally_in_assignments_and_arguments() {
        let answer = "0.44.0 with spaces ' \" $(printf unexpected);\n*";
        let answers = BTreeMap::from([("Version?".into(), answer.into())]);
        let steps = resolve_build_steps(
            vec![step(
                "VERSION={{ Version? }} sh -c 'printf \"%s\\n\" \"$VERSION\"'; printf '%s' {{ Version? }}",
            )],
            &answers,
        )
        .unwrap();
        let output = Command::new("sh")
            .args(["-c", &steps[0].command])
            .output()
            .unwrap();
        assert!(output.status.success());
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            [answer, "\n", answer].concat()
        );
    }

    #[test]
    fn ordinary_commands_are_unchanged() {
        let steps = vec![step("echo ok"), step("echo '{{ }}'")];
        assert_eq!(resolve_build_steps(steps.clone(), &BTreeMap::new()).unwrap(), steps);
    }
}

impl BuildExecution {
    pub(super) fn for_executor(
        config_dir: PathBuf,
        run_id: Uuid,
        workspace: PathBuf,
        steps: Vec<BuildStep>,
        log_dir: Option<&str>,
        broadcasts: mpsc::Sender<TicketBroadcast>,
    ) -> Self {
        let (stdout, stderr) = build_log_paths(&workspace, log_dir, run_id);
        Self {
            config_dir,
            run_id,
            ticket_id: None,
            broadcasts,
            workspace,
            output: ShellOutputFiles { stdout, stderr },
            steps,
        }
    }

    pub(super) async fn run(self, cancelled: watch::Receiver<bool>) {
        let config = self.config_dir.clone();
        let run_id = self.run_id;
        let ticket_id = self.ticket_id.clone();
        let broadcasts = self.broadcasts.clone();
        let output = self.output.clone();
        if let Err(error) = self.execute(cancelled).await {
            tracing::error!(%error, "Could not persist build run result");
            if let Err(error) = build_store::finish_with_logs(
                &config,
                run_id,
                BuildRunState::Failed,
                Some(BuildFailure::RunnerFailed),
                None,
                Utc::now().timestamp(),
                build_store::BuildLogPaths {
                    stdout: &output.stdout,
                    stderr: &output.stderr,
                },
            )
            .await
            {
                tracing::error!(%error, "Could not release failed build claim");
            } else {
                let _ = broadcasts
                    .send(TicketBroadcast::BuildRunChanged { ticket_id, run_id })
                    .await;
            }
        }
    }

    async fn execute(self, mut cancelled: watch::Receiver<bool>) -> Result<(), TicketError> {
        let mut failure = None;
        let mut exit_code = None;
        if let Some(parent) = self.output.stdout.parent() {
            if tokio::fs::create_dir_all(parent).await.is_err() {
                failure = Some(BuildFailure::LogUnavailable);
            }
        } else {
            failure = Some(BuildFailure::LogUnavailable);
        }
        for step in self.steps.iter().cloned() {
            if failure.is_some() {
                break;
            }
            if *cancelled.borrow() {
                exit_code = None;
                failure = Some(BuildFailure::Cancelled);
                break;
            }
            let directory = step.cwd.as_deref().map_or(Path::new(""), Path::new);
            let cwd = match build_step_directory(&self.workspace, directory) {
                Ok(cwd) => cwd,
                Err(_) => {
                    exit_code = None;
                    failure = Some(BuildFailure::UnreachableWorkspace);
                    break;
                }
            };
            let spec = ShellRunSpec {
                interpreter: step.interpreter,
                script: step.command,
                cwd,
                timeout: Duration::from_secs(step.timeout_secs.unwrap_or(600)),
                output: Some(self.output.clone()),
            };
            let (terminate, receiver) = oneshot::channel();
            let shell = run_shell(spec, receiver);
            tokio::pin!(shell);
            let terminal = tokio::select! {
                terminal = &mut shell => terminal,
                () = async {
                    if cancelled.wait_for(|requested| *requested).await.is_ok() {
                        let _ = terminate.send(());
                    }
                } => {
                    shell.await
                }
            };
            let (code, cause) = match terminal.cause {
                ShellTerminalCause::Exited { code: 0 } => (Some(0), None),
                ShellTerminalCause::Exited { code } => (Some(code), Some(BuildFailure::NonZeroExit)),
                ShellTerminalCause::Signaled { .. } => (None, Some(BuildFailure::Signaled)),
                ShellTerminalCause::TimedOut { .. } => (None, Some(BuildFailure::TimedOut)),
                ShellTerminalCause::Cancelled => (None, Some(BuildFailure::Cancelled)),
                ShellTerminalCause::SpawnFailed { .. } => (None, Some(BuildFailure::SpawnFailed)),
                ShellTerminalCause::PostSpawnFailed { .. } => (None, Some(BuildFailure::RunnerFailed)),
                ShellTerminalCause::OutputUnavailable => (None, Some(BuildFailure::LogUnavailable)),
            };
            exit_code = code;
            if cause.is_some() {
                failure = cause;
                break;
            }
        }
        let state = if failure.is_some() {
            BuildRunState::Failed
        } else {
            BuildRunState::Succeeded
        };
        build_store::finish_with_logs(
            &self.config_dir,
            self.run_id,
            state,
            failure,
            exit_code,
            Utc::now().timestamp(),
            build_store::BuildLogPaths {
                stdout: &self.output.stdout,
                stderr: &self.output.stderr,
            },
        )
        .await?;
        self.announce().await;
        Ok(())
    }

    pub(super) async fn announce(&self) {
        let _ = self
            .broadcasts
            .send(TicketBroadcast::BuildRunChanged {
                ticket_id: self.ticket_id.clone(),
                run_id: self.run_id,
            })
            .await;
    }
}
