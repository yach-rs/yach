use std::path::Path;
use std::sync::Arc;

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
    EnsureMode, EnsureSonyaScopeSessionInput, GetProjectInput, LaunchDelegatedStageInput, ListWorkspaceSetupInput,
    ProjectError, ProjectLandingState, ProjectSudoService, ProjectWorkspaceIntent, ReadStageLandingInput,
    SaveWorkspaceIntentInput, SonyaScope, WorkspaceError, dispatch_ensure_sonya_scope_session, dispatch_get_project,
    dispatch_list_workspace_setup,
};
use crate::utils::database::open_local_db;

use super::capabilities::{CapabilityStore, CapabilitySubject};
use super::compose::{ChildNames, compose_child_with_instruction};
use super::domain::TicketSudoService;
use super::interactive_node::project_name;
use super::messages::{AttachProjectCapabilitiesInput, TicketBroadcast};
use super::placement::{committed_base, read_placement};
use super::session_tooling::{compose, compose_project_chat_tooling};
use super::shape::read_ticket;
use super::types::{
    ChildSource, EntryStatus, FinishedStage, LaunchFailure, ProjectId, SequenceDefinition, StageIdentity, StageLaunch,
    Ticket, TicketEntry, TicketError, TicketState,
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
const MARK_CONVERSATION_RUNNING: &str = include_str!("queries/mark_conversation_running.sql");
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
    permission_set_ids: Vec<String>,
    existing_flow_id: Option<FlowId>,
    definition: &'a SequenceDefinition,
    session_name: String,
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
        session_name,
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
                &store,
                (&project_id, ticket.work_instruction.as_deref()),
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
            intent: workspace_intent(ProjectId(project_id), source, workspace_source, flow_id, definition),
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
) -> ProjectWorkspaceIntent {
    let agent_identity = match source {
        ChildSource::Agent { config } => Some(WorkspaceAgentIdentity {
            provider: config.provider.clone(),
            agent: config.agent.clone(),
        }),
        ChildSource::Interactive { .. }
        | ChildSource::Conversation { .. }
        | ChildSource::Referenced { .. }
        | ChildSource::Pinned { .. } => None,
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
        ChildSource::Agent { .. }
        | ChildSource::Conversation { .. }
        | ChildSource::Referenced { .. }
        | ChildSource::Pinned { .. } => None,
    };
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
        SequenceDefinition::Publication { child, .. } => child,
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

/// Refuse before claiming the stage while any workspace setup command awaits the user's approval, so the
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
    if commands.iter().any(|command| !command.approved) {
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
    (project, gate, discuss): LaunchServices,
    service: Arc<dyn TicketSudoService>,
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
    launch_current(
        config_dir,
        context,
        (project, gate, discuss),
        service,
        ticket,
        broadcasts,
    )
    .await
}

/// Claim and dispatch the frozen remote stage.
async fn launch_remote(
    config_dir: &Path,
    context: &BusRpcContext,
    project_service: &dyn ProjectSudoService,
    tickets: &dyn TicketSudoService,
    ticket: &Ticket,
    entry: &TicketEntry,
    placement: (MachineIssuerId, Option<String>),
) -> Result<(StageIdentity, FlowId, FlowExecutionId), TicketError> {
    if matches!(&entry.definition, SequenceDefinition::Stage { stage } if matches!(stage.child, ChildSource::Conversation { .. }))
    {
        return Err(TicketError::ConversationPlacementLocalOnly);
    }
    if entry.definition.user_workspace() {
        return Err(TicketError::UserWorkspaceLocalOnly);
    }
    if ticket.work_instruction.is_some()
        && matches!(&entry.definition, SequenceDefinition::Stage { stage } if matches!(stage.child, ChildSource::Interactive { .. }))
    {
        return Err(TicketError::InteractiveInstructionLocalOnly);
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
            let base_commit = committed_base(context, &ticket.project_id).await?;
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
        let (child, permissions) = match &entry.definition {
            SequenceDefinition::Stage { stage } => (&stage.child, stage.permission_set_ids.clone()),
            SequenceDefinition::Publication { child, .. } => (child, Vec::new()),
        };
        let session_name =
            ticket.stage_session_name(&project_name(context, &ticket.project_id.0).await?, entry.stage_number);
        let flow = match dispatch_get_flow(context, GetFlowInput { flow_id }).await {
            Ok(output) => output.flow,
            Err(FlowError::DefinitionNotFound) => {
                tickets
                    .attach_project_capabilities(AttachProjectCapabilitiesInput {
                        project_id: ticket.project_id.0.clone(),
                        flow_id,
                        permission_set_ids: permissions,
                    })
                    .await?;
                let store = CapabilityStore {
                    config_dir: config_dir.to_owned(),
                    bus_requests: context.clone(),
                };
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
                    &store,
                    (&ticket.project_id.0, ticket.work_instruction.as_deref()),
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
        let (interactive_launch, interactive_subject) = if let Some(record) = prior {
            (record.manifest.interactive_launch, record.manifest.interactive_subject)
        } else if let Some(config) = delegated_interactive_config(&flow)? {
            let store = CapabilityStore {
                config_dir: config_dir.to_owned(),
                bus_requests: context.clone(),
            };
            (
                compose(
                    &store,
                    &ticket.project_id.0,
                    flow_id,
                    config.subject.as_ref(),
                    &config.tooling,
                )
                .await?,
                config.subject.clone(),
            )
        } else {
            (None, None)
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

/// Prepare and start the current stage outside the Ticket actor mailbox.
pub(super) async fn launch_current(
    config_dir: &Path,
    context: &BusRpcContext,
    (project_service, gate, discuss): LaunchServices,
    tickets: Arc<dyn TicketSudoService>,
    ticket: Ticket,
    broadcasts: mpsc::Sender<TicketBroadcast>,
) -> Result<(StageIdentity, StageLaunch), TicketError> {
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
    if let SequenceDefinition::Stage { stage: definition } = &entry.definition
        && let ChildSource::Conversation { config } = &definition.child
    {
        if !matches!(entry.status, EntryStatus::Upcoming | EntryStatus::Running)
            || entry.child_flow_id.is_some()
            || entry.execution_id.is_some()
        {
            return Err(TicketError::StageNumberInvalid);
        }
        let (placement, _) = read_placement(config_dir, &ticket.id, entry.stage_number).await?;
        if placement.is_some() {
            return Err(TicketError::ConversationPlacementLocalOnly);
        }
        let tooling = compose_project_chat_tooling(
            config_dir,
            context,
            &ticket.project_id.0,
            config.subject.as_ref(),
            &config.tooling,
        )
        .await?
        .unwrap_or_default();
        let ensured = dispatch_ensure_sonya_scope_session(
            context,
            EnsureSonyaScopeSessionInput {
                scope: SonyaScope::Ticket {
                    ticket_id: ticket.id.clone(),
                },
                mode: EnsureMode::Launch,
                provider: config.provider.clone(),
                tooling,
            },
        )
        .await
        .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?;
        if !ensured.deferred && ticket.work_instruction.is_some() {
            if let Some(discuss) = discuss.as_deref() {
                if let Err(error) = super::interactive_node::deliver_conversation_instruction(
                    context,
                    discuss,
                    config_dir,
                    &ticket.id,
                    ensured.session_id,
                )
                .await
                {
                    tracing::warn!(%error, "Conversation instruction delivery failed");
                }
            } else {
                tracing::warn!("Conversation instruction delivery deferred: discuss service unavailable");
            }
        }
        super::approve::ensure_conversation_gate(gate.as_ref(), &ticket, entry).await?;
        let database = open_local_db(config_dir).await?;
        let connection = connect_database(&database).await?;
        let definition = serde_json::to_string(&entry.definition)?;
        if connection
            .execute(
                MARK_CONVERSATION_RUNNING,
                (ticket.id.0.as_str(), i64::from(entry.stage_number), definition.as_str()),
            )
            .await?
            != 1
        {
            return Err(TicketError::StageNumberInvalid);
        }
        return Ok((
            stage,
            StageLaunch::Conversation {
                session_id: ensured.session_id,
            },
        ));
    }
    if let (Some(flow_id), Some(execution_id)) = (entry.child_flow_id, entry.execution_id) {
        if entry.status != EntryStatus::Running {
            return Err(TicketError::StageNumberInvalid);
        }
        return Ok((stage, StageLaunch::Execution { flow_id, execution_id }));
    }
    if entry.status != EntryStatus::Upcoming {
        return Err(TicketError::StageNumberInvalid);
    }
    let (placement, base_commit) = read_placement(config_dir, &ticket.id, entry.stage_number).await?;
    if let Some(executor) = placement {
        return launch_remote(
            config_dir,
            context,
            project_service.as_ref(),
            tickets.as_ref(),
            &ticket,
            entry,
            (executor, base_commit),
        )
        .await
        .map(|(stage, flow_id, execution_id)| (stage, StageLaunch::Execution { flow_id, execution_id }));
    }
    if let Some(flow_id) = entry.child_flow_id {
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
    let (child, permission_set_ids) = match &entry.definition {
        SequenceDefinition::Stage { stage } => (&stage.child, stage.permission_set_ids.clone()),
        SequenceDefinition::Publication { child, .. } => (child, Vec::new()),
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
    let previous_conversation = if reopen_source.is_none() && entry.stage_number > 1 {
        let previous = ticket
            .entries
            .iter()
            .find(|previous| previous.stage_number == entry.stage_number - 1)
            .ok_or(TicketError::LandingRequired)?;
        // Nothing lands from a conversation or a user-workspace stage; the next stage starts from the project.
        if previous.definition.user_workspace()
            || matches!(&previous.definition, SequenceDefinition::Stage { stage } if matches!(stage.child, ChildSource::Conversation { .. }))
        {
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
    let workspace_source = if let Some((root, commit_id)) = reopen_source.filter(|_| !user_workspace) {
        WorkspaceIntentSource::GitCommit {
            root: HandedOverProjectRoot::new(Path::new(&root))
                .map_err(|error| TicketError::ProjectValidation(Box::new(error.into())))?,
            commit_id,
        }
    } else if user_workspace || entry.stage_number == 1 || previous_conversation {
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
    if !user_workspace && entry.child_flow_id.is_none() {
        require_setup_approved(context, &ticket.project_id).await?;
    }
    let session_name =
        ticket.stage_session_name(&project_name(context, &ticket.project_id.0).await?, entry.stage_number);
    let flow_id = prepare_child(
        config_dir,
        context,
        project_service,
        tickets,
        ChildPreparation {
            session_name,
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
