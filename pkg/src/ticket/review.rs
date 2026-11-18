use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use aves::bus::BusRpcContext;
use aves::flow::{
    AbortInput, AgentNodeConfig, BlackboardBinding, CreateFlowInput, FlowDefinition, FlowError, FlowExecutionDetail,
    FlowExecutionId, FlowId, GetFlowInput, GraphNode, NodeExecutionStatus, RuntimeConstraints, dispatch_abort,
    dispatch_create_flow, dispatch_get_flow,
};
use aves::utils::database::connect_database;
use corv::{CancelSessionInput, DiscussSessionId, DiscussStreamingService};
use serde::Serialize;
use serde_json::{Value, json};
use turso::Connection;
use uuid::Uuid;

use crate::application_ui::labels::{session_names, ticket as labels};
use crate::gate::{
    GateError, GateEvaluation, GateIdentity, GatePolicySelection, GateSudoService, ListRolesInput,
    ReadGateProgressInput, RecordReviewVoteInput, RoleScope, VoteDecision, dispatch_list_roles,
    dispatch_read_gate_progress,
};
use crate::project::workspace::{
    ReviewParent, WorkspaceAgentIdentity, WorkspaceCancelMode, WorkspaceIntentSource, WorkspaceOwner,
    WorkspaceOwnerKind,
};
use crate::project::{
    PrepareStageReviewWorkspaceInput, ProjectSudoService, ProjectWorkspaceIntent, SaveWorkspaceIntentInput,
    StageReviewWorkspace,
};
use crate::utils::database::open_local_db;

use super::capabilities::CapabilityStore;
use super::compose::configure_graph_agents;
use super::compose::single_node;
use super::engine::StageRun;
use super::interactive_node::{GET_RECONCILIATION, RECONCILIATION_LOCK, prepare_review_workspace};
use super::launch::{LaunchRecovery, recover_child, start_child};
use super::read_model::{ReconciliationStatus, ReconciliationView, ReviewPurpose, ReviewStatus, ReviewStatusView};
use super::storage_error::TicketStorageError;
use super::types::TicketId;
use super::types::{Ticket, TicketError, TicketState};
use crate::gate::GateProgress;

const RESERVE_AGENT_REVIEW: &str = include_str!("queries/reserve_agent_review.sql");
const SET_AGENT_REVIEW_STATUS: &str = include_str!("queries/set_agent_review_status.sql");
const LIVE_AGENT_REVIEWS: &str = include_str!("queries/live_agent_reviews.sql");
const CLOSE_AGENT_REVIEW: &str = include_str!("queries/close_agent_review.sql");
const MARK_AGENT_REVIEW_QUIESCING: &str = include_str!("queries/mark_agent_review_quiescing.sql");
const RECOVER_AGENT_REVIEWS: &str = include_str!("queries/recover_agent_reviews.sql");
const RECONCILE_AGENT_REVIEW: &str = include_str!("queries/reconcile_agent_review.sql");
const LATEST_AGENT_REVIEW: &str = include_str!("queries/latest_agent_review.sql");
const SUPERSEDE_AGENT_REVIEW: &str = include_str!("queries/supersede_agent_review.sql");
const INSERT_RETRY_AGENT_REVIEW: &str = include_str!("queries/insert_retry_agent_review.sql");
const LATEST_HUMAN_REVIEW: &str = include_str!("queries/latest_human_review.sql");
const LIVE_HUMAN_REVIEWS: &str = include_str!("queries/live_human_reviews.sql");
const SUPERSEDE_HUMAN_REVIEWS: &str = include_str!("queries/supersede_human_reviews.sql");
const INSERT_HUMAN_REVIEW: &str = include_str!("queries/insert_human_review.sql");
const SET_HUMAN_REVIEW_STATUS: &str = include_str!("queries/set_human_review_status.sql");
const RECOVER_HUMAN_REVIEWS: &str = include_str!("queries/recover_human_reviews.sql");
const RECONCILE_HUMAN_REVIEW: &str = include_str!("queries/reconcile_human_review.sql");
static MESSAGING_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static AGENT_REVIEW_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
const QUIESCE_REVIEWS: &str = include_str!("queries/quiesce_reviews.sql");
const QUIESCING_REVIEWS: &str = include_str!("queries/quiescing_reviews.sql");
const CLOSE_QUIESCING_REVIEW: &str = include_str!("queries/close_quiescing_review.sql");
const CLOSE_RECONCILIATION: &str = include_str!("queries/close_reconciliation.sql");
const READ_REVIEW_STATUS: &str = include_str!("queries/read_review_status.sql");

