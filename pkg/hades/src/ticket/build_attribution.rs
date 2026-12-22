use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use aves::auth::AuthProjection;
use aves::bus::BusRpcContext;
use aves::flow::{
    FlowExecutionDetail, FlowExecutionId, FlowExecutionStatus, FlowId, GetExecutionDetailInput, NodeExecutionId,
    NodeExecutionStatus, dispatch_get_execution_detail,
};
use aves::runtime::ServiceReader;
use aves::utils::database::connect_database;
use corv::{DiscussIdentityService, DiscussSessionId, ResolveSessionIdentityInput};
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use uuid::Uuid;

use crate::project::{
    DispatchRemoteBuildInput, ListExecutorDelegationsInput, ProjectSudoService, RequestBuildAuthorizationInput,
};
use crate::utils::database::open_local_db;

use super::actor::{Actor, OperationCompletion};
use super::build_grants::resolve_build;
use super::build_runs::{BuildAdmission, BuildRunRequest};
use super::build_targeting::{BuildChoice, BuildDispatchRole, BuildTarget, RemoteBuildPhase};
use super::messages::{TicketRequest, TicketRequestPayload, TicketResponse};
use super::my_work::attribute;
use super::session::{SessionStageResolution, SessionStore};
use super::storage_error::TicketStorageError;
use super::types::{BuildRun, BuildRunState, EntryStatus, SequenceDefinition, TicketError, TicketId, TicketState};

const AGENT_CORRELATION_CAP: usize = 32;
const RUNNING_STAGES: &str = include_str!("queries/build_running_stages.sql");
const INTERACTIVE_SESSION: &str = include_str!("queries/build_interactive_session.sql");
const DELEGATED_SESSION: &str = include_str!("queries/build_delegated_session.sql");
const SESSION_OWNS_REMOTE_RUN: &str = include_str!("queries/build_session_owns_remote_run.sql");

enum ForwardBuild {
    Request(TicketRequestPayload),
    Started(BuildRun),
}

struct DelegatedBuild {
    session: DiscussSessionId,
    node: Option<NodeExecutionId>,
    build_id: Option<Uuid>,
    build_name: Option<String>,
    answers: Option<BTreeMap<String, String>>,
    target: Option<BuildTarget>,
}

