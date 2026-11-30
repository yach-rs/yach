//! Interactive merge-back session node.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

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
    dispatch_load_session, dispatch_set_config_option, send_new_session,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::actor::{Actor, shape_error};
use super::capabilities::{CapabilityStore, CapabilitySubject};
use super::queries;
use super::session_tooling::compose;
use super::types::{InteractiveConfig, MergeBackRecord, MergeBackState, StageIdentity, TicketError, TicketId};
use crate::labels::ticket as labels;
use crate::project::WriteMergeBackResultInput;
use crate::utils::database::open_local_db;

struct Services {
    data_dir: PathBuf,
    context: BusRpcContext,
    discuss: ServiceReader<dyn DiscussStreamingService>,
    start: tokio::sync::Mutex<()>,
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(super) struct RecoverySessionConfig {
    #[serde(flatten)]
    pub(super) interactive: InteractiveConfig,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) config_overrides: BTreeMap<String, String>,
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
    let loaded = dispatch_load_session(
        &services.context,
        LoadSessionInput {
            discuss_session_id: session_id,
            page: None,
        },
    )
    .await
    .map_err(dispatch_error)?;
    if loaded
        .turns
        .iter()
        .map(|turn| turn.position)
        .min()
        .is_some_and(|position| position > 0)
    {
        return Err(dispatch_error(TicketError::LaunchAmbiguous));
    }
    for turn in loaded.turns.iter().filter(|turn| turn.role == "user") {
        let value: serde_json::Value = serde_json::from_str(&turn.content_json).map_err(dispatch_error)?;
        if value.get("text").and_then(serde_json::Value::as_str) == Some(text.as_str()) {
            return Ok(());
        }
    }
    // A live modes request is handled only after the worker finishes ACP setup.
    if !overrides.is_empty() {
        if let Err(error) = dispatch_get_session_modes(
            &services.context,
            GetSessionModesInput { discuss_session_id: session_id },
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
        })
        .await
        .map_err(dispatch_error)?;
    Ok(())
}

pub(super) fn registration(
    data_dir: PathBuf,
    context: BusRpcContext,
    discuss: ServiceReader<dyn DiscussStreamingService>,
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
            } = config;
            let services = owner(&context)?;
            let _guard = services.start.lock().await;
            let (record, attempt) = record(services, &context).await.map_err(dispatch_error)?;
            let text = serde_json::to_string(&context.inputs.as_value()).map_err(dispatch_error)?;
            if let Some(session_id) = record.session_id {
                seed_session(services, session_id, text, &config_overrides).await?;
                return Ok(NodeLifecycleResult::Running);
            }
            let ticket = super::shape::read_ticket(&services.data_dir, &record.ticket_id, &Default::default())
                .await
                .map_err(dispatch_error)?;
            let store = CapabilityStore {
                config_dir: services.data_dir.clone(),
                bus_requests: services.context.clone(),
            };
            let launch_config = compose(
                &store,
                &ticket.project_id.0,
                context.correlation.flow_id,
                config.subject.as_ref(),
                &config.tooling,
            )
            .await
            .map_err(dispatch_error)?;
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
            let jwt = services.context.jwt().map_err(dispatch_error)?;
            let sender = services.context.bus_sender().map_err(dispatch_error)?;
            send_new_session(
                jwt,
                &sender,
                NewSessionInput {
                    requires_mcp_isolation: false,
                    launch_config,
                    discuss_session_id: session_id,
                    agent_key: config.provider,
                    session_name: None,
                    setup: Some(setup),
                    session_cwd: Some(context.execution_root.clone()),
                    application_mcp_enabled: None,
                },
            )
            .await
            .map_err(|error| dispatch_error(shape_error(error)))?;
            let db = open_local_db(&services.data_dir)
                .await
                .map_err(dispatch_error)?;
            let conn = connect_database(&db).await.map_err(dispatch_error)?;
            if !queries::record_merge_back_session(&conn, &record.ticket_id, record.stage_number, attempt, session_id)
                .await
                .map_err(dispatch_error)?
            {
                return Err(dispatch_error(TicketError::LaunchAmbiguous));
            }
            seed_session(services, session_id, text, &config_overrides).await?;
            Ok(NodeLifecycleResult::Running)
        },
        |context: NodeLifecycleContext, config: RecoverySessionConfig| async move {
            let services = owner(&context)?;
            let (record, attempt) = record(services, &context).await.map_err(dispatch_error)?;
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
        |context: NodeLifecycleContext, _config| async move {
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
            if let (Some(session_id), Some(discuss)) = (record.session_id, services.discuss.get()) {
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
        let db = open_local_db(&self.config_dir).await?;
        let conn = connect_database(&db).await?;
        let record = queries::get_merge_back(&conn, &ticket_id, stage_number)
            .await?
            .ok_or(TicketError::NotFound)?;
        if record.attempt_id != attempt_id
            || record.state != MergeBackState::Running
            || record.session_id.is_none()
            || record.session_failed
            || record
                .session_resolved_attempt_id
                .is_some_and(|id| id != attempt_id)
            || record
                .session_resolved_commit
                .as_ref()
                .is_some_and(|commit| commit != &returned_commit)
        {
            return Err(TicketError::LaunchAmbiguous);
        }
        let ticket = self.get_ticket(&ticket_id).await?;
        let project = self.project.get().ok_or(TicketError::ProjectNotFound)?;
        project
            .write_merge_back_result(WriteMergeBackResultInput {
                project_id: ticket.project_id.0,
                ticket_id: ticket_id.0.clone(),
                stage_number,
                attempt_id,
                worktree_id: record.worktree_id.ok_or(TicketError::LaunchAmbiguous)?,
                managed_parent: record.managed_parent.ok_or(TicketError::LaunchAmbiguous)?,
                commit: returned_commit.clone(),
            })
            .await
            .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?;
        if !queries::resolve_merge_back_session(&conn, &ticket_id, stage_number, attempt_id, &returned_commit).await? {
            return Err(TicketError::LaunchAmbiguous);
        }
        Ok(())
    }
}
