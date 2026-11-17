use aves::bus::EventBus;
use aves::flow::NodeRegistrationSupply;
use aves::runtime::ServicePublisher;
use aves::utils::buffers::DEFAULT_BUFFER_SIZE;
use std::path::PathBuf;
use tokio::sync::mpsc;

use super::actor::{Actor, run_actor};
use super::domain::{
    PublishingDomain, PublishingGeneratedHandler, PublishingServices, PublishingSudoService, PublishingSudoServiceImpl,
};
use super::flow_nodes::PublishingNodeHandle;
use super::messages::{PublishingBroadcast, PublishingRequest};
use super::providers::PUBLISHING_PROVIDERS;
use crate::application_ui::labels::publishing as labels;

/// Registers the bus and starts the publishing actor.
pub(super) async fn new<Root>(
    bus: &mut EventBus<Root>,
    config_dir: PathBuf,
    service_publisher: ServicePublisher<dyn PublishingSudoService>,
    services: PublishingServices,
    registrations: NodeRegistrationSupply,
) -> PublishingGeneratedHandler<Root, PublishingBroadcast>
where
    Root: Clone + Send + 'static,
    PublishingBroadcast: Into<Root> + Clone + Send + 'static,
{
    let channels = bus.register::<PublishingDomain, PublishingRequest, PublishingBroadcast>();
    let (actor_tasks, actor_tasks_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let (actor_broadcast_tx, actor_broadcast_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let (service, service_rx) = PublishingSudoServiceImpl::channel(DEFAULT_BUFFER_SIZE);
    let (node_tx, node_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let node_handle = PublishingNodeHandle::new(node_tx.clone());
    for provider in PUBLISHING_PROVIDERS {
        registrations.push(provider.registration(node_handle.clone()));
    }
    assert!(
        service_publisher.publish(service).is_ok(),
        "{}",
        labels::SERVICE_PUBLISH_FAILED
    );
    let actor = Actor::new(
        config_dir,
        actor_tasks_rx,
        actor_broadcast_tx,
        services,
        node_rx,
        node_tx,
    );
    tokio::spawn(run_actor(actor));
    PublishingGeneratedHandler::new(
        channels.requests_rx,
        actor_tasks,
        channels.broadcasts_tx,
        actor_broadcast_rx,
        service_rx,
    )
}
