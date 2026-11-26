use std::path::PathBuf;
use std::sync::Arc;

use aves::bus::{BusRpcContext, EventBus};
use aves::runtime::{ServicePublisher, ServiceReader};
use aves::utils::buffers::DEFAULT_BUFFER_SIZE;
use corv::DiscussIdentityService;
use tokio::sync::mpsc;

use super::actor::ReviewsActor;
use super::domain::{ReviewDomain, ReviewGeneratedHandler, ReviewSudoService, ReviewSudoServiceImpl};
use super::messages::{ReviewBroadcast, ReviewRequest};
use crate::utils::events::YachBroadcast;

pub(super) async fn new(
    bus: &mut EventBus<YachBroadcast>,
    config_dir: PathBuf,
    publisher: ServicePublisher<dyn ReviewSudoService>,
    identity: ServiceReader<dyn DiscussIdentityService>,
    context: BusRpcContext,
) -> ReviewGeneratedHandler<YachBroadcast, ReviewBroadcast> {
    let channels = bus.register::<ReviewDomain, ReviewRequest, ReviewBroadcast>();
    let (requests, requests_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let (forwarded, forwarded_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let (broadcasts, broadcasts_rx) = mpsc::channel(DEFAULT_BUFFER_SIZE);
    let (service, service_rx) = ReviewSudoServiceImpl::channel(DEFAULT_BUFFER_SIZE);
    let actor = ReviewsActor::new(config_dir, broadcasts).with_lookups(Arc::new(context.clone()));
    tokio::spawn(async move { actor.run(requests_rx).await });
    assert!(publisher.publish(service).is_ok(), "Review service must publish once.");
    tokio::spawn(super::forwarder::forward(
        channels.requests_rx,
        forwarded,
        requests.clone(),
        identity,
        context,
    ));
    ReviewGeneratedHandler::new(
        forwarded_rx,
        requests,
        channels.broadcasts_tx,
        broadcasts_rx,
        service_rx,
    )
}