/// Read persisted review attempts and reconciliation without starting any work.
pub(super) async fn read_status(
    config_dir: &Path,
    ticket_id: &TicketId,
    stage: u32,
    execution: FlowExecutionId,
    progress: Option<&GateProgress>,
) -> Result<(Vec<ReviewStatusView>, Option<ReconciliationView>), TicketError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let execution = execution.to_string();
    let key = (ticket_id.0.as_str(), i64::from(stage), execution.as_str());
    let mut rows = connection.query(READ_REVIEW_STATUS, key).await?;
    let mut reviews = Vec::new();
    while let Some(row) = rows.next().await? {
        let purpose = match row.get::<String>(0)?.as_str() {
            "agent_review" => ReviewPurpose::Agent,
            "human_request" => ReviewPurpose::Human,
            _ => return Err(TicketError::LaunchAmbiguous),
        };
        let member_key: String = row.get(1)?;
        let identity = match (purpose, GateIdentity::from_member_key(&member_key)) {
            (ReviewPurpose::Human, Some(GateIdentity::User)) => GateIdentity::User,
            (ReviewPurpose::Agent, Some(identity @ GateIdentity::Agent { .. })) => identity,
            _ => return Err(TicketError::LaunchAmbiguous),
        };
        let status = match row.get::<String>(3)?.as_str() {
            "pending" => ReviewStatus::Pending,
            "launched" => ReviewStatus::Launched,
            "answered" => ReviewStatus::Answered,
            "expired" => ReviewStatus::Expired,
            "superseded" => ReviewStatus::Superseded,
            "failed" => ReviewStatus::Failed,
            "launch_unknown" => ReviewStatus::LaunchUnknown,
            "completed_without_vote" => ReviewStatus::CompletedWithoutVote,
            "quiescing" => ReviewStatus::Quiescing,
            "closed" => ReviewStatus::Closed,
            _ => return Err(TicketError::LaunchAmbiguous),
        };
        let latest_vote = progress
            .and_then(|progress| {
                progress
                    .votes
                    .iter()
                    .rev()
                    .find(|vote| vote.identity == identity)
            })
            .cloned();
        reviews.push(ReviewStatusView {
            purpose,
            member_key,
            identity,
            attempt_number: u32::try_from(row.get::<i64>(2)?).map_err(|_| TicketError::StageNumberInvalid)?,
            status,
            latest_vote,
        });
    }
    drop(rows);
    let mut rows = connection.query(GET_RECONCILIATION, key).await?;
    let reconciliation = match rows.next().await? {
        Some(row) => Some(ReconciliationView {
            session_id: row.get(0)?,
            status: match row.get::<String>(1)?.as_str() {
                "reserved" => ReconciliationStatus::Reserved,
                "launched" => ReconciliationStatus::Launched,
                "closed" => ReconciliationStatus::Closed,
                _ => return Err(TicketError::LaunchAmbiguous),
            },
        }),
        None => None,
    };
    Ok((reviews, reconciliation))
}

/// Whether every writer has stopped, or settlement must retry.
pub(super) enum WritersState {
    Ready,
    Pending,
}

/// Stop every writer of the stage's borrowed workspace before landing.
pub(super) async fn quiesce_writers(
    config_dir: &Path,
    context: &BusRpcContext,
    discuss: Option<&dyn DiscussStreamingService>,
    ticket: &Ticket,
    run: StageRun,
) -> Result<WritersState, TicketError> {
    let _agents = AGENT_REVIEW_LOCK.lock().await;
    let _messaging = MESSAGING_LOCK.lock().await;
    let _reconciliation = RECONCILIATION_LOCK.lock().await;
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let execution = run.execution_id.to_string();
    let key = (ticket.id.0.as_str(), i64::from(run.stage_number), execution.as_str());
    connection.execute(QUIESCE_REVIEWS, key).await?;
    let mut rows = connection.query(QUIESCING_REVIEWS, key).await?;
    let mut flows = Vec::new();
    while let Some(row) = rows.next().await? {
        let flow: String = row.get(0)?;
        flows.push(FlowId(
            Uuid::parse_str(&flow).map_err(|_| TicketError::LaunchAmbiguous)?,
        ));
    }
    drop(rows);
    let mut pending = false;
    for flow_id in flows {
        let mut recovery = recover_child(context, flow_id).await?;
        if matches!(recovery, LaunchRecovery::Absent) {
            recovery = recover_child(context, flow_id).await?;
        }
        match recovery {
            LaunchRecovery::Active(detail) => {
                if let Err(error) = dispatch_abort(
                    context,
                    AbortInput {
                        execution_id: detail.execution.execution_id,
                    },
                )
                .await
                {
                    tracing::warn!(%error, "Review abort left pending");
                }
                pending = true;
            }
            LaunchRecovery::Terminal(_) | LaunchRecovery::Absent => {
                connection
                    .execute(CLOSE_QUIESCING_REVIEW, (flow_id.to_string(),))
                    .await?;
            }
        }
    }
    let mut rows = connection.query(GET_RECONCILIATION, key).await?;
    let session = match rows.next().await? {
        Some(row) if row.get::<String>(1)? != "closed" => Some(row.get::<String>(0)?),
        _ => None,
    };
    drop(rows);
    if let Some(session) = session {
        let id: DiscussSessionId = session.parse().map_err(|_| TicketError::LaunchAmbiguous)?;
        if let Some(discuss) = discuss {
            match discuss
                .cancel_session(CancelSessionInput { discuss_session_id: id })
                .await
            {
                Ok(_) => {
                    connection.execute(CLOSE_RECONCILIATION, key).await?;
                }
                Err(error) => {
                    tracing::warn!(%error, "Reconciliation cancellation left pending");
                    pending = true;
                }
            }
        } else {
            pending = true;
        }
    }
    Ok(if pending {
        WritersState::Pending
    } else {
        WritersState::Ready
    })
}

pub(super) struct MessagingRequest {
    pub(super) stage_number: u32,
    pub(super) execution_id: FlowExecutionId,
    pub(super) connection_id: String,
    pub(super) provider: String,
    pub(super) destination: String,
    pub(super) duration_seconds: u64,
}

pub(super) struct MessagingRequested {
    pub(super) request_id: String,
    pub(super) attempt_number: u32,
    pub(super) status: String,
}

#[derive(Serialize)]
struct PermissionConfig {
    connection_id: String,
    provider: String,
    destination: Value,
    body: String,
    metadata: Value,
    duration_seconds: u64,
}

