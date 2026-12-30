use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use aves::bus::BusRpcContext;
use aves::flow::{
    BoundOutputs, CancellationDisposition, FlowExecutionId, FlowId, FlowRegistrationError, NodeKind,
    NodeKindDescriptor, NodeKindRegistration, NodeLifecycleContext, NodeLifecycleDispatchError, NodeLifecycleResult,
    SideEffectDisposition, WorkspacePreparation,
};
use aves::runtime::ServiceReader;
use aves::utils::database::{DatabaseError, connect_database};
use corv::{
    CancelSessionInput, DiscussError, DiscussSessionId, DiscussSessionSetup, DiscussStreamingService,
    GetConfigOptionsInput, GetSessionModesInput, LoadSessionInput, NewSessionInput, SendUserTurnInput,
    SetConfigOptionInput, dispatch_get_config_options, dispatch_get_session_modes, dispatch_load_session,
    dispatch_set_config_option,
};
use tokio::task::JoinSet;
use uuid::Uuid;

use crate::app::ProfileRoots;
use crate::gate::{
    DecisionKind, DecisionSigner, GateError, GateEvaluation, GateSudoService, ListDecisionsInput,
    ReadGateProgressInput, dispatch_read_gate_progress,
};
use crate::project::delegation::{DelegationManifest, DelegationRecord};
use crate::project::{
    EnsureMode, EnsureSonyaScopeSessionInput, GetProjectInput, ListSonyaScopeSessionsInput,
    PrepareStageReviewWorkspaceInput, Project, ProjectError, ProjectMachineKind, ProjectSudoService,
    ReadDelegationForFlowInput, SonyaScope, StageReviewWorkspace, dispatch_ensure_sonya_scope_session,
    dispatch_get_project, dispatch_list_sonya_scope_sessions, ensure_sonya_project,
};

use crate::user::{GetUserStateInput, ListSavedResponsesInput, dispatch_get_user_state, dispatch_list_saved_responses};
use crate::utils::config::load_chat_provider_settings;
use crate::utils::database::open_local_db;
use crate::utils::error::YachError;
use crate::utils::session_enqueue::SessionEnqueueHandle;

use super::actor::{Actor, OperationCompletion, shape_error};
use super::compose::session_tooling;
use super::domain::TicketSudoService;
use super::engine::StageRun;
use super::launch::{interactive_prompt, response_message};
use super::messages::{
    CancelInteractiveSessionInput, GetTicketInput, StartInteractiveSessionInput, TickInteractiveSessionInput,
    TicketBroadcast, TicketRequest, TicketRequestPayload, TicketResponse, dispatch_get_ticket,
};
use super::shape;
use super::storage_error::TicketStorageError;
use super::types::CapabilitySubject;
use super::types::{
    InstructionState, InteractiveConfig, ProjectId, StageIdentity, Ticket, TicketError, TicketId, TicketState,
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
const CLAIM_DELEGATED_INSTRUCTION: &str = include_str!("queries/delegated_claim_instruction.sql");
const UPDATE_DELEGATED_INSTRUCTION: &str = include_str!("queries/delegated_update_instruction.sql");
const GET_DELEGATED_INSTRUCTION: &str = include_str!("queries/delegated_get_instruction.sql");
const RECORDED_SESSION_STAGE: &str = include_str!("queries/resolve_session_stage.sql");

async fn recorded_root(
    config_dir: &Path,
    session_id: DiscussSessionId,
) -> Result<(Option<PathBuf>, Option<TicketId>, Option<u32>), TicketError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut root = None;
    for query in [INTERACTIVE_SESSION_ROOT, DELEGATED_SESSION_ROOT, SONYA_SESSION_ROOT] {
        let mut rows = connection.query(query, (session_id.to_string(),)).await?;
        if let Some(row) = rows.next().await? {
            root = row.get::<Option<String>>(0)?.map(PathBuf::from);
            break;
        }
    }
    if root.is_none() {
        return Ok((None, None, None));
    }
    let mut rows = connection
        .query(RECORDED_SESSION_STAGE, (session_id.to_string(),))
        .await?;
    if let Some(row) = rows.next().await? {
        let ticket = TicketId(row.get(0)?);
        let stage = u32::try_from(row.get::<i64>(1)?).map_err(|_| TicketError::StageNumberInvalid)?;
        return Ok((root, Some(ticket), Some(stage)));
    }
    Ok((root, None, None))
}

