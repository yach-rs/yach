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
use aves::utils::database::connect_database;
use cap_fs_ext::DirExt;
use cap_std::{ambient_authority, fs::Dir};
use chrono::Utc;
use corv::DiscussSessionId;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinSet;
use uuid::Uuid;

use crate::project::{
    AdmissionHandoff, AdmissionRecord, BuildRequester, DispatchRemoteBuildInput, GetProjectInput,
    ListBuildTargetsInput, ProjectSudoService, ReadWorkLocationInput, RecordBuildAdmissionInput, RemoteDelegation,
    dispatch_get_project, dispatch_list_build_targets,
};
use crate::utils::database::open_local_db;
use crate::workshop::{
    BuildStep, ListProjectBuildsInput, ProjectBuild, build_placeholders, build_questions, dispatch_list_project_builds,
};

use super::actor::{Actor, OperationCompletion};
use super::build_grants::{BuildGrantDeny, grant_for};
use super::build_store;
use super::build_targeting::{self, BuildChoice, BuildDispatchRole, BuildTarget, RemoteBuildFinish, RemoteBuildPhase};
use super::domain::TicketSudoService;
use super::messages::{
    ClaimRemoteBuildRunInput, FinishRemoteBuildInput, TicketBroadcast, TicketRequest, TicketRequestPayload,
    TicketResponse,
};
use super::placement;
use super::shape;
use super::types::{
    BuildFailure, BuildResult, BuildRun, BuildRunState, ChildSource, EntryStatus, ProjectId, SequenceDefinition,
    Ticket, TicketEntry, TicketError, TicketId, TicketState, build_log_paths,
};

