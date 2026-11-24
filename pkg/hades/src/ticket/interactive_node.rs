use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use aves::bus::BusRpcContext;
use aves::flow::{
    BoundOutputs, CancellationDisposition, FlowExecutionId, FlowId, FlowRegistrationError, NodeKind,
    NodeKindDescriptor, NodeKindRegistration, NodeLifecycleContext, NodeLifecycleDispatchError, NodeLifecycleResult,
    SideEffectDisposition, WorkspacePreparation,
};
use aves::runtime::ServiceReader;
use aves::utils::database::connect_database;
use corv::{
    CancelSessionInput, DiscussError, DiscussSessionId, DiscussSessionSetup, DiscussStreamingService, LoadSessionInput,
    NewSessionInput, SendUserTurnInput, dispatch_load_session, send_new_session,
};
use tokio::task::JoinSet;
use uuid::Uuid;

use crate::gate::{
    DecisionKind, DecisionSigner, GateEvaluation, GatePolicySelection, GateSudoService, ListDecisionsInput,
    ReadGateProgressInput, dispatch_read_gate_progress,
};
use crate::project::delegation::{DelegationManifest, DelegationRecord};
use crate::project::{
    EnsureMode, EnsureSonyaScopeSessionInput, GetProjectInput, ListSonyaScopeSessionsInput,
    PrepareStageReviewWorkspaceInput, ProjectSudoService, ReadDelegationForFlowInput, SonyaScope, StageReviewWorkspace,
    dispatch_ensure_sonya_scope_session, dispatch_get_project, dispatch_list_sonya_scope_sessions,
    ensure_sonya_project,
};
use crate::todo::StageTodoSetup;
use crate::user::{GetUserStateInput, dispatch_get_user_state};
use crate::utils::database::open_local_db;
use crate::utils::error::YachError;
use crate::workshop::{
    GetLinkedContextTeamInput, LinkedContextTeam, MaterializeDelegatedContextInput, RecordContextLaunchInput,
    RecordContextLaunchSessionInput, WorkshopSudoService, dispatch_get_linked_context_team,
};

use super::actor::{Actor, OperationCompletion, shape_error};
use super::capabilities::{CapabilityStore, CapabilitySubject};
use super::domain::TicketSudoService;
use super::engine::StageRun;
use super::messages::{
    CancelInteractiveSessionInput, GetTicketInput, StartInteractiveSessionInput, TickInteractiveSessionInput,
    TicketBroadcast, TicketRequest, TicketRequestPayload, TicketResponse, dispatch_get_ticket,
};
use super::session_tooling::compose;
use super::shape;
use super::types::{
    ChildSource, InstructionState, InteractiveConfig, ProjectId, SequenceDefinition, StageDefinition, StageIdentity,
    Ticket, TicketError, TicketId, TicketState,
};

const INSERT_INTERACTIVE_SESSION: &str = include_str!("queries/insert_interactive_session.sql");
const INTERACTIVE_SESSION_BY_FLOW: &str = include_str!("queries/interactive_session_by_flow.sql");
const INTERACTIVE_FLOW_TICKET_STATE: &str = include_str!("queries/interactive_flow_ticket_state.sql");
const RECORD_INTERACTIVE_FAILURE: &str = include_str!("queries/record_interactive_failure.sql");
const CLEAR_INTERACTIVE_FAILURE: &str = include_str!("queries/clear_interactive_failure.sql");
const CLEAR_DELEGATED_SESSION_FAILURE: &str = include_str!("queries/clear_delegated_session_failure.sql");
const INTERACTIVE_SESSION_FAILED: &str = include_str!("queries/interactive_session_failed.sql");
const INTERACTIVE_SESSION_ROOT: &str = include_str!("queries/interactive_session_root.sql");
const DELEGATED_SESSION_INSERT: &str = include_str!("queries/delegated_session_insert.sql");
const DELEGATED_SESSION_GET: &str = include_str!("queries/delegated_session_get.sql");
const DELEGATED_SESSION_ROOT: &str = include_str!("queries/delegated_session_root.sql");
const SONYA_SESSION_ROOT: &str = include_str!("queries/sonya_session_root.sql");
const RESERVE_RECONCILIATION: &str = include_str!("queries/reserve_reconciliation.sql");
pub(super) const GET_RECONCILIATION: &str = include_str!("queries/get_reconciliation.sql");
const CLAIM_RECONCILIATION: &str = include_str!("queries/claim_reconciliation.sql");
const SENT_RECONCILIATION: &str = include_str!("queries/sent_reconciliation.sql");
const DELETE_RECONCILIATION: &str = include_str!("queries/delete_reconciliation.sql");
const RESERVED_RECONCILIATIONS: &str = include_str!("queries/reserved_reconciliations.sql");
pub(super) static RECONCILIATION_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
const DELEGATED_SESSION_FAILURE: &str = include_str!("queries/delegated_session_failure.sql");
const CLAIM_INTERACTIVE_INSTRUCTION: &str = include_str!("queries/claim_interactive_instruction.sql");
const UPDATE_INTERACTIVE_INSTRUCTION: &str = include_str!("queries/update_interactive_instruction.sql");
const GET_INTERACTIVE_INSTRUCTION: &str = include_str!("queries/get_interactive_instruction.sql");
const GET_CONVERSATION_INSTRUCTION: &str = include_str!("queries/get_conversation_instruction.sql");
const GET_TICKET_CONVERSATION_INSTRUCTION: &str = include_str!("queries/get_ticket_conversation_instruction.sql");
const CLAIM_CONVERSATION_INSTRUCTION: &str = include_str!("queries/claim_conversation_instruction.sql");
const SENT_CONVERSATION_INSTRUCTION: &str = include_str!("queries/sent_conversation_instruction.sql");
static CONVERSATION_INSTRUCTION_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Owner-visible blackboard binding for a ticket stage identity.
pub(super) const INTERACTIVE_STAGE_IDENTITY_INPUT: &str = "stage_identity";

struct NodeServices {
    ticket: Arc<dyn TicketSudoService>,
    context: BusRpcContext,
    workshop: ServiceReader<dyn WorkshopSudoService>,
    project: ServiceReader<dyn ProjectSudoService>,
}

#[async_trait]
trait LocalContextLaunch: Sync {
    async fn linked_team(
        &self,
        project: &str,
        leader: &str,
    ) -> Result<Option<LinkedContextTeam>, NodeLifecycleDispatchError>;
    async fn record_use(
        &self,
        project: &str,
        input: &StartInteractiveSessionInput,
        team: LinkedContextTeam,
    ) -> Result<(), NodeLifecycleDispatchError>;
    async fn start(&self, input: StartInteractiveSessionInput) -> Result<DiscussSessionId, NodeLifecycleDispatchError>;
    async fn record_session(
        &self,
        project: &str,
        flow: FlowId,
        execution: FlowExecutionId,
        session: DiscussSessionId,
    ) -> Result<(), NodeLifecycleDispatchError>;
}

#[async_trait]
impl LocalContextLaunch for NodeServices {
    async fn linked_team(
        &self,
        project: &str,
        leader: &str,
    ) -> Result<Option<LinkedContextTeam>, NodeLifecycleDispatchError> {
        Ok(dispatch_get_linked_context_team(
            &self.context,
            GetLinkedContextTeamInput {
                project_id: project.to_owned(),
                base_leader_id: leader.to_owned(),
            },
        )
        .await
        .map_err(|error| NodeLifecycleDispatchError::Owner(Box::new(error)))?
        .team)
    }

    async fn record_use(
        &self,
        project: &str,
        input: &StartInteractiveSessionInput,
        team: LinkedContextTeam,
    ) -> Result<(), NodeLifecycleDispatchError> {
        let workshop = self
            .workshop
            .get()
            .ok_or_else(|| NodeLifecycleDispatchError::Owner(Box::new(TicketError::LaunchAmbiguous)))?;
        workshop
            .record_context_launch(RecordContextLaunchInput {
                project_id: project.to_owned(),
                flow_id: input.flow_id,
                execution_id: input.execution_id,
                ticket_id: input.stage.ticket_id.clone(),
                stage: input.stage.stage_number,
                uses: team.skills,
            })
            .await
            .map_err(|error| NodeLifecycleDispatchError::Owner(Box::new(error)))?;
        Ok(())
    }

