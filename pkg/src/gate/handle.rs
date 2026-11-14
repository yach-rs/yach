use std::path::PathBuf;

use tokio::sync::mpsc;

use aves::bus::EventBus;
use aves::runtime::{ServicePublisher, ServiceReader};
use aves::utils::buffers::DEFAULT_BUFFER_SIZE;

use crate::application_ui::labels::gate as labels;
use crate::enclave::EnclaveManagementService;

use super::actor::{Actor, run_actor};
use super::domain::{GateDomain, GateGeneratedHandler, GateSudoService, GateSudoServiceImpl};
use super::messages::{GateBroadcast, GateRequest};

/// Registers Gate's bus marker and starts its decision-owning actor.
pub(super) async fn new<Root>(
    bus: &mut EventBus<Root>,
    config_dir: PathBuf,
    service_publisher: ServicePublisher<dyn GateSudoService>,
    enclave: ServiceReader<dyn EnclaveManagementService>,
) -> GateGeneratedHandler<Root, GateBroadcast>
where
    Root: Clone + Send + 'static,
    GateBroadcast: Into<Root> + Clone + Send + 'static,
{
    let channels = bus.register::<GateDomain, GateRequest, GateBroadcast>();
    let (actor_tasks, actor_tasks_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let (actor_broadcast_tx, actor_broadcast_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let (service, service_rx) = GateSudoServiceImpl::channel(DEFAULT_BUFFER_SIZE);

    tokio::spawn(run_actor(Actor::with_enclave(
        config_dir,
        actor_tasks_rx,
        actor_broadcast_tx,
        enclave,
    )));
    assert!(
        service_publisher.publish(service).is_ok(),
        "{}",
        labels::GATE_SERVICE_PUBLISH_FAILED
    );

    GateGeneratedHandler::new(
        channels.requests_rx,
        actor_tasks,
        channels.broadcasts_tx,
        actor_broadcast_rx,
        service_rx,
    )
}