/// Authorize a delegated request and claim its remote run before dispatching it.
async fn forward_delegated_build(
    config: &Path,
    context: &BusRpcContext,
    project: &dyn ProjectSudoService,
    actor: &mpsc::Sender<TicketRequest>,
    request: DelegatedBuild,
) -> Result<ForwardBuild, TicketError> {
    let DelegatedBuild {
        session,
        node,
        build_id,
        build_name,
        answers,
        target,
    } = request;
    let (delegation_id, execution_id) = remote_correlation(config, context, project, session, node).await?;
    let authorization = project
        .request_build_authorization(RequestBuildAuthorizationInput {
            delegation_id,
            execution_id,
            build_id,
            build_name,
            session_id: Some(session),
            answers: answers.clone().unwrap_or_default(),
            target: target.clone(),
        })
        .await
        .map_err(|error| match error {
            crate::project::ProjectError::Ticket(error)
                if matches!(
                    error.as_ref(),
                    TicketError::BuildNameAmbiguous(_)
                        | TicketError::BuildSelectorInvalid
                        | TicketError::BuildRunUnresolved
                ) =>
            {
                *error
            }
            _ => TicketError::BuildAttributionDenied,
        })?;
    if let Some(run_id) = authorization.existing_run_id {
        return Ok(ForwardBuild::Started(owned_remote_run(config, run_id, session).await?));
    }
    if let Some(record) = authorization.admission {
        let workspace = tokio::fs::canonicalize(&authorization.workspace)
            .await
            .map_err(|_| TicketError::BuildWorkspaceUnreachable)?;
        let identity = workspace
            .to_str()
            .ok_or(TicketError::BuildWorkspaceUnreachable)?
            .to_owned();
        let run = BuildRun {
            run_id: record.run_id,
            ticket_id: None,
            stage_number: None,
            machine_id: record.target_machine.clone(),
            workspace_identity: identity,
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
        let (reply, receive) = tokio::sync::oneshot::channel();
        actor
            .send(TicketRequest {
                payload: TicketRequestPayload::ClaimRemoteBuildRun {
                    run,
                    answers: record.answers.clone(),
                    session: Some(session),
                },
                reply_to: reply,
            })
            .await
            .map_err(|_| TicketError::BuildClaimUnavailable)?;
        let TicketResponse::RemoteBuildRunClaimed { run, existing } = receive
            .await
            .map_err(|_| TicketError::BuildClaimUnavailable)??
        else {
            return Err(TicketError::BuildClaimUnavailable);
        };
        if existing {
            if run.run_id != record.run_id {
                return Err(TicketError::BuildClaimUnavailable);
            }
            return Ok(ForwardBuild::Started(
                owned_remote_run(config, run.run_id, session).await?,
            ));
        }
        if let Err(error) = project
            .dispatch_remote_build(DispatchRemoteBuildInput {
                run_id: run.run_id,
                record: Some(record),
            })
            .await
        {
            tracing::warn!(%error, run_id = %run.run_id, "Remote build dispatch remains unresolved");
        }
        return Ok(ForwardBuild::Started(run));
    }
    Ok(ForwardBuild::Request(TicketRequestPayload::ExecutorRunBuild {
        session_id: session,
        build_id: authorization.build_id,
        build_name: authorization.build_name,
        steps: authorization.steps,
        answers: answers.unwrap_or_default(),
        workspace: authorization.workspace,
        log_dir: authorization.log_dir,
    }))
}

async fn owned_remote_run(config: &Path, run_id: Uuid, session: DiscussSessionId) -> Result<BuildRun, TicketError> {
    let database = open_local_db(config).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(SESSION_OWNS_REMOTE_RUN, (run_id.to_string(), session.to_string()))
        .await?;
    if rows.next().await?.is_none() {
        return Err(TicketError::BuildAttributionDenied);
    }
    super::build_store::get(config, run_id)
        .await?
        .ok_or(TicketError::BuildAttributionDenied)
}

#[cfg(test)]
mod ownership_tests {
    use super::{BuildDispatchRole, BuildRun, BuildRunState, DiscussSessionId, TicketError, owned_remote_run};
    use crate::ticket::build_store;
    use crate::utils::migrations::apply_all_migrations;
    use uuid::Uuid;

    #[tokio::test]
    async fn existing_remote_run_only_returns_to_its_claiming_session() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let session: DiscussSessionId = serde_json::from_value(Uuid::new_v4().to_string().into()).unwrap();
        let other: DiscussSessionId = serde_json::from_value(Uuid::new_v4().to_string().into()).unwrap();
        let run = BuildRun {
            run_id: Uuid::new_v4(),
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
            dispatch_role: Some(BuildDispatchRole::Owner),
            remote_phase: None,
            log_destination: None,
            output_complete: None,
            omissions: Vec::new(),
        };
        assert!(
            build_store::claim_remote(dir.path(), &run, Some(session), &Default::default())
                .await
                .unwrap()
        );
        assert_eq!(
            owned_remote_run(dir.path(), run.run_id, session)
                .await
                .unwrap()
                .run_id,
            run.run_id
        );
        assert!(matches!(
            owned_remote_run(dir.path(), run.run_id, other).await,
            Err(TicketError::BuildAttributionDenied)
        ));
    }
}

fn running_agent(detail: &FlowExecutionDetail, node_id: NodeExecutionId) -> bool {
    if detail.execution.status != FlowExecutionStatus::Active {
        return false;
    }
    let mut matching = false;
    detail.flow.graph.root.for_each_leaf(&mut |node| {
        if node.node_kind.as_str() == "AgentNode"
            && detail.nodes.iter().any(|snapshot| {
                snapshot.flow_node_id == node.id
                    && snapshot.node_execution_id == node_id
                    && snapshot.status == NodeExecutionStatus::Running
            })
        {
            matching = true;
        }
    });
    matching
}