    async fn start(&self, input: StartInteractiveSessionInput) -> Result<DiscussSessionId, NodeLifecycleDispatchError> {
        Ok(self
            .ticket
            .start_interactive_session(input)
            .await
            .map_err(|error| NodeLifecycleDispatchError::Owner(Box::new(error)))?
            .session_id)
    }

    async fn record_session(
        &self,
        project: &str,
        flow: FlowId,
        execution: FlowExecutionId,
        session: DiscussSessionId,
    ) -> Result<(), NodeLifecycleDispatchError> {
        let workshop = self
            .workshop
            .get()
            .ok_or_else(|| NodeLifecycleDispatchError::Owner(Box::new(TicketError::LaunchAmbiguous)))?;
        workshop
            .record_context_launch_session(RecordContextLaunchSessionInput {
                project_id: project.to_owned(),
                flow_id: flow,
                execution_id: execution,
                session_id: session,
            })
            .await
            .map_err(|error| NodeLifecycleDispatchError::Owner(Box::new(error)))?;
        Ok(())
    }
}

async fn start_local_team(
    operations: &dyn LocalContextLaunch,
    project: &str,
    leader: &str,
    mut input: StartInteractiveSessionInput,
) -> Result<(), NodeLifecycleDispatchError> {
    let linked = operations.linked_team(project, leader).await?;
    if let Some(team) = linked {
        input.leader_override = Some(team.leader_id.clone());
        operations.record_use(project, &input, team).await?;
    }
    let has_context = input.leader_override.is_some();
    let flow = input.flow_id;
    let execution = input.execution_id;
    let session = operations.start(input).await?;
    if has_context {
        operations
            .record_session(project, flow, execution, session)
            .await?;
    }
    Ok(())
}

pub(super) fn registration(
    service: Arc<dyn TicketSudoService>,
    bus_context: BusRpcContext,
    workshop: ServiceReader<dyn WorkshopSudoService>,
    project: ServiceReader<dyn ProjectSudoService>,
) -> NodeKindRegistration {
    let descriptor = NodeKindDescriptor {
        kind: NodeKind::parse("YachInteractiveSession").expect("The interactive node kind is invalid."),
        cancellation: CancellationDisposition::Cancellable,
        side_effects: SideEffectDisposition::SideEffecting,
    };
    NodeKindRegistration::typed::<InteractiveConfig, _, _, _, _, _, _, _>(
        descriptor,
        |config| {
            if config.provider.trim().is_empty() {
                Err(FlowRegistrationError::Configuration {
                    message: "An interactive session needs a provider.".to_owned(),
                })
            } else {
                Ok(())
            }
        },
        |context, config| async move {
            let services = context
                .owner_state
                .as_ref()
                .and_then(|state| state.downcast_ref::<NodeServices>())
                .ok_or_else(|| {
                    NodeLifecycleDispatchError::Owner(Box::new(std::io::Error::other(
                        "Ticket service must publish once.",
                    )))
                })?;
            let stage: StageIdentity = serde_json::from_value(
                context
                    .inputs
                    .get(INTERACTIVE_STAGE_IDENTITY_INPUT)
                    .cloned()
                    .ok_or_else(|| {
                        NodeLifecycleDispatchError::Owner(Box::new(std::io::Error::other(
                            "The interactive session needs a phase identity.",
                        )))
                    })?,
            )
            .map_err(|error| NodeLifecycleDispatchError::Owner(Box::new(error)))?;
            let flow_id = context.correlation.flow_id;
            let execution_id = context.correlation.flow_execution_id;
            let linked = if let Some(CapabilitySubject::Team(leader_id)) = &config.subject {
                let project_service = services
                    .project
                    .get()
                    .ok_or_else(|| NodeLifecycleDispatchError::Owner(Box::new(TicketError::ProjectNotFound)))?;
                let delegated = project_service
                    .read_delegation_for_flow(ReadDelegationForFlowInput { flow_id })
                    .await
                    .map_err(|error| NodeLifecycleDispatchError::Owner(Box::new(error)))?;
                if let Some(record) = delegated.record {
                    if record.manifest.flow_id != flow_id
                        || record.execution_id.is_some_and(|id| id != execution_id)
                        || record.manifest.interactive_subject != config.subject
                        || record
                            .manifest
                            .definition
                            .blackboard_defaults
                            .get(INTERACTIVE_STAGE_IDENTITY_INPUT)
                            != Some(
                                &serde_json::to_value(&stage)
                                    .map_err(|error| NodeLifecycleDispatchError::Owner(Box::new(error)))?,
                            )
                    {
                        return Err(NodeLifecycleDispatchError::Owner(Box::new(
                            TicketError::LaunchAmbiguous,
                        )));
                    }
                    if let Some(delegated_context) = record.manifest.context {
                        if delegated_context.leader_base != *leader_id {
                            return Err(NodeLifecycleDispatchError::Owner(Box::new(
                                TicketError::LaunchAmbiguous,
                            )));
                        }
                        let project_id = record.manifest.project_id;
                        let workshop = services
                            .workshop
                            .get()
                            .ok_or_else(|| NodeLifecycleDispatchError::Owner(Box::new(TicketError::LaunchAmbiguous)))?;
                        let result = workshop
                            .materialize_delegated_context(MaterializeDelegatedContextInput {
                                project_id: project_id.clone(),
                                context: delegated_context,
                                flow_id,
                                execution_id,
                                ticket_id: stage.ticket_id.clone(),
                                stage: stage.stage_number,
                            })
                            .await
                            .map_err(|error| NodeLifecycleDispatchError::Owner(Box::new(error)))?;
                        Some((project_id, result.leader_id))
                    } else {
                        None
                    }
                } else {
                    let ticket = dispatch_get_ticket(
                        &services.context,
                        GetTicketInput {
                            ticket_id: stage.ticket_id.clone(),
                        },
                    )
                    .await
                    .map_err(|error| NodeLifecycleDispatchError::Owner(Box::new(error)))?
                    .ticket;
                    let project_id = ticket.project_id.0;
                    let leader_id = leader_id.clone();
                    start_local_team(
                        services,
                        &project_id,
                        &leader_id,
                        StartInteractiveSessionInput {
                            stage,
                            flow_id,
                            execution_id,
                            config,
                            execution_root: context.execution_root,
                            leader_override: None,
                        },
                    )
                    .await?;
                    return Ok(NodeLifecycleResult::Running);
                }
            } else {
                None
            };
            let started = services
                .ticket
                .start_interactive_session(StartInteractiveSessionInput {
                    stage,
                    flow_id,
                    execution_id,
                    config,
                    execution_root: context.execution_root,
                    leader_override: linked.as_ref().map(|(_, leader)| leader.clone()),
                })
                .await
                .map_err(|error| NodeLifecycleDispatchError::Owner(Box::new(error)))?;
            if let Some((project_id, _)) = linked {
                let workshop = services
                    .workshop
                    .get()
                    .ok_or_else(|| NodeLifecycleDispatchError::Owner(Box::new(TicketError::LaunchAmbiguous)))?;
                workshop
                    .record_context_launch_session(RecordContextLaunchSessionInput {
                        project_id,
                        flow_id,
                        execution_id,
                        session_id: started.session_id,
                    })
                    .await
                    .map_err(|error| NodeLifecycleDispatchError::Owner(Box::new(error)))?;
            }
            Ok(NodeLifecycleResult::Running)
        },
        |context: NodeLifecycleContext, _config| async move {
            let service = owner_service(&context)?;
            let output = service
                .tick_interactive_session(TickInteractiveSessionInput {
                    flow_id: context.correlation.flow_id,
                    execution_id: context.correlation.flow_execution_id,
                })
                .await
                .map_err(|error| NodeLifecycleDispatchError::Owner(Box::new(error)))?;
            match output.decision {
                None | Some(DecisionKind::Decline) => Ok(NodeLifecycleResult::Running),
                Some(DecisionKind::Approval | DecisionKind::Override) => Ok(NodeLifecycleResult::Succeeded {
                    outputs: BoundOutputs::default(),
                    state: serde_json::Value::Null,
                }),
            }
        },
        |context: NodeLifecycleContext, _config| async move {
            let service = owner_service(&context)?;
            service
                .cancel_interactive_session(CancelInteractiveSessionInput {
                    flow_id: context.correlation.flow_id,
                    execution_id: context.correlation.flow_execution_id,
                })
                .await
                .map_err(|error| NodeLifecycleDispatchError::Owner(Box::new(error)))?;
            Ok(NodeLifecycleResult::Failed {
                message: "The interactive phase was cancelled.".to_owned(),
                state: serde_json::Value::Null,
            })
        },
        Some(Arc::new(NodeServices {
            ticket: service,
            context: bus_context,
            workshop,
            project,
        })),
        WorkspacePreparation::new(),
    )
}

