use std::path::Path;
use std::sync::Arc;

use aves::bus::BusRpcContext;
use aves::flow::{
    CreateFlowInput, FlowError, FlowExecutionDetail, FlowExecutionId, FlowExecutionStatus, FlowId,
    GetExecutionDetailInput, GetFlowInput, ListActiveExecutionsInput, ListTerminalExecutionsInput, StartInput,
    dispatch_create_flow, dispatch_get_execution_detail, dispatch_get_flow, dispatch_list_active_executions,
    dispatch_list_terminal_executions, dispatch_start,
};
use aves::utils::database::connect_database;
use tokio::sync::mpsc;
use uuid::Uuid;

use super::storage_error::TicketStorageError;
use crate::project::workspace::{
    HandedOverProjectRoot, WorkspaceAgentIdentity, WorkspaceCancelMode, WorkspaceIntentSource,
};
use crate::project::{
    GetProjectInput, ProjectLandingState, ProjectSudoService, ProjectWorkspaceIntent, ReadStageLandingInput,
    SaveWorkspaceIntentInput, dispatch_get_project,
};
use crate::utils::database::open_local_db;

use super::capabilities::{CapabilityStore, CapabilitySubject};
use super::compose::compose_child;
use super::domain::TicketSudoService;
use super::messages::{AttachProjectCapabilitiesInput, TicketBroadcast};
use super::types::{
    ChildSource, EntryStatus, FinishedStage, LaunchFailure, ProjectId, SequenceDefinition, StageIdentity, Ticket,
    TicketError, TicketState,
};

const CLAIM_STAGE_LAUNCH: &str = include_str!("queries/claim_stage_launch.sql");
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

/// The authoritative outcome of looking up a single-run child flow.
pub(super) enum LaunchRecovery {
    Active(FlowExecutionDetail),
    Terminal(FlowExecutionDetail),
    Absent,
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
    permission_set_ids: Vec<String>,
    existing_flow_id: Option<FlowId>,
    definition: &'a SequenceDefinition,
}

/// Persist the stage's unique flow identity before creating its immutable child.
async fn prepare_child(
    config_dir: &Path,
    context: &BusRpcContext,
    project: Arc<dyn ProjectSudoService>,
    tickets: Arc<dyn TicketSudoService>,
    input: ChildPreparation<'_>,
    broadcasts: &mpsc::Sender<TicketBroadcast>,
) -> Result<FlowId, TicketError> {
    let ChildPreparation {
        project_id,
        stage,
        source,
        workspace_source,
        permission_set_ids,
        existing_flow_id,
        definition,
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
    }

    match dispatch_get_flow(context, GetFlowInput { flow_id }).await {
        Ok(_) => {}
        Err(FlowError::DefinitionNotFound) => {
            tickets
                .attach_project_capabilities(AttachProjectCapabilitiesInput {
                    project_id: project_id.clone(),
                    flow_id,
                    permission_set_ids: permission_set_ids.clone(),
                })
                .await?;
            let store = CapabilityStore {
                config_dir: config_dir.to_owned(),
                bus_requests: context.clone(),
            };
            let flow = compose_child(context, source, flow_id, &stage, &store, &project_id).await?;
            dispatch_create_flow(context, CreateFlowInput { flow })
                .await
                .map_err(TicketStorageError::from)?;
        }
        Err(error) => return Err(TicketStorageError::from(error).into()),
    }
    let agent_identity = match source {
        ChildSource::Agent { config } => Some(WorkspaceAgentIdentity {
            provider: config.provider.clone(),
            agent: config.agent.clone(),
        }),
        _ => None,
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
        _ => None,
    };
    project
        .save_workspace_intent(SaveWorkspaceIntentInput {
            intent: ProjectWorkspaceIntent {
                flow_id,
                project_id: Some(ProjectId(project_id)),
                source: workspace_source,
                scope: None,
                agent_identity,
                team,
                cancel_mode: WorkspaceCancelMode::Discard,
            },
        })
        .await
        .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?;
    Ok(flow_id)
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
        Err(error) => match recover_child(context, flow_id).await? {
            LaunchRecovery::Active(detail) | LaunchRecovery::Terminal(detail) => Ok(detail.execution.execution_id),
            LaunchRecovery::Absent => Err(TicketError::StartFailed(Box::new(error))),
        },
    }
}

