use std::path::PathBuf;

use crate::project::ProjectSudoService;
use aves::bus::{BusRpcContext, EventBus};
use aves::runtime::{ServicePublisher, ServiceReader};
use aves::utils::buffers::DEFAULT_BUFFER_SIZE;
use corv::DiscussIdentityService;
use tokio::sync::mpsc;

use super::actor::TaskActor;
use super::domain::{TaskDomain, TaskGeneratedHandler, TaskSudoService, TaskSudoServiceImpl};
use super::messages::{TaskBroadcast, TaskRequest};

/// Registers the task bus and starts its actor.
pub(super) async fn new<Root>(
    bus: &mut EventBus<Root>,
    config_dir: PathBuf,
    context: BusRpcContext,
    publisher: ServicePublisher<dyn TaskSudoService>,
    identity: ServiceReader<dyn DiscussIdentityService>,
    project: ServiceReader<dyn ProjectSudoService>,
) -> TaskGeneratedHandler<Root, TaskBroadcast>
where
    Root: Clone + Send + 'static,
    TaskBroadcast: Into<Root> + Clone + Send + 'static,
{
    let channels = bus.register::<TaskDomain, TaskRequest, TaskBroadcast>();
    let (actor_tasks, actor_tasks_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let (forwarded, forwarded_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let (actor_broadcast_tx, actor_broadcast_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let (service, service_rx) = TaskSudoServiceImpl::channel(DEFAULT_BUFFER_SIZE);
    let actor = TaskActor::new(config_dir, actor_broadcast_tx)
        .with_context(context)
        .with_project(project);
    tokio::spawn(super::capture_ingress::forward(
        channels.requests_rx,
        forwarded,
        actor_tasks.clone(),
        identity,
    ));
    tokio::spawn(async move { actor.run(actor_tasks_rx).await });
    assert!(publisher.publish(service).is_ok(), "Task service must publish once.");
    TaskGeneratedHandler::new(
        forwarded_rx,
        actor_tasks,
        channels.broadcasts_tx,
        actor_broadcast_rx,
        service_rx,
    )
}
