use aves::bus::EventBus;
use aves::coordination::CoordinationBroadcast;
use aves::flow::NodeRegistrationSupply;
use aves::runtime::ServicePublisher;
use aves::utils::buffers::DEFAULT_BUFFER_SIZE;
use std::path::PathBuf;
use tokio::sync::{broadcast, mpsc};

use super::actor::{Actor, ActorParams, CoverageEvent, run_actor};
use super::domain::{
    PublishingDomain, PublishingGeneratedHandler, PublishingServices, PublishingSharedRecordsService,
    PublishingSharedRecordsServiceImpl, PublishingSudoService, PublishingSudoServiceImpl,
};
use super::flow_nodes::PublishingNodeHandle;
use super::messages::{PublishingBroadcast, PublishingRequest};
use super::providers::PUBLISHING_PROVIDERS;
use crate::application_ui::labels::publishing as labels;
use crate::utils::events::YachBroadcast;

/// Registers the bus and starts the publishing actor.
pub(super) async fn new(
    bus: &mut EventBus<YachBroadcast>,
    config_dir: PathBuf,
    service_publisher: ServicePublisher<dyn PublishingSudoService>,
    shared_publisher: ServicePublisher<dyn PublishingSharedRecordsService>,
    services: PublishingServices,
    registrations: NodeRegistrationSupply,
) -> PublishingGeneratedHandler<YachBroadcast, PublishingBroadcast> {
    let coordination_events = bus.subscribe();
    let channels = bus.register::<PublishingDomain, PublishingRequest, PublishingBroadcast>();
    let (actor_tasks, actor_tasks_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let (actor_broadcast_tx, actor_broadcast_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let (service, service_rx) = PublishingSudoServiceImpl::channel(DEFAULT_BUFFER_SIZE);
    let (shared_service, shared_rx) = PublishingSharedRecordsServiceImpl::channel(DEFAULT_BUFFER_SIZE);
    let (node_tx, node_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let (coverage_tx, coverage_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    tokio::spawn(forward_coverage_events(coordination_events, coverage_tx.clone()));
    let node_handle = PublishingNodeHandle::new(node_tx.clone());
    for provider in PUBLISHING_PROVIDERS {
        registrations.push(provider.registration(node_handle.clone()));
    }
    assert!(
        service_publisher.publish(service).is_ok(),
        "{}",
        labels::SERVICE_PUBLISH_FAILED
    );
    assert!(
        shared_publisher.publish(shared_service).is_ok(),
        "{}",
        labels::SERVICE_PUBLISH_FAILED
    );
    let actor = Actor::new(ActorParams {
        config_dir,
        requests: actor_tasks_rx,
        broadcasts: actor_broadcast_tx,
        services,
        nodes: node_rx,
        node_sender: node_tx,
        coverage_events: coverage_rx,
        coverage_sender: coverage_tx,
    });
    tokio::spawn(run_actor(actor));
    PublishingGeneratedHandler::new(
        channels.requests_rx,
        actor_tasks,
        channels.broadcasts_tx,
        actor_broadcast_rx,
        service_rx,
        shared_rx,
    )
}

async fn forward_coverage_events(
    mut events: broadcast::Receiver<YachBroadcast>,
    coverage: mpsc::Sender<CoverageEvent>,
) {
    loop {
        match events.recv().await {
            Ok(YachBroadcast::Coordination(CoordinationBroadcast::ChainAdvanced { domain, .. })) => {
                if coverage
                    .send(CoverageEvent::ChainAdvanced(domain))
                    .await
                    .is_err()
                {
                    break;
                }
            }
            Err(broadcast::error::RecvError::Lagged(_)) => {
                if coverage.send(CoverageEvent::ReconcileAll).await.is_err() {
                    break;
                }
            }
            Ok(_) => {}
            Err(broadcast::error::RecvError::Closed) => break,
        }
    }
}
