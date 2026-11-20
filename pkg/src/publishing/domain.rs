use aves::bus::{BusRpcContext, EventBus};
use aves::config::ConfigDirectory;
use aves::coordination::CoordinationSigningService;
use aves::flow::NodeRegistrationSupply;
use aves::runtime::{
    ConstructionFacade, DomainCallbacks, DomainDescriptorFactory, DomainFuture, ServicePublisher, ServiceReader,
};
use aves::utils::errors::SharedInfraError;

use super::handle;
use super::messages::{
    CredentialGrantRemovedOutput, CredentialGrantSetOutput, CredentialGrantsListedOutput, ListCredentialGrantsInput,
    PublishingBroadcast, PublishingPrivilegedListCredentialGrants, PublishingPrivilegedReadSharedEnvelope,
    PublishingPrivilegedRemoveCredentialGrant, PublishingPrivilegedSetCredentialGrant, PublishingRequest,
    PublishingRequestPayload, PublishingResponse, PublishingSudoServicePrivilegeMapping, ReadSharedEnvelopeInput,
    RemoveCredentialGrantInput, SetCredentialGrantInput, SharedEnvelopeReadOutput,
};
use super::types::PublishingError;
use crate::application_ui::labels::publishing as labels;
use crate::enclave::EnclavePublishingCredentialsService;
use crate::project::ProjectSudoService;
use crate::ticket::TicketSudoService;
use crate::utils::events::YachBroadcast;

/// Marker for the publishing domain.
pub struct PublishingDomain;

pub(super) struct PublishingServices {
    pub(super) bus: BusRpcContext,
    pub(super) ticket: ServiceReader<dyn TicketSudoService>,
    pub(super) project: ServiceReader<dyn ProjectSudoService>,
    pub(super) credentials: ServiceReader<dyn EnclavePublishingCredentialsService>,
    pub(super) signing: ServiceReader<dyn CoordinationSigningService>,
}

aves::domain! {
    marker PublishingDomain;
    request PublishingRequestPayload => PublishingResponse
    error = PublishingError
    transport = PublishingError
    transport_error_path = SharedInfraError
    target = "publishing";
    pub service PublishingSudoService {
        SetCredentialGrant => CredentialGrantSet,
        RemoveCredentialGrant => CredentialGrantRemoved,
        ListCredentialGrants => CredentialGrantsListed,
    }
    pub service PublishingSharedRecordsService {
        ReadSharedEnvelope => SharedEnvelopeRead,
    }
    outbound PublishingResponse => PublishingBroadcast {
        OutcomeRecorded { ticket_id, operation_id, status } => OutcomeRecorded { ticket_id, operation_id, status },
    }
}

impl From<SharedInfraError> for PublishingError {
    fn from(error: SharedInfraError) -> Self {
        match error {
            SharedInfraError::ChannelSend { .. } => Self::ChannelSend,
            SharedInfraError::ChannelRecv { .. }
            | SharedInfraError::OneshotReplyTimeout { .. }
            | SharedInfraError::OneshotReplyMissing { .. } => Self::ChannelReceive,
        }
    }
}

pub(super) use __Publishing_generated_routing::PublishingGeneratedHandler;

impl DomainDescriptorFactory<EventBus<YachBroadcast>> for PublishingDomain {
    fn callbacks() -> DomainCallbacks<EventBus<YachBroadcast>> {
        fn construct<'facade, 'bus>(
            facade: &'facade mut ConstructionFacade<'bus, EventBus<YachBroadcast>>,
        ) -> DomainFuture<'facade> {
            let config_dir = facade
                .input::<ConfigDirectory>()
                .expect(labels::CONFIG_DIRECTORY_REQUIRED)
                .0
                .clone();
            let registrations = facade
                .input::<NodeRegistrationSupply>()
                .expect(labels::SERVICE_REQUIRED)
                .clone();
            let service: ServicePublisher<dyn PublishingSudoService> = facade.publisher();
            let shared_records: ServicePublisher<dyn PublishingSharedRecordsService> = facade.publisher();
            let services = PublishingServices {
                bus: facade.root_context().clone(),
                ticket: facade.reader::<dyn TicketSudoService>(),
                project: facade.reader::<dyn ProjectSudoService>(),
                credentials: facade.reader::<dyn EnclavePublishingCredentialsService>(),
                signing: facade.reader::<dyn CoordinationSigningService>(),
            };
            let future = handle::new(
                facade.bus_mut(),
                config_dir,
                service,
                shared_records,
                services,
                registrations,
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
