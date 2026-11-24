use std::path::PathBuf;

use aves::bus::EventBus;
use aves::utils::buffers::DEFAULT_BUFFER_SIZE;
use tokio::sync::mpsc;

use super::actor::TodoActor;
use super::domain::{TodoDomain, TodoGeneratedHandler};
use super::messages::{TodoBroadcast, TodoRequest};

/// Registers the todo bus and starts its actor.
pub(super) async fn new<Root>(
    bus: &mut EventBus<Root>,
    config_dir: PathBuf,
) -> TodoGeneratedHandler<Root, TodoBroadcast>
where
    Root: Clone + Send + 'static,
    TodoBroadcast: Into<Root> + Clone + Send + 'static,
{
    let channels = bus.register::<TodoDomain, TodoRequest, TodoBroadcast>();
    let (actor_tasks, actor_tasks_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let (actor_broadcast_tx, actor_broadcast_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let actor = TodoActor::new(config_dir, actor_broadcast_tx);
    tokio::spawn(async move { actor.run(actor_tasks_rx).await });
    TodoGeneratedHandler::new(
        channels.requests_rx,
        actor_tasks,
        channels.broadcasts_tx,
        actor_broadcast_rx,
    )
}