/// Verified session identity, and execution evidence for a Flow agent when present.
#[derive(Clone, Debug)]
pub struct BuildAttribution {
    pub(super) discuss_session_id: DiscussSessionId,
    pub(super) node_execution_id: Option<NodeExecutionId>,
    pub(super) correlated: Option<BuildCorrelation>,
}

/// The particular stage execution containing the caller.
#[derive(Clone, Debug)]
pub(super) struct BuildCorrelation {
    pub(super) ticket_id: TicketId,
    pub(super) stage_number: u32,
    pub(super) flow_id: FlowId,
    pub(super) execution_id: FlowExecutionId,
}

/// Find exactly one current local stage containing the running AgentNode.
pub(super) async fn correlate_agent_node(
    config: &Path,
    context: &BusRpcContext,
    node_id: NodeExecutionId,
) -> Result<Option<BuildCorrelation>, TicketError> {
    let database = open_local_db(config).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(RUNNING_STAGES, ((AGENT_CORRELATION_CAP + 1) as i64,))
        .await?;
    let mut candidates = Vec::new();
    while let Some(row) = rows.next().await? {
        if candidates.len() == AGENT_CORRELATION_CAP {
            return Err(TicketError::BuildAttributionDenied);
        }
        let flow: String = row.get(2)?;
        let execution: String = row.get(3)?;
        candidates.push(BuildCorrelation {
            ticket_id: TicketId(row.get(0)?),
            stage_number: u32::try_from(row.get::<i64>(1)?).map_err(|_| TicketError::BuildAttributionDenied)?,
            flow_id: FlowId(Uuid::parse_str(&flow).map_err(|_| TicketError::BuildAttributionDenied)?),
            execution_id: FlowExecutionId(
                Uuid::parse_str(&execution).map_err(|_| TicketError::BuildAttributionDenied)?,
            ),
        });
    }
    drop(rows);
    drop(connection);
    let mut found = None;
    for candidate in candidates {
        let detail = dispatch_get_execution_detail(
            context,
            GetExecutionDetailInput {
                execution_id: candidate.execution_id,
            },
        )
        .await
        .map_err(TicketStorageError::from)?
        .detail;
        if detail.execution.flow_id != candidate.flow_id
            || detail.execution.execution_id != candidate.execution_id
            || detail.execution.status != FlowExecutionStatus::Active
        {
            continue;
        }
        if running_agent(&detail, node_id) {
            if found.is_some() {
                return Err(TicketError::BuildAttributionDenied);
            }
            found = Some(candidate);
        }
    }
    Ok(found)
}

async fn delegated_session(
    config: &Path,
    session: DiscussSessionId,
) -> Result<Option<(Uuid, FlowExecutionId)>, TicketError> {
    let database = open_local_db(config).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(DELEGATED_SESSION, (session.to_string(),))
        .await?;
    let Some(row) = rows.next().await? else { return Ok(None) };
    let id = Uuid::parse_str(&row.get::<String>(0)?).map_err(|_| TicketError::BuildAttributionDenied)?;
    let execution =
        FlowExecutionId(Uuid::parse_str(&row.get::<String>(1)?).map_err(|_| TicketError::BuildAttributionDenied)?);
    if rows.next().await?.is_some() {
        return Err(TicketError::BuildAttributionDenied);
    }
    Ok(Some((id, execution)))
}

async fn remote_correlation(
    config: &Path,
    context: &BusRpcContext,
    project: &dyn ProjectSudoService,
    session: DiscussSessionId,
    node: Option<NodeExecutionId>,
) -> Result<(Uuid, FlowExecutionId), TicketError> {
    let Some(node_id) = node else {
        return delegated_session(config, session)
            .await?
            .ok_or(TicketError::BuildAttributionDenied);
    };
    let delegations = project
        .list_executor_delegations(ListExecutorDelegationsInput {})
        .await
        .map_err(|_| TicketError::BuildAttributionDenied)?
        .delegations;
    if delegations.len() > AGENT_CORRELATION_CAP {
        return Err(TicketError::BuildAttributionDenied);
    }
    let mut found = None;
    for delegation in delegations {
        let detail = dispatch_get_execution_detail(
            context,
            GetExecutionDetailInput {
                execution_id: delegation.execution_id,
            },
        )
        .await
        .map_err(TicketStorageError::from)?
        .detail;
        let matches = detail.execution.execution_id == delegation.execution_id
            && detail.execution.flow_id == detail.flow.flow_id
            && running_agent(&detail, node_id);
        if matches {
            if found.is_some() {
                return Err(TicketError::BuildAttributionDenied);
            }
            found = Some((delegation.delegation_id, delegation.execution_id));
        }
    }
    found.ok_or(TicketError::BuildAttributionDenied)
}

