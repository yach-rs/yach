use aves::bus::EventBus;
use aves::config::BootDirectories;
use aves::runtime::{ConstructionFacade, DomainCallbacks, DomainDescriptorFactory, DomainFuture, ServicePublisher};
use aves::utils::errors::SharedInfraError;
use corv::DiscussIdentityService;

use super::handle;
use super::messages::{
    CreateReviewAsUserInput, ReviewCreatedOutput, ReviewPrivilegedCreateReviewAsUser,
    DecideFindingAsUserInput, FinalizeReviewAsUserInput, FindingDecidedOutput, ReviewBroadcast, ReviewFinalizedOutput,
    ReviewPrivilegedDecideFindingAsUser, ReviewPrivilegedFinalizeReviewAsUser, ReviewRequest, ReviewRequestPayload,
    ReviewSudoServicePrivilegeMapping,
};
use super::types::ReviewError;
use crate::utils::events::YachBroadcast;

/// Marker for the reviews domain.
pub struct ReviewDomain;

aves::domain! {
    marker ReviewDomain;
    request ReviewRequestPayload => ReviewResponse
    error = ReviewError
    transport = ReviewError
    transport_error_path = SharedInfraError
    target = "ticket_reviews";
    pub service ReviewSudoService {
        CreateReviewAsUser => ReviewCreated,
        DecideFindingAsUser => FindingDecided,
        FinalizeReviewAsUser => ReviewFinalized,
    }
    outbound ReviewBroadcast => ReviewBroadcast {
        ReviewsChanged { ticket_id } => ReviewsChanged { ticket_id },
        SchemasChanged => SchemasChanged,
    }
}

pub(super) use __Review_generated_routing::ReviewGeneratedHandler;

impl DomainDescriptorFactory<EventBus<YachBroadcast>> for ReviewDomain {
    fn callbacks() -> DomainCallbacks<EventBus<YachBroadcast>> {
        fn construct<'facade, 'bus>(
            facade: &'facade mut ConstructionFacade<'bus, EventBus<YachBroadcast>>,
        ) -> DomainFuture<'facade> {
            let config_dir = facade
                .reader::<BootDirectories>()
                .get()
                .expect("Config boot directories must be published")
                .data_dir
                .clone();
            let identity = facade.reader::<dyn DiscussIdentityService>();
            let service: ServicePublisher<dyn ReviewSudoService> = facade.publisher();
            let context = facade.root_context().clone();
            let future = handle::new(facade.bus_mut(), config_dir, service, identity, context);
            Box::pin(async move {
                let handler = future.await;
                tokio::spawn(async move { handler.run().await });
            })
        }
        DomainCallbacks {
            new: construct,
            start: |_| Box::pin(async {}),
            stop: |_| Box::pin(async {}),
        }
    }
}
