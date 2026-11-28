use std::sync::Arc;

use aves::bus::BusRpcContext;
use corv::DiscussStreamingService;
use gpui::{App, AppContext as _, Context, Entity, Task, Window};
use tokio::{
    runtime::Handle,
    sync::{broadcast, watch},
};

use crate::settings::{ApplicationSettings, KeyboardShortcuts};
use hades::app::{ProfileRoots, YachBackend};
use hades::enclave::{EnclaveCredentialService, EnclaveManagementService};
use hades::gate::GateSudoService;
use hades::project::ProjectSudoService;
use hades::publishing::PublishingSudoService;
use hades::reviews::ReviewSudoService;
use hades::ticket::TicketSudoService;
use hades::user::UserSudoService;
use hades::utils::credentials::{CredentialOwner, CredentialSupplyState};
use hades::utils::events::YachBroadcast;
use hades::workshop::WorkshopSudoService;
use hermes::{DiscussBridge, SharedProjects};
use {
    crate::settings::store::AppearanceSettings, crate::settings::store::AssistantReadingSettings,
    crate::settings::store::ConfigWatches, crate::settings::store::KeybindingOverridesSettings,
    crate::settings::store::NotificationRouteSettings, crate::settings::store::ShellStateSettings,
    crate::settings::store::TerminalSettings,
};
use {crate::utils::bus_watch::watch_bridge_with, crate::utils::bus_watch::watch_bus};

use super::last_view::{UserInterfaceStatePersistence, UserInterfaceStateWriter};

use super::view::YachUserInterface;

pub(crate) type SettingsSurfaceClose = Box<dyn Fn(&mut Window, &mut App)>;

/// In-process domain authorities and executor for retained UI surfaces.
#[derive(Clone)]
pub(crate) struct DomainServices {
    pub(crate) machine_pairing: Option<(Arc<dyn aves::auth::AuthSudoService>, Arc<dyn aves::bus::BusSudoService>)>,
    pub(crate) requests: BusRpcContext,
    pub(crate) project: Arc<dyn ProjectSudoService>,
    pub(crate) ticket: Arc<dyn TicketSudoService>,
    pub(crate) gate: Arc<dyn GateSudoService>,
    pub(crate) reviews: Arc<dyn ReviewSudoService>,
    pub(crate) user: Arc<dyn UserSudoService>,
    pub(crate) discuss: Option<Arc<dyn DiscussStreamingService>>,
    pub(crate) workshop: Option<Arc<dyn WorkshopSudoService>>,
    /// Root custody service; absent when custody is unavailable.
    pub(crate) enclave: Option<Arc<dyn EnclaveManagementService>>,
    pub(crate) enclave_credentials: Option<Arc<dyn EnclaveCredentialService>>,
    pub(crate) publishing: Option<Arc<dyn PublishingSudoService>>,
    pub(crate) runtime: Handle,
    pub(crate) roots: ProfileRoots,
    pub(crate) terminal_settings: watch::Receiver<Option<TerminalSettings>>,
    /// The shared store of projects, tickets, chat sessions and the user's own state; every surface reads them
    /// through it.
    pub(crate) store: SharedProjects,
    subscribe: Arc<dyn Fn() -> broadcast::Receiver<YachBroadcast> + Send + Sync>,
}

impl DomainServices {
    /// Subscribe before an authoritative read; handle lag by rereading affected state.
    pub(crate) fn subscribe(&self) -> broadcast::Receiver<YachBroadcast> {
        (self.subscribe)()
    }

    #[cfg(test)]
    pub(crate) fn for_test(requests: BusRpcContext, runtime: Handle) -> Self {
        let (broadcasts, _) = broadcast::channel(16);
        Self {
            machine_pairing: None,
            project: hades::project::unavailable_test_service(),
            ticket: hades::ticket::unavailable_test_service(),
            gate: hades::gate::unavailable_test_service(),
            reviews: Arc::new(test_reviews::Unavailable),
            user: hades::user::unavailable_test_service(),
            discuss: None,
            workshop: None,
            enclave: Some(hades::enclave::rootless_test_service(&runtime)),
            enclave_credentials: None,
            publishing: None,
            store: SharedProjects::start(requests.clone(), runtime.clone(), broadcasts.subscribe()),
            requests,
            runtime,
            roots: ProfileRoots::new(Default::default(), Default::default()),
            terminal_settings: watch::channel(None).1,
            subscribe: Arc::new(move || broadcasts.subscribe()),
        }
    }
}

