use aves::bus::EventBus;
use aves::config::ConfigDirectory;
use aves::runtime::{ConstructionFacade, DomainCallbacks, DomainDescriptorFactory, DomainFuture};
use aves::utils::errors::SharedInfraError;

use crate::utils::events::YachBroadcast;

use super::handle;
use super::messages::{TodoBroadcast, TodoRequest, TodoRequestPayload};
use super::types::TodoError;

/// Marker for the todo domain.
pub struct TodoDomain;

aves::domain! {
    marker TodoDomain;
    request TodoRequestPayload => TodoResponse
    error = TodoError
    transport = TodoError
    transport_error_path = SharedInfraError
    target = "todo";
    outbound TodoBroadcast => TodoBroadcast {
        TodosChanged { ticket_id } => TodosChanged { ticket_id },
    }
}

impl From<SharedInfraError> for TodoError {
    fn from(error: SharedInfraError) -> Self {
        match error {
            SharedInfraError::ChannelSend { .. } => Self::ChannelSend,
            SharedInfraError::ChannelRecv { .. }
            | SharedInfraError::OneshotReplyTimeout { .. }
            | SharedInfraError::OneshotReplyMissing { .. } => Self::ChannelReceive,
        }
    }
}

pub(super) use __Todo_generated_routing::TodoGeneratedHandler;

impl DomainDescriptorFactory<EventBus<YachBroadcast>> for TodoDomain {
    fn callbacks() -> DomainCallbacks<EventBus<YachBroadcast>> {
        fn construct<'facade, 'bus>(
            facade: &'facade mut ConstructionFacade<'bus, EventBus<YachBroadcast>>,
        ) -> DomainFuture<'facade> {
            let config_dir = facade
                .input::<ConfigDirectory>()
                .expect("Todo requires a configuration directory.")
                .0
                .clone();
            let future = handle::new(facade.bus_mut(), config_dir);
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
