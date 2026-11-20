use std::path::PathBuf;

use aves::bus::BusRpcContext;
use aves::bus::EventBus;
use aves::runtime::{ServicePublisher, ServiceReader};
use aves::utils::buffers::DEFAULT_BUFFER_SIZE;
use corv::DiscussIdentityService;
use tokio::sync::mpsc;

use super::actor::{Actor, run_actor};
use super::domain::{WorkshopDomain, WorkshopGeneratedHandler, WorkshopSudoService, WorkshopSudoServiceImpl};
use super::messages::{WorkshopBroadcast, WorkshopRequest};
use crate::project::ProjectSudoService;
use crate::user::UserSudoService;
use crate::utils::events::YachBroadcast;

pub(super) async fn new(
    bus: &mut EventBus<YachBroadcast>,
    config_dir: PathBuf,
    bus_context: BusRpcContext,
    user: ServiceReader<dyn UserSudoService>,
    project: ServiceReader<dyn ProjectSudoService>,
    identity: ServiceReader<dyn DiscussIdentityService>,
    publisher: ServicePublisher<dyn WorkshopSudoService>,
) -> WorkshopGeneratedHandler<YachBroadcast, WorkshopBroadcast> {
    let flow_events = bus.subscribe();
    let channels = bus.register::<WorkshopDomain, WorkshopRequest, WorkshopBroadcast>();
    let (actor_requests, receiver) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let (forwarded_requests, forwarded_receiver) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let (broadcasts, broadcast_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let (events_tx, events_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let (service, service_rx) = WorkshopSudoServiceImpl::channel(DEFAULT_BUFFER_SIZE);
    assert!(
        publisher.publish(service).is_ok(),
        "{}",
        crate::application_ui::labels::workshop::SERVICE_PUBLISH_FAILED
    );
    tokio::spawn(super::observer::listen(flow_events, events_tx.clone()));
    tokio::spawn(run_actor(Actor::new(
        config_dir.clone(),
        bus_context,
        receiver,
        broadcasts,
        user,
        project,
        events_rx,
    )));
    tokio::spawn(super::forwarder::forward(
        config_dir,
        channels.requests_rx,
        forwarded_requests,
        actor_requests.clone(),
        identity,
    ));
    WorkshopGeneratedHandler::new(
        forwarded_receiver,
        actor_requests,
        channels.broadcasts_tx,
        broadcast_rx,
        service_rx,
    )
}