fn owner_service(context: &NodeLifecycleContext) -> Result<&Arc<dyn TicketSudoService>, NodeLifecycleDispatchError> {
    context
        .owner_state
        .as_ref()
        .and_then(|state| state.downcast_ref::<NodeServices>())
        .map(|services| &services.ticket)
        .ok_or_else(|| {
            NodeLifecycleDispatchError::Owner(Box::new(std::io::Error::other("Ticket service must publish once.")))
        })
}

/// Prepare a review workspace and verify that it belongs to the requested stage run.
pub(super) async fn prepare_review_workspace(
    project: &dyn ProjectSudoService,
    input: PrepareStageReviewWorkspaceInput,
) -> Result<StageReviewWorkspace, TicketError> {
    let flow_id = input.flow_id;
    let execution_id = input.execution_id;
    let workspace = project
        .prepare_stage_review_workspace(input)
        .await
        .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?
        .workspace;
    match &workspace {
        StageReviewWorkspace::Ready {
            flow_id: actual_flow,
            execution_id: actual_execution,
            ..
        } if *actual_flow != flow_id || *actual_execution != execution_id => Err(TicketError::LaunchAmbiguous),
        _ => Ok(workspace),
    }
}

/// Retry pending reconciliation briefs for this ticket.
pub(super) async fn reconcile_sonya(
    config_dir: &Path,
    context: &BusRpcContext,
    project: &dyn ProjectSudoService,
    discuss: Option<&dyn DiscussStreamingService>,
    ticket: &Ticket,
) -> Result<(), YachError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(RESERVED_RECONCILIATIONS, (ticket.id.0.as_str(),))
        .await
        .map_err(TicketError::from)?;
    let mut pending = Vec::new();
    while let Some(row) = rows.next().await.map_err(TicketError::from)? {
        pending.push((
            row.get::<i64>(0).map_err(TicketError::from)?,
            row.get::<String>(1).map_err(TicketError::from)?,
        ));
    }
    drop(rows);
    for (stage, execution) in pending {
        if ticket.state != TicketState::Active {
            connection
                .execute(DELETE_RECONCILIATION, (ticket.id.0.as_str(), stage, execution.as_str()))
                .await
                .map_err(TicketError::from)?;
            continue;
        }
        let stage_number = u32::try_from(stage).map_err(|_| TicketError::StageNumberInvalid)?;
        let Some(entry) = ticket
            .entries
            .iter()
            .find(|entry| entry.stage_number == stage_number)
        else {
            connection
                .execute(DELETE_RECONCILIATION, (ticket.id.0.as_str(), stage, execution.as_str()))
                .await
                .map_err(TicketError::from)?;
            continue;
        };
        let (Some(flow_id), Some(execution_id)) = (entry.child_flow_id, entry.execution_id) else {
            connection
                .execute(DELETE_RECONCILIATION, (ticket.id.0.as_str(), stage, execution.as_str()))
                .await
                .map_err(TicketError::from)?;
            continue;
        };
        if ticket.current_stage != stage_number || execution_id.to_string() != execution {
            connection
                .execute(DELETE_RECONCILIATION, (ticket.id.0.as_str(), stage, execution.as_str()))
                .await
                .map_err(TicketError::from)?;
            continue;
        }
        ensure_reconciliation(
            config_dir,
            context,
            project,
            discuss,
            ticket,
            StageRun {
                stage_number,
                flow_id,
                execution_id,
            },
        )
        .await?;
    }
    Ok(())
}

/// Read the provider directly configured on a stage, if any.
pub(super) fn stage_sonya_provider(definition: &SequenceDefinition) -> Option<String> {
    match definition {
        SequenceDefinition::Stage { stage } => match &stage.child {
            ChildSource::Agent { config } => Some(config.provider.clone()),
            ChildSource::Interactive { config } | ChildSource::Conversation { config } => Some(config.provider.clone()),
            _ => None,
        },
        _ => None,
    }
}

/// Prefer the stage, project, application, then selected user provider.
pub(super) async fn resolve_sonya_provider(
    context: &BusRpcContext,
    project_id: &ProjectId,
    preferred: Option<String>,
) -> Result<Option<String>, YachError> {
    if preferred.is_some() {
        return Ok(preferred);
    }
    let sessions = dispatch_list_sonya_scope_sessions(context, ListSonyaScopeSessionsInput {})
        .await
        .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?
        .sessions;
    let provider = sessions
        .iter()
        .find(|session| matches!(&session.scope, SonyaScope::Project { project_id: id } if id == project_id))
        .or_else(|| {
            sessions
                .iter()
                .find(|session| matches!(&session.scope, SonyaScope::Application))
        })
        .map(|session| session.provider.clone());
    if provider.is_some() {
        return Ok(provider);
    }
    Ok(dispatch_get_user_state(context, GetUserStateInput {})
        .await?
        .state
        .first_touch
        .selected_provider)
}

