use aves::bus::EventBus;
use aves::config::ConfigDirectory;
use aves::runtime::{ConstructionFacade, DomainCallbacks, DomainDescriptorFactory, DomainFuture, ServicePublisher};
use aves::utils::errors::SharedInfraError;

use crate::application_ui::labels::user as labels;
use crate::gate::GateSudoService;
use crate::ticket::TicketSudoService;
use crate::utils::events::YachBroadcast;

use super::handle;
use super::messages::{
    CelebrationShownOutput, MarkCelebrationShownInput, MarkViewVisitedInput, UserBroadcast,
    UserPrivilegedMarkCelebrationShown, UserPrivilegedMarkViewVisited, UserRequest, UserRequestPayload,
    UserSudoServicePrivilegeMapping, ViewVisitedOutput,
};
use super::types::UserError;

/// User-wide identity and onboarding domain.
pub struct UserDomain;

aves::domain! {
    marker UserDomain;
    request UserRequestPayload => UserResponse
    error = UserError
    transport = UserError
    transport_error_path = SharedInfraError
    target = "user";
    pub service UserSudoService {
        MarkCelebrationShown => CelebrationShown,
        MarkViewVisited => ViewVisited,
    }
    outbound UserBroadcast => UserBroadcast {
        StateChanged => StateChanged,
        UnlockChanged { views, bills } => UnlockChanged { views, bills },
    }
}

impl From<SharedInfraError> for UserError {
    fn from(error: SharedInfraError) -> Self {
        match error {
            SharedInfraError::ChannelSend { .. } => Self::ChannelSend,
            SharedInfraError::ChannelRecv { .. }
            | SharedInfraError::OneshotReplyTimeout { .. }
            | SharedInfraError::OneshotReplyMissing { .. } => Self::ChannelReceive,
        }
    }
}

pub(super) use __User_generated_routing::UserGeneratedHandler;

impl DomainDescriptorFactory<EventBus<YachBroadcast>> for UserDomain {
    fn callbacks() -> DomainCallbacks<EventBus<YachBroadcast>> {
        fn construct<'facade, 'bus>(
            facade: &'facade mut ConstructionFacade<'bus, EventBus<YachBroadcast>>,
        ) -> DomainFuture<'facade> {
            let config_dir = facade
                .input::<ConfigDirectory>()
                .expect(labels::CONFIG_REQUIRED)
                .0
                .clone();
            let service: ServicePublisher<dyn UserSudoService> = facade.publisher();
            let gate = facade.reader::<dyn GateSudoService>();
            let ticket = facade.reader::<dyn TicketSudoService>();
            let future = handle::new(facade.bus_mut(), config_dir, service, gate, ticket);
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
