use std::path::PathBuf;

use aves::bus::EventBus;
use aves::runtime::{ServicePublisher, ServiceReader};
use aves::utils::buffers::DEFAULT_BUFFER_SIZE;
use tokio::sync::mpsc;

use super::actor::{Actor, run_actor};
use super::domain::{UserDomain, UserGeneratedHandler, UserSudoService, UserSudoServiceImpl};
use super::messages::{UserBroadcast, UserRequest};
use crate::application_ui::labels::user as labels;
use crate::gate::{GateBroadcast, GateSudoService};
use crate::ticket::TicketSudoService;
use crate::utils::events::YachBroadcast;

pub(super) async fn new(
    bus: &mut EventBus<YachBroadcast>,
    config_dir: PathBuf,
    publisher: ServicePublisher<dyn UserSudoService>,
    gate: ServiceReader<dyn GateSudoService>,
    ticket: ServiceReader<dyn TicketSudoService>,
) -> UserGeneratedHandler<YachBroadcast, UserBroadcast> {
    let mut events = bus.subscribe();
    let channels = bus.register::<UserDomain, UserRequest, UserBroadcast>();
    let (requests, receiver) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let (broadcasts, broadcast_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let (service, service_rx) = UserSudoServiceImpl::channel(DEFAULT_BUFFER_SIZE);
    let (reconcile, reconcile_rx) = mpsc::channel(1);
    tokio::spawn(async move {
        loop {
            match events.recv().await {
                Ok(YachBroadcast::Gate(GateBroadcast::DecisionRecorded { .. }))
                | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => match reconcile.try_send(()) {
                    Ok(()) | Err(mpsc::error::TrySendError::Full(())) => {}
                    Err(mpsc::error::TrySendError::Closed(())) => break,
                },
                Ok(_) => {}
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });
    tokio::spawn(run_actor(
        Actor::new(config_dir, receiver, broadcasts).with_readers(gate, ticket),
        reconcile_rx,
    ));
    assert!(publisher.publish(service).is_ok(), "{}", labels::SERVICE_FAILED);
    UserGeneratedHandler::new(
        channels.requests_rx,
        requests,
        channels.broadcasts_tx,
        broadcast_rx,
        service_rx,
    )
}