/// Reserve and launch an explicitly addressed human approval request.
pub(super) async fn request_messaging(
    config_dir: &Path,
    context: &BusRpcContext,
    gate: &dyn GateSudoService,
    project: &dyn ProjectSudoService,
    ticket: &Ticket,
    request: MessagingRequest,
) -> Result<MessagingRequested, TicketError> {
    let _guard = MESSAGING_LOCK.lock().await;
    let MessagingRequest {
        stage_number,
        execution_id,
        connection_id,
        provider,
        destination,
        duration_seconds,
    } = request;
    if ticket.id.0.trim().is_empty()
        || connection_id.trim().is_empty()
        || provider.trim().is_empty()
        || destination.trim().is_empty()
        || duration_seconds == 0
    {
        return Err(TicketError::MessagingRequestInvalid);
    }
    let destination = match provider.as_str() {
        "Slack" => json!({"channel_id": destination}),
        "Telegram" => json!({"chat_id": destination}),
        _ => return Err(TicketError::MessagingRequestInvalid),
    };
    let progress = dispatch_read_gate_progress(
        context,
        ReadGateProgressInput {
            ticket_id: ticket.id.0.clone(),
            stage_number,
        },
    )
    .await
    .map_err(TicketError::Gate)?
    .progress;
    if progress
        .as_ref()
        .is_none_or(|progress| progress.opening.is_some() || progress.execution_id != execution_id)
    {
        return Err(TicketError::MessagingRequestNotAllowed);
    }
    let detail = super::read_model::detail(config_dir, context, gate, project, ticket.clone()).await?;
    let facts = serde_json::to_string(&detail)?;
    let execution = execution_id.to_string();
    let config = PermissionConfig {
        connection_id,
        provider,
        destination,
        body: labels::human_review_prompt(&ticket.id.0, stage_number, &execution, &facts),
        metadata: json!({"ticket_id": ticket.id.0, "stage_number": stage_number, "execution_id": execution}),
        duration_seconds,
    };
    let flow_id = FlowId(Uuid::new_v4());
    let mut flow = single_node(
        flow_id,
        "PermissionNode",
        serde_json::to_value(config)?,
        RuntimeConstraints::default(),
        false,
    );
    let GraphNode::Leaf { node } = &mut flow.graph.root else {
        return Err(TicketError::LaunchAmbiguous);
    };
    node.outputs = ["approved", "provider_receipt", "decided_at"]
        .into_iter()
        .map(|name| BlackboardBinding {
            name: name.to_owned(),
            key: name.to_owned(),
        })
        .collect();
    let node_id = node.id.0.to_string();
    let definition = serde_json::to_string(&flow)?;
    let database = open_local_db(config_dir).await?;
    let mut connection = connect_database(&database).await?;
    let transaction = connection.transaction().await?;
    let key = (ticket.id.0.as_str(), i64::from(stage_number), execution.as_str());
    let mut rows = transaction.query(LATEST_HUMAN_REVIEW, key).await?;
    let previous = match rows.next().await? {
        Some(row) => row.get::<i64>(0)?,
        None => 0,
    };
    drop(rows);
    let attempt_number = u32::try_from(previous)
        .ok()
        .and_then(|number| number.checked_add(1))
        .ok_or(TicketError::MessagingRequestNotAllowed)?;
    let mut rows = transaction.query(LIVE_HUMAN_REVIEWS, key).await?;
    let mut replaced = Vec::new();
    while let Some(row) = rows.next().await? {
        let id: String = row.get(0)?;
        replaced.push(FlowId(Uuid::parse_str(&id).map_err(|_| TicketError::LaunchAmbiguous)?));
    }
    drop(rows);
    transaction.execute(SUPERSEDE_HUMAN_REVIEWS, key).await?;
    let flow_key = flow_id.to_string();
    transaction
        .execute(
            INSERT_HUMAN_REVIEW,
            (
                key.0,
                key.1,
                key.2,
                i64::from(attempt_number),
                flow_key.as_str(),
                node_id.as_str(),
                definition.as_str(),
            ),
        )
        .await?;
    transaction.commit().await?;
    for previous in replaced {
        if let LaunchRecovery::Active(detail) = recover_child(context, previous).await? {
            dispatch_abort(
                context,
                AbortInput {
                    execution_id: detail.execution.execution_id,
                },
            )
            .await
            .map_err(TicketStorageError::from)?;
        }
    }
    let status = launch_messaging(context, &connection, ticket, stage_number, execution_id, flow).await?;
    Ok(MessagingRequested {
        request_id: flow_key,
        attempt_number,
        status: status.to_owned(),
    })
}

/// Create the reserved flow and start it only while its gate remains unresolved.
async fn launch_messaging(
    context: &BusRpcContext,
    connection: &Connection,
    ticket: &Ticket,
    stage_number: u32,
    execution_id: FlowExecutionId,
    flow: FlowDefinition,
) -> Result<&'static str, TicketError> {
    let flow_id = flow.flow_id;
    let prepared = create_review_flow(context, flow).await;
    if let Err(error) = prepared {
        connection
            .execute(SET_HUMAN_REVIEW_STATUS, (flow_id.to_string(), "failed"))
            .await?;
        tracing::warn!(%error, "Messaging approval preparation failed");
        return Ok("failed");
    }
    let current = dispatch_read_gate_progress(
        context,
        ReadGateProgressInput {
            ticket_id: ticket.id.0.clone(),
            stage_number,
        },
    )
    .await
    .map_err(TicketError::Gate)?
    .progress;
    if current
        .as_ref()
        .is_none_or(|progress| progress.opening.is_some() || progress.execution_id != execution_id)
    {
        connection
            .execute(SET_HUMAN_REVIEW_STATUS, (flow_id.to_string(), "closed"))
            .await?;
        return Ok("closed");
    }
    let result = start_child(context, flow_id).await;
    let status = match &result {
        Ok(_) => "launched",
        Err(TicketError::StartFailed(_)) => "failed",
        Err(_) => "launch_unknown",
    };
    connection
        .execute(SET_HUMAN_REVIEW_STATUS, (flow_id.to_string(), status))
        .await?;
    if let Err(error) = result {
        tracing::warn!(%error, "Messaging approval start failed or is unknown");
    }
    Ok(status)
}

