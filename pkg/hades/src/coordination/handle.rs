use std::sync::Arc;

use aves::bus::EventBus;
use aves::coordination::{CoordinationAppService, CoordinationBroadcast, CoordinationSigningService};
use aves::runtime::{ServicePublisher, ServiceReader};
use aves::utils::buffers::DEFAULT_BUFFER_SIZE;
use tokio::sync::mpsc;

use crate::utils::events::YachBroadcast;

use super::actor::{Actor, run_actor};
use super::domain::{
    YachCoordinationDomain, YachCoordinationGeneratedHandler, YachCoordinationSudoService,
    YachCoordinationSudoServiceImpl,
};
use super::messages::YachCoordinationRequest;
use super::registry::CoordinationRegistry;

pub(super) struct ServiceReaders {
    pub(super) app_service: ServiceReader<CoordinationAppService>,
    pub(super) machine_signing: ServiceReader<dyn CoordinationSigningService>,
    pub(super) registry: Arc<CoordinationRegistry>,
}

pub(super) async fn new(
    bus: &mut EventBus<YachBroadcast>,
    publisher: ServicePublisher<dyn YachCoordinationSudoService>,
    readers: ServiceReaders,
) -> YachCoordinationGeneratedHandler<YachBroadcast, CoordinationBroadcast> {
    let channels = bus.register::<YachCoordinationDomain, YachCoordinationRequest, CoordinationBroadcast>();
    let (requests, receiver) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let (service, service_rx) = YachCoordinationSudoServiceImpl::channel(DEFAULT_BUFFER_SIZE);
    let actor = Actor::new(receiver, readers.app_service, readers.machine_signing, readers.registry);
    tokio::spawn(run_actor(actor));
    assert!(
        publisher.publish(service).is_ok(),
        "Yach coordination service must publish once"
    );
    YachCoordinationGeneratedHandler::new(channels.requests_rx, requests, channels.broadcasts_tx, service_rx)
}
