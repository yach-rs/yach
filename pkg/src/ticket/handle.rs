use std::path::PathBuf;

use crate::gate::GateSudoService;
use crate::project::ProjectSudoService;
use aves::bus::{BusRpcContext, EventBus};
use aves::flow::NodeRegistrationSupply;
use aves::runtime::{ServicePublisher, ServiceReader};
use aves::utils::buffers::DEFAULT_BUFFER_SIZE;
use corv::DiscussStreamingService;
use tokio::sync::mpsc;

use crate::application_ui::labels::ticket as labels;
use crate::utils::events::YachBroadcast;

use super::actor::{Actor, run_actor};
use super::domain::{TicketDomain, TicketGeneratedHandler, TicketSudoService, TicketSudoServiceImpl};
use super::messages::{TicketBroadcast, TicketRequest};

pub(super) struct ServiceReaders {
    pub(super) gate: ServiceReader<dyn GateSudoService>,
    pub(super) discuss: ServiceReader<dyn DiscussStreamingService>,
    pub(super) project: ServiceReader<dyn ProjectSudoService>,
}

pub(super) async fn new(
    bus: &mut EventBus<YachBroadcast>,
    config_dir: PathBuf,
    bus_context: BusRpcContext,
    publisher: ServicePublisher<dyn TicketSudoService>,
    registrations: NodeRegistrationSupply,
    workshop: ServiceReader<dyn crate::workshop::WorkshopSudoService>,
    readers: ServiceReaders,
) -> TicketGeneratedHandler<YachBroadcast, TicketBroadcast> {
    let flow_events = bus.subscribe();
    let gate_events = bus.subscribe();
    let channels = bus.register::<TicketDomain, TicketRequest, TicketBroadcast>();
    let (requests, requests_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let (broadcasts, broadcasts_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let (service, service_rx) = TicketSudoServiceImpl::channel(DEFAULT_BUFFER_SIZE);
    let (sequence_tx, sequence_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let periodic = sequence_tx.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(super::engine::LANDING_RETRY_DELAY).await;
            if periodic
                .send(super::completion::SequenceEvent::Reconcile)
                .await
                .is_err()
            {
                break;
            }
        }
    });
    tokio::spawn(super::completion::listen(
        config_dir.clone(),
        bus_context.clone(),
        flow_events,
        sequence_tx.clone(),
    ));
    tokio::spawn(super::decisions::listen(gate_events, sequence_tx.clone()));
    registrations.push(super::interactive_node::registration(
        service.clone(),
        bus_context.clone(),
        workshop,
        readers.project.clone(),
    ));
    tokio::spawn(run_actor(Actor::new(
        config_dir,
        bus_context,
        requests_rx,
        broadcasts,
        readers,
        service.clone(),
        (sequence_tx, sequence_rx),
    )));
    assert!(publisher.publish(service).is_ok(), "{}", labels::SERVICE_PUBLISH_FAILED);
    TicketGeneratedHandler::new(
        channels.requests_rx,
        requests,
        channels.broadcasts_tx,
        broadcasts_rx,
        service_rx,
    )
}