/// Persist a stable failure category without flattening the original returned error.
pub(super) async fn record_failure(
    config_dir: &Path,
    stage: &StageIdentity,
    error: &TicketError,
) -> Result<(), TicketError> {
    let failure = match error {
        TicketError::StartFailed(_) => LaunchFailure::StartRejected,
        TicketError::Session(_) => LaunchFailure::FlowOperation,
        TicketError::ProjectValidation(_) | TicketError::ProjectNotFound => LaunchFailure::Workspace,
        TicketError::LandingRequired => LaunchFailure::LandingUnavailable,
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
    project: Arc<dyn ProjectSudoService>,
    service: Arc<dyn TicketSudoService>,
    sender: mpsc::Sender<super::completion::SequenceEvent>,
    broadcasts: mpsc::Sender<TicketBroadcast>,
    missing: MissingChild,
) -> Result<(StageIdentity, FlowId, FlowExecutionId), TicketError> {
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
            return Ok((stage, flow_id, execution_id));
        }
        LaunchRecovery::Terminal(detail) => {
            if detail.execution.execution_id != execution_id {
                return Err(TicketError::LaunchAmbiguous);
            }
            super::completion::record_snapshot(config_dir, &sender, detail.execution, true).await?;
            return Ok((stage, flow_id, execution_id));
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
    launch_current(config_dir, context, project, service, ticket, broadcasts).await
}

/// Prepare and start the current stage outside the Ticket actor mailbox.
pub(super) async fn launch_current(
    config_dir: &Path,
    context: &BusRpcContext,
    project_service: Arc<dyn ProjectSudoService>,
    tickets: Arc<dyn TicketSudoService>,
    ticket: Ticket,
    broadcasts: mpsc::Sender<TicketBroadcast>,
) -> Result<(StageIdentity, FlowId, FlowExecutionId), TicketError> {
    if ticket.state != TicketState::Active {
        return Err(TicketError::StageNumberInvalid);
    }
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
    let stage = StageIdentity {
        ticket_id: ticket.id.clone(),
        stage_number: entry.stage_number,
    };
    if let (Some(flow_id), Some(execution_id)) = (entry.child_flow_id, entry.execution_id) {
        if entry.status != EntryStatus::Running {
            return Err(TicketError::StageNumberInvalid);
        }
        return Ok((stage, flow_id, execution_id));
    }
    if entry.status != EntryStatus::Upcoming {
        return Err(TicketError::StageNumberInvalid);
    }
    if let Some(flow_id) = entry.child_flow_id {
        match recover_child(context, flow_id).await? {
            LaunchRecovery::Active(detail) | LaunchRecovery::Terminal(detail) => {
                return Ok((stage, flow_id, detail.execution.execution_id));
            }
            LaunchRecovery::Absent => {}
        }
    }
    let (child, permission_set_ids) = match &entry.definition {
        SequenceDefinition::Stage { stage } => (&stage.child, stage.permission_set_ids.clone()),
        SequenceDefinition::Publication { child } => (child, Vec::new()),
    };
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(GET_REOPEN_SOURCE, (ticket.id.0.as_str(), i64::from(entry.stage_number)))
        .await?;
    let reopen_source = if let Some(row) = rows.next().await? {
        Some((row.get::<String>(0)?, row.get::<String>(1)?))
    } else {
        None
    };
    drop(rows);
    let workspace_source = if let Some((root, commit_id)) = reopen_source {
        WorkspaceIntentSource::GitCommit {
            root: HandedOverProjectRoot::new(Path::new(&root))
                .map_err(|error| TicketError::ProjectValidation(Box::new(error.into())))?,
            commit_id,
        }
    } else if entry.stage_number == 1 {
        let project = dispatch_get_project(
            context,
            GetProjectInput {
                project_id: ticket.project_id.0.clone(),
            },
        )
        .await
        .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?
        .project;
        let root = HandedOverProjectRoot::new(Path::new(&project.root_path))
            .map_err(|error| TicketError::ProjectValidation(Box::new(error.into())))?;
        WorkspaceIntentSource::Project { root }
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
    let flow_id = prepare_child(
        config_dir,
        context,
        project_service,
        tickets,
        ChildPreparation {
            project_id: ticket.project_id.0,
            stage: stage.clone(),
            source: child,
            workspace_source,
            permission_set_ids,
            existing_flow_id: entry.child_flow_id,
            definition: &entry.definition,
        },
        &broadcasts,
    )
    .await?;
    let execution_id = start_child(context, flow_id).await?;
    Ok((stage, flow_id, execution_id))
}
