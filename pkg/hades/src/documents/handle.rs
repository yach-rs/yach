use std::path::PathBuf;

use aves::bus::{BusRpcContext, EventBus};
use aves::runtime::{ServicePublisher, ServiceReader};
use aves::utils::buffers::DEFAULT_BUFFER_SIZE;
use corv::DiscussIdentityService;
use tokio::sync::mpsc;

use super::actor::DocumentsActor;
use super::domain::{DocumentsDomain, DocumentsGeneratedHandler, DocumentsSudoService, DocumentsSudoServiceImpl};
use super::messages::{DocumentsBroadcast, DocumentsRequest};
use crate::utils::events::YachBroadcast;

pub(super) async fn new(
    bus: &mut EventBus<YachBroadcast>,
    config_dir: PathBuf,
    publisher: ServicePublisher<dyn DocumentsSudoService>,
    identity: ServiceReader<dyn DiscussIdentityService>,
    context: BusRpcContext,
) -> DocumentsGeneratedHandler<YachBroadcast, DocumentsBroadcast> {
    let channels = bus.register::<DocumentsDomain, DocumentsRequest, DocumentsBroadcast>();
    let (requests, requests_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let (forwarded, forwarded_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let (broadcasts, broadcasts_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let (service, service_rx) = DocumentsSudoServiceImpl::channel(DEFAULT_BUFFER_SIZE);
    assert!(
        publisher.publish(service).is_ok(),
        "Documents service could not be published"
    );
    let actor = DocumentsActor::new(config_dir, broadcasts).with_context(context.clone());
    tokio::spawn(async move { actor.run(requests_rx).await });
    tokio::spawn(super::forwarder::forward(
        channels.requests_rx,
        forwarded,
        requests.clone(),
        identity,
        context,
    ));
    DocumentsGeneratedHandler::new(
        forwarded_rx,
        requests,
        channels.broadcasts_tx,
        broadcasts_rx,
        service_rx,
    )
}