/// Create a reserved immutable review definition if it is not already present.
async fn create_review_flow(context: &BusRpcContext, flow: FlowDefinition) -> Result<(), TicketStorageError> {
    match dispatch_get_flow(context, GetFlowInput { flow_id: flow.flow_id }).await {
        Ok(_) => Ok(()),
        Err(FlowError::DefinitionNotFound) => dispatch_create_flow(context, CreateFlowInput { flow })
            .await
            .map(|_| ())
            .map_err(TicketStorageError::from),
        Err(error) => Err(TicketStorageError::from(error)),
    }
}

pub(super) struct RetryRequest {
    pub(super) stage_number: u32,
    pub(super) execution_id: FlowExecutionId,
    pub(super) member_key: String,
}

/// Reserve and dispatch an explicit retry of a failed or unanswered review.
pub(super) async fn retry(
    config_dir: &Path,
    context: &BusRpcContext,
    gate: &dyn GateSudoService,
    project: &dyn ProjectSudoService,
    ticket: &Ticket,
    request: RetryRequest,
) -> Result<u32, TicketError> {
    let _guard = AGENT_REVIEW_LOCK.lock().await;
    let RetryRequest {
        stage_number,
        execution_id,
        member_key,
    } = request;
    let member_key = member_key.as_str();
    let progress = dispatch_read_gate_progress(
        context,
        ReadGateProgressInput {
            ticket_id: ticket.id.0.clone(),
            stage_number,
        },
    )
    .await
    .map_err(TicketError::Gate)?
    .progress;
    if progress
        .as_ref()
        .is_none_or(|progress| progress.opening.is_some() || progress.execution_id != execution_id)
    {
        return Err(TicketError::ReviewRetryNotAllowed);
    }
    let Some(GateIdentity::Agent { provider, name }) = GateIdentity::from_member_key(member_key) else {
        return Err(TicketError::ReviewRetryNotAllowed);
    };
    let entry = ticket
        .entries
        .iter()
        .find(|entry| entry.stage_number == stage_number)
        .ok_or(TicketError::ReviewRetryNotAllowed)?;
    let parent_flow = entry
        .child_flow_id
        .ok_or(TicketError::ReviewRetryNotAllowed)?;
    if entry.execution_id != Some(execution_id) || ticket.state != TicketState::Active {
        return Err(TicketError::ReviewRetryNotAllowed);
    }
    let database = open_local_db(config_dir).await?;
    let mut connection = connect_database(&database).await?;
    let execution = execution_id.to_string();
    let mut rows = connection
        .query(
            LATEST_AGENT_REVIEW,
            (
                ticket.id.0.as_str(),
                i64::from(stage_number),
                execution.as_str(),
                member_key,
            ),
        )
        .await?;
    let row = rows
        .next()
        .await?
        .ok_or(TicketError::ReviewRetryNotAllowed)?;
    if !matches!(row.get::<String>(1)?.as_str(), "failed" | "completed_without_vote") {
        return Err(TicketError::ReviewRetryNotAllowed);
    }
    drop(rows);
    let run = StageRun {
        stage_number,
        flow_id: parent_flow,
        execution_id,
    };
    let detail = super::read_model::detail(config_dir, context, gate, project, ticket.clone()).await?;
    let facts = serde_json::to_string(&detail)?;
    let prompt = labels::agent_review_prompt(&ticket.id.0, stage_number, &execution_id.to_string(), &facts);
    let flow_id = FlowId(Uuid::new_v4());
    let step = ticket.step_name(stage_number);
    let node = AgentNodeConfig {
        session_name: Some(session_names::agent(
            &name[..],
            &[&detail.view.project_name, &ticket.title, &step],
        )),
        provider_name: provider.to_owned(),
        agent_name: name.to_owned(),
        prompt,
        max_turns: None,
        max_tool_calls: None,
        max_duration_secs: None,
        config_overrides: Default::default(),
        launch_config: None,
        application_mcp_enabled: true,
        workspace: None,
    };
    let mut flow = agent_flow(flow_id, node, RuntimeConstraints::default())?;
    let store = CapabilityStore {
        config_dir: config_dir.to_owned(),
        bus_requests: context.clone(),
    };
    configure_graph_agents(&store, &ticket.project_id.0, flow_id, &mut flow.graph).await?;
    let GraphNode::Leaf { node } = &flow.graph.root else {
        return Err(TicketError::LaunchAmbiguous);
    };
    let node_id = node.id.0.to_string();
    let definition = serde_json::to_string(&flow)?;
    let transaction = connection.transaction().await?;
    let mut rows = transaction
        .query(
            LATEST_AGENT_REVIEW,
            (
                ticket.id.0.as_str(),
                i64::from(stage_number),
                execution.as_str(),
                member_key,
            ),
        )
        .await?;
    let row = rows
        .next()
        .await?
        .ok_or(TicketError::ReviewRetryNotAllowed)?;
    let previous = row.get::<i64>(0)?;
    let status = row.get::<String>(1)?;
    drop(rows);
    if !matches!(status.as_str(), "failed" | "completed_without_vote") {
        return Err(TicketError::ReviewRetryNotAllowed);
    }
    let attempt_number = u32::try_from(previous)
        .ok()
        .and_then(|number| number.checked_add(1))
        .ok_or(TicketError::ReviewRetryNotAllowed)?;
    if transaction
        .execute(
            SUPERSEDE_AGENT_REVIEW,
            (
                ticket.id.0.as_str(),
                i64::from(stage_number),
                execution.as_str(),
                member_key,
                previous,
            ),
        )
        .await?
        != 1
    {
        return Err(TicketError::ReviewRetryNotAllowed);
    }
    transaction
        .execute(
            INSERT_RETRY_AGENT_REVIEW,
            (
                ticket.id.0.as_str(),
                i64::from(stage_number),
                execution.as_str(),
                member_key,
                i64::from(attempt_number),
                flow_id.to_string(),
                node_id,
                definition,
            ),
        )
        .await?;
    transaction.commit().await?;
    let workspace = prepare_review_workspace(
        project,
        PrepareStageReviewWorkspaceInput {
            project_id: ticket.project_id.0.clone(),
            ticket_id: ticket.id.0.clone(),
            stage_number,
            flow_id: run.flow_id,
            execution_id: run.execution_id,
        },
    )
    .await?;
    let StageReviewWorkspace::Ready { root_id, .. } = workspace else {
        return Ok(attempt_number);
    };
    launch_attempt(
        config_dir,
        context,
        project,
        ticket,
        run,
        Attempt {
            root_id: &root_id,
            flow_id,
            provider: provider.to_owned(),
            name: name.to_owned(),
            flow,
        },
    )
    .await?;
    Ok(attempt_number)
}