/// Deliver a durable reconciliation brief to the ticket's Sonya conversation.
pub(super) async fn ensure_reconciliation(
    config_dir: &Path,
    context: &BusRpcContext,
    _project: &dyn ProjectSudoService,
    discuss: Option<&dyn DiscussStreamingService>,
    ticket: &Ticket,
    run: StageRun,
) -> Result<(), YachError> {
    let _guard = RECONCILIATION_LOCK.lock().await;
    let input = || ReadGateProgressInput {
        ticket_id: ticket.id.0.clone(),
        stage_number: run.stage_number,
    };
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let execution = run.execution_id.to_string();
    let key = (ticket.id.0.as_str(), i64::from(run.stage_number), execution.as_str());
    let progress = dispatch_read_gate_progress(context, input())
        .await
        .map_err(TicketError::Gate)?
        .progress;
    let Some(_) = progress.filter(|p| {
        p.execution_id() == Some(run.execution_id) && p.opening.is_none() && p.evaluation == GateEvaluation::Blocked
    }) else {
        connection
            .execute(DELETE_RECONCILIATION, key)
            .await
            .map_err(TicketError::from)?;
        return Ok(());
    };
    connection
        .execute(RESERVE_RECONCILIATION, key)
        .await
        .map_err(TicketError::from)?;
    let mut rows = connection
        .query(GET_RECONCILIATION, key)
        .await
        .map_err(TicketError::from)?;
    let row = rows
        .next()
        .await
        .map_err(TicketError::from)?
        .ok_or(TicketError::LaunchAmbiguous)?;
    let status: String = row.get(0).map_err(TicketError::from)?;
    let baseline: Option<i64> = row.get(1).map_err(TicketError::from)?;
    let claimed_text: Option<String> = row.get(2).map_err(TicketError::from)?;
    drop(rows);
    let current = dispatch_read_gate_progress(context, input())
        .await
        .map_err(TicketError::Gate)?
        .progress;
    if current.as_ref().is_none_or(|p| {
        p.opening.is_some() || p.execution_id() != Some(run.execution_id) || p.evaluation != GateEvaluation::Blocked
    }) {
        connection
            .execute(DELETE_RECONCILIATION, key)
            .await
            .map_err(TicketError::from)?;
        return Ok(());
    }
    if status == "sent" {
        return Ok(());
    }
    let Some(discuss) = discuss else { return Ok(()) };
    let associations = dispatch_list_sonya_scope_sessions(context, ListSonyaScopeSessionsInput {})
        .await
        .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?;
    let association = associations
        .sessions
        .into_iter()
        .find(|session| matches!(&session.scope, SonyaScope::Ticket { ticket_id } if ticket_id == &ticket.id));
    let provider = if let Some(association) = association {
        Some(association.provider)
    } else {
        let preferred = ticket
            .entries
            .first()
            .and_then(|entry| stage_sonya_provider(&entry.definition));
        resolve_sonya_provider(context, &ticket.project_id, preferred).await?
    };
    let Some(provider) = provider else {
        return Ok(());
    };
    let ensured = dispatch_ensure_sonya_scope_session(
        context,
        EnsureSonyaScopeSessionInput {
            scope: SonyaScope::Ticket {
                ticket_id: ticket.id.clone(),
            },
            mode: EnsureMode::Launch,
            provider,
            tooling: Default::default(),
        },
    )
    .await
    .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?;
    if ensured.deferred {
        return Ok(());
    }
    let id = ensured.session_id;
    let Ok(output) = dispatch_load_session(context, LoadSessionInput { discuss_session_id: id }).await else {
        return Ok(());
    };
    if output.session.active_turn {
        return Ok(());
    }
    let current = dispatch_read_gate_progress(context, input())
        .await
        .map_err(TicketError::Gate)?
        .progress;
    if current.as_ref().is_none_or(|p| {
        p.opening.is_some() || p.execution_id() != Some(run.execution_id) || p.evaluation != GateEvaluation::Blocked
    }) {
        connection
            .execute(DELETE_RECONCILIATION, key)
            .await
            .map_err(TicketError::from)?;
        return Ok(());
    }
    let text = if status == "ready" {
        let rules = current
            .as_ref()
            .ok_or(TicketError::LaunchAmbiguous)?
            .rules
            .iter()
            .map(|rule| {
                super::prompts::reconciliation_rule(&rule.role_id, rule.required_approvals, rule.eligible, rule.yes)
            })
            .collect::<Vec<_>>()
            .join("\n");
        let text = super::prompts::reconciliation_brief(&ticket.id.0, run.stage_number, &execution, &rules);
        let last_user = output
            .turns
            .iter()
            .filter(|turn| turn.role == "user")
            .map(|turn| turn.position)
            .max();
        if last_user.is_none()
            && output
                .turns
                .iter()
                .map(|turn| turn.position)
                .min()
                .is_some_and(|position| position > 0)
        {
            return Ok(());
        }
        let baseline = last_user.unwrap_or(-1);
        if connection
            .execute(CLAIM_RECONCILIATION, (key.0, key.1, key.2, baseline, text.as_str()))
            .await
            .map_err(TicketError::from)?
            != 1
        {
            return Ok(());
        }
        text
    } else if status == "claimed" {
        let (Some(baseline), Some(text)) = (baseline, claimed_text) else {
            return Ok(());
        };
        let complete = output
            .turns
            .iter()
            .map(|turn| turn.position)
            .min()
            .map_or(baseline == -1, |min| min <= baseline.saturating_add(1));
        if !complete {
            return Ok(());
        }
        let mut found = false;
        for turn in output
            .turns
            .iter()
            .filter(|turn| turn.role == "user" && turn.position > baseline)
        {
            let Ok(value) = serde_json::from_str::<serde_json::Value>(&turn.content_json) else {
                return Ok(());
            };
            let Some(turn_text) = value.get("text").and_then(serde_json::Value::as_str) else {
                return Ok(());
            };
            if turn_text == text {
                found = true;
                break;
            }
        }
        if found {
            connection
                .execute(SENT_RECONCILIATION, key)
                .await
                .map_err(TicketError::from)?;
            return Ok(());
        }
        text
    } else {
        return Err(TicketError::LaunchAmbiguous.into());
    };
    let current = dispatch_read_gate_progress(context, input())
        .await
        .map_err(TicketError::Gate)?
        .progress;
    if current.as_ref().is_none_or(|p| {
        p.opening.is_some() || p.execution_id() != Some(run.execution_id) || p.evaluation != GateEvaluation::Blocked
    }) {
        connection
            .execute(DELETE_RECONCILIATION, key)
            .await
            .map_err(TicketError::from)?;
        return Ok(());
    }
    if let Err(error) = discuss
        .send_user_turn(SendUserTurnInput {
            discuss_session_id: id,
            text,
            images: Vec::new(),
            resource_links: Vec::new(),
        })
        .await
    {
        tracing::warn!(%error, "Sonya reconciliation brief failed");
        return Ok(());
    }
    connection
        .execute(SENT_RECONCILIATION, key)
        .await
        .map_err(TicketError::from)?;
    Ok(())
}

pub(super) struct InteractiveServices {
    pub(super) config_dir: PathBuf,
    pub(super) bus_context: BusRpcContext,
    pub(super) project: ServiceReader<dyn ProjectSudoService>,
    pub(super) gate: ServiceReader<dyn GateSudoService>,
    pub(super) discuss: ServiceReader<dyn DiscussStreamingService>,
    pub(super) broadcasts: tokio::sync::mpsc::Sender<TicketBroadcast>,
    pub(super) interactive_failure_recording_failed: bool,
    pub(super) instruction_delivery: Arc<tokio::sync::Mutex<()>>,
    pub(super) interactive_start: Arc<tokio::sync::Mutex<()>>,
}

impl Actor {
    /// Create the single conversation stage and approval gate for a just-do-it ticket.
    pub(super) async fn create_just_do_it(
        &self,
        project_id: String,
        title: String,
        provider: String,
        creation_key: Option<String>,
        work_instruction: Option<String>,
    ) -> Result<Ticket, TicketError> {
        let stage = StageDefinition {
            name: Some(super::types::TicketSessionIdentity::Perform.stable_name()),
            child: ChildSource::Conversation {
                config: InteractiveConfig {
                    provider,
                    subject: None,
                    tooling: Default::default(),
                },
            },
            gate: GatePolicySelection::UserOpen,
            permission_set_ids: Vec::new(),
            todo: StageTodoSetup::Unconfigured,
            workspace: Default::default(),
        };
        self.create_ticket_inner(
            project_id,
            title,
            vec![SequenceDefinition::Stage { stage }],
            true,
            None,
            (creation_key, work_instruction),
        )
        .await
    }

    pub(super) fn start_interactive_operation(
        &self,
        request: TicketRequest,
        operations: &mut JoinSet<OperationCompletion>,
        tracked_ticket: Option<TicketId>,
    ) {
        let services = self.interactive_services();
        operations.spawn(async move {
            let result = match request.payload {
                TicketRequestPayload::StartInteractiveSession {
                    stage,
                    flow_id,
                    execution_id,
                    config,
                    execution_root,
                    leader_override,
                } => services
                    .start_interactive_session(stage, flow_id, execution_id, config, execution_root, leader_override)
                    .await
                    .map(|session_id| TicketResponse::InteractiveSessionStarted { session_id }),
                TicketRequestPayload::TickInteractiveSession { flow_id, execution_id } => services
                    .tick_interactive_session(flow_id, execution_id)
                    .await
                    .map(|decision| TicketResponse::InteractiveSessionTicked { decision }),
                _ => unreachable!(),
            };
            let _ = request.reply_to.send(result);
            tracked_ticket.map_or(OperationCompletion::Complete, OperationCompletion::Ticket)
        });
    }