/// The local ticket phase a verified session or running AgentNode works in.
async fn local_phase(
    projection: AuthProjection,
    identity: &ServiceReader<dyn DiscussIdentityService>,
    config: &Path,
    context: &BusRpcContext,
) -> Result<(TicketId, u32), TicketError> {
    let service = identity.get().ok_or(TicketError::BuildAttributionDenied)?;
    let resolved = service
        .resolve_session_identity(ResolveSessionIdentityInput {
            issuer: projection.issuer,
            subject: projection.sub,
            allow_provider_label: false,
        })
        .await
        .map_err(|_| TicketError::BuildAttributionDenied)?;
    if let Some(node_id) = resolved.node_execution_id {
        let correlation = correlate_agent_node(config, context, node_id)
            .await?
            .ok_or(TicketError::BuildAttributionDenied)?;
        return Ok((correlation.ticket_id, correlation.stage_number));
    }
    match (SessionStore {
        config_dir: config.to_path_buf(),
    })
    .resolve_stage(resolved.discuss_session_id)
    .await?
    {
        SessionStageResolution::Resolved {
            ticket_id,
            stage_number,
        } => Ok((ticket_id, stage_number)),
        SessionStageResolution::Absent { .. } => Err(TicketError::BuildAttributionDenied),
    }
}

