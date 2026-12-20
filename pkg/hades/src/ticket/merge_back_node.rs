//! Interactive merge-back session node.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use std::time::Instant;

use aves::bus::BusRpcContext;
use aves::flow::{
    BoundOutputs, CancellationDisposition, FlowRegistrationError, NodeKind, NodeKindDescriptor, NodeKindRegistration,
    NodeLifecycleContext, NodeLifecycleDispatchError, NodeLifecycleResult, SideEffectDisposition, WorkspacePreparation,
};
use aves::runtime::ServiceReader;
use aves::utils::database::connect_database;
use corv::{
    CancelSessionInput, DiscussSessionId, DiscussSessionSetup, DiscussStreamingService, GetSessionModesInput,
    LoadSessionInput, NewSessionInput, SendUserTurnInput, SetConfigOptionInput, dispatch_get_session_modes,
    dispatch_load_session, dispatch_set_config_option,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::actor::{Actor, shape_error};
use super::compose::session_tooling;
use super::launch::{LaunchRecovery, recover_child};
use super::merge_back_compose::MERGE_BACK_LAUNCH;
use super::messages::TicketBroadcast;
use super::queries;
use super::storage_error::TicketStorageError;
use crate::utils::session_enqueue::SessionEnqueueHandle;
use super::types::CapabilitySubject;
use super::types::{
    InteractiveConfig, MergeBackRecord, MergeBackState, SequenceDefinition, StageIdentity, TicketError, TicketId,
};
use crate::labels::ticket as labels;
use crate::project::{VerifyMergeBackResultInput, WriteMergeBackResultInput};
use crate::utils::database::open_local_db;

struct Services {
    data_dir: PathBuf,
    context: BusRpcContext,
    discuss: ServiceReader<dyn DiscussStreamingService>,
    enqueue: SessionEnqueueHandle,
    broadcasts: tokio::sync::mpsc::Sender<TicketBroadcast>,
    start: tokio::sync::Mutex<()>,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct RecoverySessionConfig {
    #[serde(flatten)]
    pub(super) interactive: InteractiveConfig,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) config_overrides: BTreeMap<String, String>,
    #[serde(default)]
    pub(super) automated: bool,
}

fn owner(context: &NodeLifecycleContext) -> Result<&Services, NodeLifecycleDispatchError> {
    context
        .owner_state
        .as_ref()
        .and_then(|state| state.downcast_ref::<Services>())
        .ok_or_else(|| NodeLifecycleDispatchError::Owner(Box::new(std::io::Error::other(labels::SERVICES_UNAVAILABLE))))
}

fn dispatch_error(error: impl std::error::Error + Send + Sync + 'static) -> NodeLifecycleDispatchError {
    NodeLifecycleDispatchError::Owner(Box::new(error))
}

async fn record(services: &Services, context: &NodeLifecycleContext) -> Result<(MergeBackRecord, Uuid), TicketError> {
    let stage: StageIdentity = serde_json::from_value(
        context
            .inputs
            .get("stage_identity")
            .cloned()
            .ok_or(TicketError::LaunchAmbiguous)?,
    )?;
    let attempt: Uuid = serde_json::from_value(
        context
            .inputs
            .get("attempt_id")
            .cloned()
            .ok_or(TicketError::LaunchAmbiguous)?,
    )?;
    let db = open_local_db(&services.data_dir).await?;
    let conn = connect_database(&db).await?;
    let record = queries::get_merge_back(&conn, &stage.ticket_id, stage.stage_number)
        .await?
        .ok_or(TicketError::NotFound)?;
    if record.attempt_id != attempt
        || record.flow_id != Some(context.correlation.flow_id)
        || record
            .execution_id
            .is_some_and(|id| id != context.correlation.flow_execution_id)
        || record.state != MergeBackState::Running
    {
        return Err(TicketError::LaunchAmbiguous);
    }
    Ok((record, attempt))
}

/// Check the complete initial transcript before retrying an uncertain seed delivery.
async fn seed_session(
    services: &Services,
    session_id: DiscussSessionId,
    text: String,
    overrides: &BTreeMap<String, String>,
) -> Result<(), NodeLifecycleDispatchError> {
    let started = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let loaded = dispatch_load_session(
                &services.context,
                LoadSessionInput {
                    discuss_session_id: session_id,
                    page: None,
                },
            )
            .await?;
            if loaded.session.active_turn || !loaded.turns.is_empty() {
                return Ok::<_, corv::DiscussError>(true);
            }
            if loaded.session.acp_session_id.is_some() {
                return Ok(false);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .map_err(dispatch_error)?
    .map_err(dispatch_error)?;
    if started {
        return Ok(());
    }
    // A live modes request is handled only after the worker finishes ACP setup.
    if !overrides.is_empty() {
        if let Err(error) = dispatch_get_session_modes(
            &services.context,
            GetSessionModesInput {
                discuss_session_id: session_id,
            },
        )
        .await
        {
            tracing::warn!(%session_id, ?error, "Could not wait for merge-back provider options");
        } else {
            for (config_id, value) in overrides {
                if let Err(error) = dispatch_set_config_option(
                    &services.context,
                    SetConfigOptionInput {
                        discuss_session_id: session_id,
                        config_id: config_id.clone(),
                        value: value.clone(),
                    },
                )
                .await
                {
                    tracing::warn!(%session_id, %config_id, ?error, "Could not restore merge-back provider option");
                }
            }
        }
    }
    let discuss = services
        .discuss
        .get()
        .ok_or_else(|| dispatch_error(TicketError::NotFound))?;
    discuss
        .send_user_turn(SendUserTurnInput {
            discuss_session_id: session_id,
            text,
            images: Vec::new(),
            resource_links: Vec::new(),
            audio: Vec::new(),
        })
        .await
        .map_err(dispatch_error)?;
    Ok(())
}

pub(super) fn registration(
    data_dir: PathBuf,
    context: BusRpcContext,
    discuss: ServiceReader<dyn DiscussStreamingService>,
    enqueue: SessionEnqueueHandle,
    broadcasts: tokio::sync::mpsc::Sender<TicketBroadcast>,
) -> NodeKindRegistration {
    NodeKindRegistration::typed::<RecoverySessionConfig, _, _, _, _, _, _, _>(
        NodeKindDescriptor {
            kind: NodeKind::parse("YachMergeBackSession").expect("valid merge-back node kind"),
            cancellation: CancellationDisposition::Cancellable,
            side_effects: SideEffectDisposition::SideEffecting,
        },
        |config| {
            if config.interactive.provider.trim().is_empty() {
                Err(FlowRegistrationError::Configuration {
                    message: labels::SESSION_PROVIDER_REQUIRED.to_owned(),
                })
            } else {
                Ok(())
            }
        },
        |context, config| async move {
            let RecoverySessionConfig {
                interactive: config,
                config_overrides,
                automated,
            } = config;
            let services = owner(&context)?;
            let _guard = services.start.lock().await;
            let (record, attempt) = record(services, &context).await.map_err(dispatch_error)?;
            let ticket = super::shape::read_ticket(&services.data_dir, &record.ticket_id, &Default::default())
                .await
                .map_err(dispatch_error)?;
            let prompt = ticket
                .entries
                .iter()
                .find_map(|entry| match &entry.definition {
                    SequenceDefinition::Stage { stage } if entry.stage_number == record.stage_number => stage
                        .merge_back
                        .as_ref()
                        .map(|config| config.prompt.as_str()),
                    _ => None,
                })
                .ok_or_else(|| dispatch_error(TicketError::StageNumberInvalid))?;
            let inputs = serde_json::to_string(&context.inputs.as_value()).map_err(dispatch_error)?;
            let text = [
                if automated {
                    labels::MERGE_BACK_AUTOMATED_PROMPT
                } else {
                    labels::MERGE_BACK_INTERACTIVE_PROMPT
                },
                prompt,
                labels::MERGE_BACK_PRESERVE_PROMPT,
                &inputs,
            ]
            .join("\n\n");
            if let Some(session_id) = if automated {
                record.automated_session_id
            } else {
                record.session_id
            } {
                seed_session(services, session_id, text, &config_overrides).await?;
                return Ok(NodeLifecycleResult::Running);
            }
            let project_name = super::interactive_node::project_name(&services.context, &ticket.project_id.0)
                .await
                .map_err(dispatch_error)?;
            let session_name = ticket.session_name(
                &project_name,
                if automated {
                    labels::MERGE_BACK_AUTOMATED_SESSION
                } else {
                    labels::MERGE_BACK_RECOVERY_SESSION
                },
            );
            let mut launch_config = session_tooling(&config.tooling).unwrap_or_default();
            launch_config.project_id = Some(ticket.project_id.0.clone());
            let setup = match &config.subject {
                Some(CapabilitySubject::Agent(agent_id)) => DiscussSessionSetup::Agent {
                    agent_id: agent_id.clone(),
                },
                Some(CapabilitySubject::Team(leader_id)) => DiscussSessionSetup::TeamAtRoot {
                    leader_id: leader_id.clone(),
                },
                None => DiscussSessionSetup::Provider {
                    config_overrides: Default::default(),
                },
            };
            let session_id = DiscussSessionId::new();
            services
                .enqueue
                .start_session(
                    &services.context,
                    NewSessionInput {
                        requires_mcp_isolation: true,
                        launch_config: Some(launch_config),
                        discuss_session_id: session_id,
                        agent_key: config.provider,
                        session_name: Some(session_name),
                        setup: Some(setup),
                        session_cwd: Some(context.execution_root.clone()),
                        application_mcp_enabled: Some(true),
                    },
                )
                .await
                .map_err(|error| dispatch_error(shape_error(error)))?;
            let db = open_local_db(&services.data_dir)
                .await
                .map_err(dispatch_error)?;
            let conn = connect_database(&db).await.map_err(dispatch_error)?;
            if !queries::record_merge_back_session(
                &conn,
                &record.ticket_id,
                record.stage_number,
                attempt,
                session_id,
                automated,
            )
            .await
            .map_err(dispatch_error)?
            {
                return Err(dispatch_error(TicketError::LaunchAmbiguous));
            }
            let _ = services
                .broadcasts
                .send(TicketBroadcast::TicketChanged {
                    ticket_id: record.ticket_id,
                })
                .await;
            seed_session(services, session_id, text, &config_overrides).await?;
            Ok(NodeLifecycleResult::Running)
        },
        |context: NodeLifecycleContext, config: RecoverySessionConfig| async move {
            let services = owner(&context)?;
            let (record, attempt) = record(services, &context).await.map_err(dispatch_error)?;
            if config.automated {
                let session_id = record
                    .automated_session_id
                    .ok_or_else(|| dispatch_error(TicketError::NotFound))?;
                let loaded = dispatch_load_session(
                    &services.context,
                    LoadSessionInput {
                        discuss_session_id: session_id,
                        page: None,
                    },
                )
                .await
                .map_err(dispatch_error)?;
                if !loaded.session.active_turn && loaded.turns.iter().any(|turn| turn.role == "user") {
                    return Ok(NodeLifecycleResult::Succeeded {
                        outputs: BoundOutputs::default(),
                        state: serde_json::Value::Null,
                    });
                }
                return Ok(NodeLifecycleResult::Running);
            }
            if record.session_failed {
                return Ok(NodeLifecycleResult::Failed {
                    message: labels::SESSION_FAILED.to_owned(),
                    state: serde_json::Value::Null,
                });
            }
            if record.session_resolved_attempt_id == Some(attempt) {
                return Ok(NodeLifecycleResult::Succeeded {
                    outputs: BoundOutputs::default(),
                    state: serde_json::Value::Null,
                });
            }
            let session_id = record
                .session_id
                .ok_or_else(|| dispatch_error(TicketError::NotFound))?;
            let loaded = dispatch_load_session(
                &services.context,
                LoadSessionInput {
                    discuss_session_id: session_id,
                    page: None,
                },
            )
            .await;
            let Ok(loaded) = loaded else {
                return Ok(NodeLifecycleResult::Failed {
                    message: labels::SESSION_UNAVAILABLE.to_owned(),
                    state: serde_json::Value::Null,
                });
            };
            if loaded.turns.is_empty() {
                let _guard = services.start.lock().await;
                let text = serde_json::to_string(&context.inputs.as_value()).map_err(dispatch_error)?;
                seed_session(services, session_id, text, &config.config_overrides).await?;
            }
            Ok(NodeLifecycleResult::Running)
        },
        |context: NodeLifecycleContext, config: RecoverySessionConfig| async move {
            let services = owner(&context)?;
            let db = open_local_db(&services.data_dir)
                .await
                .map_err(dispatch_error)?;
            let conn = connect_database(&db).await.map_err(dispatch_error)?;
            let record = queries::merge_back_by_execution(
                &conn,
                context.correlation.flow_id,
                context.correlation.flow_execution_id,
            )
            .await
            .map_err(dispatch_error)?
            .ok_or_else(|| dispatch_error(TicketError::NotFound))?;
            let session = if config.automated {
                record.automated_session_id
            } else {
                record.session_id
            };
            if let (Some(session_id), Some(discuss)) = (session, services.discuss.get()) {
                discuss
                    .cancel_session(CancelSessionInput {
                        discuss_session_id: session_id,
                    })
                    .await
                    .map_err(dispatch_error)?;
            }
            Ok(NodeLifecycleResult::Failed {
                message: labels::SESSION_CANCELLED.to_owned(),
                state: serde_json::Value::Null,
            })
        },
        Some(Arc::new(Services {
            data_dir,
            context,
            discuss,
            enqueue,
            broadcasts,
            start: tokio::sync::Mutex::new(()),
        })),
        WorkspacePreparation::new(),
    )
}

impl Actor {
    /// Resolve a particular merge-back attempt.
    pub(super) async fn resolve_merge_back_session(
        &self,
        ticket_id: TicketId,
        stage_number: u32,
        attempt_id: Uuid,
        returned_commit: String,
    ) -> Result<(), TicketError> {
        let _launch = MERGE_BACK_LAUNCH
            .try_lock()
            .map_err(|_| TicketError::LaunchBusy)?;
        let db = open_local_db(&self.config_dir).await?;
        let mut conn = connect_database(&db).await?;
        let record = queries::get_merge_back(&conn, &ticket_id, stage_number)
            .await?
            .ok_or(TicketError::NotFound)?;
        if record.attempt_id == attempt_id
            && (returned_commit.is_empty()
                || record.state == MergeBackState::FailedPreserved
                || (record.state == MergeBackState::Verified
                    && record.terminal_evidence.as_deref() == Some("manual-return")))
        {
            let started = Instant::now();
            tracing::debug!(ticket_id = %ticket_id.0, stage_number, %attempt_id, "Manual merge-back confirmation entered Ticket handler");
            let ticket = self.get_ticket(&ticket_id).await?;
            if ticket.state != super::types::TicketState::Active || ticket.current_stage != stage_number {
                return Err(TicketError::StageFrozen);
            }
            let project = self.project.get().ok_or(TicketError::ProjectNotFound)?;
            let mut record = record;
            if record.state == MergeBackState::Returned {
                return Ok(());
            }
            let mut active = None;
            if let Some(flow) = record.flow_id
                && let LaunchRecovery::Active(detail) = recover_child(&self.bus_context, flow).await?
            {
                let execution = detail.execution.execution_id;
                if record.execution_id != Some(execution)
                    && (record.execution_id.is_some()
                        || !queries::record_execution(&mut conn, &ticket_id, stage_number, attempt_id, flow, execution)
                            .await?)
                {
                    return Err(TicketError::LaunchAmbiguous);
                }
                active = Some(execution);
            }
            tracing::debug!(ticket_id = %ticket_id.0, %attempt_id, elapsed_ms = started.elapsed().as_millis(), "Manual merge-back recovery execution checked");
            if record.state != MergeBackState::Verified {
                let destination = match record.destination.clone() {
                    Some(destination) => destination,
                    None => queries::get_approval(&conn, &ticket_id, stage_number)
                        .await?
                        .and_then(|approval| approval.destination_override)
                        .or(queries::get_takeoff(&conn, &ticket_id, stage_number)
                            .await?
                            .and_then(|takeoff| takeoff.branch))
                        .unwrap_or_default(),
                };
                let result = project
                    .verify_merge_back_result(VerifyMergeBackResultInput {
                        project_id: ticket.project_id.0.clone(),
                        ticket_id: ticket_id.0.clone(),
                        stage_number,
                        attempt_id,
                        worktree_id: record.worktree_id.ok_or(TicketError::LaunchAmbiguous)?,
                        managed_parent: record.managed_parent.clone().unwrap_or_default(),
                        manual_return: Some((destination, returned_commit)),
                    })
                    .await
                    .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?;
                if !queries::record_verified_result(
                    &mut conn,
                    &ticket_id,
                    stage_number,
                    attempt_id,
                    record.state,
                    &result.commit,
                    Some(
                        result
                            .destination
                            .as_deref()
                            .ok_or(TicketError::LaunchAmbiguous)?,
                    ),
                )
                .await?
                {
                    return Err(TicketError::LaunchAmbiguous);
                }
                // The result is durable whether or not there is a recovery execution left to abort.
                let _ = self
                    .broadcasts
                    .send(TicketBroadcast::TicketChanged {
                        ticket_id: ticket_id.clone(),
                    })
                    .await;
                record = queries::get_merge_back(&conn, &ticket_id, stage_number)
                    .await?
                    .ok_or(TicketError::NotFound)?;
            }
            tracing::debug!(ticket_id = %ticket_id.0, %attempt_id, elapsed_ms = started.elapsed().as_millis(), "Manual merge-back result recorded");
            if let Some(execution_id) = active {
                aves::flow::dispatch_abort(&self.bus_context, aves::flow::AbortInput { execution_id })
                    .await
                    .map_err(TicketStorageError::from)?;
                tracing::debug!(%attempt_id, %execution_id, elapsed_ms = started.elapsed().as_millis(), "Manual merge-back recovery abort acknowledged");
                return Ok(());
            }
            super::merge_back_terminal::finish_verified(
                &mut conn,
                &self.bus_context,
                project.as_ref(),
                &ticket,
                record,
            )
            .await?;
            let _ = self
                .broadcasts
                .send(TicketBroadcast::TicketChanged {
                    ticket_id: ticket_id.clone(),
                })
                .await;
            return Ok(());
        }
        if record.attempt_id != attempt_id
            || record.state != MergeBackState::Running
            || record.session_id.is_none()
            || record.session_failed
            || record
                .session_resolved_attempt_id
                .is_some_and(|id| id != attempt_id)
        {
            return Err(TicketError::LaunchAmbiguous);
        }
        let ticket = self.get_ticket(&ticket_id).await?;
        let project = self.project.get().ok_or(TicketError::ProjectNotFound)?;
        let worktree_id = record.worktree_id.ok_or(TicketError::LaunchAmbiguous)?;
        let managed_parent = record.managed_parent.ok_or(TicketError::LaunchAmbiguous)?;
        let verified = project
            .verify_merge_back_result(VerifyMergeBackResultInput {
                project_id: ticket.project_id.0.clone(),
                ticket_id: ticket_id.0.clone(),
                stage_number,
                attempt_id,
                worktree_id,
                managed_parent: managed_parent.clone(),
                manual_return: Some((record.destination.ok_or(TicketError::LaunchAmbiguous)?, returned_commit)),
            })
            .await
            .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?;
        let returned_commit = verified.commit;
        if record
            .session_resolved_commit
            .as_ref()
            .is_some_and(|commit| commit != &returned_commit)
        {
            return Err(TicketError::LaunchAmbiguous);
        }
        project
            .write_merge_back_result(WriteMergeBackResultInput {
                project_id: ticket.project_id.0.clone(),
                ticket_id: ticket_id.0.clone(),
                stage_number,
                attempt_id,
                worktree_id,
                managed_parent: managed_parent.clone(),
                commit: returned_commit.clone(),
            })
            .await
            .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?;
        project
            .verify_merge_back_result(VerifyMergeBackResultInput {
                project_id: ticket.project_id.0,
                ticket_id: ticket_id.0.clone(),
                stage_number,
                attempt_id,
                worktree_id,
                managed_parent,
                manual_return: None,
            })
            .await
            .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?;
        if !queries::resolve_merge_back_session(&conn, &ticket_id, stage_number, attempt_id, &returned_commit).await? {
            return Err(TicketError::LaunchAmbiguous);
        }
        Ok(())
    }
}