/// Reconcile starts and re-drive durable pending attempts.
pub(super) async fn reconcile_started(
    config_dir: &Path,
    context: &BusRpcContext,
    gate: &dyn GateSudoService,
    project: &dyn ProjectSudoService,
    ticket: &Ticket,
) -> Result<(), TicketError> {
    let _guard = AGENT_REVIEW_LOCK.lock().await;
    if let Err(error) = reconcile_messaging(config_dir, context, gate, ticket).await {
        tracing::warn!(%error, "Messaging review recovery failed");
    }
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(RECOVER_AGENT_REVIEWS, (ticket.id.0.as_str(),))
        .await?;
    let mut attempts = Vec::new();
    while let Some(row) = rows.next().await? {
        attempts.push((
            row.get::<i64>(0)?,
            row.get::<String>(1)?,
            row.get::<String>(2)?,
            row.get::<String>(3)?,
            row.get::<String>(4)?,
            row.get::<i64>(5)?,
            row.get::<String>(6)?,
        ));
    }
    drop(rows);
    for (stage, execution, member, flow, status, created_at, definition) in attempts {
        let flow_id = FlowId(Uuid::parse_str(&flow).map_err(|_| TicketError::LaunchAmbiguous)?);
        let recovery = recover_child(context, flow_id).await?;
        if status == "pending" {
            match recovery {
                LaunchRecovery::Absent => {
                    if ticket.state != TicketState::Active {
                        continue;
                    }
                    let stage_number = u32::try_from(stage).map_err(|_| TicketError::StageNumberInvalid)?;
                    let Some(entry) = ticket
                        .entries
                        .iter()
                        .find(|entry| entry.stage_number == stage_number)
                    else {
                        continue;
                    };
                    let (Some(parent_flow), Some(execution_id)) = (entry.child_flow_id, entry.execution_id) else {
                        continue;
                    };
                    if execution_id.to_string() != execution {
                        continue;
                    }
                    let run = StageRun {
                        stage_number,
                        flow_id: parent_flow,
                        execution_id,
                    };
                    let workspace = prepare_review_workspace(
                        project,
                        PrepareStageReviewWorkspaceInput {
                            project_id: ticket.project_id.0.clone(),
                            ticket_id: ticket.id.0.clone(),
                            stage_number,
                            flow_id: run.flow_id,
                            execution_id: run.execution_id,
                        },
                    )
                    .await?;
                    let StageReviewWorkspace::Ready { root_id, .. } = workspace else {
                        continue;
                    };
                    let Some(GateIdentity::Agent { provider, name }) = GateIdentity::from_member_key(&member) else {
                        return Err(TicketError::LaunchAmbiguous);
                    };
                    let definition: FlowDefinition = serde_json::from_str(&definition)?;
                    if definition.flow_id != flow_id {
                        return Err(TicketError::LaunchAmbiguous);
                    }
                    launch_attempt(
                        config_dir,
                        context,
                        project,
                        ticket,
                        run,
                        Attempt {
                            root_id: &root_id,
                            flow_id,
                            provider: provider.to_owned(),
                            name: name.to_owned(),
                            flow: definition,
                        },
                    )
                    .await?;
                    continue;
                }
                LaunchRecovery::Active(_) | LaunchRecovery::Terminal(_) => {
                    connection
                        .execute(SET_AGENT_REVIEW_STATUS, (flow.as_str(), "launched"))
                        .await?;
                }
            }
        }
        let next = match recovery {
            LaunchRecovery::Absent if status == "launch_unknown" => "failed",
            LaunchRecovery::Absent => continue,
            LaunchRecovery::Active(_) if status == "launch_unknown" => "launched",
            LaunchRecovery::Active(_) => continue,
            LaunchRecovery::Terminal(_) => {
                let stage_number = u32::try_from(stage).map_err(|_| TicketError::StageNumberInvalid)?;
                let progress = dispatch_read_gate_progress(
                    context,
                    ReadGateProgressInput {
                        ticket_id: ticket.id.0.clone(),
                        stage_number,
                    },
                )
                .await
                .map_err(TicketError::Gate)?
                .progress;
                let Some(progress) = progress else { continue };
                if progress.execution_id.to_string() != execution {
                    continue;
                }
                if progress.votes.iter().any(|vote| {
                    vote.execution_id.to_string() == execution
                        && vote.identity.member_key() == member
                        && vote.recorded_at >= created_at
                }) {
                    "answered"
                } else {
                    "completed_without_vote"
                }
            }
        };
        connection
            .execute(RECONCILE_AGENT_REVIEW, (flow.as_str(), next))
            .await?;
    }
    Ok(())
}