    pub(super) fn interactive_services(&self) -> InteractiveServices {
        InteractiveServices {
            config_dir: self.config_dir.clone(),
            bus_context: self.bus_context.clone(),
            project: self.project.clone(),
            gate: self.gate.clone(),
            discuss: self.discuss.clone(),
            broadcasts: self.broadcasts.clone(),
            interactive_failure_recording_failed: self.interactive_failure_recording_failed,
            instruction_delivery: self.instruction_delivery.clone(),
            interactive_start: self.interactive_start.clone(),
        }
    }
}

/// Whether the ticket's instruction still awaits a delivery attempt in its Sonya conversation.
pub(super) async fn conversation_instruction_pending(config_dir: &Path, ticket: &Ticket) -> Result<bool, TicketError> {
    if ticket.work_instruction.is_none() {
        return Ok(false);
    }
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(GET_TICKET_CONVERSATION_INSTRUCTION, (ticket.id.0.as_str(),))
        .await?;
    let Some(row) = rows.next().await? else { return Ok(true) };
    let state = row
        .get::<Option<String>>(0)?
        .map(|state| serde_json::from_value::<InstructionState>(serde_json::Value::String(state)))
        .transpose()?;
    Ok(!matches!(
        state,
        Some(InstructionState::Sent | InstructionState::Unknown)
    ))
}

/// Deliver the ticket's instruction once to its shared Sonya conversation.
pub(super) async fn deliver_conversation_instruction(
    context: &BusRpcContext,
    discuss: &dyn DiscussStreamingService,
    config_dir: &Path,
    ticket_id: &TicketId,
    session_id: DiscussSessionId,
) -> Result<(), TicketError> {
    let ticket = dispatch_get_ticket(
        context,
        GetTicketInput {
            ticket_id: ticket_id.clone(),
        },
    )
    .await?
    .ticket;
    let Some(instruction) = ticket.work_instruction else {
        return Ok(());
    };
    let _guard = CONVERSATION_INSTRUCTION_LOCK.lock().await;
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let session = session_id.to_string();
    let key = (ticket_id.0.as_str(), session.as_str());
    let mut rows = connection.query(GET_CONVERSATION_INSTRUCTION, key).await?;
    let row = rows.next().await?.ok_or(TicketError::NotFound)?;
    let state: Option<String> = row.get(0)?;
    let baseline: Option<i64> = row.get(1)?;
    let claimed_text: Option<String> = row.get(2)?;
    drop(rows);
    if state.as_deref() == Some(InstructionState::Sent.database_key()) {
        return Ok(());
    }
    let Ok(output) = dispatch_load_session(
        context,
        LoadSessionInput {
            discuss_session_id: session_id,
        },
    )
    .await
    else {
        return Ok(());
    };
    let text = if state.is_none() || state.as_deref() == Some(InstructionState::Ready.database_key()) {
        let baseline = output
            .turns
            .iter()
            .map(|turn| turn.position)
            .max()
            .unwrap_or(-1);
        if connection
            .execute(
                CLAIM_CONVERSATION_INSTRUCTION,
                (key.0, key.1, baseline, instruction.as_str()),
            )
            .await?
            != 1
        {
            return Ok(());
        }
        instruction
    } else if state.as_deref() == Some(InstructionState::Claimed.database_key()) {
        let (Some(baseline), Some(text)) = (baseline, claimed_text) else {
            return Ok(());
        };
        for turn in output
            .turns
            .iter()
            .filter(|turn| turn.role == "user" && turn.position > baseline)
        {
            let Ok(value) = serde_json::from_str::<serde_json::Value>(&turn.content_json) else {
                return Ok(());
            };
            let Some(turn_text) = value.get("text").and_then(serde_json::Value::as_str) else {
                return Ok(());
            };
            if turn_text == text {
                connection
                    .execute(SENT_CONVERSATION_INSTRUCTION, key)
                    .await?;
                return Ok(());
            }
        }
        let complete = output
            .turns
            .iter()
            .map(|turn| turn.position)
            .min()
            .map_or(baseline == -1, |min| min == 0 || min <= baseline.saturating_add(1));
        if !complete {
            return Ok(());
        }
        text
    } else {
        return Err(TicketError::LaunchAmbiguous);
    };
    if let Err(error) = discuss
        .send_user_turn(SendUserTurnInput {
            discuss_session_id: session_id,
            text,
            images: Vec::new(),
            resource_links: Vec::new(),
        })
        .await
    {
        tracing::warn!(%error, "Conversation instruction delivery uncertain");
        return Ok(());
    }
    connection
        .execute(SENT_CONVERSATION_INSTRUCTION, key)
        .await?;
    Ok(())
}

