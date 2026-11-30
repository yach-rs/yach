//! Commit-message preparation for managed stage landings.

use std::path::Path;

use aves::bus::BusRpcContext;
use aves::flow::{
    AbortInput, AgentNodeConfig, CreateFlowInput, FlowError, FlowExecutionId, FlowExecutionStatus, FlowId,
    GetExecutionDetailInput, GetFlowInput, ListActiveExecutionsInput, NodeExecutionId, NodeExecutionStatus,
    RuntimeConstraints, dispatch_abort, dispatch_create_flow, dispatch_get_execution_detail, dispatch_get_flow,
    dispatch_list_active_executions,
};
use aves::utils::database::connect_database;
use tokio::sync::mpsc;
use turso::Connection;
use uuid::Uuid;

use crate::project::workspace::{
    ReviewParent, WorkspaceAgentIdentity, WorkspaceCancelMode, WorkspaceIntentSource, WorkspaceOwner,
    WorkspaceOwnerKind,
};
use crate::project::{
    GetCommitInstructionsInput, PrepareStageReviewWorkspaceInput, ProjectSudoService, ProjectWorkspaceIntent,
    SaveWorkspaceIntentInput, StageReviewWorkspace, dispatch_get_commit_instructions,
};
use crate::utils::database::open_local_db;

use super::actor::Actor;
use super::messages::TicketBroadcast;
use super::queries::{COMMIT_MESSAGE_CANDIDATES, COMMIT_MESSAGE_RECORD};
use super::storage_error::TicketStorageError;
use super::types::{ChildSource, CommitMessageState, SequenceDefinition, TicketError, TicketId, TicketState};

