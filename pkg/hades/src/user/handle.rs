use std::path::PathBuf;

use aves::bus::{BusRpcContext, EventBus};
use aves::coordination::CoordinationSigningService;
use aves::runtime::{ServicePublisher, ServiceReader};
use aves::utils::buffers::DEFAULT_BUFFER_SIZE;
use tokio::sync::mpsc;

use super::actor::{Actor, run_actor};
use super::domain::{UserDomain, UserGeneratedHandler, UserSudoService, UserSudoServiceImpl};
use super::messages::{UserBroadcast, UserRequest};
use crate::enclave::{EnclaveManagementService, EnclaveRootSigningService};
use crate::gate::{GateBroadcast, GateSudoService};
use crate::ticket::{ProjectId, TicketSudoService};
use crate::utils::events::YachBroadcast;

pub(super) struct ServiceReaders {
    pub(super) gate: ServiceReader<dyn GateSudoService>,
    pub(super) ticket: ServiceReader<dyn TicketSudoService>,
    pub(super) enclave: ServiceReader<dyn EnclaveManagementService>,
    pub(super) root_signing: ServiceReader<dyn EnclaveRootSigningService>,
    pub(super) machine_signing: ServiceReader<dyn CoordinationSigningService>,
}

pub(super) async fn new(
    bus: &mut EventBus<YachBroadcast>,
    config_dir: PathBuf,
    data_dir: PathBuf,
    publisher: ServicePublisher<dyn UserSudoService>,
    readers: ServiceReaders,
    context: BusRpcContext,
    sonya: Option<ProjectId>,
) -> UserGeneratedHandler<YachBroadcast, UserBroadcast> {
    let ServiceReaders {
        gate,
        ticket,
        enclave,
        root_signing,
        machine_signing,
    } = readers;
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
        Actor::new(config_dir, data_dir, receiver, broadcasts)
            .with_readers(gate, ticket)
            .with_identity(enclave, context, sonya)
            .with_chain_signers(root_signing, machine_signing),
        reconcile_rx,
    ));
    assert!(
        publisher.publish(service).is_ok(),
        "User service could not be published"
    );
    UserGeneratedHandler::new(
        channels.requests_rx,
        requests,
        channels.broadcasts_tx,
        broadcast_rx,
        service_rx,
    )
}