impl InteractiveServices {
    pub(super) async fn record_interactive_failure(
        &self,
        session_id: DiscussSessionId,
        error: DiscussError,
    ) -> Result<(), TicketError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        connection
            .execute(
                RECORD_INTERACTIVE_FAILURE,
                (session_id.to_string(), serde_json::to_string(&error)?),
            )
            .await?;
        connection
            .execute(
                DELEGATED_SESSION_FAILURE,
                (session_id.to_string(), serde_json::to_string(&error)?),
            )
            .await?;
        Ok(())
    }

    /// Clears a recorded failure once its session is ready again.
    pub(super) async fn clear_interactive_failure(&self, session_id: DiscussSessionId) -> Result<(), TicketError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        connection
            .execute(CLEAR_INTERACTIVE_FAILURE, (session_id.to_string(),))
            .await?;
        connection
            .execute(CLEAR_DELEGATED_SESSION_FAILURE, (session_id.to_string(),))
            .await?;
        Ok(())
    }

    pub(super) async fn interactive_session_root(
        &self,
        session_id: DiscussSessionId,
    ) -> Result<Option<PathBuf>, TicketError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(INTERACTIVE_SESSION_ROOT, (session_id.to_string(),))
            .await?;
        if let Some(row) = rows.next().await? {
            return Ok(Some(PathBuf::from(row.get::<String>(0)?)));
        }
        drop(rows);
        let mut rows = connection
            .query(DELEGATED_SESSION_ROOT, (session_id.to_string(),))
            .await?;
        if let Some(row) = rows.next().await? {
            return Ok(Some(PathBuf::from(row.get::<String>(0)?)));
        }
        drop(rows);
        let mut rows = connection
            .query(SONYA_SESSION_ROOT, (session_id.to_string(),))
            .await?;
        if let Some(row) = rows.next().await? {
            let root: Option<String> = row.get(0)?;
            drop(rows);
            if let Some(root) = root {
                return Ok(Some(PathBuf::from(root)));
            }
            let sonya = ensure_sonya_project(&self.config_dir)
                .await
                .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?;
            return Ok(Some(
                sonya
                    .local_root()
                    .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?
                    .to_path_buf(),
            ));
        }
        drop(rows);
        Ok(None)
    }

    async fn delegation_for_flow(&self, flow_id: FlowId) -> Result<Option<(Uuid, DelegationRecord)>, TicketError> {
        let project = self.project.get().ok_or(TicketError::NotFound)?;
        let output = project
            .read_delegation_for_flow(ReadDelegationForFlowInput { flow_id })
            .await
            .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?;
        match (output.delegation_id, output.record) {
            (Some(id), Some(record)) => Ok(Some((id, record))),
            (None, None) => Ok(None),
            _ => Err(TicketError::LaunchAmbiguous),
        }
    }

    pub(super) async fn start_interactive_session(
        &self,
        stage: StageIdentity,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
        config: InteractiveConfig,
        execution_root: PathBuf,
        leader_override: Option<String>,
    ) -> Result<DiscussSessionId, TicketError> {
        let _guard = self.interactive_start.lock().await;
        if super::archive::hidden(&self.config_dir, &stage.ticket_id).await? {
            return Err(TicketError::NotFound);
        }
        match shape::read_ticket(&self.config_dir, &stage.ticket_id, &Default::default()).await {
            Ok(ticket) if ticket.state != TicketState::Active => return Err(TicketError::StageFrozen),
            Ok(_) | Err(TicketError::NotFound) => {}
            Err(error) => return Err(error),
        }
        if let Some((delegation_id, record)) = self.delegation_for_flow(flow_id).await? {
            if record.manifest.flow_id != flow_id
                || record.execution_id.is_some_and(|id| id != execution_id)
                || record
                    .manifest
                    .definition
                    .blackboard_defaults
                    .get(INTERACTIVE_STAGE_IDENTITY_INPUT)
                    != Some(&serde_json::to_value(&stage)?)
            {
                return Err(TicketError::LaunchAmbiguous);
            }
            let (session_id, root, _) =
                reserve_delegated_session(&self.config_dir, delegation_id, flow_id, execution_id, &execution_root)
                    .await?;
            let jwt = self.bus_context.jwt()?;
            let sender = self.bus_context.bus_sender()?;
            send_new_session(
                jwt,
                &sender,
                delegated_session_input(record.manifest, config.provider, session_id, root, leader_override),
            )
            .await
            .map_err(shape_error)?;
            return Ok(session_id);
        }
        let ticket = dispatch_get_ticket(
            &self.bus_context,
            GetTicketInput {
                ticket_id: stage.ticket_id.clone(),
            },
        )
        .await?
        .ticket;
        if ticket.state != TicketState::Active {
            return Err(TicketError::StageFrozen);
        }
        let entry = ticket
            .entries
            .iter()
            .find(|entry| entry.stage_number == stage.stage_number)
            .ok_or(TicketError::StageNumberInvalid)?;
        if ticket.current_stage != stage.stage_number || entry.child_flow_id != Some(flow_id) {
            return Err(TicketError::NotFound);
        }
        let store = CapabilityStore {
            config_dir: self.config_dir.clone(),
            bus_requests: self.bus_context.clone(),
        };
        let launch_config = compose(
            &store,
            &ticket.project_id.0,
            flow_id,
            config.subject.as_ref(),
            &config.tooling,
        )
        .await?;
        let session_id = if entry.session_id.is_some() {
            self.interactive_session(flow_id, execution_id).await?.2
        } else {
            self.insert_interactive_session(&stage, execution_id, &execution_root)
                .await?
        };
        let execution_root = self
            .interactive_session_root(session_id)
            .await?
            .ok_or(TicketError::NotFound)?;
        let project_name = project_name(&self.bus_context, &ticket.project_id.0).await?;
        let session_name = ticket.stage_session_name(&project_name, stage.stage_number);
        let jwt = self.bus_context.jwt()?;
        let sender = self.bus_context.bus_sender()?;
        send_new_session(
            jwt,
            &sender,
            NewSessionInput {
                launch_config,
                discuss_session_id: session_id,
                agent_key: config.provider,
                session_name: Some(session_name),
                setup: Some(session_setup(config.subject.as_ref(), leader_override)),
                session_cwd: Some(execution_root),
                application_mcp_enabled: None,
            },
        )
        .await
        .map_err(shape_error)?;
        if let Some(instruction) = &ticket.work_instruction {
            self.deliver_interactive_instruction(session_id, instruction)
                .await?;
        }
        Ok(session_id)
    }

    async fn insert_interactive_session(
        &self,
        stage: &StageIdentity,
        execution_id: FlowExecutionId,
        execution_root: &Path,
    ) -> Result<DiscussSessionId, TicketError> {
        let session_id = DiscussSessionId::new();
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let root = execution_root
            .to_str()
            .ok_or(TicketError::StageNumberInvalid)?;
        connection
            .execute(
                INSERT_INTERACTIVE_SESSION,
                (
                    stage.ticket_id.0.clone(),
                    i64::from(stage.stage_number),
                    session_id.to_string(),
                    execution_id.to_string(),
                    root,
                ),
            )
            .await?;
        let _ = self
            .broadcasts
            .send(TicketBroadcast::TicketChanged {
                ticket_id: stage.ticket_id.clone(),
            })
            .await;
        Ok(session_id)
    }

    async fn deliver_interactive_instruction(
        &self,
        session_id: DiscussSessionId,
        instruction: &str,
    ) -> Result<(), TicketError> {
        let _guard = self.instruction_delivery.lock().await;
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        if connection
            .execute(CLAIM_INTERACTIVE_INSTRUCTION, (session_id.to_string(),))
            .await?
            != 1
        {
            return Ok(());
        }
        let Some(discuss) = self.discuss.get() else {
            return Ok(());
        };
        match discuss
            .send_user_turn(SendUserTurnInput {
                discuss_session_id: session_id,
                text: instruction.to_owned(),
                images: Vec::new(),
                resource_links: Vec::new(),
            })
            .await
        {
            Ok(_) => {
                connection
                    .execute(
                        UPDATE_INTERACTIVE_INSTRUCTION,
                        (session_id.to_string(), InstructionState::Sent.database_key()),
                    )
                    .await?;
            }
            Err(_) => tracing::warn!("Interactive instruction delivery uncertain"),
        }
        Ok(())
    }

    async fn reconcile_interactive_instruction(
        &self,
        ticket_id: &str,
        session_id: DiscussSessionId,
    ) -> Result<(), TicketError> {
        let _guard = self.instruction_delivery.lock().await;
        if interactive_instruction_state(&self.config_dir, session_id).await? != Some(InstructionState::Claimed) {
            return Ok(());
        }
        let ticket = dispatch_get_ticket(
            &self.bus_context,
            GetTicketInput {
                ticket_id: TicketId(ticket_id.to_owned()),
            },
        )
        .await?
        .ticket;
        let Some(instruction) = ticket.work_instruction else {
            return Ok(());
        };
        let Ok(output) = dispatch_load_session(
            &self.bus_context,
            LoadSessionInput {
                discuss_session_id: session_id,
            },
        )
        .await
        else {
            return Ok(());
        };
        let complete_prefix = output.turns.iter().map(|turn| turn.position).min() == Some(0);
        let matches = output
            .turns
            .iter()
            .filter(|turn| turn.role == "user")
            .min_by_key(|turn| turn.position)
            .filter(|_| complete_prefix)
            .and_then(|turn| serde_json::from_str::<serde_json::Value>(&turn.content_json).ok())
            .and_then(|value| {
                value
                    .get("text")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned)
            })
            .is_some_and(|text| text == instruction);
        let state = if matches {
            InstructionState::Sent
        } else {
            InstructionState::Unknown
        };
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        connection
            .execute(
                UPDATE_INTERACTIVE_INSTRUCTION,
                (session_id.to_string(), state.database_key()),
            )
            .await?;
        let _ = self
            .broadcasts
            .send(TicketBroadcast::TicketChanged {
                ticket_id: TicketId(ticket_id.to_owned()),
            })
            .await;
        Ok(())
    }

    async fn interactive_session(
        &self,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    ) -> Result<(String, u32, DiscussSessionId, Option<DiscussError>), TicketError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(
                INTERACTIVE_SESSION_BY_FLOW,
                (flow_id.to_string(), execution_id.to_string()),
            )
            .await?;
        let row = rows.next().await?.ok_or(TicketError::NotFound)?;
        let stage = u32::try_from(row.get::<i64>(1)?).map_err(|_| TicketError::StageNumberInvalid)?;
        let session = serde_json::from_value(serde_json::Value::String(row.get(2)?))?;
        let failure = row
            .get::<Option<String>>(3)?
            .map(|value| serde_json::from_str(&value))
            .transpose()?;
        Ok((row.get(0)?, stage, session, failure))
    }

    pub(super) async fn tick_interactive_session(
        &self,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    ) -> Result<Option<DecisionKind>, TicketError> {
        if self.interactive_failure_recording_failed {
            return Err(TicketError::InteractiveFailureRecordingUnavailable);
        }
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(
                INTERACTIVE_FLOW_TICKET_STATE,
                (flow_id.to_string(), execution_id.to_string()),
            )
            .await?;
        if let Some(row) = rows.next().await? {
            let state: TicketState = serde_json::from_str(&row.get::<String>(0)?)?;
            if state != TicketState::Active {
                return Err(TicketError::StageFrozen);
            }
        }
        drop(rows);
        if let Some((id, record)) = self.delegation_for_flow(flow_id).await? {
            if record
                .execution_id
                .is_some_and(|execution| execution != execution_id)
            {
                return Err(TicketError::LaunchAmbiguous);
            }
            return delegated_tick(&self.config_dir, id, flow_id, execution_id).await;
        }
        // A recorded session failure leaves the phase running: the session can be reconnected, and the
        // ticket shows it as disconnected until it is.
        let (ticket_id, stage_number, session_id, _) = self.interactive_session(flow_id, execution_id).await?;
        let ticket = shape::read_ticket(&self.config_dir, &TicketId(ticket_id.clone()), &Default::default()).await?;
        if ticket.state != TicketState::Active || super::archive::hidden(&self.config_dir, &ticket.id).await? {
            return Err(TicketError::StageFrozen);
        }
        self.reconcile_interactive_instruction(&ticket_id, session_id)
            .await?;
        let gate = self.gate.get().ok_or(TicketError::NotFound)?;
        let decisions = gate
            .list_decisions(ListDecisionsInput {
                ticket_id: ticket_id.clone(),
                stage_number,
            })
            .await
            .map_err(shape_error)?
            .decisions;
        // Override ends through Flow's abort; historical declines do not affect the live session.
        let latest = decisions.iter().rev().find(|decision| match decision.kind {
            DecisionKind::Approval => {
                decision.signer == DecisionSigner::User
                    && decision.basis.as_ref().is_some_and(|basis| {
                        basis.ticket_id == ticket_id
                            && basis.stage_number == stage_number
                            && basis.execution_id == execution_id
                    })
            }
            DecisionKind::Override => true,
            DecisionKind::Decline => false,
        });
        Ok(latest
            .filter(|decision| decision.kind == DecisionKind::Approval)
            .map(|decision| decision.kind))
    }

    pub(super) async fn cancel_interactive_session(
        &self,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    ) -> Result<(), TicketError> {
        if let Some((id, record)) = self.delegation_for_flow(flow_id).await? {
            if record
                .execution_id
                .is_some_and(|execution| execution != execution_id)
            {
                return Err(TicketError::LaunchAmbiguous);
            }
            let (session_id, _, _) = read_delegated_session(&self.config_dir, id, flow_id, execution_id).await?;
            self.cancel_recorded_session(session_id).await;
            return Ok(());
        }
        let (_, _, session_id, _) = self.interactive_session(flow_id, execution_id).await?;
        self.cancel_recorded_session(session_id).await;
        Ok(())
    }

    async fn cancel_recorded_session(&self, session_id: DiscussSessionId) {
        if let Some(service) = self.discuss.get() {
            match tokio::time::timeout(
                Duration::from_secs(1),
                service.cancel_session(CancelSessionInput {
                    discuss_session_id: session_id,
                }),
            )
            .await
            {
                Ok(Ok(_)) => {}
                Ok(Err(_)) => tracing::warn!(%session_id, "Interactive session cancellation failed"),
                Err(_) => tracing::warn!(%session_id, "Interactive session cancellation timed out"),
            }
        } else {
            tracing::warn!(%session_id, "Interactive session cancellation service unavailable");
        }
    }
}

