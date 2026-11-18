use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use aves::bus::BusRpcContext;
use aves::flow::{
    BoundOutputs, CancellationDisposition, FlowExecutionId, FlowId, FlowRegistrationError, NodeKind,
    NodeKindDescriptor, NodeKindRegistration, NodeLifecycleContext, NodeLifecycleDispatchError, NodeLifecycleResult,
    SideEffectDisposition, WorkspacePreparation,
};
use aves::utils::database::connect_database;
use corv::{
    CancelSessionInput, DiscussError, DiscussSessionId, DiscussSessionSetup, DiscussStreamingService, LoadSessionInput,
    NewSessionInput, SendUserTurnInput, dispatch_load_session, send_new_session,
};
use turso::transaction::TransactionBehavior;
use uuid::Uuid;

use crate::application_ui::labels::{session_names, ticket as labels};
use crate::gate::{
    DecisionKind, DecisionSigner, GateEvaluation, ListDecisionsInput, ReadGateProgressInput,
    dispatch_read_gate_progress,
};
use crate::project::delegation::{DelegationManifest, DelegationRecord};
use crate::project::{
    GetProjectInput, PrepareStageReviewWorkspaceInput, ProjectSudoService, ReadDelegationForFlowInput,
    StageReviewWorkspace, dispatch_get_project, project_sonya_provider, start_reconciliation_session,
};
use crate::utils::database::open_local_db;
use crate::utils::error::YachError;

use super::actor::{Actor, shape_error};
use super::capabilities::{CapabilityStore, CapabilitySubject};
use super::domain::TicketSudoService;
use super::engine::StageRun;
use super::messages::{
    CancelInteractiveSessionInput, StartInteractiveSessionInput, TickInteractiveSessionInput, TicketBroadcast,
};
use super::session_tooling::compose;
use super::storage_error::TicketStorageError;
use super::types::{
    ChildSource, InteractiveConfig, SequenceDefinition, StageIdentity, Ticket, TicketError, TicketState,
};

const INSERT_INTERACTIVE_SESSION: &str = include_str!("queries/insert_interactive_session.sql");
const INTERACTIVE_SESSION_BY_FLOW: &str = include_str!("queries/interactive_session_by_flow.sql");
const RECORD_INTERACTIVE_FAILURE: &str = include_str!("queries/record_interactive_failure.sql");
const INTERACTIVE_SESSION_ROOT: &str = include_str!("queries/interactive_session_root.sql");
const DELEGATED_SESSION_INSERT: &str = include_str!("queries/delegated_session_insert.sql");
const DELEGATED_SESSION_GET: &str = include_str!("queries/delegated_session_get.sql");
const DELEGATED_SESSION_ROOT: &str = include_str!("queries/delegated_session_root.sql");
const RECONCILIATION_SESSION_ROOT: &str = include_str!("queries/reconciliation_session_root.sql");
const RESERVE_RECONCILIATION: &str = include_str!("queries/reserve_reconciliation.sql");
pub(super) const GET_RECONCILIATION: &str = include_str!("queries/get_reconciliation.sql");
const LAUNCH_RECONCILIATION: &str = include_str!("queries/launch_reconciliation.sql");
const RESERVED_RECONCILIATIONS: &str = include_str!("queries/reserved_reconciliations.sql");
pub(super) static RECONCILIATION_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
const DELEGATED_SESSION_FAILURE: &str = include_str!("queries/delegated_session_failure.sql");

/// Owner-visible blackboard binding for a ticket stage identity.
pub(super) const INTERACTIVE_STAGE_IDENTITY_INPUT: &str = "stage_identity";