struct HumanAttempt {
    stage_number: u32,
    execution_id: FlowExecutionId,
    flow_id: FlowId,
    node_id: String,
    definition: String,
    correlation: String,
    status: String,
}

/// Recover durable messaging launches and apply only their correlated terminal result.
pub(super) async fn reconcile_messaging(
    config_dir: &Path,
    context: &BusRpcContext,
    gate: &dyn GateSudoService,
    ticket: &Ticket,
) -> Result<(), TicketError> {
    let _guard = MESSAGING_LOCK.lock().await;
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(RECOVER_HUMAN_REVIEWS, (ticket.id.0.as_str(),))
        .await?;
    let mut attempts = Vec::new();
    while let Some(row) = rows.next().await? {
        let execution: String = row.get(1)?;
        let flow: String = row.get(2)?;
        attempts.push(HumanAttempt {
            stage_number: u32::try_from(row.get::<i64>(0)?).map_err(|_| TicketError::StageNumberInvalid)?,
            execution_id: FlowExecutionId(Uuid::parse_str(&execution).map_err(|_| TicketError::LaunchAmbiguous)?),
            flow_id: FlowId(Uuid::parse_str(&flow).map_err(|_| TicketError::LaunchAmbiguous)?),
            node_id: row.get(3)?,
            definition: row.get(4)?,
            correlation: row.get(5)?,
            status: row.get(6)?,
        });
    }
    drop(rows);
    for attempt in attempts {
        let flow_key = attempt.flow_id.to_string();
        let recovery = recover_child(context, attempt.flow_id).await?;
        if attempt.status == "pending" && matches!(&recovery, LaunchRecovery::Absent) {
            if ticket.state != TicketState::Active {
                continue;
            }
            let flow: FlowDefinition = serde_json::from_str(&attempt.definition)?;
            if flow.flow_id != attempt.flow_id {
                return Err(TicketError::LaunchAmbiguous);
            }
            launch_messaging(
                context,
                &connection,
                ticket,
                attempt.stage_number,
                attempt.execution_id,
                flow,
            )
            .await?;
            continue;
        }
        match recovery {
            LaunchRecovery::Absent => continue,
            LaunchRecovery::Active(_) => {
                if attempt.status != "launched" {
                    connection
                        .execute(
                            RECONCILE_HUMAN_REVIEW,
                            (flow_key.as_str(), "launched", attempt.status.as_str()),
                        )
                        .await?;
                }
            }
            LaunchRecovery::Terminal(detail) => {
                if attempt.status != "launched"
                    && connection
                        .execute(
                            RECONCILE_HUMAN_REVIEW,
                            (flow_key.as_str(), "launched", attempt.status.as_str()),
                        )
                        .await?
                        != 1
                {
                    continue;
                }
                let status = apply_human_result(context, gate, ticket, &attempt, &detail).await?;
                connection
                    .execute(RECONCILE_HUMAN_REVIEW, (flow_key.as_str(), status, "launched"))
                    .await?;
            }
        }
    }
    Ok(())
}

/// Apply the one persisted PermissionNode result to its exact gate execution.
async fn apply_human_result(
    context: &BusRpcContext,
    gate: &dyn GateSudoService,
    ticket: &Ticket,
    attempt: &HumanAttempt,
    detail: &FlowExecutionDetail,
) -> Result<&'static str, TicketError> {
    let mut nodes = detail
        .nodes
        .iter()
        .filter(|node| node.flow_node_id.0.to_string() == attempt.node_id);
    let Some(node) = nodes.next() else { return Ok("failed") };
    if nodes.next().is_some() {
        return Ok("failed");
    }
    let outputs = serde_json::to_value(&node.outputs)?;
    let values = outputs.get("values");
    // This exact terminal text mirrors Tyto's current contract by explicit user decision.
    let (decision, decided_at) = match node.status {
        NodeExecutionStatus::Succeeded
            if values
                .and_then(|value| value.get("approved"))
                .and_then(Value::as_bool)
                == Some(true) =>
        {
            let Some(decided_at) = values
                .and_then(|value| value.get("decided_at"))
                .and_then(Value::as_i64)
            else {
                return Ok("failed");
            };
            (VoteDecision::Yes, decided_at)
        }
        NodeExecutionStatus::Failed if node.error.as_deref() == Some("permission denied") => {
            if node.completed_at.is_none() {
                return Ok("failed");
            }
            let decided_at = i64::try_from(
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_err(|_| TicketStorageError::Clock)?
                    .as_secs(),
            )
            .map_err(|_| TicketStorageError::Clock)?;
            (VoteDecision::No, decided_at)
        }
        NodeExecutionStatus::Failed if node.error.as_deref() == Some("permission expired") => return Ok("expired"),
        _ => return Ok("failed"),
    };
    let progress = dispatch_read_gate_progress(
        context,
        ReadGateProgressInput {
            ticket_id: ticket.id.0.clone(),
            stage_number: attempt.stage_number,
        },
    )
    .await
    .map_err(TicketError::Gate)?
    .progress;
    let Some(progress) = progress else { return Ok("closed") };
    if progress
        .votes
        .iter()
        .any(|vote| vote.request_correlation.as_deref() == Some(attempt.correlation.as_str()))
    {
        return Ok("answered");
    }
    if progress.opening.is_some() || progress.execution_id != attempt.execution_id {
        return Ok("closed");
    }
    match gate
        .record_review_vote(RecordReviewVoteInput {
            ticket_id: ticket.id.0.clone(),
            stage_number: attempt.stage_number,
            execution_id: attempt.execution_id,
            decision,
            request_correlation: attempt.correlation.clone(),
            decided_at,
        })
        .await
    {
        Ok(_) => Ok("answered"),
        Err(error) => match error {
            GateError::GateAlreadyOpen | GateError::BasisExecutionMismatch => Ok("closed"),
            error => Err(TicketError::Gate(error)),
        },
    }
}