/// Whether a local interactive session's last recorded state is a failure not yet cleared by a reconnect.
pub(super) async fn interactive_session_failed(
    config_dir: &Path,
    session_id: DiscussSessionId,
) -> Result<bool, TicketError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(INTERACTIVE_SESSION_FAILED, (session_id.to_string(),))
        .await?;
    Ok(rows.next().await?.is_some())
}

/// Read the durable instruction state for one local interactive session.
pub(super) async fn interactive_instruction_state(
    config_dir: &Path,
    session_id: DiscussSessionId,
) -> Result<Option<InstructionState>, TicketError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(GET_INTERACTIVE_INSTRUCTION, (session_id.to_string(),))
        .await?;
    let Some(row) = rows.next().await? else { return Ok(None) };
    row.get::<Option<String>>(0)?
        .map(|state| serde_json::from_value(serde_json::Value::String(state)))
        .transpose()
        .map_err(TicketError::from)
}

/// The project's display name, used to name the sessions Yach starts for it.
pub(super) async fn project_name(context: &BusRpcContext, project_id: &str) -> Result<String, TicketError> {
    Ok(dispatch_get_project(
        context,
        GetProjectInput {
            project_id: project_id.to_owned(),
        },
    )
    .await
    .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?
    .project
    .name)
}

/// How an interactive session launches: a team's leader at the session root, an installed custom agent, or the
/// provider's default agent when no subject is set. A linked Context team overrides only a team's leader.
fn session_setup(subject: Option<&CapabilitySubject>, leader_override: Option<String>) -> DiscussSessionSetup {
    match subject {
        Some(CapabilitySubject::Team(leader_id)) => DiscussSessionSetup::TeamAtRoot {
            leader_id: leader_override.unwrap_or_else(|| leader_id.clone()),
        },
        Some(CapabilitySubject::Agent(agent_id)) => DiscussSessionSetup::Agent {
            agent_id: agent_id.clone(),
        },
        None => DiscussSessionSetup::Provider {
            config_overrides: Default::default(),
        },
    }
}

fn delegated_session_input(
    manifest: DelegationManifest,
    provider: String,
    session_id: DiscussSessionId,
    root: PathBuf,
    leader_override: Option<String>,
) -> NewSessionInput {
    NewSessionInput {
        launch_config: manifest.interactive_launch,
        discuss_session_id: session_id,
        agent_key: provider,
        session_name: Some(manifest.session_name.unwrap_or(manifest.definition.name)),
        setup: Some(session_setup(manifest.interactive_subject.as_ref(), leader_override)),
        session_cwd: Some(root),
        application_mcp_enabled: None,
    }
}

async fn reserve_delegated_session(
    config_dir: &Path,
    id: Uuid,
    flow: FlowId,
    execution: FlowExecutionId,
    root: &Path,
) -> Result<(DiscussSessionId, PathBuf, Option<DiscussError>), TicketError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let root = root.to_str().ok_or(TicketError::StageNumberInvalid)?;
    connection
        .execute(
            DELEGATED_SESSION_INSERT,
            (
                id.to_string(),
                flow.to_string(),
                execution.to_string(),
                DiscussSessionId::new().to_string(),
                root,
            ),
        )
        .await?;
    let result = read_delegated_session(config_dir, id, flow, execution).await?;
    if result.1 != *root {
        return Err(TicketError::LaunchAmbiguous);
    }
    Ok(result)
}

async fn read_delegated_session(
    config_dir: &Path,
    id: Uuid,
    flow: FlowId,
    execution: FlowExecutionId,
) -> Result<(DiscussSessionId, PathBuf, Option<DiscussError>), TicketError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(DELEGATED_SESSION_GET, (id.to_string(),))
        .await?;
    let row = rows.next().await?.ok_or(TicketError::NotFound)?;
    if row.get::<String>(0)? != flow.to_string() || row.get::<String>(1)? != execution.to_string() {
        return Err(TicketError::LaunchAmbiguous);
    }
    let session = serde_json::from_value(serde_json::Value::String(row.get(2)?))?;
    let root = PathBuf::from(row.get::<String>(3)?);
    let failure = row
        .get::<Option<String>>(4)?
        .map(|value| serde_json::from_str(&value))
        .transpose()?;
    Ok((session, root, failure))
}

