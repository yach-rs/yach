use std::io::Error as IoError;
use std::path::PathBuf;
use std::sync::Arc;

use aves::flow::{
    CancellationDisposition, FlowRegistrationError, LifecycleCorrelation, NodeExecutionId, NodeKind,
    NodeKindDescriptor, NodeKindRegistration, NodeLifecycleContext, NodeLifecycleDispatchError, NodeLifecycleResult,
    SideEffectDisposition, WorkspacePreparation,
};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::{mpsc, oneshot};

use crate::application_ui::labels::publishing as labels;

use super::providers::{ConfiguredPusher, PushOutcome};

type LifecycleReply = oneshot::Sender<Result<NodeLifecycleResult, NodeLifecycleDispatchError>>;

/// Private Flow owner-state channel to the publishing actor.
#[derive(Clone)]
pub(super) struct PublishingNodeHandle {
    tx: mpsc::Sender<NodeEvent>,
}

impl PublishingNodeHandle {
    pub(super) fn new(tx: mpsc::Sender<NodeEvent>) -> Self {
        Self { tx }
    }

    async fn request(
        context: &NodeLifecycleContext,
        event: impl FnOnce(LifecycleReply) -> NodeEvent,
    ) -> Result<NodeLifecycleResult, NodeLifecycleDispatchError> {
        let owner = context
            .owner_state
            .as_ref()
            .and_then(|state| state.downcast_ref::<Self>())
            .ok_or_else(|| NodeLifecycleDispatchError::Owner(Box::new(IoError::other(labels::SERVICE_REQUIRED))))?;
        let (reply, response) = oneshot::channel();
        owner
            .tx
            .send(event(reply))
            .await
            .map_err(|error| NodeLifecycleDispatchError::Send(Box::new(error)))?;
        response
            .await
            .map_err(|_| NodeLifecycleDispatchError::ReplyDropped)?
    }
}

pub(super) enum NodeEvent {
    Start {
        context: NodeStart,
        reply: LifecycleReply,
    },
    Tick {
        correlation: LifecycleCorrelation,
        reply: LifecycleReply,
    },
    Cancel {
        correlation: LifecycleCorrelation,
        reply: LifecycleReply,
    },
    Completed {
        node_execution_id: NodeExecutionId,
        outcome: PushOutcome,
    },
}

pub(super) struct NodeStart {
    pub(super) correlation: LifecycleCorrelation,
    pub(super) execution_root: PathBuf,
    pub(super) node_configuration: Value,
    pub(super) job: Arc<dyn ConfiguredPusher>,
}

/// Registers typed provider callbacks that only dispatch to the owner actor.
pub(super) fn registration<C>(
    kind: &'static str,
    validate: fn(&C) -> Result<(), FlowRegistrationError>,
    build: fn(C) -> Arc<dyn ConfiguredPusher>,
    handle: PublishingNodeHandle,
) -> NodeKindRegistration
where
    C: DeserializeOwned + Send + Sync + 'static,
{
    let descriptor = NodeKindDescriptor {
        kind: NodeKind::parse(kind).expect(labels::PROVIDER_UNKNOWN),
        cancellation: CancellationDisposition::Cancellable,
        side_effects: SideEffectDisposition::SideEffecting,
    };
    NodeKindRegistration::typed::<C, _, _, _, _, _, _, _>(
        descriptor,
        validate,
        move |context: NodeLifecycleContext, config| async move {
            PublishingNodeHandle::request(&context, |reply| NodeEvent::Start {
                context: NodeStart {
                    correlation: context.correlation.clone(),
                    execution_root: context.execution_root.clone(),
                    node_configuration: context.node.configuration.clone(),
                    job: build(config),
                },
                reply,
            })
            .await
        },
        |context: NodeLifecycleContext, _config| async move {
            PublishingNodeHandle::request(&context, |reply| NodeEvent::Tick {
                correlation: context.correlation.clone(),
                reply,
            })
            .await
        },
        |context: NodeLifecycleContext, _config| async move {
            PublishingNodeHandle::request(&context, |reply| NodeEvent::Cancel {
                correlation: context.correlation.clone(),
                reply,
            })
            .await
        },
        Some(Arc::new(handle)),
        WorkspacePreparation::new(),
    )
}
