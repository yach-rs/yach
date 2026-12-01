use aves::bus::EventBus;
use aves::config::BootDirectories;
use aves::runtime::{ConstructionFacade, DomainCallbacks, DomainDescriptorFactory, DomainFuture};
use aves::utils::errors::SharedInfraError;
use corv::DiscussIdentityService;

use super::handle;
use super::messages::{DocumentsBroadcast, DocumentsRequest, DocumentsRequestPayload};
use super::messages::{
    DocumentsPrivilegedOpenTicketGalleryImage, DocumentsSudoServicePrivilegeMapping, OpenTicketGalleryImageInput,
    TicketGalleryImageOpenedOutput,
};
use super::types::DocumentsError;
use crate::utils::events::YachBroadcast;

/// Marker for the documents domain.
pub struct DocumentsDomain;

aves::domain! {
    marker DocumentsDomain;
    request DocumentsRequestPayload => DocumentsResponse
    error = DocumentsError
    transport = DocumentsError
    transport_error_path = SharedInfraError
    target = "documents";
    pub service DocumentsSudoService {
        OpenTicketGalleryImage => TicketGalleryImageOpened,
    }
    outbound DocumentsBroadcast => DocumentsBroadcast {
        DocumentsChanged { ticket_id } => DocumentsChanged { ticket_id },
        WorkbookCatalogChanged => WorkbookCatalogChanged,
    }
}

impl From<SharedInfraError> for DocumentsError {
    fn from(error: SharedInfraError) -> Self {
        match error {
            SharedInfraError::ChannelSend { .. } => Self::ChannelSend,
            SharedInfraError::ChannelRecv { .. }
            | SharedInfraError::OneshotReplyTimeout { .. }
            | SharedInfraError::OneshotReplyMissing { .. } => Self::ChannelReceive,
        }
    }
}

pub(super) use __Documents_generated_routing::DocumentsGeneratedHandler;

impl DomainDescriptorFactory<EventBus<YachBroadcast>> for DocumentsDomain {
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
            let tickets = facade.reader::<dyn crate::ticket::TicketSudoService>();
            let publisher = facade.publisher::<dyn DocumentsSudoService>();
            let context = facade.root_context().clone();
            let future = handle::new(facade.bus_mut(), config_dir, identity, tickets, publisher, context);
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
