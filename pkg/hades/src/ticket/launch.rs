use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use aves::auth::MachineIssuerId;
use aves::bus::BusRpcContext;
use aves::flow::{
    CreateFlowInput, FlowError, FlowExecutionDetail, FlowExecutionId, FlowExecutionStatus, FlowId,
    GetExecutionDetailInput, GetFlowInput, GraphNode, ListActiveExecutionsInput, ListTerminalExecutionsInput,
    StartInput, dispatch_create_flow, dispatch_get_execution_detail, dispatch_get_flow,
    dispatch_list_active_executions, dispatch_list_terminal_executions, dispatch_start,
};
use aves::utils::database::connect_database;
use corv::DiscussStreamingService;
use tokio::sync::mpsc;
use uuid::Uuid;

use super::storage_error::TicketStorageError;
use crate::gate::GateSudoService;
use crate::project::delegation;
use crate::project::workspace::{
    HandedOverProjectRoot, WorkspaceAgentIdentity, WorkspaceCancelMode, WorkspaceIntentSource, WorkspaceOwner,
    WorkspaceOwnerKind,
};
use crate::project::{
    GetProjectInput, LaunchDelegatedStageInput, ListWorkspaceSetupInput, Project, ProjectError, ProjectLandingState,
    ProjectSudoService, ProjectWorkspaceIntent, ReadProjectGitHistoryInput, ReadStageLandingInput,
    SaveWorkspaceIntentInput, SetupHook, WorkspaceError, dispatch_get_project, dispatch_list_workspace_setup,
    dispatch_read_project_git_history,
};
use crate::user::{ListSavedResponsesInput, SavedResponse, dispatch_list_saved_responses};
use crate::utils::database::open_local_db;
use crate::utils::response_template::{ResponseContext, compose_first_turn, expand};

use super::compose::{ChildNames, compose_child_with_instruction, session_tooling};
use super::interactive_node::project_name;
use super::messages::TicketBroadcast;
use super::placement::{committed_base, read_placement};
use super::shape::read_ticket;
use super::types::{
    CapabilitySubject, ChildSource, EntryStatus, FinishedStage, LaunchFailure, MergeBackState, ProjectId,
    SequenceDefinition, StageIdentity, StageLaunch, StageTakeoffRecord, Ticket, TicketEntry, TicketError, TicketState,
};

type LaunchServices = (
    Arc<dyn ProjectSudoService>,
    Arc<dyn GateSudoService>,
    Option<Arc<dyn DiscussStreamingService>>,
);

const CLAIM_STAGE_LAUNCH: &str = include_str!("queries/claim_stage_launch.sql");
const CLAIM_REMOTE_STAGE_LAUNCH: &str = include_str!("queries/claim_remote_stage_launch.sql");
const GET_STAGE_DELEGATION: &str = include_str!("queries/get_stage_delegation.sql");
const SET_STAGE_DELEGATION: &str = include_str!("queries/set_stage_delegation.sql");
const GET_REOPEN_SOURCE: &str = include_str!("queries/get_reopen_source.sql");
const INSERT_STAGE_LAUNCH: &str = include_str!("queries/insert_stage_launch.sql");
const ADOPT_STAGE_EXECUTION: &str = include_str!("queries/adopt_stage_execution.sql");
const ADOPT_LAUNCH_EXECUTION: &str = include_str!("queries/adopt_launch_execution.sql");
const RECORD_LAUNCH_FAILURE: &str = include_str!("queries/record_launch_failure.sql");
const RESET_MISSING_STAGE: &str = include_str!("queries/reset_missing_stage.sql");
const RESET_MISSING_LAUNCH: &str = include_str!("queries/reset_missing_launch.sql");
const ARCHIVE_MISSING_SESSION: &str = include_str!("queries/archive_missing_session.sql");
const ARCHIVE_MISSING_RUN: &str = include_str!("queries/archive_missing_run.sql");
const DELETE_MISSING_SESSION: &str = include_str!("queries/delete_missing_session.sql");

/// Resolve the frozen remote identity, refusing malformed or incomplete placement.
pub(super) async fn stage_delegation(
    config_dir: &Path,
    ticket: &Ticket,
    stage: u32,
) -> Result<Option<(Uuid, MachineIssuerId)>, TicketError> {
    let id = super::reconcile::stage_delegation(config_dir, ticket, stage).await?;
    let Some(id) = id else { return Ok(None) };
    let (executor, _) = read_placement(config_dir, &ticket.id, stage).await?;
    Ok(Some((id, executor.ok_or(TicketError::LaunchAmbiguous)?)))
}

/// The authoritative outcome of looking up a single-run child flow.
pub(super) enum LaunchRecovery {
    Active(FlowExecutionDetail),
    Terminal(FlowExecutionDetail),
    Absent,
}

/// Result of reconciling a failed start reply against the unique managed flow.
pub(super) enum StartReconciled {
    Adopted(FlowExecutionId),
    Absent(FlowError),
}

pub(super) async fn reconcile_start_error(
    context: &BusRpcContext,
    flow_id: FlowId,
    error: FlowError,
) -> Result<StartReconciled, TicketError> {
    match recover_child(context, flow_id).await? {
        LaunchRecovery::Active(detail) | LaunchRecovery::Terminal(detail) => {
            Ok(StartReconciled::Adopted(detail.execution.execution_id))
        }
        LaunchRecovery::Absent => Ok(StartReconciled::Absent(error)),
    }
}

/// Reconcile before any retry; active is listed first so a concurrent terminalization is visible.
pub(super) async fn recover_child(context: &BusRpcContext, flow_id: FlowId) -> Result<LaunchRecovery, TicketError> {
    let active = dispatch_list_active_executions(context, ListActiveExecutionsInput {})
        .await
        .map_err(TicketStorageError::from)?;
    let terminal = dispatch_list_terminal_executions(context, ListTerminalExecutionsInput {})
        .await
        .map_err(TicketStorageError::from)?;
    let mut matches = active
        .executions
        .into_iter()
        .chain(terminal.executions)
        .filter(|snapshot| snapshot.flow_id == flow_id)
        .collect::<Vec<_>>();
    matches.sort_by_key(|snapshot| snapshot.execution_id.to_string());
    matches.dedup_by(|left, right| left.execution_id == right.execution_id);
    if matches.len() > 1 {
        return Err(TicketError::LaunchAmbiguous);
    }
    let Some(snapshot) = matches.pop() else {
        return Ok(LaunchRecovery::Absent);
    };
    let detail = dispatch_get_execution_detail(
        context,
        GetExecutionDetailInput {
            execution_id: snapshot.execution_id,
        },
    )
    .await
    .map_err(TicketStorageError::from)?
    .detail;
    if matches!(
        &detail.execution.status,
        FlowExecutionStatus::Succeeded | FlowExecutionStatus::Failed | FlowExecutionStatus::Aborted
    ) {
        Ok(LaunchRecovery::Terminal(detail))
    } else {
        Ok(LaunchRecovery::Active(detail))
    }
}