/// How long `awaitBuildResult` waits before answering that a run is still going; under the shortest provider
/// tool-call limit (Antigravity, 180 s) so the agent never sees a timeout while the build continues.
const BUILD_RESULT_WAIT: Duration = Duration::from_secs(150);
const SESSION_OWNS_REMOTE_RUN: &str = include_str!("queries/build_session_owns_remote_run.sql");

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
    pub(super) choice: BuildChoice,
    pub(super) origin: Option<BuildRun>,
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
    pub(super) fn fallback_build_as_user(&self, request: TicketRequest, operations: &mut JoinSet<OperationCompletion>) {
        let TicketRequestPayload::FallbackBuildAsUser { run_id } = request.payload else {
            unreachable!()
        };
        let Some(project) = self.project.get() else {
            let _ = request
                .reply_to
                .send(Err(TicketError::BuildWorkspaceUnreachable));
            return;
        };
        let config = self.config_dir.clone();
        let context = self.bus_context.clone();
        let broadcasts = self.broadcasts.clone();
        let ticket_service = self.service.clone();
        operations.spawn(async move {
            let result = async {
                let origin = build_store::get(&config, run_id)
                    .await?
                    .ok_or(TicketError::NotFound)?;
                if origin.state != BuildRunState::Failed
                    || !matches!(
                        origin.failure_category,
                        Some(
                            BuildFailure::TargetUnavailable
                                | BuildFailure::TransferFailed
                                | BuildFailure::PreparationFailed
                        )
                    )
                {
                    return Err(TicketError::BuildNoRunContext);
                }
                let ticket_id = origin
                    .ticket_id
                    .clone()
                    .ok_or(TicketError::BuildNoRunContext)?;
                let answers = build_store::read_answers(&config, run_id)
                    .await?
                    .ok_or(TicketError::BuildNoRunContext)?;
                let input = BuildRunRequest {
                    ticket_id,
                    build_id: origin.build_work_item_id,
                    run_id: Uuid::new_v4(),
                    answers,
                    admission: BuildAdmission::User,
                    choice: BuildChoice::Local,
                    origin: Some(origin),
                };
                Self::prepare_build_run(config, context, project, ticket_service, input, broadcasts).await
            }
            .await;
            OperationCompletion::Build(request.reply_to, Box::new(result))
        });
    }

    pub(super) fn start_build_run(&self, request: TicketRequest, operations: &mut JoinSet<OperationCompletion>) {
        let TicketRequestPayload::RunBuildAsUser {
            ticket_id,
            build_id,
            answers,
            target,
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
            choice: target.unwrap_or(BuildChoice::Default),
            origin: None,
        };
        let config = self.config_dir.clone();
        let context = self.bus_context.clone();
        let broadcasts = self.broadcasts.clone();
        let ticket_service = self.service.clone();
        operations.spawn(async move {
            let result = Actor::prepare_build_run(config, context, project, ticket_service, input, broadcasts).await;
            OperationCompletion::Build(request.reply_to, Box::new(result))
        });
    }

    /// Wait off the mailbox for a run in the caller's own phase to finish, bounded by `BUILD_RESULT_WAIT`.
    pub(super) fn await_build_result(&self, request: TicketRequest, operations: &mut JoinSet<OperationCompletion>) {
        let TicketRequestPayload::AttributedAwaitBuildResult {
            run_id,
            ticket_id,
            stage_number,
            claiming_session,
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
                        .ok_or(TicketError::NotFound)?;
                    let allowed = match (&ticket_id, stage_number, claiming_session) {
                        (Some(ticket), Some(stage), None) => {
                            run.ticket_id.as_ref() == Some(ticket) && run.stage_number == Some(stage)
                        }
                        (None, None, Some(session)) if run.dispatch_role == Some(BuildDispatchRole::Owner) => {
                            let database = open_local_db(&config).await?;
                            let connection = connect_database(&database).await?;
                            let mut rows = connection
                                .query(SESSION_OWNS_REMOTE_RUN, (run_id.to_string(), session.to_string()))
                                .await?;
                            rows.next().await?.is_some()
                        }
                        _ => false,
                    };
                    if !allowed {
                        return Err(TicketError::NotFound);
                    }
                    if run.state != BuildRunState::Running || tokio::time::timeout_at(deadline, finished).await.is_err()
                    {
                        break run;
                    }
                };
                let (stdout_path, stderr_path) = if let Some(destination) = &run.log_destination {
                    build_targeting::recorded_log_paths(destination, run.run_id)
                } else {
                    let ticket_id = ticket_id.as_ref().ok_or(TicketError::NotFound)?;
                    let ticket = shape::read_ticket(&config, ticket_id, &HashSet::new()).await?;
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
                    build_log_paths(Path::new(&run.workspace_identity), log_dir.as_deref(), run.run_id)
                };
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
        ticket_service: Arc<dyn TicketSudoService>,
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
        if let Some(source) = placement::read_placement(&config, &before.id, entry.stage_number)
            .await?
            .0
        {
            return Self::prepare_delegated_build(
                &config,
                &context,
                project.as_ref(),
                ticket_service.as_ref(),
                request,
                (&before, entry),
                source,
            )
            .await;
        }
        Self::prepare_controller_build(config, context, project, ticket_service, request, broadcasts, before).await
    }

    /// Admit a run whose source workspace is delegated to another machine.
    async fn prepare_delegated_build(
        config: &Path,
        context: &BusRpcContext,
        project: &dyn ProjectSudoService,
        ticket_service: &dyn TicketSudoService,
        request: BuildRunRequest,
        stage: (&Ticket, &TicketEntry),
        source: MachineIssuerId,
    ) -> Result<PreparedBuild, TicketError> {
        let (before, entry) = stage;
        let choice = build_targeting::gate_workspace(entry.definition.user_workspace(), &request.choice)?;
        if entry.definition.user_workspace() || !matches!(&request.admission, BuildAdmission::User) {
            return Err(TicketError::BuildPhaseRemote);
        }
        let execution_id = entry.execution_id.ok_or(TicketError::BuildPhaseChanged)?;
        let delegation_id = super::build_remote::stage_delegation(config, &before.id, entry.stage_number).await?;
        let source = source.to_string();
        let status = dispatch_read_machine_status(context, ReadMachineStatusInput {})
            .await
            .map_err(|_| TicketError::PlacementMachineUnavailable)?
            .status;
        let authority = status.transport_identity.to_string();
        let build = available(context, before, request.build_id).await?;
        let steps = resolve_build_steps(build.steps, &request.answers)?;
        let (project_default, build_default, allowed) =
            build_targeting::read_policy(config, &before.project_id.0, request.build_id).await?;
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
        machines.push(authority.clone());
        build_targeting::authorize_build_target(&target, false, &machines, &allowed)?;
        let target_machine = match target {
            BuildTarget::Local => source.clone(),
            BuildTarget::Machine { machine_id } => machine_id,
        };
        let identity = ["delegated:", &execution_id.to_string()].concat();
        if let Some(existing) = build_store::active_by_source(config, &source, &identity, request.build_id).await? {
            if existing.failure_category == Some(BuildFailure::OutcomeUnknown) {
                return Err(TicketError::BuildRunUnresolved);
            }
            return Ok(PreparedBuild {
                run: existing,
                execution: None,
            });
        }
        if let Some(origin) = &request.origin
            && (origin.ticket_id.as_ref() != Some(&before.id)
                || origin.stage_number != Some(before.current_stage)
                || origin.workspace_identity != identity
                || origin.source_machine_id.as_deref() != Some(source.as_str()))
        {
            return Err(TicketError::BuildPhaseChanged);
        }
        let record = AdmissionRecord {
            run_id: request.run_id,
            ticket_id: Some(before.id.clone()),
            stage_number: Some(entry.stage_number),
            build_id: request.build_id,
            build_name: build.name,
            steps,
            answers: request.answers,
            requester: BuildRequester::User,
            authority,
            source_machine: source,
            workspace_identity: identity,
            target_machine,
            delegation: Some(RemoteDelegation {
                delegation_id,
                execution_id,
            }),
        };
        let record = match super::build_remote::claim_delegated_mirror(project, ticket_service, record).await? {
            super::build_remote::MirrorClaim::Admitted(record) => record,
            super::build_remote::MirrorClaim::Existing(run) => {
                return Ok(PreparedBuild { run, execution: None });
            }
        };
        if let Err(error) = project
            .dispatch_remote_build(DispatchRemoteBuildInput {
                run_id: record.run_id,
                record: None,
            })
            .await
        {
            tracing::warn!(%error, run_id = %record.run_id, "Delegated build dispatch remains unresolved");
        }
        let run = build_store::get(config, record.run_id)
            .await?
            .ok_or(TicketError::NotFound)?;
        Ok(PreparedBuild { run, execution: None })
    }

    /// Admit a run sourced from the controller's workspace.
    async fn prepare_controller_build(
        config: PathBuf,
        context: BusRpcContext,
        project: Arc<dyn ProjectSudoService>,
        ticket_service: Arc<dyn TicketSudoService>,
        request: BuildRunRequest,
        broadcasts: mpsc::Sender<TicketBroadcast>,
        before: Ticket,
    ) -> Result<PreparedBuild, TicketError> {
        let entry = before
            .entries
            .iter()
            .find(|entry| entry.stage_number == before.current_stage)
            .ok_or(TicketError::BuildNoRunContext)?;
        Self::authorize(&config, &context, &before, request.build_id, &request.admission).await?;
        let workspace = Self::resolve(&context, project.as_ref(), &before).await?;
        if let Some(origin) = &request.origin
            && (origin.ticket_id.as_ref() != Some(&before.id)
                || origin.stage_number != Some(before.current_stage)
                || workspace.to_str() != Some(origin.workspace_identity.as_str()))
        {
            return Err(TicketError::BuildPhaseChanged);
        }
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
        if request
            .origin
            .as_ref()
            .is_some_and(|origin| origin.source_machine_id.as_deref() != Some(machine.as_str()))
        {
            return Err(TicketError::BuildPhaseChanged);
        }
        let identity = workspace
            .to_str()
            .ok_or(TicketError::BuildWorkspaceUnreachable)?
            .to_owned();
        let choice = build_targeting::gate_workspace(entry.definition.user_workspace(), &request.choice)?;
        let (project_default, build_default, allowed) =
            build_targeting::read_policy(&config, &before.project_id.0, request.build_id).await?;
        let target = build_targeting::resolve_build_target(choice, project_default, build_default, &machine)?;
        let authorized = if matches!(target, BuildTarget::Machine { .. }) {
            dispatch_list_build_targets(&context, ListBuildTargetsInput {})
                .await
                .map_err(|_| TicketError::PlacementMachineUnavailable)?
                .machines
                .into_iter()
                .map(|machine| machine.machine_id)
                .collect()
        } else {
            Vec::new()
        };
        build_targeting::authorize_build_target(
            &target,
            matches!(&request.admission, BuildAdmission::Agent { .. }),
            &authorized,
            &allowed,
        )?;
        if let Some(existing) = build_store::active_by_source(&config, &machine, &identity, request.build_id).await? {
            if existing.failure_category == Some(BuildFailure::OutcomeUnknown) {
                return Err(TicketError::BuildRunUnresolved);
            }
            return Ok(PreparedBuild {
                run: existing,
                execution: None,
            });
        }
        let target_machine = match &target {
            BuildTarget::Local => machine.clone(),
            BuildTarget::Machine { machine_id } => machine_id.clone(),
        };
        let remote = matches!(target, BuildTarget::Machine { .. });
        let run = BuildRun {
            run_id: request.run_id,
            ticket_id: Some(before.id.clone()),
            stage_number: Some(before.current_stage),
            machine_id: target_machine.clone(),
            workspace_identity: identity,
            build_work_item_id: request.build_id,
            build_name: build.name,
            state: BuildRunState::Running,
            exit_code: None,
            failure_category: None,
            started_at: Utc::now().timestamp(),
            finished_at: None,
            source_machine_id: remote.then_some(machine.clone()),
            dispatch_role: remote.then_some(BuildDispatchRole::Owner),
            remote_phase: remote.then_some(RemoteBuildPhase::Staging),
            log_destination: None,
            output_complete: None,
            omissions: Vec::new(),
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
        if remote {
            return Self::prepare_controller_remote(
                &config,
                project.as_ref(),
                ticket_service.as_ref(),
                request,
                run,
                steps,
                (session, machine, target_machine),
            )
            .await;
        }
        let mut claimed = false;
        for _ in 0..3 {
            if build_store::claim(&config, &run, session).await? {
                claimed = true;
                break;
            }
            if let Some(existing) =
                build_store::active_by_source(&config, &run.machine_id, &run.workspace_identity, request.build_id)
                    .await?
            {
                if existing.failure_category == Some(BuildFailure::OutcomeUnknown) {
                    return Err(TicketError::BuildRunUnresolved);
                }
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

    /// Claim and dispatch a remote run sourced from the controller.
    async fn prepare_controller_remote(
        config: &Path,
        project: &dyn ProjectSudoService,
        ticket_service: &dyn TicketSudoService,
        request: BuildRunRequest,
        run: BuildRun,
        steps: Vec<BuildStep>,
        placement: (Option<DiscussSessionId>, String, String),
    ) -> Result<PreparedBuild, TicketError> {
        let (session, machine, target_machine) = placement;
        let claimed = ticket_service
            .claim_remote_build_run(ClaimRemoteBuildRunInput {
                run,
                answers: request.answers.clone(),
                session,
            })
            .await?;
        if claimed.existing {
            return Ok(PreparedBuild {
                run: claimed.run,
                execution: None,
            });
        }
        let run = claimed.run;
        let record = AdmissionRecord {
            run_id: run.run_id,
            ticket_id: run.ticket_id.clone(),
            stage_number: run.stage_number,
            build_id: request.build_id,
            build_name: run.build_name.clone(),
            steps,
            answers: request.answers,
            requester: match session {
                Some(session_id) => BuildRequester::Session { session_id },
                None => BuildRequester::User,
            },
            authority: machine.clone(),
            source_machine: machine,
            workspace_identity: run.workspace_identity.clone(),
            target_machine,
            delegation: None,
        };
        let handoff = project
            .record_build_admission(RecordBuildAdmissionInput { record })
            .await
            .map(|answer| answer.handoff)
            .unwrap_or(AdmissionHandoff::Pending);
        if handoff == AdmissionHandoff::NotWritten {
            ticket_service
                .finish_remote_build(FinishRemoteBuildInput {
                    run_id: run.run_id,
                    finish: RemoteBuildFinish {
                        state: BuildRunState::Failed,
                        exit_code: None,
                        failure: Some(BuildFailure::TargetUnavailable),
                        output_complete: false,
                        log_destination: run.log_destination.clone(),
                    },
                })
                .await?;
            let run = build_store::get(config, run.run_id)
                .await?
                .ok_or(TicketError::NotFound)?;
            return Ok(PreparedBuild { run, execution: None });
        }
        if let Err(error) = project
            .dispatch_remote_build(DispatchRemoteBuildInput {
                run_id: run.run_id,
                record: None,
            })
            .await
        {
            tracing::warn!(%error, run_id = %run.run_id, "Remote build dispatch remains unresolved");
        }
        Ok(PreparedBuild { run, execution: None })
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
