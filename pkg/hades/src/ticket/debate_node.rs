//! Gate-owned adapter for the Corv debate lifecycle.

use std::sync::Arc;

use aves::flow::{
    BoundOutputs, CancellationDisposition, FlowExecutionId, FlowRegistrationError, NodeKind, NodeKindDescriptor,
    NodeKindRegistration, NodeLifecycleContext, NodeLifecycleDispatchError, NodeLifecycleResult, SideEffectDisposition,
    WorkspacePreparation,
};
use aves::runtime::ServiceReader;
use corv::{
    CancelNodeInput, DebateEndKind, DebateError, DebateMember, DebateNodeConfig, DebateNodeLifecycleService,
    DebateNodeTickResult, DebateOperatorService, DebateOutcome, DebateParticipantSession, DebateRoomId, GetRoomInput,
    StartNodeInput, TickNodeInput,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::gate::{
    DebateBackerRecord, DebateBindingLookup, DebateBindingState, DebateBindingView, DebateBindingWrite,
    DebateBlockReason, DebateChildCorrelation, DebateLaunchState, DebateOutcomeRecord, DebateParticipantBinding,
    GateError, GateSudoService, ReadDebateBindingInput, RecordDebateBindingInput,
};
use crate::labels::ticket as labels;

pub(crate) const KIND: &str = "GateDebate";

/// The stage run owning a gate-only debate.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GateDebateNodeConfig {
    pub(crate) ticket_id: String,
    pub(crate) stage_number: u32,
    pub(crate) execution_id: FlowExecutionId,
    pub(crate) node: DebateNodeConfig,
}

struct Services {
    gate: ServiceReader<dyn GateSudoService>,
    lifecycle: ServiceReader<dyn DebateNodeLifecycleService>,
    operator: ServiceReader<dyn DebateOperatorService>,
}

fn error(source: impl std::error::Error + Send + Sync + 'static) -> NodeLifecycleDispatchError {
    NodeLifecycleDispatchError::Owner(Box::new(source))
}

fn unavailable() -> NodeLifecycleDispatchError {
    error(std::io::Error::other(labels::DEBATE_SERVICE_UNAVAILABLE))
}

fn services(context: &NodeLifecycleContext) -> Result<&Services, NodeLifecycleDispatchError> {
    context
        .owner_state
        .as_ref()
        .and_then(|s| s.downcast_ref())
        .ok_or_else(unavailable)
}

fn correlation(context: &NodeLifecycleContext) -> DebateChildCorrelation {
    DebateChildCorrelation {
        flow_id: context.correlation.flow_id,
        flow_execution_id: context.correlation.flow_execution_id,
        node_execution_id: context.correlation.node_execution_id,
        node_id: context.correlation.flow_node_id.to_string(),
    }
}

async fn record(
    s: &Services,
    config: &GateDebateNodeConfig,
    write: DebateBindingWrite,
) -> Result<DebateBindingView, NodeLifecycleDispatchError> {
    Ok(s.gate
        .get()
        .ok_or_else(unavailable)?
        .record_debate_binding(RecordDebateBindingInput {
            ticket_id: config.ticket_id.clone(),
            stage_number: config.stage_number,
            execution_id: config.execution_id,
            write,
        })
        .await
        .map_err(error)?
        .binding)
}

async fn binding(s: &Services, config: &GateDebateNodeConfig) -> Result<DebateBindingView, NodeLifecycleDispatchError> {
    s.gate
        .get()
        .ok_or_else(unavailable)?
        .read_debate_binding(ReadDebateBindingInput {
            by: DebateBindingLookup::Correlation {
                ticket_id: config.ticket_id.clone(),
                stage_number: config.stage_number,
                execution_id: config.execution_id,
            },
        })
        .await
        .map_err(error)?
        .binding
        .ok_or_else(unavailable)
}