pub(super) fn registration(service: Arc<dyn TicketSudoService>) -> NodeKindRegistration {
    let descriptor = NodeKindDescriptor {
        kind: NodeKind::parse("YachInteractiveSession").expect(labels::INTERACTIVE_KIND_INVALID),
        cancellation: CancellationDisposition::Cancellable,
        side_effects: SideEffectDisposition::SideEffecting,
    };
    NodeKindRegistration::typed::<InteractiveConfig, _, _, _, _, _, _, _>(
        descriptor,
        |config| {
            if config.provider.trim().is_empty() {
                Err(FlowRegistrationError::Configuration {
                    message: labels::INTERACTIVE_PROVIDER_REQUIRED.to_owned(),
                })
            } else {
                Ok(())
            }
        },
        |context, config| async move {
            let service = context
                .owner_state
                .as_ref()
                .and_then(|state| state.downcast_ref::<Arc<dyn TicketSudoService>>())
                .ok_or_else(|| {
                    NodeLifecycleDispatchError::Owner(Box::new(std::io::Error::other(labels::SERVICE_PUBLISH_FAILED)))
                })?;
            let stage: StageIdentity = serde_json::from_value(
                context
                    .inputs
                    .get(INTERACTIVE_STAGE_IDENTITY_INPUT)
                    .cloned()
                    .ok_or_else(|| {
                        NodeLifecycleDispatchError::Owner(Box::new(std::io::Error::other(
                            labels::INTERACTIVE_STAGE_REQUIRED,
                        )))
                    })?,
            )
            .map_err(|error| NodeLifecycleDispatchError::Owner(Box::new(error)))?;
            service
                .start_interactive_session(StartInteractiveSessionInput {
                    stage,
                    flow_id: context.correlation.flow_id,
                    execution_id: context.correlation.flow_execution_id,
                    config,
                    execution_root: context.execution_root,
                })
                .await
                .map_err(|error| NodeLifecycleDispatchError::Owner(Box::new(error)))?;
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
                message: labels::INTERACTIVE_CANCELLED.to_owned(),
                state: serde_json::Value::Null,
            })
        },
        Some(Arc::new(service)),
        WorkspacePreparation::new(),
    )
}

