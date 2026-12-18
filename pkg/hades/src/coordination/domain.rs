use std::sync::Arc;

use aves::bus::EventBus;
use aves::coordination::{CoordinationAppService, CoordinationSigningService};
use aves::runtime::{ConstructionFacade, DomainCallbacks, DomainDescriptorFactory, DomainFuture, ServicePublisher};
use aves::utils::errors::SharedInfraError;

use crate::utils::events::YachBroadcast;

use super::handle;
use super::messages::{
    SignMachineRecordInput, SignedMachineRecordOutput, YachCoordinationPrivilegedSignMachineRecord,
    YachCoordinationRequest, YachCoordinationRequestPayload, YachCoordinationSudoServicePrivilegeMapping,
};
use super::registry::CoordinationRegistry;
use super::types::YachCoordinationError;

/// Marker for Yach's typed coordination operations.
pub struct YachCoordinationDomain;

aves::domain! {
    marker YachCoordinationDomain;
    request YachCoordinationRequestPayload => YachCoordinationResponse
    error = YachCoordinationError
    transport = YachCoordinationError
    transport_error_path = SharedInfraError
    target = "yach_coordination";
    pub service YachCoordinationSudoService {
        SignMachineRecord => SignedMachineRecord,
    }
}

pub(super) use __YachCoordination_generated_routing::YachCoordinationGeneratedHandler;

impl DomainDescriptorFactory<EventBus<YachBroadcast>> for YachCoordinationDomain {
    fn callbacks() -> DomainCallbacks<EventBus<YachBroadcast>> {
        fn construct<'facade, 'bus>(
            facade: &'facade mut ConstructionFacade<'bus, EventBus<YachBroadcast>>,
        ) -> DomainFuture<'facade> {
            let service: ServicePublisher<dyn YachCoordinationSudoService> = facade.publisher();
            let app_service = facade.reader::<CoordinationAppService>();
            let machine_signing = facade.reader::<dyn CoordinationSigningService>();
            let registry = facade
                .input::<Arc<CoordinationRegistry>>()
                .cloned()
                .expect("Coordination registry must be supplied");
            let future = handle::new(
                facade.bus_mut(),
                service,
                handle::ServiceReaders {
                    app_service,
                    machine_signing,
                    registry,
                },
            );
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