async fn verify_bound(
    s: &Services,
    context: &NodeLifecycleContext,
    config: &GateDebateNodeConfig,
    view: &DebateBindingView,
) -> Result<(), NodeLifecycleDispatchError> {
    if let Some(room_id) = &view.room_id {
        record(
            s,
            config,
            DebateBindingWrite::Bound {
                correlation: correlation(context),
                room_id: room_id.clone(),
                participants: view.participants.clone(),
            },
        )
        .await?;
    } else if view.flow_id != context.correlation.flow_id
        || view.node_id != context.correlation.flow_node_id.to_string()
    {
        return Err(error(GateError::BasisMismatch));
    }
    Ok(())
}

fn room_id(id: &str) -> Result<DebateRoomId, NodeLifecycleDispatchError> {
    Ok(DebateRoomId(aves::utils::uuid::SpectaUuid(
        Uuid::parse_str(id).map_err(error)?,
    )))
}

fn failed(message: &str) -> NodeLifecycleResult {
    NodeLifecycleResult::Failed {
        message: message.to_owned(),
        state: Value::Null,
    }
}

async fn tick_inner(
    context: &NodeLifecycleContext,
    config: &GateDebateNodeConfig,
) -> Result<NodeLifecycleResult, NodeLifecycleDispatchError> {
    let s = services(context)?;
    let view = binding(s, config).await?;
    verify_bound(s, context, config, &view).await?;
    let Some(id) = &view.room_id else {
        return Box::pin(start(context, config)).await;
    };
    // A corrupt stored room must fail closed even when the lifecycle would report running.
    room_id(id)?;
    let result = s
        .lifecycle
        .get()
        .ok_or_else(unavailable)?
        .tick_node(TickNodeInput {
            correlation: context.correlation.clone(),
        })
        .await
        .map_err(error)?
        .result;
    let DebateNodeTickResult::Complete(outcome) = result else {
        return Ok(NodeLifecycleResult::Running);
    };
    let evidence = match &outcome {
        DebateOutcome::Consensus {
            proposal_id,
            answer,
            backers,
        } => DebateOutcomeRecord::Consensus {
            proposal_id: proposal_id.0.0.to_string(),
            answer: answer.clone(),
            backers: backers
                .iter()
                .map(|member| match member {
                    DebateMember::User => DebateBackerRecord::User,
                    DebateMember::Participant(id) => DebateBackerRecord::Participant {
                        participant_id: id.0.0.to_string(),
                    },
                })
                .collect(),
        },
        DebateOutcome::NoConsensus { reason, end_kind } => DebateOutcomeRecord::NoConsensus {
            reason: reason.clone(),
            end_kind: match end_kind {
                DebateEndKind::UserEnded => "user_ended",
                DebateEndKind::Timeout => "timeout",
            }
            .to_owned(),
        },
        DebateOutcome::Cancelled => DebateOutcomeRecord::Cancelled,
        DebateOutcome::Failed => DebateOutcomeRecord::Failed {
            reason: labels::DEBATE_FAILED.to_owned(),
        },
    };
    record(
        s,
        config,
        DebateBindingWrite::Outcome {
            correlation: correlation(context),
            outcome: evidence,
        },
    )
    .await?;
    match &outcome {
        DebateOutcome::Cancelled => Ok(NodeLifecycleResult::Cancelled),
        DebateOutcome::Failed => Ok(failed(labels::DEBATE_FAILED)),
        _ => {
            let state = serde_json::to_value(&outcome).map_err(error)?;
            let (answer, backers) = match &outcome {
                DebateOutcome::Consensus { answer, backers, .. } => (json!(answer), json!(backers)),
                _ => (Value::Null, Value::Null),
            };
            let outputs = context
                .node
                .outputs
                .iter()
                .map(|b| {
                    (
                        b.name.clone(),
                        match b.name.as_str() {
                            "answer" => answer.clone(),
                            "backers" => backers.clone(),
                            "outcome" => state.clone(),
                            _ => Value::Null,
                        },
                    )
                })
                .collect();
            Ok(NodeLifecycleResult::Succeeded {
                outputs: BoundOutputs::new(outputs),
                state,
            })
        }
    }
}

