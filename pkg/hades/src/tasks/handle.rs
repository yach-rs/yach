use std::path::PathBuf;

use aves::bus::{BusRpcContext, EventBus};
use aves::utils::buffers::DEFAULT_BUFFER_SIZE;
use tokio::sync::mpsc;

use super::actor::TaskActor;
use super::domain::{TaskDomain, TaskGeneratedHandler};
use super::messages::{TaskBroadcast, TaskRequest};

/// Registers the task bus and starts its actor.
pub(super) async fn new<Root>(
    bus: &mut EventBus<Root>,
    config_dir: PathBuf,
    context: BusRpcContext,
) -> TaskGeneratedHandler<Root, TaskBroadcast>
where
    Root: Clone + Send + 'static,
    TaskBroadcast: Into<Root> + Clone + Send + 'static,
{
    let channels = bus.register::<TaskDomain, TaskRequest, TaskBroadcast>();
    let (actor_tasks, actor_tasks_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let (actor_broadcast_tx, actor_broadcast_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let actor = TaskActor::new(config_dir, actor_broadcast_tx).with_context(context);
    tokio::spawn(async move { actor.run(actor_tasks_rx).await });
    TaskGeneratedHandler::new(
        channels.requests_rx,
        actor_tasks,
        channels.broadcasts_tx,
        actor_broadcast_rx,
    )
}