struct ChildPreparation<'a> {
    project_id: String,
    stage: StageIdentity,
    source: &'a ChildSource,
    workspace_source: WorkspaceIntentSource,
    existing_flow_id: Option<FlowId>,
    definition: &'a SequenceDefinition,
    session_name: String,
    takeoff: Option<&'a StageTakeoffRecord>,
    expected_takeoff: Option<&'a StageTakeoffRecord>,
}

/// Freeze the selected source with the launch claim, refusing a concurrent override.
async fn persist_takeoff(
    connection: &turso::Connection,
    ticket: &super::types::TicketId,
    stage: u32,
    expected: Option<&StageTakeoffRecord>,
    selected: Option<&StageTakeoffRecord>,
) -> Result<(), TicketError> {
    let current = super::queries::get_takeoff(connection, ticket, stage).await?;
    let same = |left: Option<&StageTakeoffRecord>, right: Option<&StageTakeoffRecord>| match (left, right) {
        (None, None) => true,
        (Some(left), Some(right)) => {
            left.branch == right.branch && left.commit == right.commit && left.overridden == right.overridden
        }
        _ => false,
    };
    if !same(current.as_ref(), expected) {
        return Err(TicketError::StageFrozen);
    }
    if let Some(record) = selected {
        connection
            .execute(
                super::queries::TAKEOFF_RECORD_UPSERT,
                (
                    ticket.0.as_str(),
                    i64::from(stage),
                    record.branch.as_deref(),
                    record.commit.as_deref(),
                    i64::from(record.overridden),
                ),
            )
            .await?;
    }
    Ok(())
}