const FENCE: &str = include_str!("queries/commit_message_fence.sql");
const CLAIM: &str = include_str!("queries/commit_message_claim.sql");
const FLOW: &str = include_str!("queries/commit_message_flow.sql");
const EXECUTION: &str = include_str!("queries/commit_message_execution.sql");
const FAILED: &str = include_str!("queries/commit_message_failed.sql");
static PREPARATION_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Admit or recover the unique preparation borrower for the current stage execution.
/// A start after quiescence lists the flow is aborted by the post-start fence check.
pub(super) async fn admit_preparation(
    config_dir: &Path,
    ctx: &BusRpcContext,
    project: &dyn ProjectSudoService,
    ticket_id: &TicketId,
    stage_number: u32,
    execution_id: FlowExecutionId,
) -> Result<(), TicketError> {
    let _guard = PREPARATION_LOCK.lock().await;
    let ticket = super::shape::read_ticket(config_dir, ticket_id, &Default::default()).await?;
    if ticket.state != TicketState::Active || ticket.current_stage != stage_number {
        return Ok(());
    }
    let Some(entry) = ticket
        .entries
        .iter()
        .find(|entry| entry.stage_number == stage_number)
    else {
        return Ok(());
    };
    let SequenceDefinition::Stage { stage } = &entry.definition else {
        return Ok(());
    };
    if entry.definition.user_workspace() || entry.execution_id != Some(execution_id) {
        return Ok(());
    }
    let Some(parent_flow) = entry.child_flow_id else {
        return Ok(());
    };
    let project_instructions = dispatch_get_commit_instructions(
        ctx,
        GetCommitInstructionsInput {
            project_id: ticket.project_id.0.clone(),
        },
    )
    .await
    .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?
    .instructions
    .text;
    let preparation = stage.commit_preparation.as_deref();
    let Some(prompt) = super::prompts::commit_message_prompt(
        &ticket_id.0, stage_number,
        preparation.map(|config| config.instructions.as_str()), project_instructions.as_deref(),
    ) else {
        return Ok(());
    };
    let db = open_local_db(config_dir).await?;
    let conn = connect_database(&db).await?;
    let execution = execution_id.to_string();
    let key = (ticket_id.0.as_str(), i64::from(stage_number), execution.as_str());
    let mut rows = conn.query(FLOW, key).await?;
    let current = match rows.next().await? {
        Some(row) => Some((row.get::<String>(0)?, row.get::<i64>(1)?, row.get::<Option<String>>(2)?)),
        None => None,
    };
    drop(rows);
    let flow_id = match current {
        Some((_, fenced, _)) if fenced != 0 => return Ok(()),
        Some((state, _, _)) if state == "ready" => return Ok(()),
        Some((state, _, Some(flow))) if state == "preparing" => {
            FlowId(Uuid::parse_str(&flow).map_err(|_| TicketError::LaunchAmbiguous)?)
        }
        _ => {
            let flow = FlowId(Uuid::new_v4());
            if conn
                .execute(CLAIM, (key.0, key.1, key.2, flow.to_string()))
                .await?
                != 1
            {
                return Ok(());
            }
            flow
        }
    };
    match super::launch::recover_child(ctx, flow_id).await? {
        super::launch::LaunchRecovery::Active(detail) => {
            conn.execute(
                EXECUTION,
                (
                    key.0,
                    key.1,
                    key.2,
                    flow_id.to_string(),
                    detail.execution.execution_id.to_string(),
                ),
            )
            .await?;
            return Ok(());
        }
        super::launch::LaunchRecovery::Terminal(_) => {
            conn.execute(FAILED, (key.0, key.1, key.2, flow_id.to_string()))
                .await?;
            return Ok(());
        }
        super::launch::LaunchRecovery::Absent => {}
    }
    let workspace = super::interactive_node::prepare_review_workspace(
        project,
        PrepareStageReviewWorkspaceInput {
            project_id: ticket.project_id.0.clone(),
            ticket_id: ticket_id.0.clone(),
            stage_number,
            flow_id: parent_flow,
            execution_id,
        },
    )
    .await?;
    let StageReviewWorkspace::Ready { root_id, .. } = workspace else {
        return Ok(());
    };
    let preferred = match &stage.child {
        ChildSource::Agent { config } => Some(config.provider.clone()),
        ChildSource::Interactive { config } => Some(config.provider.clone()),
        _ => None,
    };
    let (provider, agent, config_overrides) = match preparation.and_then(|config| config.provider.as_ref()) {
        Some(config) => (config.provider.clone(), config.agent.clone(), config.config_overrides.clone()),
        None => (
            super::interactive_node::resolve_sonya_provider(ctx, &ticket.project_id, preferred)
                .await
                .map_err(|_| TicketError::LaunchAmbiguous)?
                .ok_or(TicketError::LaunchAmbiguous)?,
            String::new(),
            Default::default(),
        ),
    };
    project
        .save_workspace_intent(SaveWorkspaceIntentInput {
            intent: ProjectWorkspaceIntent {
                flow_id,
                project_id: Some(ticket.project_id.clone()),
                source: WorkspaceIntentSource::RecordedRoot {
                    reference: root_id.clone(),
                },
                scope: None,
                agent_identity: Some(WorkspaceAgentIdentity {
                    provider: provider.clone(),
                    agent: agent.clone(),
                }),
                team: None,
                cancel_mode: WorkspaceCancelMode::Discard,
                owner: Some(WorkspaceOwner {
                    kind: WorkspaceOwnerKind::GateReview,
                    reference: flow_id.to_string(),
                }),
                controller: None,
                review_parent: Some(ReviewParent {
                    project_id: ticket.project_id.0.clone(),
                    flow_id: parent_flow,
                    execution_id,
                    root_id,
                }),
            },
            if_absent: false,
        })
        .await
        .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?;
    match dispatch_get_flow(ctx, GetFlowInput { flow_id }).await {
        Ok(_) => {}
        Err(FlowError::DefinitionNotFound) => {
            let node = AgentNodeConfig {
                session_name: None,
                provider_name: provider,
                agent_name: agent,
                prompt,
                max_turns: None,
                max_tool_calls: None,
                max_duration_secs: None,
                config_overrides,
                launch_config: None,
                application_mcp_enabled: true,
                workspace: None,
            };
            let mut flow = super::review::agent_flow(flow_id, node, RuntimeConstraints::default())?;
            let store = super::capabilities::CapabilityStore {
                config_dir: config_dir.to_owned(),
                bus_requests: ctx.clone(),
            };
            super::compose::configure_graph_agents(&store, &ticket.project_id.0, flow_id, &mut flow.graph).await?;
            dispatch_create_flow(ctx, CreateFlowInput { flow })
                .await
                .map_err(TicketStorageError::from)?;
        }
        Err(error) => return Err(TicketStorageError::from(error).into()),
    }
    if preparation_fenced(&conn, ticket_id, stage_number, execution_id).await? {
        return Ok(());
    }
    let started = match super::launch::start_child(ctx, flow_id).await {
        Ok(started) => started,
        Err(error @ TicketError::StartFailed(_)) => {
            conn.execute(FAILED, (key.0, key.1, key.2, flow_id.to_string()))
                .await?;
            return Err(error);
        }
        Err(error) => return Err(error),
    };
    if preparation_fenced(&conn, ticket_id, stage_number, execution_id).await? {
        dispatch_abort(ctx, AbortInput { execution_id: started })
            .await
            .map_err(TicketStorageError::from)?;
        return Ok(());
    }
    conn.execute(
        EXECUTION,
        (key.0, key.1, key.2, flow_id.to_string(), started.to_string()),
    )
    .await?;
    Ok(())
}