/// Resolve build, `awaitBuildResult`, `myWork` and `myAllocation` calls before the generated Ticket handler.
pub(super) async fn forward(
    mut requests: mpsc::Receiver<(TicketRequest, AuthProjection)>,
    forwarded: mpsc::Sender<(TicketRequest, AuthProjection)>,
    actor: mpsc::Sender<TicketRequest>,
    identity: ServiceReader<dyn DiscussIdentityService>,
    project: ServiceReader<dyn ProjectSudoService>,
    config: PathBuf,
    context: BusRpcContext,
) {
    while let Some((request, projection)) = requests.recv().await {
        let TicketRequest { payload, reply_to } = request;
        match payload {
            TicketRequestPayload::RunBuild {
                build_id,
                build_name,
                answers,
                target,
            } => {
                let identity = identity.clone();
                let project = project.clone();
                let actor = actor.clone();
                let config = config.clone();
                let context = context.clone();
                tokio::spawn(async move {
                    let result = async {
                        let service = identity.get().ok_or(TicketError::BuildAttributionDenied)?;
                        let resolved = service
                            .resolve_session_identity(ResolveSessionIdentityInput {
                                issuer: projection.issuer,
                                subject: projection.sub,
                                allow_provider_label: false,
                            })
                            .await
                            .map_err(|_| TicketError::BuildAttributionDenied)?;
                        let correlated = match resolved.node_execution_id {
                            Some(node_id) => correlate_agent_node(&config, &context, node_id).await?,
                            None => None,
                        };
                        let local = if resolved.node_execution_id.is_some() {
                            correlated.is_some()
                        } else {
                            matches!(
                                (SessionStore {
                                    config_dir: config.clone()
                                })
                                .resolve_stage(resolved.discuss_session_id)
                                .await?,
                                SessionStageResolution::Resolved { .. }
                            )
                        };
                        if !local {
                            let service = project.get().ok_or(TicketError::BuildAttributionDenied)?;
                            return forward_delegated_build(
                                &config,
                                &context,
                                service.as_ref(),
                                &actor,
                                DelegatedBuild {
                                    session: resolved.discuss_session_id,
                                    node: resolved.node_execution_id,
                                    build_id,
                                    build_name,
                                    answers,
                                    target,
                                },
                            )
                            .await;
                        }
                        Ok::<_, TicketError>(ForwardBuild::Request(TicketRequestPayload::AttributedRunBuild {
                            build_id,
                            build_name,
                            answers: answers.unwrap_or_default(),
                            target,
                            attribution: BuildAttribution {
                                discuss_session_id: resolved.discuss_session_id,
                                node_execution_id: resolved.node_execution_id,
                                correlated,
                            },
                        }))
                    }
                    .await;
                    match result {
                        Ok(ForwardBuild::Started(run)) => {
                            let _ = reply_to.send(Ok(TicketResponse::BuildStarted { run }));
                        }
                        Ok(ForwardBuild::Request(payload)) => {
                            let request = TicketRequest { payload, reply_to };
                            if let Err(error) = actor.send(request).await {
                                let _ = error
                                    .0
                                    .reply_to
                                    .send(Err(TicketError::BuildAttributionDenied));
                            }
                        }
                        Err(error) => {
                            let _ = reply_to.send(Err(error));
                        }
                    }
                });
            }
            TicketRequestPayload::AwaitBuildResult { run_id } => {
                let identity = identity.clone();
                let actor = actor.clone();
                let config = config.clone();
                let context = context.clone();
                tokio::spawn(async move {
                    match local_phase(projection.clone(), &identity, &config, &context).await {
                        Ok((ticket_id, stage_number)) => {
                            let payload = TicketRequestPayload::AttributedAwaitBuildResult {
                                run_id,
                                ticket_id: Some(ticket_id),
                                stage_number: Some(stage_number),
                                claiming_session: None,
                            };
                            if let Err(error) = actor.send(TicketRequest { payload, reply_to }).await {
                                let _ = error
                                    .0
                                    .reply_to
                                    .send(Err(TicketError::BuildAttributionDenied));
                            }
                        }
                        Err(_) => {
                            let resolved = async {
                                let service = identity.get().ok_or(TicketError::BuildAttributionDenied)?;
                                service
                                    .resolve_session_identity(ResolveSessionIdentityInput {
                                        issuer: projection.issuer,
                                        subject: projection.sub,
                                        allow_provider_label: false,
                                    })
                                    .await
                                    .map_err(|_| TicketError::BuildAttributionDenied)
                            }
                            .await;
                            match resolved {
                                Ok(resolved) => {
                                    let payload = TicketRequestPayload::AttributedAwaitBuildResult {
                                        run_id,
                                        ticket_id: None,
                                        stage_number: None,
                                        claiming_session: Some(resolved.discuss_session_id),
                                    };
                                    if let Err(error) = actor.send(TicketRequest { payload, reply_to }).await {
                                        let _ = error
                                            .0
                                            .reply_to
                                            .send(Err(TicketError::BuildAttributionDenied));
                                    }
                                }
                                Err(error) => {
                                    let _ = reply_to.send(Err(error));
                                }
                            }
                        }
                    }
                });
            }
            TicketRequestPayload::MyAllocation => {
                let identity = identity.clone();
                let actor = actor.clone();
                tokio::spawn(async move {
                    match super::my_allocation::attribute(projection, &identity).await {
                        Ok(caller) => {
                            let payload = TicketRequestPayload::AttributedMyAllocation { caller };
                            if let Err(error) = actor.send(TicketRequest { payload, reply_to }).await {
                                let _ = error.0.reply_to.send(Err(TicketError::CallerUnverified));
                            }
                        }
                        Err(error) => {
                            let _ = reply_to.send(Err(error));
                        }
                    }
                });
            }
            TicketRequestPayload::MyWork | TicketRequestPayload::MyFileReviews => {
                let reviews = matches!(payload, TicketRequestPayload::MyFileReviews);
                let identity = identity.clone();
                let actor = actor.clone();
                let config = config.clone();
                tokio::spawn(async move {
                    match attribute(projection, &identity, config).await {
                        Ok(caller) => {
                            let payload = if reviews {
                                TicketRequestPayload::AttributedMyFileReviews { caller }
                            } else {
                                TicketRequestPayload::AttributedMyWork { caller }
                            };
                            if let Err(error) = actor.send(TicketRequest { payload, reply_to }).await {
                                let _ = error.0.reply_to.send(Err(TicketError::CallerUnverified));
                            }
                        }
                        Err(error) => {
                            let _ = reply_to.send(Err(error));
                        }
                    }
                });
            }
            payload => {
                let request = TicketRequest { payload, reply_to };
                if let Err(error) = forwarded.send((request, projection)).await {
                    let _ = error
                        .0
                        .0
                        .reply_to
                        .send(Err(TicketError::BuildAttributionDenied));
                }
            }
        }
    }
}