/// Owner-visible blackboard binding for a ticket stage identity.
pub(super) const INTERACTIVE_STAGE_IDENTITY_INPUT: &str = "stage_identity";

struct NodeServices {
    ticket: Arc<dyn TicketSudoService>,
    project: ServiceReader<dyn ProjectSudoService>,
}

pub(super) fn registration(
    service: Arc<dyn TicketSudoService>,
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
            if matches!(&config.subject, Some(CapabilitySubject::Team(_))) {
                let project_service = services
                    .project
                    .get()
                    .ok_or_else(|| NodeLifecycleDispatchError::Owner(Box::new(TicketError::ProjectNotFound)))?;
                let delegated = project_service
                    .read_delegation_for_flow(ReadDelegationForFlowInput { flow_id })
                    .await
                    .map_err(|error| NodeLifecycleDispatchError::Owner(Box::new(error)))?;
                if let Some(record) = delegated.record
                    && (record.manifest.flow_id != flow_id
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
                            ))
                {
                    return Err(NodeLifecycleDispatchError::Owner(Box::new(
                        TicketError::LaunchAmbiguous,
                    )));
                }
            }
            services
                .ticket
                .start_interactive_session(StartInteractiveSessionInput {
                    stage,
                    flow_id,
                    execution_id,
                    config,
                    execution_root: context.execution_root,
                    leader_override: None,
                })
                .await
                .map_err(|error| NodeLifecycleDispatchError::Owner(Box::new(error)))?;
            Ok(NodeLifecycleResult::Running)
        },
        |context: NodeLifecycleContext, _config| async move {
            let service = owner_service(&context)?;
            let output = match service
                .tick_interactive_session(TickInteractiveSessionInput {
                    flow_id: context.correlation.flow_id,
                    execution_id: context.correlation.flow_execution_id,
                })
                .await
            {
                Ok(output) => output,
                Err(error) if temporarily_unavailable(&error) => {
                    tracing::debug!(execution_id = %context.correlation.flow_execution_id, ?error,
                        "Interactive phase state check deferred until the next tick");
                    return Ok(NodeLifecycleResult::Running);
                }
                Err(error) => return Err(NodeLifecycleDispatchError::Owner(Box::new(error))),
            };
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
            project,
        })),
        WorkspacePreparation::new(),
    )
}