/// Treat a missing reservation as closed to new writers.
async fn preparation_fenced(
    conn: &Connection,
    ticket: &TicketId,
    stage: u32,
    execution: FlowExecutionId,
) -> Result<bool, TicketError> {
    let mut rows = conn
        .query(FLOW, (ticket.0.as_str(), i64::from(stage), execution.to_string()))
        .await?;
    match rows.next().await? {
        Some(row) => Ok(row.get::<i64>(1)? != 0),
        None => Ok(true),
    }
}

/// Message to use for the landing snapshot, or a reason to wait.
pub(super) enum LandingMessage {
    Mechanical,
    Ready(String),
    NotReady,
}

/// Resolve the message selected for the exact stage execution.
pub(super) async fn landing_message(
    config_dir: &Path,
    _ctx: &BusRpcContext,
    ticket_id: &TicketId,
    stage_number: u32,
    execution_id: FlowExecutionId,
) -> Result<LandingMessage, TicketError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let Some(record) = super::queries::get_commit_message(&connection, ticket_id, stage_number, execution_id).await?
    else {
        return Ok(LandingMessage::Mechanical);
    };
    if record.state != CommitMessageState::Ready {
        return Ok(LandingMessage::NotReady);
    }
    let approval = super::queries::get_approval(&connection, ticket_id, stage_number).await?;
    match approval
        .and_then(|record| record.edited_commit_message)
        .or(record.message)
    {
        Some(message) => Ok(LandingMessage::Ready(message)),
        None => Ok(LandingMessage::NotReady),
    }
}

/// Close the stage's message writes and return its borrowed preparation flows.
pub(super) async fn fence_preparation(
    connection: &Connection,
    ticket_id: &TicketId,
    stage_number: u32,
) -> Result<Vec<FlowId>, TicketError> {
    let mut rows = connection
        .query(FENCE, (ticket_id.0.as_str(), i64::from(stage_number)))
        .await?;
    let mut flows = Vec::new();
    while let Some(row) = rows.next().await? {
        if let Some(flow) = row.get::<Option<String>>(0)? {
            flows.push(FlowId(
                Uuid::parse_str(&flow).map_err(|_| TicketError::LaunchAmbiguous)?,
            ));
        }
    }
    Ok(flows)
}

