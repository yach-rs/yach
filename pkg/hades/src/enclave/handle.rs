use std::sync::Arc;

use aves::bus::{BusRpcContext, EventBus};
use aves::runtime::ServicePublisher;
use aves::utils::buffers::DEFAULT_BUFFER_SIZE;
use keyring_core::api::CredentialStore;
use tokio::sync::mpsc;

use crate::utils::events::YachBroadcast;

use super::actor::{Actor, run_actor};
use super::domain::{
    EnclaveDomain, EnclaveGeneratedHandler, EnclaveManagementService, EnclaveManagementServiceImpl,
    EnclaveRootSigningService, EnclaveRootSigningServiceImpl,
};
use super::keystore::RootKeyring;
use super::messages::{EnclaveBroadcast, EnclaveRequest};

/// Registers Enclave's bus marker and starts its single root-custody actor.
pub(super) async fn new(
    bus: &mut EventBus<YachBroadcast>,
    service_publisher: ServicePublisher<dyn EnclaveManagementService>,
    signing_publisher: ServicePublisher<dyn EnclaveRootSigningService>,
    context: BusRpcContext,
    keyring_service: String,
    store: Option<Arc<CredentialStore>>,
) -> EnclaveGeneratedHandler<YachBroadcast, EnclaveBroadcast> {
    let channels = bus.register::<EnclaveDomain, EnclaveRequest, EnclaveBroadcast>();
    let (actor_tasks, actor_tasks_rx) = mpsc::channel::<EnclaveRequest>(DEFAULT_BUFFER_SIZE);
    let broadcasts = channels.broadcasts_tx.clone();
    let (service, service_rx) = EnclaveManagementServiceImpl::channel(DEFAULT_BUFFER_SIZE);
    let (signing_service, signing_rx) = EnclaveRootSigningServiceImpl::channel(DEFAULT_BUFFER_SIZE);

    tokio::spawn(run_actor(Actor::new(
        RootKeyring::with_store(keyring_service, store),
        context,
        actor_tasks_rx,
        broadcasts,
    )));
    assert!(
        service_publisher.publish(service).is_ok(),
        "{}",
        "The enclave management service could not be published."
    );
    assert!(
        signing_publisher.publish(signing_service).is_ok(),
        "{}",
        "The enclave root signing service could not be published."
    );

    EnclaveGeneratedHandler::new(
        channels.requests_rx,
        actor_tasks,
        channels.broadcasts_tx,
        service_rx,
        signing_rx,
    )
}