impl Actor {
    pub(super) async fn start_attributed_build(
        &self,
        request: TicketRequest,
        operations: &mut JoinSet<OperationCompletion>,
    ) {
        let TicketRequestPayload::AttributedRunBuild {
            build_id,
            build_name,
            answers,
            target,
            attribution,
        } = request.payload
        else {
            unreachable!()
        };
        let evidence = async {
            let (ticket_id, stage_number) = match (attribution.node_execution_id, attribution.correlated.as_ref()) {
                (Some(_), Some(correlation)) => (correlation.ticket_id.clone(), correlation.stage_number),
                (None, None) => match (SessionStore {
                    config_dir: self.config_dir.clone(),
                })
                .resolve_stage(attribution.discuss_session_id)
                .await?
                {
                    SessionStageResolution::Resolved {
                        ticket_id,
                        stage_number,
                    } => (ticket_id, stage_number),
                    SessionStageResolution::Absent { .. } => return Err(TicketError::BuildAttributionDenied),
                },
                _ => return Err(TicketError::BuildAttributionDenied),
            };
            let ticket = self.get_ticket(&ticket_id).await?;
            let entry = ticket
                .entries
                .iter()
                .find(|entry| entry.stage_number == stage_number)
                .filter(|entry| {
                    ticket.state == TicketState::Active
                        && ticket.current_stage == stage_number
                        && entry.status == EntryStatus::Running
                })
                .ok_or(TicketError::BuildAttributionDenied)?;
            let SequenceDefinition::Stage { stage } = &entry.definition else {
                return Err(TicketError::BuildAttributionDenied);
            };
            if attribution.node_execution_id.is_none() {
                let database = open_local_db(&self.config_dir).await?;
                let connection = connect_database(&database).await?;
                let mut rows = connection
                    .query(
                        INTERACTIVE_SESSION,
                        (
                            attribution.discuss_session_id.to_string(),
                            ticket_id.0.as_str(),
                            i64::from(stage_number),
                        ),
                    )
                    .await?;
                if rows.next().await?.is_none() {
                    return Err(TicketError::BuildAttributionDenied);
                }
            }
            if let Some(correlation) = attribution.correlated.as_ref()
                && (entry.child_flow_id != Some(correlation.flow_id)
                    || entry.execution_id != Some(correlation.execution_id))
            {
                return Err(TicketError::BuildAttributionDenied);
            }
            Ok((
                ticket_id,
                stage_number,
                ticket.project_id.clone(),
                stage.child.clone(),
                entry.child_flow_id,
                entry.execution_id,
            ))
        }
        .await;
        let (ticket_id, stage_number, project_id, child, flow_id, execution_id) = match evidence {
            Ok(evidence) => evidence,
            Err(error) => {
                let _ = request.reply_to.send(Err(error));
                return;
            }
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
                let build_id =
                    resolve_build(&config, &context, &project_id, &child, build_id, build_name.as_deref()).await?;
                let input = BuildRunRequest {
                    ticket_id,
                    build_id,
                    run_id: Uuid::new_v4(),
                    answers,
                    choice: match target {
                        None => BuildChoice::Default,
                        Some(BuildTarget::Local) => BuildChoice::Local,
                        Some(BuildTarget::Machine { machine_id }) => BuildChoice::Machine { machine_id },
                    },
                    origin: None,
                    admission: BuildAdmission::Agent {
                        session_id: attribution.discuss_session_id,
                        stage_number,
                        project_id,
                        child: Box::new(child),
                        flow_id,
                        execution_id,
                    },
                };
                Actor::prepare_build_run(config, context, project, ticket_service, input, broadcasts).await
            }
            .await;
            OperationCompletion::Build(request.reply_to, Box::new(result))
        });
    }
}