/// Shared live inputs for shell initialization and each newly created window.
#[derive(Clone)]
pub struct UserInterfaceInputs {
    pub(crate) application: Arc<YachBackend>,
    pub(crate) domains: DomainServices,
    pub(crate) discuss: DiscussBridge,
    pub(crate) shell_state: watch::Receiver<ShellStateSettings>,
    pub(crate) shell_state_writer: UserInterfaceStateWriter,
    pub(crate) runtime: Handle,
    pub(crate) notifications: watch::Receiver<bool>,
    pub(crate) notification_routes: watch::Receiver<NotificationRouteSettings>,
    pub(crate) appearance: watch::Receiver<AppearanceSettings>,
    pub(crate) assistant_reading: watch::Receiver<AssistantReadingSettings>,
    pub(crate) keybinding_overrides: watch::Receiver<KeybindingOverridesSettings>,
    pub(crate) credential_owner: Arc<CredentialOwner>,
    pub(crate) credential_supply: CredentialSupplyState,
    pub(crate) roots: ProfileRoots,
}

impl UserInterfaceInputs {
    pub fn new(
        application: Arc<YachBackend>,
        discuss: DiscussBridge,
        runtime_inputs: (
            Handle,
            watch::Receiver<bool>,
            ConfigWatches,
            Arc<CredentialOwner>,
            CredentialSupplyState,
            ProfileRoots,
        ),
    ) -> Self {
        let (runtime, notifications, config_watches, credential_owner, credential_supply, roots) = runtime_inputs;
        let ConfigWatches {
            appearance,
            assistant_reading,
            terminal,
            _keybinding_overrides: keybinding_overrides,
            _shell_state: shell_state,
            notification_routes,
            ..
        } = config_watches;
        let shell_state_writer = UserInterfaceStateWriter::new(Arc::clone(&application), &runtime);
        let requests = application.harness_connection().bus_requests;
        let domains = DomainServices {
            machine_pairing: Some((application.auth_sudo_service(), application.bus_sudo_service())),
            store: SharedProjects::start(requests.clone(), runtime.clone(), application.subscribe_broadcasts()),
            requests,
            project: application.project_sudo_service(),
            ticket: application.ticket_sudo_service(),
            gate: application.gate_sudo_service(),
            reviews: application.reviews_sudo_service(),
            user: application.user_sudo_service(),
            discuss: Some(application.discuss_streaming_service()),
            workshop: Some(application.workshop_sudo_service()),
            enclave: Some(application.enclave_management_service()),
            enclave_credentials: Some(application.enclave_credential_service()),
            publishing: Some(application.publishing_sudo_service()),
            runtime: runtime.clone(),
            roots: roots.clone(),
            terminal_settings: terminal,
            subscribe: {
                let application = Arc::clone(&application);
                Arc::new(move || application.subscribe_broadcasts())
            },
        };
        Self {
            application,
            domains,
            discuss,
            shell_state,
            shell_state_writer,
            runtime,
            notifications,
            notification_routes,
            appearance,
            assistant_reading,
            keybinding_overrides,
            credential_owner,
            credential_supply,
            roots,
        }
    }
}

#[cfg(test)]
mod test_reviews {
    use hades::reviews::{
        DecideFindingAsUserInput, FinalizeReviewAsUserInput, FindingDecidedOutput, ReviewError, ReviewFinalizedOutput,
        ReviewSudoService,
        CreateReviewAsUserInput, ReviewCreatedOutput,
    };
    use std::{future::Future, pin::Pin};

    pub(super) struct Unavailable;

    impl ReviewSudoService for Unavailable {
        fn create_review_as_user<'a, 'b>(
            &'a self,
            _: CreateReviewAsUserInput,
        ) -> Pin<Box<dyn Future<Output = Result<ReviewCreatedOutput, ReviewError>> + Send + 'b>>
        where
            'a: 'b,
            Self: 'b,
        {
            Box::pin(async { Err(ReviewError::ChannelSend) })
        }
        fn decide_finding_as_user<'a, 'b>(
            &'a self,
            _: DecideFindingAsUserInput,
        ) -> Pin<Box<dyn Future<Output = Result<FindingDecidedOutput, ReviewError>> + Send + 'b>>
        where
            'a: 'b,
            Self: 'b,
        {
            Box::pin(async { Err(ReviewError::ChannelSend) })
        }