fn retry_transient(
    result: Result<NodeLifecycleResult, NodeLifecycleDispatchError>,
) -> Result<NodeLifecycleResult, NodeLifecycleDispatchError> {
    match result {
        Err(NodeLifecycleDispatchError::Owner(source)) => {
            if source.downcast_ref::<std::io::Error>().is_some()
                || source.downcast_ref::<GateError>().is_some_and(|e| {
                    matches!(
                        e,
                        GateError::Database(_)
                            | GateError::Query(_)
                            | GateError::ChannelSend
                            | GateError::ChannelReceive
                    )
                })
                || source
                    .downcast_ref::<DebateError>()
                    .is_some_and(|e| matches!(e, DebateError::Bus))
            {
                Ok(NodeLifecycleResult::Running)
            } else {
                Err(NodeLifecycleDispatchError::Owner(source))
            }
        }
        result => result,
    }
}

async fn tick(
    context: &NodeLifecycleContext,
    config: &GateDebateNodeConfig,
) -> Result<NodeLifecycleResult, NodeLifecycleDispatchError> {
    retry_transient(tick_inner(context, config).await)
}

async fn start(
    context: &NodeLifecycleContext,
    config: &GateDebateNodeConfig,
) -> Result<NodeLifecycleResult, NodeLifecycleDispatchError> {
    retry_transient(start_inner(context, config).await)
}

async fn start_inner(
    context: &NodeLifecycleContext,
    config: &GateDebateNodeConfig,
) -> Result<NodeLifecycleResult, NodeLifecycleDispatchError> {
    let s = services(context)?;
    let view = binding(s, config).await?;
    verify_bound(s, context, config, &view).await?;
    if let Some(id) = &view.room_id {
        match s
            .operator
            .get()
            .ok_or_else(unavailable)?
            .get_room(GetRoomInput { room_id: room_id(id)? })
            .await
        {
            Ok(_) => return tick(context, config).await,
            Err(DebateError::UnknownRoom) => {
                record(
                    s,
                    config,
                    DebateBindingWrite::Blocked {
                        reason: DebateBlockReason::RoomMissing,
                    },
                )
                .await?;
                return Ok(failed(labels::DEBATE_ROOM_MISSING));
            }
            Err(e) => return Err(error(e)),
        }
    }
    if !matches!(
        view.state,
        DebateBindingState::Reserved | DebateBindingState::Started | DebateBindingState::LaunchUnknown
    ) {
        return Err(unavailable());
    }
    let started = record(
        s,
        config,
        DebateBindingWrite::State {
            state: DebateLaunchState::Started,
        },
    )
    .await?;
    if started.state != DebateBindingState::Started {
        return Err(unavailable());
    }
    let lifecycle = s.lifecycle.get().ok_or_else(unavailable)?;
    let id = lifecycle
        .start_node(StartNodeInput {
            correlation: context.correlation.clone(),
            config: config.node.clone(),
            workspace: context.execution_root.clone(),
        })
        .await
        .map_err(error)?
        .room_id;
    let room = s
        .operator
        .get()
        .ok_or_else(unavailable)?
        .get_room(GetRoomInput { room_id: id })
        .await
        .map_err(error)?
        .room;
    let mut participants = Vec::new();
    for selection in &config.node.participants {
        let matching: Vec<_> = room
            .participants
            .iter()
            .filter(|p| {
                p.participant.label == selection.label && {
                    let mut a = p.participant.roles.clone();
                    let mut b = selection.roles.clone();
                    a.sort();
                    b.sort();
                    a == b
                }
            })
            .collect();
        if matching.len() != 1
            || participants
                .iter()
                .any(|p: &DebateParticipantBinding| p.label == selection.label)
        {
            lifecycle
                .cancel_node(CancelNodeInput {
                    node_execution_id: context.correlation.node_execution_id,
                })
                .await
                .map_err(error)?;
            record(
                s,
                config,
                DebateBindingWrite::Blocked {
                    reason: DebateBlockReason::MappingMismatch,
                },
            )
            .await?;
            return Ok(failed(labels::DEBATE_MAPPING_MISMATCH));
        }
        participants.push(DebateParticipantBinding {
            label: selection.label.clone(),
            participant_id: matching[0].participant.id.0.0.to_string(),
            roles: selection.roles.clone(),
        });
    }
    if participants.len() != room.participants.len() {
        lifecycle
            .cancel_node(CancelNodeInput {
                node_execution_id: context.correlation.node_execution_id,
            })
            .await
            .map_err(error)?;
        record(
            s,
            config,
            DebateBindingWrite::Blocked {
                reason: DebateBlockReason::MappingMismatch,
            },
        )
        .await?;
        return Ok(failed(labels::DEBATE_MAPPING_MISMATCH));
    }
    record(
        s,
        config,
        DebateBindingWrite::Bound {
            correlation: correlation(context),
            room_id: id.0.0.to_string(),
            participants,
        },
    )
    .await?;
    Ok(NodeLifecycleResult::Running)
}