/// Dispatch at most one initial review for each currently eligible agent.
pub(super) async fn dispatch_agents(
    config_dir: &Path,
    context: &BusRpcContext,
    gate: &dyn GateSudoService,
    project: &dyn ProjectSudoService,
    ticket: &Ticket,
    run: StageRun,
) -> Result<(), TicketError> {
    let _guard = AGENT_REVIEW_LOCK.lock().await;
    let input = || ReadGateProgressInput {
        ticket_id: ticket.id.0.clone(),
        stage_number: run.stage_number,
    };
    let Some(progress) = dispatch_read_gate_progress(context, input())
        .await
        .map_err(TicketError::Gate)?
        .progress
    else {
        return Ok(());
    };
    if progress.execution_id != run.execution_id
        || progress.opening.is_some()
        || !matches!(progress.selection, GatePolicySelection::Quorum { .. })
        || !matches!(
            progress.evaluation,
            GateEvaluation::WaitingForApproval | GateEvaluation::Blocked
        )
    {
        return Ok(());
    }
    let role_ids: HashSet<_> = progress
        .rules
        .iter()
        .map(|rule| rule.role_id.as_str())
        .collect();
    let mut agents = BTreeMap::new();
    for scope in [
        RoleScope::Global,
        RoleScope::Project {
            project_id: ticket.project_id.0.clone(),
        },
    ] {
        for role in dispatch_list_roles(context, ListRolesInput { scope })
            .await
            .map_err(TicketError::Gate)?
            .roles
        {
            if role_ids.contains(role.id.as_str()) {
                for member in role.members {
                    if matches!(member, GateIdentity::Agent { .. }) {
                        agents.insert(member.member_key(), member);
                    }
                }
            }
        }
    }
    close_removed(config_dir, context, ticket, run, &agents).await?;
    for vote in &progress.votes {
        if vote.execution_id == run.execution_id {
            agents.remove(&vote.identity.member_key());
        }
    }
    if agents.is_empty() {
        return Ok(());
    }
    let workspace = prepare_review_workspace(
        project,
        PrepareStageReviewWorkspaceInput {
            project_id: ticket.project_id.0.clone(),
            ticket_id: ticket.id.0.clone(),
            stage_number: run.stage_number,
            flow_id: run.flow_id,
            execution_id: run.execution_id,
        },
    )
    .await?;
    let StageReviewWorkspace::Ready { root_id, .. } = workspace else {
        return Ok(());
    };
    let detail = super::read_model::detail(config_dir, context, gate, project, ticket.clone()).await?;
    let facts = serde_json::to_string(&detail)?;
    let prompt = labels::agent_review_prompt(&ticket.id.0, run.stage_number, &run.execution_id.to_string(), &facts);
    let step = ticket.step_name(run.stage_number);
    let store = CapabilityStore {
        config_dir: config_dir.to_owned(),
        bus_requests: context.clone(),
    };
    for (member_key, member) in agents {
        let Some(current) = dispatch_read_gate_progress(context, input())
            .await
            .map_err(TicketError::Gate)?
            .progress
        else {
            break;
        };
        if current.opening.is_some()
            || current.execution_id != run.execution_id
            || !matches!(
                current.evaluation,
                GateEvaluation::WaitingForApproval | GateEvaluation::Blocked
            )
        {
            break;
        }
        let GateIdentity::Agent { provider, name } = member else {
            continue;
        };
        let flow_id = FlowId(Uuid::new_v4());
        let node = AgentNodeConfig {
            session_name: Some(session_names::agent(
                &name[..],
                &[&detail.view.project_name, &ticket.title, &step],
            )),
            provider_name: provider.clone(),
            agent_name: name.clone(),
            prompt: prompt.clone(),
            max_turns: None,
            max_tool_calls: None,
            max_duration_secs: None,
            config_overrides: Default::default(),
            launch_config: None,
            application_mcp_enabled: true,
            workspace: None,
        };
        let mut flow = agent_flow(flow_id, node, RuntimeConstraints::default())?;
        configure_graph_agents(&store, &ticket.project_id.0, flow_id, &mut flow.graph).await?;
        let GraphNode::Leaf { node } = &flow.graph.root else {
            return Err(TicketError::LaunchAmbiguous);
        };
        let node_id = node.id.0.to_string();
        let definition = serde_json::to_string(&flow)?;
        let database = open_local_db(config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection.transaction().await?;
        let inserted = transaction
            .execute(
                RESERVE_AGENT_REVIEW,
                (
                    ticket.id.0.as_str(),
                    i64::from(run.stage_number),
                    run.execution_id.to_string(),
                    member_key.as_str(),
                    flow_id.to_string(),
                    node_id.as_str(),
                    definition.as_str(),
                ),
            )
            .await?;
        transaction.commit().await?;
        if inserted == 0 {
            continue;
        }
        launch_attempt(
            config_dir,
            context,
            project,
            ticket,
            run,
            Attempt {
                root_id: &root_id,
                flow_id,
                provider,
                name,
                flow,
            },
        )
        .await?;
    }
    Ok(())
}

struct Attempt<'a> {
    root_id: &'a str,
    flow_id: FlowId,
    provider: String,
    name: String,
    flow: FlowDefinition,
}