impl Actor {
    /// Record a session-attributed prepared message.
    pub(super) async fn record_prepared_commit_message(
        config_dir: &Path,
        context: &BusRpcContext,
        ticket_id: TicketId,
        stage_number: u32,
        message: String,
        node_execution_id: NodeExecutionId,
        broadcasts: &mpsc::Sender<TicketBroadcast>,
    ) -> Result<(), TicketError> {
        let database = open_local_db(config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(
                COMMIT_MESSAGE_CANDIDATES,
                (ticket_id.0.as_str(), i64::from(stage_number)),
            )
            .await?;
        let mut candidates = Vec::new();
        while let Some(row) = rows.next().await? {
            if candidates.len() == 32 {
                return Err(TicketError::CallerUnverified);
            }
            candidates.push((
                row.get::<String>(0)?,
                row.get::<String>(1)?,
                row.get::<Option<String>>(2)?,
            ));
        }
        drop(rows);
        let mut matched = None;
        let active = dispatch_list_active_executions(context, ListActiveExecutionsInput {})
            .await
            .map_err(TicketStorageError::from)?
            .executions;
        for (stage_execution, flow, recorded_execution) in candidates {
            let flow_id = FlowId(Uuid::parse_str(&flow).map_err(|_| TicketError::CallerUnverified)?);
            for snapshot in active.iter().filter(|snapshot| snapshot.flow_id == flow_id) {
                let execution_id = snapshot.execution_id;
                let execution = execution_id.to_string();
                if recorded_execution
                    .as_ref()
                    .is_some_and(|recorded| recorded != &execution)
                {
                    continue;
                }
                let detail = dispatch_get_execution_detail(context, GetExecutionDetailInput { execution_id })
                    .await
                    .map_err(TicketStorageError::from)?
                    .detail;
                if detail.execution.flow_id != flow_id
                    || detail.execution.execution_id != execution_id
                    || detail.execution.status != FlowExecutionStatus::Active
                {
                    continue;
                }
                let mut running = false;
                detail.flow.graph.root.for_each_leaf(&mut |node| {
                    if node.node_kind.as_str() == "AgentNode"
                        && detail.nodes.iter().any(|snapshot| {
                            snapshot.flow_node_id == node.id
                                && snapshot.node_execution_id == node_execution_id
                                && snapshot.status == NodeExecutionStatus::Running
                        })
                    {
                        running = true;
                    }
                });
                if running {
                    if matched.is_some() {
                        return Err(TicketError::CallerUnverified);
                    }
                    matched = Some((stage_execution.clone(), flow.clone(), execution));
                }
            }
        }
        let (stage_execution, flow, execution) = matched.ok_or(TicketError::CallerUnverified)?;
        record_message(
            &connection,
            &ticket_id,
            stage_number,
            PreparationIdentity {
                stage_execution,
                flow,
                execution,
            },
            message,
            broadcasts,
        )
        .await
    }
}

pub(super) struct PreparationIdentity {
    pub(super) stage_execution: String,
    pub(super) flow: String,
    pub(super) execution: String,
}

/// Persist the attributed draft before notifying ticket readers.
pub(super) async fn record_message(
    connection: &Connection,
    ticket_id: &TicketId,
    stage_number: u32,
    identity: PreparationIdentity,
    message: String,
    broadcasts: &mpsc::Sender<TicketBroadcast>,
) -> Result<(), TicketError> {
    let changed = connection
        .execute(
            COMMIT_MESSAGE_RECORD,
            (
                ticket_id.0.as_str(),
                i64::from(stage_number),
                identity.stage_execution,
                identity.flow,
                identity.execution,
                message,
            ),
        )
        .await?;
    if changed != 1 {
        return Err(TicketError::CommitMessageFenced);
    }
    let _ = broadcasts
        .send(TicketBroadcast::TicketChanged {
            ticket_id: ticket_id.clone(),
        })
        .await;
    Ok(())
}
