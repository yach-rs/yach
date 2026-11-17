use aves::bus::{BusRpcContext, EventBus};
use aves::runtime::ServicePublisher;
use aves::utils::buffers::DEFAULT_BUFFER_SIZE;
use tokio::sync::mpsc;

use crate::application_ui::labels::enclave as labels;
use crate::utils::events::YachBroadcast;

use super::actor::{Actor, run_actor};
use super::domain::{
    EnclaveCredentialService, EnclaveCredentialServiceImpl, EnclaveDomain, EnclaveGeneratedHandler,
    EnclaveManagementService, EnclaveManagementServiceImpl, EnclavePublishingCredentialsService,
    EnclavePublishingCredentialsServiceImpl,
};
use super::keystore::RootKeyring;
use super::messages::{EnclaveBroadcast, EnclaveRequest, EnclaveResponse};

/// Registers Enclave's bus marker and starts its single root-custody actor.
pub(super) async fn new(
    bus: &mut EventBus<YachBroadcast>,
    service_publisher: ServicePublisher<dyn EnclaveManagementService>,
    credential_publisher: ServicePublisher<dyn EnclaveCredentialService>,
    publishing_publisher: ServicePublisher<dyn EnclavePublishingCredentialsService>,
    context: BusRpcContext,
) -> EnclaveGeneratedHandler<YachBroadcast, EnclaveBroadcast> {
    let channels = bus.register::<EnclaveDomain, EnclaveRequest, EnclaveBroadcast>();
    let (actor_tasks, actor_tasks_rx) = mpsc::channel::<EnclaveRequest>(DEFAULT_BUFFER_SIZE);
    let (actor_broadcast_tx, actor_broadcast_rx) = mpsc::channel::<EnclaveResponse>(DEFAULT_BUFFER_SIZE);
    let (service, service_rx) = EnclaveManagementServiceImpl::channel(DEFAULT_BUFFER_SIZE);
    let (credential_service, credential_rx) = EnclaveCredentialServiceImpl::channel(DEFAULT_BUFFER_SIZE);
    let (publishing_service, publishing_rx) = EnclavePublishingCredentialsServiceImpl::channel(DEFAULT_BUFFER_SIZE);

    tokio::spawn(run_actor(Actor::new(
        RootKeyring::with_store(None),
        context,
        actor_tasks_rx,
        actor_broadcast_tx,
    )));
    assert!(
        service_publisher.publish(service).is_ok(),
        "{}",
        labels::ROOT_SERVICE_PUBLISH_FAILED
    );
    assert!(
        credential_publisher.publish(credential_service).is_ok(),
        "{}",
        labels::CREDENTIAL_SERVICE_PUBLISH_FAILED
    );
    assert!(
        publishing_publisher.publish(publishing_service).is_ok(),
        "{}",
        labels::PUBLISHING_CREDENTIAL_SERVICE_PUBLISH_FAILED
    );

    EnclaveGeneratedHandler::new(
        channels.requests_rx,
        actor_tasks,
        channels.broadcasts_tx,
        actor_broadcast_rx,
        service_rx,
        credential_rx,
        publishing_rx,
    )
}