fn owner_service(context: &NodeLifecycleContext) -> Result<&Arc<dyn TicketSudoService>, NodeLifecycleDispatchError> {
    context
        .owner_state
        .as_ref()
        .and_then(|state| state.downcast_ref::<Arc<dyn TicketSudoService>>())
        .ok_or_else(|| {
            NodeLifecycleDispatchError::Owner(Box::new(std::io::Error::other(labels::SERVICE_PUBLISH_FAILED)))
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

/// Retry reserved reconciliation sessions for this ticket.
pub(super) async fn reconcile_sonya(
    config_dir: &Path,
    context: &BusRpcContext,
    project: &dyn ProjectSudoService,
    discuss: Option<&dyn DiscussStreamingService>,
    ticket: &Ticket,
) -> Result<(), YachError> {
    if ticket.state != TicketState::Active {
        return Ok(());
    }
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
        let stage_number = u32::try_from(stage).map_err(|_| TicketError::StageNumberInvalid)?;
        let Some(entry) = ticket
            .entries
            .iter()
            .find(|entry| entry.stage_number == stage_number)
        else {
            continue;
        };
        let (Some(flow_id), Some(execution_id)) = (entry.child_flow_id, entry.execution_id) else {
            continue;
        };
        if ticket.current_stage != stage_number || execution_id.to_string() != execution {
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

/// Reserve one Sonya session for the impossible gate and launch it in its review workspace.
pub(super) async fn ensure_reconciliation(
    config_dir: &Path,
    context: &BusRpcContext,
    project: &dyn ProjectSudoService,
    discuss: Option<&dyn DiscussStreamingService>,
    ticket: &Ticket,
    run: StageRun,
) -> Result<(), YachError> {
    let _guard = RECONCILIATION_LOCK.lock().await;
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
        || progress.evaluation != GateEvaluation::Blocked
    {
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
    let StageReviewWorkspace::Ready { mount_point, .. } = workspace else {
        return Ok(());
    };
    let fallback = ticket
        .entries
        .iter()
        .find(|entry| entry.stage_number == run.stage_number)
        .and_then(|entry| match &entry.definition {
            SequenceDefinition::Stage { stage } => match &stage.child {
                ChildSource::Agent { config } => Some(config.provider.clone()),
                ChildSource::Interactive { config } => Some(config.provider.clone()),
                ChildSource::Referenced { .. } => None,
            },
            _ => None,
        });
    let Some(provider) = project_sonya_provider(config_dir, &ticket.project_id.0)
        .await?
        .or(fallback)
        .filter(|p| !p.is_empty())
    else {
        return Ok(());
    };
    let Some(discuss) = discuss else { return Ok(()) };
    let database = open_local_db(config_dir).await?;
    let mut connection = connect_database(&database).await?;
    let transaction = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .await
        .map_err(TicketError::from)?;
    let execution = run.execution_id.to_string();
    let key = (ticket.id.0.as_str(), i64::from(run.stage_number), execution.as_str());
    transaction
        .execute(
            RESERVE_RECONCILIATION,
            (key.0, key.1, key.2, DiscussSessionId::new().to_string()),
        )
        .await
        .map_err(TicketError::from)?;
    let mut rows = transaction
        .query(GET_RECONCILIATION, key)
        .await
        .map_err(TicketError::from)?;
    let row = rows
        .next()
        .await
        .map_err(TicketError::from)?
        .ok_or(TicketError::LaunchAmbiguous)?;
    let id: String = row.get(0).map_err(TicketError::from)?;
    let status: String = row.get(1).map_err(TicketError::from)?;
    drop(rows);
    transaction.commit().await.map_err(TicketError::from)?;
    let id: DiscussSessionId = id.parse().map_err(|_| TicketError::LaunchAmbiguous)?;
    if status == "closed" {
        return Ok(());
    }
    if status == "launched"
        && let Ok(output) = dispatch_load_session(context, LoadSessionInput { discuss_session_id: id }).await
        && output
            .session
            .acp_session_id
            .as_deref()
            .is_some_and(|id| !id.is_empty())
    {
        return Ok(());
    }
    let current = dispatch_read_gate_progress(context, input())
        .await
        .map_err(TicketError::Gate)?
        .progress;
    if current.as_ref().is_none_or(|p| {
        p.opening.is_some() || p.execution_id != run.execution_id || p.evaluation != GateEvaluation::Blocked
    }) {
        return Ok(());
    }
    let project = project_name(context, &ticket.project_id.0).await?;
    let step = ticket.step_name(run.stage_number);
    let name = session_names::agent(session_names::SONYA, &[&project, &ticket.title, &step]);
    if let Err(error) = start_reconciliation_session(
        config_dir,
        context,
        &ticket.project_id.0,
        &provider,
        id,
        name,
        mount_point,
    )
    .await
    {
        tracing::warn!(%error, "Sonya reconciliation launch failed");
        return Ok(());
    }
    let transitioned = connection
        .execute(LAUNCH_RECONCILIATION, key)
        .await
        .map_err(TicketError::from)?
        == 1;
    if transitioned {
        let current = dispatch_read_gate_progress(context, input())
            .await
            .map_err(TicketError::Gate)?
            .progress;
        if let Some(current) = current.filter(|p| {
            p.opening.is_none() && p.execution_id == run.execution_id && p.evaluation == GateEvaluation::Blocked
        }) {
            let rules = current
                .rules
                .iter()
                .map(|rule| {
                    labels::reconciliation_rule(&rule.role_id, rule.required_approvals, rule.eligible, rule.yes)
                })
                .collect::<Vec<_>>()
                .join("\n");
            let text = labels::reconciliation_brief(&ticket.id.0, run.stage_number, &execution, &rules);
            if let Err(error) = discuss
                .send_user_turn(SendUserTurnInput {
                    discuss_session_id: id,
                    text,
                    images: Vec::new(),
                })
                .await
            {
                tracing::warn!(%error, "Sonya reconciliation brief failed");
            }
        }
    }
    Ok(())
}

impl Actor {
    pub(super) async fn record_interactive_failure(
        &mut self,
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
            .query(RECONCILIATION_SESSION_ROOT, (session_id.to_string(),))
            .await?;
        let Some(row) = rows.next().await? else { return Ok(None) };
        let status: String = row.get(0)?;
        if status == "closed" {
            return Err(TicketStorageError::SessionNotFound.into());
        }
        let ticket_id: String = row.get(1)?;
        let stage_number = u32::try_from(row.get::<i64>(2)?).map_err(|_| TicketError::StageNumberInvalid)?;
        let execution: String = row.get(3)?;
        let project_id: Option<String> = row.get(4)?;
        let flow: Option<String> = row.get(5)?;
        let project_id = project_id.ok_or(TicketError::LaunchAmbiguous)?;
        let flow_id = FlowId(
            Uuid::parse_str(&flow.ok_or(TicketError::LaunchAmbiguous)?).map_err(|_| TicketError::LaunchAmbiguous)?,
        );
        let execution_id = FlowExecutionId(Uuid::parse_str(&execution).map_err(|_| TicketError::LaunchAmbiguous)?);
        drop(rows);
        let project = self.project.get().ok_or(TicketError::ProjectNotFound)?;
        let workspace = prepare_review_workspace(
            project.as_ref(),
            PrepareStageReviewWorkspaceInput {
                project_id,
                ticket_id,
                stage_number,
                flow_id,
                execution_id,
            },
        )
        .await?;
        match workspace {
            StageReviewWorkspace::Ready { mount_point, .. } => Ok(Some(mount_point)),
            StageReviewWorkspace::Pending { .. } => Err(TicketError::LandingRequired),
        }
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
    ) -> Result<DiscussSessionId, TicketError> {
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
                delegated_session_input(record.manifest, config.provider, session_id, root),
            )
            .await
            .map_err(shape_error)?;
            return Ok(session_id);
        }
        let ticket = self.get_ticket(&stage.ticket_id).await?;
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
                    ticket_id: stage.ticket_id,
                })
                .await;
            session_id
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
                setup: Some(match &config.subject {
                    Some(CapabilitySubject::Team(leader_id)) => DiscussSessionSetup::TeamAtRoot {
                        leader_id: leader_id.clone(),
                    },
                    _ => DiscussSessionSetup::Provider {
                        config_overrides: Default::default(),
                    },
                }),
                session_cwd: Some(execution_root),
                application_mcp_enabled: None,
            },
        )
        .await
        .map_err(shape_error)?;
        Ok(session_id)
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
        if let Some((id, record)) = self.delegation_for_flow(flow_id).await? {
            if record
                .execution_id
                .is_some_and(|execution| execution != execution_id)
            {
                return Err(TicketError::LaunchAmbiguous);
            }
            return delegated_tick(&self.config_dir, id, flow_id, execution_id).await;
        }
        let (ticket_id, stage_number, _, failure) = self.interactive_session(flow_id, execution_id).await?;
        if let Some(error) = failure {
            return Err(shape_error(error));
        }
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

fn delegated_session_input(
    manifest: DelegationManifest,
    provider: String,
    session_id: DiscussSessionId,
    root: PathBuf,
) -> NewSessionInput {
    NewSessionInput {
        launch_config: manifest.interactive_launch,
        discuss_session_id: session_id,
        agent_key: provider,
        session_name: Some(manifest.session_name.unwrap_or(manifest.definition.name)),
        setup: Some(match manifest.interactive_subject {
            Some(CapabilitySubject::Team(leader_id)) => DiscussSessionSetup::TeamAtRoot { leader_id },
            _ => DiscussSessionSetup::Provider {
                config_overrides: Default::default(),
            },
        }),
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
    let (_, _, failure) = read_delegated_session(config_dir, id, flow, execution).await?;
    if let Some(error) = failure {
        return Err(shape_error(error));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use aves::flow::{FlowExecutionId, FlowId};
    use uuid::Uuid;

    use super::{delegated_session_input, delegated_tick, read_delegated_session, reserve_delegated_session};
    use crate::project::delegation::DelegationManifest;
    use crate::utils::migrations::apply_all_migrations;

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
        let input = delegated_session_input(manifest, "provider".into(), session, "/workspace".into());
        assert_eq!(input.launch_config.unwrap().plugin_references, vec!["frozen-plugin"]);
        assert_eq!(input.discuss_session_id, session);
        assert!(
            matches!(input.setup, Some(corv::DiscussSessionSetup::TeamAtRoot { leader_id }) if leader_id == "leader")
        );
    }
}