/// An unreachable Ticket or Project service or busy storage is not evidence that the session failed.
fn temporarily_unavailable(error: &TicketError) -> bool {
    let query = match error {
        TicketError::ChannelSend { .. } | TicketError::ChannelRecv { .. } => return true,
        TicketError::ProjectValidation(error) => {
            return matches!(error.as_ref(), ProjectError::ChannelSend | ProjectError::ChannelReceive);
        }
        TicketError::Query(error) | TicketError::Gate(GateError::Query(error)) => error,
        TicketError::Database(error) | TicketError::Gate(GateError::Database(error)) => match error {
            DatabaseError::Database(error) | DatabaseError::OpenDatabase { source: error, .. } => error,
            DatabaseError::CreateDirectory { source, .. } => return source.kind() == ErrorKind::StorageFull,
            _ => return false,
        },
        TicketError::Session(error) => match error.as_ref() {
            TicketStorageError::Query(error) => error,
            _ => return false,
        },
        _ => return false,
    };
    matches!(
        query,
        turso::Error::IoError(ErrorKind::StorageFull, _)
            | turso::Error::DatabaseFull(_)
            | turso::Error::Busy(_)
            | turso::Error::BusySnapshot(_)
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

/// Deliver a durable reconciliation brief to the project's Sonya conversation.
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
    // The brief goes to the project's Sonya, naming the ticket; tickets have no Sonya of their own.
    let Some(provider) = resolve_sonya_provider(context, &ticket.project_id, None).await? else {
        return Ok(());
    };
    let ensured = dispatch_ensure_sonya_scope_session(
        context,
        EnsureSonyaScopeSessionInput {
            scope: SonyaScope::Project {
                project_id: ticket.project_id.clone(),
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
    let Ok(output) = dispatch_load_session(
        context,
        LoadSessionInput {
            discuss_session_id: id,
            page: None,
        },
    )
    .await
    else {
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
            audio: Vec::new(),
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
    pub(super) roots: ProfileRoots,
    pub(super) bus_context: BusRpcContext,
    pub(super) project: ServiceReader<dyn ProjectSudoService>,
    pub(super) gate: ServiceReader<dyn GateSudoService>,
    pub(super) discuss: ServiceReader<dyn DiscussStreamingService>,
    pub(super) broadcasts: tokio::sync::mpsc::Sender<TicketBroadcast>,
    pub(super) instruction_delivery: Arc<tokio::sync::Mutex<()>>,
    pub(super) interactive_start: Arc<tokio::sync::Mutex<()>>,
    pub(super) enqueue: SessionEnqueueHandle,
}

impl Actor {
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
            roots: self.roots.clone(),
            bus_context: self.bus_context.clone(),
            project: self.project.clone(),
            gate: self.gate.clone(),
            discuss: self.discuss.clone(),
            broadcasts: self.broadcasts.clone(),
            instruction_delivery: self.instruction_delivery.clone(),
            interactive_start: self.interactive_start.clone(),
            enqueue: self.session_enqueue.clone(),
        }
    }
}

impl InteractiveServices {
    pub(super) async fn record_interactive_failure(
        &self,
        session_id: DiscussSessionId,
        error: DiscussError,
    ) -> Result<(), TicketError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let updated = connection
            .execute(
                RECORD_INTERACTIVE_FAILURE,
                (session_id.to_string(), serde_json::to_string(&error)?),
            )
            .await?;
        if updated == 0 {
            super::queries::fail_merge_back_session(&connection, session_id).await?;
        }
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

    pub(super) async fn recorded_session_root(
        &self,
        session_id: DiscussSessionId,
    ) -> Result<(Option<PathBuf>, Option<TicketId>, Option<u32>), TicketError> {
        recorded_root(&self.config_dir, session_id).await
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
            let sonya = ensure_sonya_project(&self.roots)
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
        let began = Instant::now();
        let guard = self.interactive_start.lock().await;
        let locked_ms = began.elapsed().as_millis() as u64;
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
            let (session_id, root, newly_reserved) =
                reserve_delegated_session(&self.config_dir, delegation_id, flow_id, execution_id, &execution_root)
                    .await?;
            drop(guard);
            let prompt = record.manifest.interactive_initial_prompt.clone();
            self.enqueue
                .start_session(
                    &self.bus_context,
                    delegated_session_input(
                        record.manifest,
                        config.provider.clone(),
                        session_id,
                        root,
                        leader_override,
                    ),
                )
                .await
                .map_err(shape_error)?;
            if newly_reserved
                && let Err(error) = self
                    .apply_interactive_provider_preferences(&config.provider, session_id)
                    .await
            {
                tracing::warn!(%session_id, ?error, "Could not apply new phase session provider defaults");
            }
            if let Some(prompt) = prompt.as_deref() {
                self.deliver_delegated_instruction(delegation_id, session_id, prompt)
                    .await?;
            }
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
        let mut launch_config = session_tooling(&config.tooling).unwrap_or_default();
        launch_config.project_id = Some(ticket.project_id.0.clone());
        let (session_id, newly_reserved) = if entry.session_id.is_some() {
            (self.interactive_session(flow_id, execution_id).await?.2, false)
        } else {
            (
                self.insert_interactive_session(&stage, execution_id, &execution_root)
                    .await?,
                true,
            )
        };
        let execution_root = self
            .interactive_session_root(session_id)
            .await?
            .ok_or(TicketError::NotFound)?;
        drop(guard);
        let project = session_project(&self.bus_context, &ticket.project_id.0).await?;
        let response = if let Some(id) = config.response_id {
            dispatch_list_saved_responses(&self.bus_context, ListSavedResponsesInput {})
                .await
                .ok()
                .and_then(|output| response_message(id, output.responses))
        } else {
            None
        };
        let first_turn = interactive_prompt(response.as_deref(), &ticket, &project);
        let requires_mcp_isolation = entry.definition.user_workspace()
            && project.machine_kind == ProjectMachineKind::UserRepository
            && project.local_root().is_ok();
        let session_name = if config.new_chat.is_some() {
            ticket.title.clone()
        } else {
            ticket.stage_session_name(&project.name, stage.stage_number)
        };
        let setup = config.new_chat.as_ref().map_or_else(
            || session_setup(config.subject.as_ref(), leader_override),
            |chat| chat.session_setup(),
        );
        let composed_ms = began.elapsed().as_millis() as u64;
        self.enqueue
            .start_session(
                &self.bus_context,
                NewSessionInput {
                    requires_mcp_isolation,
                    launch_config: Some(launch_config),
                    discuss_session_id: session_id,
                    agent_key: config.provider.clone(),
                    session_name: Some(session_name),
                    setup: Some(setup),
                    session_cwd: Some(execution_root),
                    application_mcp_enabled: None,
                },
            )
            .await
            .map_err(shape_error)?;
        if newly_reserved
            && config.new_chat.is_none()
            && let Err(error) = self
                .apply_interactive_provider_preferences(&config.provider, session_id)
                .await
        {
            tracing::warn!(%session_id, ?error, "Could not apply new phase session provider defaults");
        }
        let session_ms = began.elapsed().as_millis() as u64;
        if let Some(instruction) = &first_turn {
            self.deliver_interactive_instruction(session_id, instruction)
                .await?;
        }
        tracing::debug!(
            %session_id,
            locked_ms,
            composed_ms,
            session_ms,
            instructed_ms = began.elapsed().as_millis() as u64,
            "Interactive phase session start finished"
        );
        Ok(session_id)
    }

    /// Apply remembered settings to the agent that actually booted, before the opening turn.
    async fn apply_interactive_provider_preferences(
        &self,
        provider: &str,
        id: DiscussSessionId,
    ) -> Result<(), TicketError> {
        let bus = &self.bus_context;
        let settings = load_chat_provider_settings(bus)
            .await
            .map_err(TicketStorageError::from)?;
        let Some(models) = settings.provider_agent_models.get(provider) else {
            return Ok(());
        };
        // Unlike the cached config read, this asks the live worker and waits for ACP setup to finish.
        dispatch_get_session_modes(bus, GetSessionModesInput { discuss_session_id: id })
            .await
            .map_err(shape_error)?;
        let read = || dispatch_get_config_options(bus, GetConfigOptionsInput { discuss_session_id: id });
        let set = |config_id: String, value: String| async move {
            // The worker publishes capabilities separately from the modes reply.
            let mut retries = 3;
            loop {
                match dispatch_set_config_option(
                    bus,
                    SetConfigOptionInput {
                        discuss_session_id: id,
                        config_id: config_id.clone(),
                        value: value.clone(),
                    },
                )
                .await
                {
                    Err(DiscussError::UnsupportedCapability { capability })
                        if capability == "set_config_option" && retries > 0 =>
                    {
                        retries -= 1;
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                    result => break result,
                }
            }
        };
        let mut config = read().await.map_err(shape_error)?;
        let Some(agent) = config
            .options
            .iter()
            .find(|option| Some(&option.id) == config.agent_config_option_id.as_ref())
        else {
            return Ok(());
        };
        let Some(model) = models.get(&agent.value) else {
            return Ok(());
        };
        let Some(model_option) = config
            .options
            .iter()
            .find(|option| (option.category == "model" || option.id == "model") && option.id != agent.id)
        else {
            return Ok(());
        };
        let model_id = model_option.id.clone();
        if model_option.value != *model {
            if !model_option
                .options
                .iter()
                .any(|choice| choice.value == *model)
            {
                return Ok(());
            }
            set(model_id.clone(), model.clone())
                .await
                .map_err(shape_error)?;
            config = read().await.map_err(shape_error)?;
        }
        if !config
            .options
            .iter()
            .any(|option| option.id == model_id && option.value == *model)
        {
            return Ok(());
        }
        if let Some(efforts) = settings
            .provider_model_efforts
            .get(provider)
            .and_then(|models| models.get(model))
        {
            for option in config.options {
                if option.id != model_id
                    && Some(&option.id) != config.agent_config_option_id.as_ref()
                    && let Some(value) = efforts.get(&option.id)
                    && option.value != *value
                    && option.options.iter().any(|choice| choice.value == *value)
                {
                    set(option.id, value.clone()).await.map_err(shape_error)?;
                }
            }
        }
        Ok(())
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
            .execute(CLAIM_INTERACTIVE_INSTRUCTION, (session_id.to_string(), instruction))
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
                audio: Vec::new(),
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

    async fn deliver_delegated_instruction(
        &self,
        delegation_id: Uuid,
        session_id: DiscussSessionId,
        prompt: &str,
    ) -> Result<(), TicketError> {
        let _guard = self.instruction_delivery.lock().await;
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        if !claim_delegated_instruction(&connection, delegation_id).await? {
            return Ok(());
        }
        let Some(discuss) = self.discuss.get() else {
            return Ok(());
        };
        match discuss
            .send_user_turn(SendUserTurnInput {
                discuss_session_id: session_id,
                text: prompt.to_owned(),
                images: Vec::new(),
                resource_links: Vec::new(),
                audio: Vec::new(),
            })
            .await
        {
            Ok(_) => {
                connection
                    .execute(
                        UPDATE_DELEGATED_INSTRUCTION,
                        (delegation_id.to_string(), InstructionState::Sent.database_key()),
                    )
                    .await?;
            }
            Err(_) => tracing::warn!("Delegated interactive instruction delivery uncertain"),
        }
        Ok(())
    }

    async fn reconcile_delegated_instruction(
        &self,
        delegation_id: Uuid,
        session_id: DiscussSessionId,
        prompt: Option<&str>,
    ) -> Result<(), TicketError> {
        let _guard = self.instruction_delivery.lock().await;
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(GET_DELEGATED_INSTRUCTION, (delegation_id.to_string(),))
            .await?;
        let Some(row) = rows.next().await? else { return Ok(()) };
        let state: Option<String> = row.get(0)?;
        drop(rows);
        if state.as_deref() != Some("claimed") {
            return Ok(());
        }
        let Ok(output) = dispatch_load_session(
            &self.bus_context,
            LoadSessionInput {
                discuss_session_id: session_id,
                page: None,
            },
        )
        .await
        else {
            return Ok(());
        };
        let state = initial_prompt_state(
            output
                .turns
                .iter()
                .map(|turn| (turn.position, turn.role.as_str(), turn.content_json.as_str())),
            prompt,
        );
        connection
            .execute(
                UPDATE_DELEGATED_INSTRUCTION,
                (delegation_id.to_string(), state.database_key()),
            )
            .await?;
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
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(GET_INTERACTIVE_INSTRUCTION, (session_id.to_string(),))
            .await?;
        let Some(row) = rows.next().await? else { return Ok(()) };
        let stored: Option<String> = row.get(1)?;
        drop(rows);
        let legacy_instruction = if stored.is_none() {
            dispatch_get_ticket(
                &self.bus_context,
                GetTicketInput {
                    ticket_id: TicketId(ticket_id.to_owned()),
                },
            )
            .await?
            .ticket
            .work_instruction
        } else {
            None
        };
        let instruction = expected_initial_prompt(stored.as_deref(), legacy_instruction.as_deref());
        let Ok(output) = dispatch_load_session(
            &self.bus_context,
            LoadSessionInput {
                discuss_session_id: session_id,
                page: None,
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
            .is_some_and(|text| Some(text.as_str()) == instruction);
        let state = if matches {
            InstructionState::Sent
        } else {
            InstructionState::Unknown
        };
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
            let (session_id, _, _) = read_delegated_session(&self.config_dir, id, flow_id, execution_id).await?;
            self.reconcile_delegated_instruction(id, session_id, record.manifest.interactive_initial_prompt.as_deref())
                .await?;
            return Ok(None);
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

fn expected_initial_prompt<'a>(stored: Option<&'a str>, legacy: Option<&'a str>) -> Option<&'a str> {
    stored.or(legacy)
}

async fn claim_delegated_instruction(connection: &turso::Connection, id: Uuid) -> Result<bool, TicketError> {
    Ok(connection
        .execute(CLAIM_DELEGATED_INSTRUCTION, (id.to_string(),))
        .await?
        == 1)
}

fn initial_prompt_state<'a>(
    turns: impl Iterator<Item = (i64, &'a str, &'a str)>,
    prompt: Option<&str>,
) -> InstructionState {
    let mut first_position = None;
    let mut first_user = None;
    for (position, role, content) in turns {
        first_position = Some(first_position.map_or(position, |first: i64| first.min(position)));
        if role == "user" && first_user.is_none_or(|(first, _)| position < first) {
            first_user = Some((position, content));
        }
    }
    let matches = first_position == Some(0)
        && first_user
            .and_then(|(_, content)| serde_json::from_str::<serde_json::Value>(content).ok())
            .and_then(|value| {
                value
                    .get("text")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned)
            })
            .is_some_and(|text| Some(text.as_str()) == prompt);
    if matches {
        InstructionState::Sent
    } else {
        InstructionState::Unknown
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
    Ok(session_project(context, project_id).await?.name)
}

async fn session_project(context: &BusRpcContext, project_id: &str) -> Result<Project, TicketError> {
    Ok(dispatch_get_project(
        context,
        GetProjectInput {
            project_id: project_id.to_owned(),
        },
    )
    .await
    .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?
    .project)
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
    let mut launch_config = manifest.interactive_launch.unwrap_or_default();
    launch_config.project_id = Some(manifest.project_id);
    NewSessionInput {
        requires_mcp_isolation: false,
        launch_config: Some(launch_config),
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
) -> Result<(DiscussSessionId, PathBuf, bool), TicketError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let root = root.to_str().ok_or(TicketError::StageNumberInvalid)?;
    let inserted = connection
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
    Ok((result.0, result.1, inserted != 0))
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

#[cfg(test)]
mod tests {
    use aves::flow::{FlowExecutionId, FlowId};
    use aves::utils::database::connect_database;
    use uuid::Uuid;

    use super::{
        TicketError, delegated_session_input, read_delegated_session, reserve_delegated_session, session_setup,
        temporarily_unavailable,
    };
    use crate::project::ProjectError;
    use crate::project::delegation::DelegationManifest;
    use crate::ticket::CapabilitySubject;
    use crate::utils::database::open_local_db;
    use crate::utils::migrations::apply_all_migrations;
    use corv::DiscussSessionSetup;

    #[test]
    fn interactive_tick_defers_project_transport_loss_but_not_invalid_delegation_data() {
        for error in [ProjectError::ChannelSend, ProjectError::ChannelReceive] {
            assert!(temporarily_unavailable(&TicketError::ProjectValidation(Box::new(
                error
            ))));
        }
        assert!(!temporarily_unavailable(&TicketError::ProjectValidation(Box::new(
            ProjectError::TaskDataInvalid,
        ))));
    }

    #[tokio::test]
    async fn recorded_roots_follow_only_persisted_launch_evidence() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let database = open_local_db(dir.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        connection
            .execute(
                "INSERT INTO projects (id, name, created_at) VALUES ('project', 'project', 0)",
                (),
            )
            .await
            .unwrap();
        connection.execute("INSERT INTO tickets (id, project_id, title, state, current_stage, shape_path) VALUES ('ticket', 'project', 'ticket', '\"active\"', 1, '')", ()).await.unwrap();
        connection.execute("INSERT INTO ticket_stages (ticket_id, stage_number, definition, status) VALUES ('ticket', 1, '{}', '\"upcoming\"')", ()).await.unwrap();
        let interactive = corv::DiscussSessionId::new();
        connection
            .execute(
                super::INSERT_INTERACTIVE_SESSION,
                ("ticket", 1_i64, interactive.to_string(), "execution", "/interactive"),
            )
            .await
            .unwrap();
        let merge = corv::DiscussSessionId::new();
        let automated = corv::DiscussSessionId::new();
        connection.execute("INSERT INTO ticket_merge_back (ticket_id, stage_number, attempt_id, state, worktree_path, session_id, automated_session_id) VALUES ('ticket', 1, 'attempt', 'pending', '/merge', ?1, ?2)", (merge.to_string(), automated.to_string())).await.unwrap();
        let delegation_id = Uuid::new_v4();
        let delegated = reserve_delegated_session(
            dir.path(),
            delegation_id,
            FlowId(Uuid::new_v4()),
            FlowExecutionId(Uuid::new_v4()),
            std::path::Path::new("/delegated"),
        )
        .await
        .unwrap()
        .0;
        connection
            .execute(
                "UPDATE ticket_stages SET delegation_id = ?1 WHERE ticket_id = 'ticket' AND stage_number = 1",
                (delegation_id.to_string(),),
            )
            .await
            .unwrap();
        let sonya = corv::DiscussSessionId::new();
        connection
            .execute(
                "INSERT INTO project_local_bindings (project_id, root_path) VALUES ('project', '/binding')",
                (),
            )
            .await
            .unwrap();
        connection.execute("INSERT INTO sonya_scope_sessions (scope_kind, ticket_id, provider, session_id, created_at, updated_at) VALUES ('ticket', 'ticket', 'provider', ?1, 0, 0)", (sonya.to_string(),)).await.unwrap();
        let project_sonya = corv::DiscussSessionId::new();
        connection.execute("INSERT INTO sonya_scope_sessions (scope_kind, project_id, provider, session_id, created_at, updated_at) VALUES ('project', 'project', 'provider', ?1, 0, 0)", (project_sonya.to_string(),)).await.unwrap();
        for (session, expected) in [
            (interactive, "/interactive"),
            (merge, "/merge"),
            (automated, "/merge"),
            (delegated, "/delegated"),
            (sonya, "/binding"),
            (project_sonya, "/binding"),
        ] {
            let (root, ticket, stage) = super::recorded_root(dir.path(), session).await.unwrap();
            assert_eq!(root, Some(std::path::PathBuf::from(expected)));
            if session == project_sonya {
                assert_eq!((ticket, stage), (None, None));
            } else {
                assert_eq!(ticket, Some(super::TicketId("ticket".into())));
                assert_eq!(stage, Some(1));
            }
        }
        connection
            .execute(
                "UPDATE project_local_bindings SET root_path = NULL WHERE project_id = 'project'",
                (),
            )
            .await
            .unwrap();
        assert_eq!(
            super::recorded_root(dir.path(), sonya).await.unwrap(),
            (None, None, None)
        );
        assert_eq!(
            super::recorded_root(dir.path(), project_sonya)
                .await
                .unwrap(),
            (None, None, None)
        );
        let app = corv::DiscussSessionId::new();
        connection.execute("INSERT INTO sonya_scope_sessions (scope_kind, provider, session_id, created_at, updated_at) VALUES ('application', 'provider', ?1, 0, 0)", (app.to_string(),)).await.unwrap();
        assert_eq!(super::recorded_root(dir.path(), app).await.unwrap(), (None, None, None));
        assert_eq!(
            super::recorded_root(dir.path(), corv::DiscussSessionId::new())
                .await
                .unwrap(),
            (None, None, None)
        );
    }

    #[test]
    fn reconcile_prefers_frozen_prompt_and_falls_back_only_for_null() {
        assert_eq!(
            super::expected_initial_prompt(Some("original response\n\ninstruction"), Some("changed")),
            Some("original response\n\ninstruction")
        );
        assert_eq!(
            super::expected_initial_prompt(Some("original response\n\ninstruction"), None),
            Some("original response\n\ninstruction")
        );
        assert_eq!(
            super::expected_initial_prompt(None, Some("legacy instruction")),
            Some("legacy instruction")
        );
        assert_eq!(
            super::expected_initial_prompt(Some(""), Some("legacy instruction")),
            Some("")
        );
        assert_eq!(super::expected_initial_prompt(None, None), None);
    }

    #[tokio::test]
    async fn interactive_claim_persists_first_turn_and_refuses_a_retry() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let database = open_local_db(dir.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        connection
            .execute(
                "INSERT INTO tickets (id, project_id, title, state, current_stage, shape_path) VALUES ('ticket', 'project', 'ticket', '\"active\"', 1, '')",
                (),
            )
            .await
            .unwrap();
        connection
            .execute(
                "INSERT INTO ticket_stages (ticket_id, stage_number, definition, status) VALUES ('ticket', 1, '{}', '\"upcoming\"')",
                (),
            )
            .await
            .unwrap();
        connection
            .execute(
                super::INSERT_INTERACTIVE_SESSION,
                ("ticket", 1_i64, "session", "execution", "/workspace"),
            )
            .await
            .unwrap();
        assert_eq!(
            connection
                .execute(
                    super::CLAIM_INTERACTIVE_INSTRUCTION,
                    ("session", "response\n\ninstruction")
                )
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            connection
                .execute(super::CLAIM_INTERACTIVE_INSTRUCTION, ("session", "changed"))
                .await
                .unwrap(),
            0
        );
        let mut rows = connection
            .query(super::GET_INTERACTIVE_INSTRUCTION, ("session",))
            .await
            .unwrap();
        let row = rows.next().await.unwrap().unwrap();
        assert_eq!(row.get::<Option<String>>(0).unwrap().as_deref(), Some("claimed"));
        assert_eq!(
            row.get::<Option<String>>(1).unwrap().as_deref(),
            Some("response\n\ninstruction")
        );
        drop(rows);
        connection
            .execute(super::UPDATE_INTERACTIVE_INSTRUCTION, ("session", "sent"))
            .await
            .unwrap();
        assert_eq!(
            connection
                .execute(super::CLAIM_INTERACTIVE_INSTRUCTION, ("session", "changed"))
                .await
                .unwrap(),
            0
        );
    }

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
        assert!(first.2);
        assert!(!retry.2);
        assert!(
            read_delegated_session(dir.path(), id, flow, FlowExecutionId(Uuid::new_v4()))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn delegated_claim_survives_session_reservation_retry() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let id = Uuid::new_v4();
        let flow = FlowId(Uuid::new_v4());
        let execution = FlowExecutionId(Uuid::new_v4());
        let first = reserve_delegated_session(dir.path(), id, flow, execution, dir.path())
            .await
            .unwrap();
        let database = open_local_db(dir.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let mut sends = 0;
        if super::claim_delegated_instruction(&connection, id)
            .await
            .unwrap()
        {
            sends += 1;
        }
        let retry = reserve_delegated_session(dir.path(), id, flow, execution, dir.path())
            .await
            .unwrap();
        assert_eq!(first.0, retry.0);
        if super::claim_delegated_instruction(&connection, id)
            .await
            .unwrap()
        {
            sends += 1;
        }
        assert_eq!(sends, 1);
        assert_eq!(
            connection
                .execute(super::UPDATE_DELEGATED_INSTRUCTION, (id.to_string(), "sent"))
                .await
                .unwrap(),
            1
        );
        assert!(
            !super::claim_delegated_instruction(&connection, id)
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn delegated_claim_reconciles_to_sent_or_unknown_without_reclaiming() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let database = open_local_db(dir.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        for (content, expected) in [(r#"{"text":"frozen"}"#, "sent"), (r#"{"text":"edited"}"#, "unknown")] {
            let id = Uuid::new_v4();
            reserve_delegated_session(
                dir.path(),
                id,
                FlowId(Uuid::new_v4()),
                FlowExecutionId(Uuid::new_v4()),
                dir.path(),
            )
            .await
            .unwrap();
            assert!(
                super::claim_delegated_instruction(&connection, id)
                    .await
                    .unwrap()
            );
            let state = super::initial_prompt_state([(0, "user", content)].into_iter(), Some("frozen"));
            assert_eq!(
                connection
                    .execute(
                        super::UPDATE_DELEGATED_INSTRUCTION,
                        (id.to_string(), state.database_key())
                    )
                    .await
                    .unwrap(),
                1
            );
            let mut rows = connection
                .query(super::GET_DELEGATED_INSTRUCTION, (id.to_string(),))
                .await
                .unwrap();
            assert_eq!(
                rows.next()
                    .await
                    .unwrap()
                    .unwrap()
                    .get::<Option<String>>(0)
                    .unwrap()
                    .as_deref(),
                Some(expected)
            );
            drop(rows);
            assert!(
                !super::claim_delegated_instruction(&connection, id)
                    .await
                    .unwrap()
            );
        }
    }

    #[test]
    fn delegated_reconcile_requires_the_frozen_first_user_turn() {
        use crate::ticket::types::InstructionState;
        for prompt in ["response", "instruction", "response\n\ninstruction"] {
            let content = serde_json::json!({"text": prompt}).to_string();
            assert_eq!(
                super::initial_prompt_state([(0, "user", content.as_str())].into_iter(), Some(prompt)),
                InstructionState::Sent
            );
            assert_eq!(
                super::initial_prompt_state([(0, "user", content.as_str())].into_iter(), Some("edited")),
                InstructionState::Unknown
            );
            assert_eq!(
                super::initial_prompt_state([(1, "user", content.as_str())].into_iter(), Some(prompt)),
                InstructionState::Unknown
            );
        }
        assert_eq!(
            super::initial_prompt_state([(0, "user", "invalid")].into_iter(), Some("prompt")),
            InstructionState::Unknown
        );
        assert_eq!(
            super::initial_prompt_state(std::iter::empty(), None),
            InstructionState::Unknown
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