pub(super) fn registration(
    gate: ServiceReader<dyn GateSudoService>,
    lifecycle: ServiceReader<dyn DebateNodeLifecycleService>,
    operator: ServiceReader<dyn DebateOperatorService>,
) -> NodeKindRegistration {
    NodeKindRegistration::typed::<GateDebateNodeConfig, _, _, _, _, _, _, _>(
        NodeKindDescriptor {
            kind: NodeKind::parse(KIND).expect(labels::DEBATE_VALID_NODE_KIND),
            cancellation: CancellationDisposition::Cancellable,
            side_effects: SideEffectDisposition::SideEffecting,
        },
        |config| {
            if config
                .node
                .participants
                .iter()
                .all(|p| matches!(&p.session, DebateParticipantSession::New { .. }))
            {
                Ok(())
            } else {
                Err(FlowRegistrationError::Configuration {
                    message: labels::DEBATE_NEW_SESSIONS_REQUIRED.to_owned(),
                })
            }
        },
        |context, config| async move { start(&context, &config).await },
        |context, config| async move { tick(&context, &config).await },
        |context, config| async move {
            let s = services(&context)?;
            let view = binding(s, &config).await?;
            verify_bound(s, &context, &config, &view).await?;
            let cancelled = s
                .lifecycle
                .get()
                .ok_or_else(unavailable)?
                .cancel_node(CancelNodeInput {
                    node_execution_id: context.correlation.node_execution_id,
                })
                .await;
            if view.room_id.is_none() {
                match cancelled {
                    Ok(_) | Err(DebateError::UnknownRoom) => {}
                    Err(e) => return Err(error(e)),
                }
                record(
                    s,
                    &config,
                    DebateBindingWrite::State {
                        state: DebateLaunchState::Closed,
                    },
                )
                .await?;
                return Ok(NodeLifecycleResult::Cancelled);
            }
            cancelled.map_err(error)?;
            record(
                s,
                &config,
                DebateBindingWrite::Outcome {
                    correlation: correlation(&context),
                    outcome: DebateOutcomeRecord::Cancelled,
                },
            )
            .await?;
            Ok(NodeLifecycleResult::Cancelled)
        },
        Some(Arc::new(Services {
            gate,
            lifecycle,
            operator,
        })),
        WorkspacePreparation::new(),
    )
}

#[cfg(test)]
mod tests {
    use super::{error, retry_transient};
    use crate::gate::GateError;
    use aves::flow::NodeLifecycleResult;

    #[test]
    fn retries_transport_but_not_invalid_stored_data_or_room_ids() {
        assert!(matches!(
            retry_transient(Err(error(GateError::ChannelReceive))),
            Ok(NodeLifecycleResult::Running)
        ));
        assert!(retry_transient(Err(error(GateError::StoredDecisionInvalid))).is_err());
        assert!(retry_transient(Err(super::room_id("not-a-uuid").unwrap_err())).is_err());
    }
}