/// Persist workspace intent and start the reserved reviewer flow.
async fn launch_attempt(
    config_dir: &Path,
    context: &BusRpcContext,
    project: &dyn ProjectSudoService,
    ticket: &Ticket,
    run: StageRun,
    attempt: Attempt<'_>,
) -> Result<(), TicketError> {
    let Attempt {
        root_id,
        flow_id,
        provider,
        name,
        flow,
    } = attempt;
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let intent = ProjectWorkspaceIntent {
        flow_id,
        project_id: Some(ticket.project_id.clone()),
        source: WorkspaceIntentSource::RecordedRoot {
            reference: root_id.to_owned(),
        },
        scope: None,
        agent_identity: Some(WorkspaceAgentIdentity { provider, agent: name }),
        team: None,
        cancel_mode: WorkspaceCancelMode::Discard,
        owner: Some(WorkspaceOwner {
            kind: WorkspaceOwnerKind::GateReview,
            reference: flow_id.to_string(),
        }),
        controller: None,
        review_parent: Some(ReviewParent {
            project_id: ticket.project_id.0.clone(),
            flow_id: run.flow_id,
            execution_id: run.execution_id,
            root_id: root_id.to_owned(),
        }),
    };
    let prepared = async {
        project
            .save_workspace_intent(SaveWorkspaceIntentInput {
                intent,
                if_absent: false,
            })
            .await
            .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?;
        create_review_flow(context, flow).await?;
        Ok::<(), TicketError>(())
    }
    .await;
    if let Err(error) = prepared {
        connection
            .execute(SET_AGENT_REVIEW_STATUS, (flow_id.to_string(), "failed"))
            .await?;
        tracing::warn!(%error, "Agent review preparation failed");
        return Ok(());
    }
    let current = dispatch_read_gate_progress(
        context,
        ReadGateProgressInput {
            ticket_id: ticket.id.0.clone(),
            stage_number: run.stage_number,
        },
    )
    .await
    .map_err(TicketError::Gate)?
    .progress;
    if current.as_ref().is_none_or(|progress| {
        progress.opening.is_some()
            || progress.execution_id != run.execution_id
            || !matches!(
                progress.evaluation,
                GateEvaluation::WaitingForApproval | GateEvaluation::Blocked
            )
    }) {
        connection
            .execute(SET_AGENT_REVIEW_STATUS, (flow_id.to_string(), "closed"))
            .await?;
        return Ok(());
    }
    let result = start_child(context, flow_id).await;
    let status = match &result {
        Ok(_) => "launched",
        Err(TicketError::StartFailed(_)) => "failed",
        Err(_) => "launch_unknown",
    };
    connection
        .execute(SET_AGENT_REVIEW_STATUS, (flow_id.to_string(), status))
        .await?;
    if let Err(error) = result {
        if matches!(error, TicketError::LaunchAmbiguous) {
            return Err(error);
        }
        tracing::warn!(%error, "Agent review start failed or is unknown");
    }
    Ok(())
}

/// Stop removed members before closing their durable attempts.
async fn close_removed(
    config_dir: &Path,
    context: &BusRpcContext,
    ticket: &Ticket,
    run: StageRun,
    eligible: &BTreeMap<String, GateIdentity>,
) -> Result<(), TicketError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(
            LIVE_AGENT_REVIEWS,
            (
                ticket.id.0.as_str(),
                i64::from(run.stage_number),
                run.execution_id.to_string(),
            ),
        )
        .await?;
    let mut removed = Vec::new();
    while let Some(row) = rows.next().await? {
        let member: String = row.get(0)?;
        let status: String = row.get(2)?;
        if status == "quiescing" || !eligible.contains_key(&member) {
            let flow: String = row.get(1)?;
            removed.push(FlowId(
                Uuid::parse_str(&flow).map_err(|_| TicketError::LaunchAmbiguous)?,
            ));
        }
    }
    drop(rows);
    for flow_id in removed {
        match recover_child(context, flow_id).await? {
            LaunchRecovery::Active(detail) => {
                dispatch_abort(
                    context,
                    AbortInput {
                        execution_id: detail.execution.execution_id,
                    },
                )
                .await
                .map_err(TicketStorageError::from)?;
                connection
                    .execute(MARK_AGENT_REVIEW_QUIESCING, (flow_id.to_string(),))
                    .await?;
                continue;
            }
            LaunchRecovery::Absent | LaunchRecovery::Terminal(_) => {}
        }
        connection
            .execute(CLOSE_AGENT_REVIEW, (flow_id.to_string(),))
            .await?;
    }
    Ok(())
}

/// Compose a non-interactive agent child before applying its explicit tooling.
pub(super) fn agent_flow(
    flow_id: FlowId,
    config: AgentNodeConfig,
    runtime: RuntimeConstraints,
) -> Result<FlowDefinition, TicketError> {
    Ok(single_node(
        flow_id,
        "AgentNode",
        serde_json::to_value(config)?,
        runtime,
        false,
    ))
}