        fn finalize_review_as_user<'a, 'b>(
            &'a self,
            _: FinalizeReviewAsUserInput,
        ) -> Pin<Box<dyn Future<Output = Result<ReviewFinalizedOutput, ReviewError>> + Send + 'b>>
        where
            'a: 'b,
            Self: 'b,
        {
            Box::pin(async { Err(ReviewError::ChannelSend) })
        }
    }
}

pub(crate) trait UserInterfaceSurfaces {
    fn domains(&self) -> Option<DomainServices> {
        None
    }
    fn watch_events(&self, cx: &mut Context<YachUserInterface>) -> UserInterfaceEventTasks;
    fn settings(&self, cx: &mut App, close: SettingsSurfaceClose) -> Entity<ApplicationSettings>;
    fn shortcuts(&self, close: SettingsSurfaceClose, window: &mut Window, cx: &mut App) -> Entity<KeyboardShortcuts>;
}

pub(crate) struct UserInterfaceRuntime {
    pub(crate) shell_state_writer: Arc<dyn UserInterfaceStatePersistence>,
    pub(crate) domains: Option<DomainServices>,
}

pub(crate) struct UserInterfaceEventTasks {
    pub(crate) discuss: Task<()>,
    pub(crate) bus: Task<()>,
}

pub(crate) struct LiveSettingsSurfaceFactory {
    pub(crate) application: Arc<YachBackend>,
    pub(crate) domains: DomainServices,
    pub(crate) discuss: DiscussBridge,
    pub(crate) runtime: Handle,
    pub(crate) notifications: watch::Receiver<bool>,
    pub(crate) notification_routes: watch::Receiver<NotificationRouteSettings>,
    pub(crate) appearance: watch::Receiver<AppearanceSettings>,
    pub(crate) credential_owner: Arc<CredentialOwner>,
    pub(crate) credential_supply: CredentialSupplyState,
    pub(crate) roots: ProfileRoots,
}

impl UserInterfaceSurfaces for LiveSettingsSurfaceFactory {
    fn domains(&self) -> Option<DomainServices> {
        Some(self.domains.clone())
    }
    fn watch_events(&self, cx: &mut Context<YachUserInterface>) -> UserInterfaceEventTasks {
        UserInterfaceEventTasks {
            discuss: watch_bridge_with(&self.discuss, cx, |shell, cx| shell.welcome_bridge_changed(cx)),
            bus: watch_bus(&self.application, cx, YachUserInterface::record_domain_event),
        }
    }

    fn settings(&self, cx: &mut App, close: SettingsSurfaceClose) -> Entity<ApplicationSettings> {
        crate::settings::build_application_settings(
            cx,
            crate::settings::SettingsInputs {
                domains: self.domains.clone(),
                runtime: self.runtime.clone(),
                application: Arc::clone(&self.application),
                notifications: self.notifications.clone(),
                notification_routes: self.notification_routes.clone(),
                appearance: self.appearance.clone(),
                data_dir: self.roots.data_dir().to_path_buf(),
                broadcasts: self.application.subscribe_broadcasts(),
                credential_owner: Arc::clone(&self.credential_owner),
                credential_service: self.application.messaging_runtime_service(),
                enclave_credentials: self
                    .domains
                    .enclave_credentials
                    .clone()
                    .unwrap_or_else(|| self.application.enclave_credential_service()),
                publishing: self
                    .domains
                    .publishing
                    .clone()
                    .unwrap_or_else(|| self.application.publishing_sudo_service()),
                credential_supply: self.credential_supply.clone(),
                close,
            },
        )
    }

    fn shortcuts(&self, close: SettingsSurfaceClose, window: &mut Window, cx: &mut App) -> Entity<KeyboardShortcuts> {
        cx.new(|cx| {
            KeyboardShortcuts::new(
                self.runtime.clone(),
                self.application.harness_connection().bus_requests.clone(),
                close,
                window,
                cx,
            )
        })
    }
}