/// Persist the stage's unique flow identity before creating its immutable child.
async fn prepare_child(
    config_dir: &Path,
    context: &BusRpcContext,
    project: Arc<dyn ProjectSudoService>,
    input: ChildPreparation<'_>,
    broadcasts: &mpsc::Sender<TicketBroadcast>,
) -> Result<FlowId, TicketError> {
    let ChildPreparation {
        project_id,
        stage,
        source,
        workspace_source,
        existing_flow_id,
        definition,
        session_name,
        takeoff,
        expected_takeoff,
    } = input;
    let flow_id = existing_flow_id.unwrap_or_else(|| FlowId(Uuid::new_v4()));
    if existing_flow_id.is_none() {
        let database = open_local_db(config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection.transaction().await?;
        let stage_number = i64::from(stage.stage_number);
        let flow_key = flow_id.to_string();
        let definition = serde_json::to_string(definition)?;
        let changed = transaction
            .execute(
                CLAIM_STAGE_LAUNCH,
                (
                    stage.ticket_id.0.as_str(),
                    stage_number,
                    flow_key.as_str(),
                    definition.as_str(),
                ),
            )
            .await?;
        if changed != 1 {
            return Err(TicketError::StageNumberInvalid);
        }
        persist_takeoff(
            &transaction,
            &stage.ticket_id,
            stage.stage_number,
            expected_takeoff,
            takeoff,
        )
        .await?;
        transaction
            .execute(
                INSERT_STAGE_LAUNCH,
                (stage.ticket_id.0.as_str(), stage_number, flow_key.as_str()),
            )
            .await?;
        transaction.commit().await?;
        let _ = broadcasts
            .send(TicketBroadcast::TicketChanged {
                ticket_id: stage.ticket_id.clone(),
            })
            .await;
    } else if let (Some(selected), Some(expected)) = (takeoff, expected_takeoff)
        && selected.commit != expected.commit
    {
        let database = open_local_db(config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection.transaction().await?;
        persist_takeoff(
            &transaction,
            &stage.ticket_id,
            stage.stage_number,
            expected_takeoff,
            takeoff,
        )
        .await?;
        transaction.commit().await?;
        let _ = broadcasts
            .send(TicketBroadcast::TicketChanged {
                ticket_id: stage.ticket_id.clone(),
            })
            .await;
    }

    match dispatch_get_flow(context, GetFlowInput { flow_id }).await {
        Ok(_) => {}
        Err(FlowError::DefinitionNotFound) => {
            let step = definition.step_name(stage.stage_number);
            let names = ChildNames {
                step: &step,
                session: &session_name,
            };
            let ticket = read_ticket(config_dir, &stage.ticket_id, &Default::default()).await?;
            let flow = compose_child_with_instruction(
                context,
                source,
                names,
                flow_id,
                &stage,
                ticket.work_instruction.as_deref(),
            )
            .await?;
            dispatch_create_flow(context, CreateFlowInput { flow })
                .await
                .map_err(TicketStorageError::from)?;
        }
        Err(error) => return Err(TicketStorageError::from(error).into()),
    }
    project
        .save_workspace_intent(SaveWorkspaceIntentInput {
            intent: workspace_intent(
                ProjectId(project_id),
                source,
                workspace_source,
                flow_id,
                definition,
                Some(&stage),
            ),
            if_absent: false,
        })
        .await
        .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?;
    Ok(flow_id)
}

fn workspace_intent(
    project_id: ProjectId,
    source: &ChildSource,
    workspace_source: WorkspaceIntentSource,
    flow_id: FlowId,
    definition: &SequenceDefinition,
    stage: Option<&StageIdentity>,
) -> ProjectWorkspaceIntent {
    let agent_identity = match source {
        ChildSource::Agent { config } => Some(WorkspaceAgentIdentity {
            provider: config.provider.clone(),
            agent: config.agent.clone(),
        }),
        ChildSource::Interactive { .. } | ChildSource::Referenced { .. } | ChildSource::Pinned { .. } => None,
    };
    // Only an explicitly selected Team subject on an interactive stage installs Team assets at takeoff.
    let team = match source {
        ChildSource::Interactive { config } => match &config.subject {
            Some(CapabilitySubject::Team(leader)) => Some(WorkspaceAgentIdentity {
                provider: config.provider.clone(),
                agent: leader.clone(),
            }),
            _ => None,
        },
        ChildSource::Agent { .. } | ChildSource::Referenced { .. } | ChildSource::Pinned { .. } => None,
    };
    let phase_branch = stage
        .filter(|_| {
            !matches!(
                workspace_source,
                WorkspaceIntentSource::UserFolder { .. } | WorkspaceIntentSource::TransferCommit { .. }
            )
        })
        .map(|stage| {
            [
                "yach/",
                stage.ticket_id.0.as_str(),
                "/",
                &stage.stage_number.to_string(),
            ]
            .concat()
        });
    ProjectWorkspaceIntent {
        flow_id,
        project_id: Some(project_id),
        source: workspace_source,
        scope: None,
        agent_identity,
        team,
        cancel_mode: WorkspaceCancelMode::Discard,
        owner: Some(WorkspaceOwner {
            kind: if matches!(definition, SequenceDefinition::Publication { .. }) {
                WorkspaceOwnerKind::Publication
            } else {
                WorkspaceOwnerKind::TicketStage
            },
            reference: flow_id.to_string(),
        }),
        controller: None,
        review_parent: None,
        phase_branch,
    }
}

/// Ensure the controller has the original intent before remote launch or recovery.
pub(super) async fn ensure_remote_workspace_intent(
    project: &dyn ProjectSudoService,
    ticket: &Ticket,
    entry: &TicketEntry,
    flow_id: FlowId,
    base_commit: &str,
) -> Result<(), TicketError> {
    let child = match &entry.definition {
        SequenceDefinition::Stage { stage } => &stage.child,
        SequenceDefinition::Publication { child, .. } => child.as_ref(),
    };
    project
        .save_workspace_intent(SaveWorkspaceIntentInput {
            intent: workspace_intent(
                ticket.project_id.clone(),
                child,
                WorkspaceIntentSource::TransferCommit {
                    commit_id: base_commit.to_owned(),
                },
                flow_id,
                &entry.definition,
                None,
            ),
            if_absent: true,
        })
        .await
        .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?;
    Ok(())
}

/// Reconcile the unique child before start, and again if the start reply fails.
pub(super) async fn start_child(context: &BusRpcContext, flow_id: FlowId) -> Result<FlowExecutionId, TicketError> {
    match recover_child(context, flow_id).await? {
        LaunchRecovery::Active(detail) | LaunchRecovery::Terminal(detail) => return Ok(detail.execution.execution_id),
        LaunchRecovery::Absent => {}
    }
    match dispatch_start(
        context,
        StartInput {
            flow_id,
            pulse: serde_json::Value::Null,
            automatic: false,
            invocation_kind: Default::default(),
        },
    )
    .await
    {
        Ok(started) => Ok(started.execution_id),
        Err(error) => match reconcile_start_error(context, flow_id, error).await? {
            StartReconciled::Adopted(execution_id) => Ok(execution_id),
            StartReconciled::Absent(error) => Err(TicketError::StartFailed(Box::new(error))),
        },
    }
}

/// Refuse before claiming the stage while any non-background setup command awaits the user's approval, so the
/// same launch can run again once they approve.
async fn require_setup_approved(context: &BusRpcContext, project_id: &ProjectId) -> Result<(), TicketError> {
    let commands = dispatch_list_workspace_setup(
        context,
        ListWorkspaceSetupInput {
            project_id: project_id.0.clone(),
        },
    )
    .await
    .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?
    .commands;
    if commands
        .iter()
        .any(|command| command.hook != SetupHook::Background && !command.approved)
    {
        return Err(TicketError::SetupNotApproved);
    }
    Ok(())
}

/// Persist a stable failure category without flattening the original returned error.
pub(super) async fn record_failure(
    config_dir: &Path,
    stage: &StageIdentity,
    error: &TicketError,
) -> Result<(), TicketError> {
    let failure = match error {
        TicketError::StartFailed(error) => match error.as_ref() {
            FlowError::AppWorkspaceTakeoff { source } => match source.downcast_ref::<WorkspaceError>() {
                Some(WorkspaceError::SetupCommandFailed { .. }) => LaunchFailure::SetupFailed,
                Some(WorkspaceError::SetupNotApproved { .. }) => LaunchFailure::SetupNotApproved,
                _ => LaunchFailure::StartRejected,
            },
            _ => LaunchFailure::StartRejected,
        },
        TicketError::Session(_) => LaunchFailure::FlowOperation,
        TicketError::ProjectValidation(_) | TicketError::ProjectNotFound => LaunchFailure::Workspace,
        TicketError::LandingRequired => LaunchFailure::LandingUnavailable,
        TicketError::SetupNotApproved => LaunchFailure::SetupNotApproved,
        TicketError::Database(_) | TicketError::Query(_) => LaunchFailure::Storage,
        _ => LaunchFailure::InvalidStage,
    };
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let failure = serde_json::to_string(&failure)?;
    connection
        .execute(
            RECORD_LAUNCH_FAILURE,
            (
                stage.ticket_id.0.as_str(),
                i64::from(stage.stage_number),
                failure.as_str(),
            ),
        )
        .await?;
    Ok(())
}

/// Adopt a start reply only for the stage and flow that still own this launch.
pub(super) async fn adopt_child(
    config_dir: &Path,
    stage: &StageIdentity,
    flow_id: FlowId,
    execution_id: FlowExecutionId,
    broadcasts: &mpsc::Sender<TicketBroadcast>,
) -> Result<(), TicketError> {
    let database = open_local_db(config_dir).await?;
    let mut connection = connect_database(&database).await?;
    let transaction = connection.transaction().await?;
    let flow = flow_id.to_string();
    let execution = execution_id.to_string();
    let args = (
        stage.ticket_id.0.as_str(),
        i64::from(stage.stage_number),
        flow.as_str(),
        execution.as_str(),
    );
    if transaction.execute(ADOPT_STAGE_EXECUTION, args).await? != 1 {
        return Err(TicketError::StageNumberInvalid);
    }
    if transaction.execute(ADOPT_LAUNCH_EXECUTION, args).await? != 1 {
        return Err(TicketError::StageNumberInvalid);
    }
    transaction.commit().await?;
    let _ = broadcasts
        .send(TicketBroadcast::TicketChanged {
            ticket_id: stage.ticket_id.clone(),
        })
        .await;
    Ok(())
}

/// The ticket snapshot and exact run identity to reconcile under the launch lease.
pub(super) struct MissingChild {
    pub(super) ticket: Ticket,
    pub(super) stage: StageIdentity,
    pub(super) flow_id: FlowId,
    pub(super) execution_id: FlowExecutionId,
}

/// Under the actor's launch lease, reconcile again and reset only the exact missing run.
pub(super) async fn recover_missing(
    config_dir: &Path,
    context: &BusRpcContext,
    (project, gate, discuss): LaunchServices,
    sender: mpsc::Sender<super::completion::SequenceEvent>,
    broadcasts: mpsc::Sender<TicketBroadcast>,
    missing: MissingChild,
) -> Result<(StageIdentity, StageLaunch), TicketError> {
    let MissingChild {
        mut ticket,
        stage,
        flow_id,
        execution_id,
    } = missing;
    let entry = ticket
        .entries
        .iter()
        .find(|entry| entry.stage_number == stage.stage_number)
        .ok_or(TicketError::StageNumberInvalid)?;
    if matches!(entry.definition, SequenceDefinition::Publication { .. }) {
        let database = open_local_db(config_dir).await?;
        let connection = connect_database(&database).await?;
        if super::queries::has_unresolved_merge_back(&connection, &ticket.id).await? {
            return Err(TicketError::NextPhaseFencedByMergeBack);
        }
    }
    if ticket.id != stage.ticket_id
        || ticket.current_stage != stage.stage_number
        || ticket.state != TicketState::Active
        || entry.status != EntryStatus::Running
        || entry.child_flow_id != Some(flow_id)
        || entry.execution_id != Some(execution_id)
    {
        return Err(TicketError::StageNumberInvalid);
    }
    match recover_child(context, flow_id).await? {
        LaunchRecovery::Active(detail) => {
            if detail.execution.execution_id != execution_id {
                return Err(TicketError::LaunchAmbiguous);
            }
            return Ok((stage, StageLaunch::Execution { flow_id, execution_id }));
        }
        LaunchRecovery::Terminal(detail) => {
            if detail.execution.execution_id != execution_id {
                return Err(TicketError::LaunchAmbiguous);
            }
            super::completion::record_snapshot(config_dir, &sender, detail.execution, true).await?;
            return Ok((stage, StageLaunch::Execution { flow_id, execution_id }));
        }
        LaunchRecovery::Absent => {}
    }
    let database = open_local_db(config_dir).await?;
    let mut connection = connect_database(&database).await?;
    let transaction = connection.transaction().await?;
    let flow = flow_id.to_string();
    let execution = execution_id.to_string();
    let args = (
        stage.ticket_id.0.as_str(),
        i64::from(stage.stage_number),
        flow.as_str(),
        execution.as_str(),
    );
    if transaction.execute(RESET_MISSING_STAGE, args).await? != 1 {
        return Err(TicketError::StageNumberInvalid);
    }
    if transaction.execute(RESET_MISSING_LAUNCH, args).await? != 1 {
        return Err(TicketError::StageNumberInvalid);
    }
    transaction.execute(ARCHIVE_MISSING_SESSION, args).await?;
    transaction.execute(ARCHIVE_MISSING_RUN, args).await?;
    transaction
        .execute(
            DELETE_MISSING_SESSION,
            (
                stage.ticket_id.0.as_str(),
                i64::from(stage.stage_number),
                execution.as_str(),
            ),
        )
        .await?;
    transaction.commit().await?;
    let _ = broadcasts
        .send(TicketBroadcast::TicketChanged {
            ticket_id: stage.ticket_id.clone(),
        })
        .await;
    let entry = ticket
        .entries
        .iter_mut()
        .find(|entry| entry.stage_number == stage.stage_number)
        .ok_or(TicketError::StageNumberInvalid)?;
    entry.status = EntryStatus::Upcoming;
    entry.execution_id = None;
    entry.session_id = None;
    entry.session_state = None;
    launch_current(config_dir, context, (project, gate, discuss), ticket, broadcasts).await
}

struct RemotePlacement<'a> {
    placement: (MachineIssuerId, Option<String>),
    takeoff: Option<&'a StageTakeoffRecord>,
    recorded_takeoff: Option<&'a StageTakeoffRecord>,
    expected_takeoff: Option<&'a StageTakeoffRecord>,
}

/// Claim and dispatch the frozen remote stage.
async fn launch_remote(
    config_dir: &Path,
    context: &BusRpcContext,
    project_service: &dyn ProjectSudoService,
    ticket: &Ticket,
    entry: &TicketEntry,
    input: RemotePlacement<'_>,
) -> Result<(StageIdentity, FlowId, FlowExecutionId), TicketError> {
    let RemotePlacement {
        placement,
        takeoff,
        recorded_takeoff,
        expected_takeoff,
    } = input;
    if entry.definition.user_workspace() {
        return Err(TicketError::UserWorkspaceLocalOnly);
    }
    let stage = StageIdentity {
        ticket_id: ticket.id.clone(),
        stage_number: entry.stage_number,
    };
    let (executor, base_commit) = placement;
    {
        let flow_id = entry
            .child_flow_id
            .unwrap_or_else(|| FlowId(Uuid::new_v4()));
        let database = open_local_db(config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let base_commit = if entry.child_flow_id.is_none() {
            let base_commit = match takeoff.and_then(|record| record.commit.clone()) {
                Some(commit) => commit,
                None => committed_base(context, &ticket.project_id).await?,
            };
            let transaction = connection.transaction().await?;
            let definition = serde_json::to_string(&entry.definition)?;
            if transaction
                .execute(
                    CLAIM_REMOTE_STAGE_LAUNCH,
                    (
                        ticket.id.0.as_str(),
                        i64::from(entry.stage_number),
                        flow_id.to_string(),
                        definition,
                        executor.to_string(),
                        base_commit.as_str(),
                    ),
                )
                .await?
                != 1
            {
                return Err(TicketError::StageNumberInvalid);
            }
            persist_takeoff(
                &transaction,
                &ticket.id,
                entry.stage_number,
                expected_takeoff,
                recorded_takeoff,
            )
            .await?;
            transaction
                .execute(
                    INSERT_STAGE_LAUNCH,
                    (ticket.id.0.as_str(), i64::from(entry.stage_number), flow_id.to_string()),
                )
                .await?;
            transaction.commit().await?;
            base_commit
        } else {
            base_commit.ok_or(TicketError::KnownBaseUnavailable)?
        };
        let child = entry.definition.child();
        let project = dispatch_get_project(
            context,
            GetProjectInput {
                project_id: ticket.project_id.0.clone(),
            },
        )
        .await
        .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?
        .project;
        let session_name = ticket.stage_session_name(&project.name, entry.stage_number);
        let flow = match dispatch_get_flow(context, GetFlowInput { flow_id }).await {
            Ok(output) => output.flow,
            Err(FlowError::DefinitionNotFound) => {
                let step = entry.definition.step_name(entry.stage_number);
                let names = ChildNames {
                    step: &step,
                    session: &session_name,
                };
                let flow = compose_child_with_instruction(
                    context,
                    child,
                    names,
                    flow_id,
                    &stage,
                    ticket.work_instruction.as_deref(),
                )
                .await?;
                dispatch_create_flow(context, CreateFlowInput { flow: flow.clone() })
                    .await
                    .map_err(TicketStorageError::from)?;
                flow
            }
            Err(error) => return Err(TicketStorageError::from(error).into()),
        };
        let mut rows = connection
            .query(
                GET_STAGE_DELEGATION,
                (ticket.id.0.as_str(), i64::from(entry.stage_number)),
            )
            .await?;
        let row = rows.next().await?.ok_or(TicketError::StageNumberInvalid)?;
        let existing: Option<String> = row.get(0)?;
        drop(rows);
        let delegation_id = match existing {
            Some(id) => Uuid::parse_str(&id).map_err(|_| TicketError::LaunchAmbiguous)?,
            None => {
                let id = Uuid::new_v4();
                if connection
                    .execute(
                        SET_STAGE_DELEGATION,
                        (
                            ticket.id.0.as_str(),
                            i64::from(entry.stage_number),
                            id.to_string(),
                            flow_id.to_string(),
                        ),
                    )
                    .await?
                    != 1
                {
                    return Err(TicketError::LaunchAmbiguous);
                }
                id
            }
        };
        let prior = delegation::read(config_dir, delegation_id)
            .await
            .map_err(|_| TicketError::LaunchAmbiguous)?;
        let (interactive_launch, interactive_subject, interactive_initial_prompt) = if let Some(record) = prior {
            (
                record.manifest.interactive_launch,
                record.manifest.interactive_subject,
                select_prompt(Some(record.manifest.interactive_initial_prompt), || None),
            )
        } else if let Some(config) = delegated_interactive_config(&flow)? {
            let response = if let Some(id) = config.response_id {
                dispatch_list_saved_responses(context, ListSavedResponsesInput {})
                    .await
                    .ok()
                    .and_then(|output| response_message(id, output.responses))
            } else {
                None
            };
            let prompt = select_prompt(None, || interactive_prompt(response.as_deref(), ticket, &project));
            (session_tooling(&config.tooling), config.subject.clone(), prompt)
        } else {
            (None, None, None)
        };
        ensure_remote_workspace_intent(project_service, ticket, entry, flow_id, &base_commit).await?;
        let record = project_service
            .launch_delegated_stage(LaunchDelegatedStageInput {
                project_id: ticket.project_id.0.clone(),
                ticket_id: ticket.id.0.clone(),
                stage: entry.stage_number,
                executor,
                flow_id,
                definition: flow,
                base_commit,
                delegation_id,
                interactive_launch,
                interactive_subject,
                interactive_initial_prompt,
                session_name: Some(session_name),
            })
            .await
            .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?
            .record;
        let execution_id = record
            .execution_id
            .ok_or_else(|| TicketError::ProjectValidation(Box::new(ProjectError::RemoteUnavailable)))?;
        Ok((stage, flow_id, execution_id))
    }
}

/// Find the selected saved response, if it still exists.
pub(super) fn response_message(id: Uuid, responses: Vec<SavedResponse>) -> Option<String> {
    responses
        .into_iter()
        .find(|response| response.id == id)
        .map(|response| response.message)
}

/// A previously frozen prompt, including an absent prompt, always wins on retry.
fn select_prompt(frozen: Option<Option<String>>, fresh: impl FnOnce() -> Option<String>) -> Option<String> {
    frozen.unwrap_or_else(fresh)
}

/// Render the controller's saved response and preserve the ticket instruction verbatim.
pub(super) fn interactive_prompt(response: Option<&str>, ticket: &Ticket, project: &Project) -> Option<String> {
    let rendered = response.map(|message| {
        expand(
            message,
            &ResponseContext {
                ticket: Some(ticket),
                project: Some(project),
            },
        )
    });
    compose_first_turn(rendered.as_deref(), ticket.work_instruction.as_deref())
}

/// Prepare and start the current stage outside the Ticket actor mailbox.
pub(super) async fn launch_current(
    config_dir: &Path,
    context: &BusRpcContext,
    (project_service, _, _): LaunchServices,
    ticket: Ticket,
    broadcasts: mpsc::Sender<TicketBroadcast>,
) -> Result<(StageIdentity, StageLaunch), TicketError> {
    let began = Instant::now();
    if ticket.state != TicketState::Active {
        return Err(TicketError::StageNumberInvalid);
    }
    let db = open_local_db(config_dir).await?;
    super::queries::require_open_project(&connect_database(&db).await?, &ticket.project_id.0).await?;
    if ticket
        .entries
        .iter()
        .any(|entry| entry.stage_number != ticket.current_stage && entry.status == EntryStatus::Running)
    {
        return Err(TicketError::LaunchBusy);
    }
    let entry = ticket
        .entries
        .iter()
        .find(|entry| entry.stage_number == ticket.current_stage)
        .ok_or(TicketError::StageNumberInvalid)?;
    if matches!(entry.definition, SequenceDefinition::Publication { .. }) {
        let database = open_local_db(config_dir).await?;
        let connection = connect_database(&database).await?;
        if super::queries::has_unresolved_merge_back(&connection, &ticket.id).await? {
            return Err(TicketError::NextPhaseFencedByMergeBack);
        }
    }
    let stage = StageIdentity {
        ticket_id: ticket.id.clone(),
        stage_number: entry.stage_number,
    };
    if let (Some(flow_id), Some(execution_id)) = (entry.child_flow_id, entry.execution_id) {
        if entry.status != EntryStatus::Running {
            return Err(TicketError::StageNumberInvalid);
        }
        return Ok((stage, StageLaunch::Execution { flow_id, execution_id }));
    }
    let retrying = entry.status == EntryStatus::LaunchFailed && entry.execution_id.is_none();
    if entry.status != EntryStatus::Upcoming && !retrying {
        return Err(TicketError::StageNumberInvalid);
    }
    // A configured return fences the next isolated phase, including publication,
    // even before its attempt has been reserved.
    let mut returned = None;
    if !entry.definition.user_workspace() && entry.stage_number > 1 {
        let previous = ticket
            .entries
            .iter()
            .find(|previous| previous.stage_number == entry.stage_number - 1)
            .ok_or(TicketError::LandingRequired)?;
        if matches!(&previous.definition, SequenceDefinition::Stage { stage }
            if stage.merge_back.as_ref().is_some_and(|config| config.enabled) && !previous.definition.user_workspace())
        {
            let database = open_local_db(config_dir).await?;
            let connection = connect_database(&database).await?;
            let record = super::queries::get_merge_back(&connection, &ticket.id, previous.stage_number).await?;
            if !record.as_ref().is_some_and(|record| {
                record.state == MergeBackState::Returned
                    && record.returned_attempt_id == Some(record.attempt_id)
                    && record.returned_commit.is_some()
                    && record.destination.is_some()
            }) {
                return Err(TicketError::NextPhaseFencedByMergeBack);
            }
            returned = record;
        }
    }
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let expected_takeoff = super::queries::get_takeoff(&connection, &ticket.id, entry.stage_number).await?;
    let mut rows = connection
        .query(GET_REOPEN_SOURCE, (ticket.id.0.as_str(), i64::from(entry.stage_number)))
        .await?;
    let reopen_source = if let Some(row) = rows.next().await? {
        Some((row.get::<String>(0)?, row.get::<String>(1)?))
    } else {
        None
    };
    drop(rows);
    let returning = matches!(&entry.definition, SequenceDefinition::Stage { stage }
        if stage.merge_back.as_ref().is_some_and(|config| config.enabled) && !entry.definition.user_workspace());
    let override_record = expected_takeoff.as_ref().filter(|record| record.overridden);
    let (placement, base_commit) = read_placement(config_dir, &ticket.id, entry.stage_number).await?;
    if retrying
        && placement.is_some()
        && !matches!(
            entry.launch_failure,
            Some(LaunchFailure::SetupFailed | LaunchFailure::SetupNotApproved)
        )
    {
        return Err(TicketError::StageNumberInvalid);
    }
    if placement.is_none()
        && let Some(flow_id) = entry.child_flow_id
    {
        match recover_child(context, flow_id).await? {
            LaunchRecovery::Active(detail) | LaunchRecovery::Terminal(detail) => {
                return Ok((
                    stage,
                    StageLaunch::Execution {
                        flow_id,
                        execution_id: detail.execution.execution_id,
                    },
                ));
            }
            LaunchRecovery::Absent => {}
        }
    }
    let eligible = placement.is_none() && !entry.definition.user_workspace();
    let needs_source = !entry.definition.user_workspace()
        && (eligible || override_record.is_some() || returned.is_some() || returning);
    let mut selected = None;
    let mut selected_root = None;
    if needs_source {
        let project = dispatch_get_project(
            context,
            GetProjectInput {
                project_id: ticket.project_id.0.clone(),
            },
        )
        .await
        .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?
        .project;
        let path = project
            .local_root()
            .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?
            .to_path_buf();
        let root = HandedOverProjectRoot::new(&path)
            .map_err(|error| TicketError::ProjectValidation(Box::new(error.into())))?;
        let record = if entry.child_flow_id.is_some() && expected_takeoff.is_some() {
            let mut record = expected_takeoff
                .clone()
                .ok_or(TicketError::LaunchAmbiguous)?;
            if retrying
                && eligible
                && let Some(branch) = record.branch.clone()
            {
                record.commit = Some(super::placement::local_branch_commit(path, branch).await?);
            }
            record
        } else if let Some(record) = override_record {
            let branch = record
                .branch
                .clone()
                .ok_or(TicketError::TakeoffBranchMissing)?;
            let commit = super::placement::local_branch_commit(path, branch.clone()).await?;
            StageTakeoffRecord {
                branch: Some(branch),
                commit: Some(commit),
                overridden: true,
            }
        } else if let Some(record) = returned.as_ref() {
            StageTakeoffRecord {
                branch: record.destination.clone(),
                commit: record.returned_commit.clone(),
                overridden: false,
            }
        } else if let Some((_, commit)) = reopen_source.as_ref().filter(|_| eligible) {
            StageTakeoffRecord {
                branch: None,
                commit: Some(commit.clone()),
                overridden: false,
            }
        } else if entry.stage_number == 1
            || ticket
                .entries
                .iter()
                .find(|previous| previous.stage_number + 1 == entry.stage_number)
                .is_some_and(|previous| previous.definition.user_workspace())
        {
            let history = dispatch_read_project_git_history(
                context,
                ReadProjectGitHistoryInput {
                    project_id: ticket.project_id.0.clone(),
                },
            )
            .await
            .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?
            .history;
            let branch = history.checked_out;
            let commit = if let Some(branch) = &branch {
                super::placement::local_branch_commit(path, branch.clone()).await?
            } else if eligible {
                committed_base(context, &ticket.project_id).await?
            } else {
                return Err(TicketError::TakeoffBranchMissing);
            };
            StageTakeoffRecord {
                branch,
                commit: Some(commit),
                overridden: false,
            }
        } else {
            let previous = ticket
                .entries
                .iter()
                .find(|previous| previous.stage_number + 1 == entry.stage_number)
                .ok_or(TicketError::LandingRequired)?;
            let commit = previous
                .landed_commit()
                .ok_or(TicketError::LandingRequired)?
                .to_owned();
            let branch = ["yach/", ticket.id.0.as_str(), "/", &previous.stage_number.to_string()].concat();
            StageTakeoffRecord {
                branch: Some(branch),
                commit: Some(commit),
                overridden: false,
            }
        };
        selected = Some(record);
        selected_root = Some(root);
    }
    let recorded_takeoff = selected
        .as_ref()
        .filter(|record| eligible || returning || record.overridden);
    if let Some(executor) = placement {
        return launch_remote(
            config_dir,
            context,
            project_service.as_ref(),
            &ticket,
            entry,
            RemotePlacement {
                placement: (executor, base_commit),
                takeoff: selected.as_ref(),
                recorded_takeoff,
                expected_takeoff: expected_takeoff.as_ref(),
            },
        )
        .await
        .map(|(stage, flow_id, execution_id)| (stage, StageLaunch::Execution { flow_id, execution_id }));
    }
    let child = entry.definition.child();
    let previous_unlanded = if reopen_source.is_none() && entry.stage_number > 1 {
        let previous = ticket
            .entries
            .iter()
            .find(|previous| previous.stage_number == entry.stage_number - 1)
            .ok_or(TicketError::LandingRequired)?;
        // Nothing lands from a user-workspace stage; the next stage starts from the project.
        if previous.definition.user_workspace() {
            if !matches!(
                previous.status,
                EntryStatus::Finished {
                    outcome: FinishedStage::Completed | FinishedStage::OverrideSettled
                }
            ) {
                return Err(TicketError::LandingRequired);
            }
            true
        } else {
            false
        }
    } else {
        false
    };
    let user_workspace = entry.definition.user_workspace();
    let explicit_source = override_record.is_some() || returned.is_some() || returning;
    let refreshed_source = retrying
        && eligible
        && entry.child_flow_id.is_some()
        && expected_takeoff
            .as_ref()
            .is_some_and(|record| record.branch.is_some());
    let use_selected = explicit_source
        || refreshed_source
        || (entry.stage_number == 1 && reopen_source.is_none())
        || previous_unlanded;
    let workspace_source =
        if let (Some(record), Some(root)) = (selected.as_ref().filter(|_| use_selected), selected_root) {
            WorkspaceIntentSource::GitCommit {
                root,
                commit_id: record.commit.clone().ok_or(TicketError::LandingRequired)?,
            }
        } else if let Some((root, commit_id)) = reopen_source.filter(|_| !user_workspace) {
            WorkspaceIntentSource::GitCommit {
                root: HandedOverProjectRoot::new(Path::new(&root))
                    .map_err(|error| TicketError::ProjectValidation(Box::new(error.into())))?,
                commit_id,
            }
        } else if user_workspace || entry.stage_number == 1 || previous_unlanded {
            let project = dispatch_get_project(
                context,
                GetProjectInput {
                    project_id: ticket.project_id.0.clone(),
                },
            )
            .await
            .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?
            .project;
            let root = HandedOverProjectRoot::new(
                project
                    .local_root()
                    .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?,
            )
            .map_err(|error| TicketError::ProjectValidation(Box::new(error.into())))?;
            if user_workspace {
                WorkspaceIntentSource::UserFolder { root }
            } else {
                WorkspaceIntentSource::Project { root }
            }
        } else {
            let previous = ticket
                .entries
                .iter()
                .find(|previous| previous.stage_number == entry.stage_number - 1)
                .ok_or(TicketError::LandingRequired)?;
            if !matches!(
                previous.status,
                EntryStatus::Finished {
                    outcome: FinishedStage::Completed | FinishedStage::OverrideSettled
                }
            ) {
                return Err(TicketError::LandingRequired);
            }
            let flow_id = previous.child_flow_id.ok_or(TicketError::LandingRequired)?;
            let execution_id = previous.execution_id.ok_or(TicketError::LandingRequired)?;
            let landing = project_service
                .read_stage_landing(ReadStageLandingInput { flow_id, execution_id })
                .await
                .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?
                .state;
            if !matches!(landing, ProjectLandingState::Landed { landing } if landing.work.is_some()) {
                return Err(TicketError::LandingRequired);
            }
            WorkspaceIntentSource::RecordedLanding { flow_id, execution_id }
        };
    if !user_workspace {
        require_setup_approved(context, &ticket.project_id).await?;
    }
    let session_name =
        ticket.stage_session_name(&project_name(context, &ticket.project_id.0).await?, entry.stage_number);
    let checked_ms = began.elapsed().as_millis() as u64;
    let flow_id = prepare_child(
        config_dir,
        context,
        project_service,
        ChildPreparation {
            session_name,
            project_id: ticket.project_id.0,
            stage: stage.clone(),
            source: child,
            workspace_source,
            existing_flow_id: entry.child_flow_id,
            definition: &entry.definition,
            takeoff: recorded_takeoff,
            expected_takeoff: expected_takeoff.as_ref(),
        },
        &broadcasts,
    )
    .await?;
    let prepared_ms = began.elapsed().as_millis() as u64;
    let execution_id = start_child(context, flow_id).await?;
    tracing::debug!(
        ticket_id = %stage.ticket_id.0,
        checked_ms,
        prepared_ms,
        started_ms = began.elapsed().as_millis() as u64,
        "Ticket phase launch finished"
    );
    Ok((stage, StageLaunch::Execution { flow_id, execution_id }))
}

/// A manifest has one interactive configuration; reject graphs that need more than one.
fn delegated_interactive_config(
    flow: &aves::flow::FlowDefinition,
) -> Result<Option<super::types::InteractiveConfig>, TicketError> {
    let mut pending = vec![&flow.graph.root];
    let mut found = None;
    while let Some(graph) = pending.pop() {
        match graph {
            GraphNode::AlwaysSucceed { child } => pending.push(child),
            GraphNode::Sequence { children }
            | GraphNode::Selector { children }
            | GraphNode::Fallback { children }
            | GraphNode::Parallel { children, .. } => pending.extend(children),
            GraphNode::Leaf { node } if node.node_kind.as_str() == "YachInteractiveSession" => {
                if found.is_some() {
                    return Err(TicketError::LaunchAmbiguous);
                }
                found = Some(serde_json::from_value(node.configuration.clone())?);
            }
            GraphNode::Leaf { .. } => {}
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use crate::project::workspace::{HandedOverProjectRoot, WorkspaceIntentSource};
    use crate::project::{Project, ProjectMachineKind};
    use crate::ticket::types::{ChildSource, SequenceDefinition, StageIdentity};
    use crate::ticket::{ProjectId, Ticket, TicketId, TicketState};
    use crate::user::SavedResponse;
    use aves::flow::FlowId;

    use uuid::Uuid;

    use super::{interactive_prompt, response_message, select_prompt, workspace_intent};

    #[test]
    fn publication_marker_uses_entry_number_and_excludes_remote_and_user_folders() {
        let dir = tempfile::tempdir().unwrap();
        let root = HandedOverProjectRoot::new(dir.path()).unwrap();
        let flow = FlowId(Uuid::new_v4());
        let child = ChildSource::Referenced { flow_id: flow };
        let definition = SequenceDefinition::Publication {
            child: Box::new(child.clone()),
            name: None,
        };
        let stage = StageIdentity {
            ticket_id: TicketId("ticket-id".into()),
            stage_number: 4,
        };
        let intent =
            |source, identity| workspace_intent(ProjectId("p".into()), &child, source, flow, &definition, identity);
        assert_eq!(
            intent(WorkspaceIntentSource::Project { root: root.clone() }, Some(&stage))
                .phase_branch
                .as_deref(),
            Some("yach/ticket-id/4")
        );
        assert_eq!(
            intent(WorkspaceIntentSource::UserFolder { root }, Some(&stage)).phase_branch,
            None
        );
        assert_eq!(
            intent(
                WorkspaceIntentSource::TransferCommit {
                    commit_id: "commit".into()
                },
                None
            )
            .phase_branch,
            None
        );
    }

    fn ticket(instruction: Option<&str>) -> Ticket {
        Ticket {
            creation_key: None,
            just_do_it: false,
            id: TicketId("ticket-1".into()),
            project_id: ProjectId("project-1".into()),
            title: "Ticket title".into(),
            work_instruction: instruction.map(str::to_owned),
            tags: vec![],
            state: TicketState::Active,
            current_stage: 1,
            entries: vec![],
            closed_at: None,
        }
    }

    fn project() -> Project {
        Project {
            id: "project-1".into(),
            name: "Project name".into(),
            local_binding: None,
            created_at: 123,
            machine_kind: ProjectMachineKind::UserRepository,
            build_log_dir: None,
            archived: false,
        }
    }

    fn response(id: Uuid, message: &str) -> SavedResponse {
        SavedResponse {
            id,
            name: "name".into(),
            message: message.into(),
            description: None,
            source_session: None,
            created_at: 0,
            updated_at: 0,
        }
    }

    #[test]
    fn local_first_turn_covers_response_instruction_and_missing_response() {
        use crate::project::{Project, ProjectMachineKind};
        use crate::ticket::{ProjectId, Ticket, TicketId, TicketState};

        let project = Project {
            id: "p".into(),
            name: "Project".into(),
            local_binding: None,
            created_at: 1,
            machine_kind: ProjectMachineKind::UserRepository,
            build_log_dir: None,
            archived: false,
        };
        let mut ticket = Ticket {
            creation_key: None,
            just_do_it: false,
            id: TicketId("t".into()),
            project_id: ProjectId("p".into()),
            title: "Ticket".into(),
            work_instruction: Some("  {{ticket.name}}  ".into()),
            tags: vec![],
            state: TicketState::Active,
            current_stage: 0,
            entries: vec![],
            closed_at: None,
        };
        assert_eq!(
            super::interactive_prompt(Some("Hi {{project.name}}"), &ticket, &project).as_deref(),
            Some("Hi Project\n\n  {{ticket.name}}  ")
        );
        assert_eq!(
            super::interactive_prompt(None, &ticket, &project).as_deref(),
            Some("  {{ticket.name}}  ")
        );
        ticket.work_instruction = None;
        assert_eq!(
            super::interactive_prompt(Some("Hi {{ticket.name}}"), &ticket, &project).as_deref(),
            Some("Hi Ticket")
        );
        assert_eq!(super::interactive_prompt(None, &ticket, &project), None);
        ticket.work_instruction = Some(" \n".into());
        assert_eq!(super::interactive_prompt(Some("\t"), &ticket, &project), None);
    }

    #[test]
    fn missing_or_deleted_response_is_not_selected() {
        let id = Uuid::new_v4();
        let response = SavedResponse {
            id,
            name: "name".into(),
            message: "message".into(),
            description: None,
            source_session: None,
            created_at: 0,
            updated_at: 0,
        };
        assert_eq!(
            super::response_message(id, vec![response.clone()]).as_deref(),
            Some("message")
        );
        assert_eq!(super::response_message(Uuid::new_v4(), vec![response]), None);
        assert_eq!(super::response_message(id, vec![]), None);
    }

    #[test]
    fn remote_prompt_composes_response_and_verbatim_instruction() {
        let project = project();
        assert_eq!(
            interactive_prompt(Some("Hello {{project.name}}"), &ticket(None), &project).as_deref(),
            Some("Hello Project name")
        );
        assert_eq!(
            interactive_prompt(None, &ticket(Some("  {{ticket.name}}  ")), &project).as_deref(),
            Some("  {{ticket.name}}  ")
        );
        assert_eq!(
            interactive_prompt(Some("Hello {{ticket.name}}"), &ticket(Some(" instruction ")), &project).as_deref(),
            Some("Hello Ticket title\n\n instruction ")
        );
        assert_eq!(interactive_prompt(None, &ticket(Some(" \n")), &project), None);
    }

    #[test]
    fn missing_or_deleted_response_leaves_instruction_alone() {
        let id = Uuid::from_u128(1);
        let other = Uuid::from_u128(2);
        for responses in [vec![], vec![response(other, "different response")]] {
            let response = response_message(id, responses);
            assert_eq!(response, None);
            assert_eq!(
                interactive_prompt(response.as_deref(), &ticket(Some("instruction")), &project()).as_deref(),
                Some("instruction")
            );
        }
    }

    #[test]
    fn retry_reuses_frozen_prompt_even_after_response_changes() {
        use std::cell::Cell;

        let id = Uuid::from_u128(1);
        let initial = response_message(id, vec![response(id, "original")]);
        let frozen = select_prompt(None, || {
            interactive_prompt(initial.as_deref(), &ticket(Some("work")), &project())
        });
        assert_eq!(frozen.as_deref(), Some("original\n\nwork"));
        let edited = response_message(id, vec![response(id, "edited")]);
        let recomputed = Cell::new(false);
        let retry = select_prompt(Some(frozen), || {
            recomputed.set(true);
            interactive_prompt(edited.as_deref(), &ticket(Some("work")), &project())
        });
        assert_eq!(retry.as_deref(), Some("original\n\nwork"));
        assert!(!recomputed.get());
        assert_eq!(select_prompt(Some(None), || Some("changed".into())), None);
    }
}