async fn delegated_tick(
    config_dir: &Path,
    id: Uuid,
    flow: FlowId,
    execution: FlowExecutionId,
) -> Result<Option<DecisionKind>, TicketError> {
    // As for local sessions, a failed delegated session waits to be reconnected rather than failing the phase.
    read_delegated_session(config_dir, id, flow, execution).await?;
    Ok(None)
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;
    use aves::flow::NodeLifecycleDispatchError;
    use aves::flow::{FlowExecutionId, FlowId};
    use std::sync::Mutex;
    use uuid::Uuid;

    use super::{
        LinkedContextTeam, LocalContextLaunch, StartInteractiveSessionInput, delegated_session_input, delegated_tick,
        read_delegated_session, reserve_delegated_session, session_setup, start_local_team,
    };
    use crate::project::delegation::DelegationManifest;
    use crate::ticket::types::{InteractiveConfig, StageIdentity};
    use crate::ticket::{CapabilitySubject, TicketId};
    use crate::utils::migrations::apply_all_migrations;
    use corv::DiscussSessionSetup;

    #[test]
    fn the_subject_chooses_how_the_session_launches() {
        assert_eq!(
            session_setup(Some(&CapabilitySubject::Agent("reviewer".into())), None),
            DiscussSessionSetup::Agent {
                agent_id: "reviewer".into()
            }
        );
        assert_eq!(
            session_setup(Some(&CapabilitySubject::Team("leader".into())), None),
            DiscussSessionSetup::TeamAtRoot {
                leader_id: "leader".into()
            }
        );
        assert_eq!(
            session_setup(None, None),
            DiscussSessionSetup::Provider {
                config_overrides: Default::default()
            }
        );
    }

    #[derive(Debug, PartialEq)]
    enum Call {
        Lookup(String, String),
        Record(String, i64),
        Start(Option<String>),
        Session,
    }

    struct FakeLaunch {
        team: Option<LinkedContextTeam>,
        calls: Mutex<Vec<Call>>,
    }

    #[async_trait]
    impl LocalContextLaunch for FakeLaunch {
        async fn linked_team(
            &self,
            project: &str,
            leader: &str,
        ) -> Result<Option<LinkedContextTeam>, NodeLifecycleDispatchError> {
            self.calls
                .lock()
                .unwrap()
                .push(Call::Lookup(project.into(), leader.into()));
            Ok(self.team.clone())
        }

        async fn record_use(
            &self,
            _project: &str,
            _input: &StartInteractiveSessionInput,
            team: LinkedContextTeam,
        ) -> Result<(), NodeLifecycleDispatchError> {
            for skill in team.skills {
                self.calls
                    .lock()
                    .unwrap()
                    .push(Call::Record(skill.work_item_id, skill.revision));
            }
            Ok(())
        }

        async fn start(
            &self,
            input: StartInteractiveSessionInput,
        ) -> Result<corv::DiscussSessionId, NodeLifecycleDispatchError> {
            self.calls
                .lock()
                .unwrap()
                .push(Call::Start(input.leader_override));
            Ok(corv::DiscussSessionId::new())
        }

        async fn record_session(
            &self,
            _project: &str,
            _flow: FlowId,
            _execution: FlowExecutionId,
            _session: corv::DiscussSessionId,
        ) -> Result<(), NodeLifecycleDispatchError> {
            self.calls.lock().unwrap().push(Call::Session);
            Ok(())
        }
    }

    fn team_launch_input() -> StartInteractiveSessionInput {
        StartInteractiveSessionInput {
            stage: StageIdentity {
                ticket_id: TicketId("ticket".into()),
                stage_number: 1,
            },
            flow_id: FlowId(Uuid::new_v4()),
            execution_id: FlowExecutionId(Uuid::new_v4()),
            config: InteractiveConfig {
                provider: "provider".into(),
                subject: Some(CapabilitySubject::Team("base".into())),
                tooling: Default::default(),
            },
            execution_root: "/workspace".into(),
            leader_override: None,
        }
    }

    #[tokio::test]
    async fn linked_context_is_recorded_before_start_with_custom_leader() {
        let team = serde_json::from_value(serde_json::json!({
            "leaderId": "custom", "skills": [{ "workItemId": "item", "revision": 7, "skillId": "skill" }]
        }))
        .unwrap();
        let fake = FakeLaunch {
            team: Some(team),
            calls: Mutex::new(Vec::new()),
        };
        start_local_team(&fake, "project", "base", team_launch_input())
            .await
            .unwrap();
        assert_eq!(
            *fake.calls.lock().unwrap(),
            vec![
                Call::Lookup("project".into(), "base".into()),
                Call::Record("item".into(), 7),
                Call::Start(Some("custom".into())),
                Call::Session,
            ]
        );
    }

    #[tokio::test]
    async fn no_link_starts_base_team_without_context_evidence() {
        let fake = FakeLaunch {
            team: None,
            calls: Mutex::new(Vec::new()),
        };
        start_local_team(&fake, "project", "base", team_launch_input())
            .await
            .unwrap();
        assert_eq!(
            *fake.calls.lock().unwrap(),
            vec![Call::Lookup("project".into(), "base".into()), Call::Start(None),]
        );
    }

    #[tokio::test]
    async fn delegated_session_reservation_reuses_id_without_a_ticket() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let id = Uuid::new_v4();
        let flow = FlowId(Uuid::new_v4());
        let execution = FlowExecutionId(Uuid::new_v4());
        let first = reserve_delegated_session(dir.path(), id, flow, execution, dir.path())
            .await
            .unwrap();
        let retry = reserve_delegated_session(dir.path(), id, flow, execution, dir.path())
            .await
            .unwrap();
        assert_eq!(first.0, retry.0);
        assert_eq!(retry.1, dir.path());
        assert!(
            delegated_tick(dir.path(), id, flow, execution)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            read_delegated_session(dir.path(), id, flow, FlowExecutionId(Uuid::new_v4()))
                .await
                .is_err()
        );
    }

    #[test]
    fn delegated_new_session_uses_frozen_manifest_configuration() {
        let flow = FlowId(Uuid::new_v4());
        let issuer = aves::auth::MachineIssuerId::from(iroh::SecretKey::from_bytes(&[4; 32]).public());
        let manifest: DelegationManifest = serde_json::from_value(serde_json::json!({
            "project_id": "p", "controller": issuer, "executor": issuer,
            "flow_id": flow, "base_commit": "a".repeat(40), "transfer_grants": [],
            "interactive_launch": {"plugin_references": ["frozen-plugin"]},
            "interactive_subject": {"team": "leader"},
            "definition": {"flow_id": flow, "name": "flow", "revision": 1,
                "graph": {"version": 1, "root": {"type": "Leaf", "node": {
                    "node_kind": "EchoNode", "id": Uuid::new_v4(), "label": "echo",
                    "constraints": {"runtime": {}, "capabilities": []},
                    "data_space": {"code_paths": [], "state_paths": []},
                    "configuration": {}, "inputs": [], "outputs": []}}},
                "blackboard_defaults": {}, "editor_metadata": {}, "automatic_enabled": false, "workspace_mappings": []}
        }))
        .unwrap();
        let session = corv::DiscussSessionId::new();
        let overridden = delegated_session_input(
            manifest.clone(),
            "provider".into(),
            session,
            "/workspace".into(),
            Some("context-leader".into()),
        );
        assert!(
            matches!(overridden.setup, Some(corv::DiscussSessionSetup::TeamAtRoot { leader_id }) if leader_id == "context-leader")
        );
        let input = delegated_session_input(manifest, "provider".into(), session, "/workspace".into(), None);
        assert_eq!(input.launch_config.unwrap().plugin_references, vec!["frozen-plugin"]);
        assert_eq!(input.discuss_session_id, session);
        assert!(
            matches!(input.setup, Some(corv::DiscussSessionSetup::TeamAtRoot { leader_id }) if leader_id == "leader")
        );
    }
}
