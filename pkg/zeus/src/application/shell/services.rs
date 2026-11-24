use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use aves::bus::BusRpcContext;
use corv::DiscussStreamingService;
use gpui::{App, AppContext as _, Context, Entity, Task, Window};
use tokio::{
    runtime::Handle,
    sync::{Mutex, broadcast, watch},
};

use crate::settings::{ApplicationSettings, KeyboardShortcuts};
use hades::app::YachBackend;
use hades::enclave::{EnclaveCredentialService, EnclaveManagementService};
use hades::gate::GateSudoService;
use hades::project::ProjectSudoService;
use hades::publishing::PublishingSudoService;
use hades::ticket::TicketSudoService;
use hades::user::UserSudoService;
use hades::utils::credentials::{CredentialOwner, CredentialSupplyState};
use hades::utils::events::YachBroadcast;
use hades::workshop::{TeamEntry, WorkshopSudoService, read_context_teams};
use hermes::DiscussBridge;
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

pub(crate) type ContextTeamCatalog = Result<Arc<[TeamEntry]>, ()>;

/// In-process domain authorities and executor for retained UI surfaces.
#[derive(Clone)]
pub(crate) struct DomainServices {
    pub(crate) requests: BusRpcContext,
    pub(crate) project: Arc<dyn ProjectSudoService>,
    pub(crate) ticket: Arc<dyn TicketSudoService>,
    pub(crate) gate: Arc<dyn GateSudoService>,
    pub(crate) user: Arc<dyn UserSudoService>,
    pub(crate) discuss: Option<Arc<dyn DiscussStreamingService>>,
    pub(crate) workshop: Option<Arc<dyn WorkshopSudoService>>,
    /// Root custody service; absent when custody is unavailable.
    pub(crate) enclave: Option<Arc<dyn EnclaveManagementService>>,
    pub(crate) enclave_credentials: Option<Arc<dyn EnclaveCredentialService>>,
    pub(crate) publishing: Option<Arc<dyn PublishingSudoService>>,
    pub(crate) runtime: Handle,
    pub(crate) config_dir: PathBuf,
    pub(crate) terminal_settings: watch::Receiver<Option<TerminalSettings>>,
    subscribe: Arc<dyn Fn() -> broadcast::Receiver<YachBroadcast> + Send + Sync>,
    generation: watch::Sender<u64>,
    context_teams: Arc<Mutex<Option<(Instant, ContextTeamCatalog)>>>,
}

impl DomainServices {
    /// Share one catalog read among Context views entering while that read is pending.
    pub(crate) async fn context_team_catalog(&self, entered_at: Instant) -> ContextTeamCatalog {
        let mut catalog = self.context_teams.lock().await;
        if let Some((completed_at, result)) = catalog.as_ref()
            && *completed_at >= entered_at
        {
            return result.clone();
        }
        let result = read_context_teams(&self.requests)
            .await
            .map(Arc::from)
            .map_err(|_| ());
        *catalog = Some((Instant::now(), result.clone()));
        result
    }

    /// Observe shell-wide invalidation generation; use scoped events for targeted reads.
    pub(crate) fn generation(&self) -> watch::Receiver<u64> {
        self.generation.subscribe()
    }

    pub(crate) fn invalidate(&self) {
        self.generation
            .send_modify(|value| *value = value.wrapping_add(1));
    }

    /// Subscribe before an authoritative read; handle lag by rereading affected state.
    pub(crate) fn subscribe(&self) -> broadcast::Receiver<YachBroadcast> {
        (self.subscribe)()
    }

    #[cfg(test)]
    pub(crate) fn for_test(requests: BusRpcContext, runtime: Handle) -> Self {
        let (broadcasts, _) = broadcast::channel(16);
        let (generation, _) = watch::channel(0);
        Self {
            requests,
            project: hades::project::unavailable_test_service(),
            ticket: hades::ticket::unavailable_test_service(),
            gate: hades::gate::unavailable_test_service(),
            user: hades::user::unavailable_test_service(),
            discuss: None,
            workshop: None,
            enclave: Some(hades::enclave::rootless_test_service(&runtime)),
            enclave_credentials: None,
            publishing: None,
            runtime,
            config_dir: PathBuf::new(),
            terminal_settings: watch::channel(None).1,
            subscribe: Arc::new(move || broadcasts.subscribe()),
            generation,
            context_teams: Arc::default(),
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
    pub(crate) config_dir: PathBuf,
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
            PathBuf,
        ),
    ) -> Self {
        let (runtime, notifications, config_watches, credential_owner, credential_supply, config_dir) = runtime_inputs;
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
        let (generation, _) = watch::channel(0);
        let domains = DomainServices {
            requests: application.harness_connection().bus_requests,
            project: application.project_sudo_service(),
            ticket: application.ticket_sudo_service(),
            gate: application.gate_sudo_service(),
            user: application.user_sudo_service(),
            discuss: Some(application.discuss_streaming_service()),
            workshop: Some(application.workshop_sudo_service()),
            enclave: Some(application.enclave_management_service()),
            enclave_credentials: Some(application.enclave_credential_service()),
            publishing: Some(application.publishing_sudo_service()),
            runtime: runtime.clone(),
            config_dir: config_dir.clone(),
            terminal_settings: terminal,
            subscribe: {
                let application = Arc::clone(&application);
                Arc::new(move || application.subscribe_broadcasts())
            },
            generation,
            context_teams: Arc::default(),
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
            config_dir,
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
    pub(crate) config_dir: PathBuf,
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
                runtime: self.runtime.clone(),
                application: Arc::clone(&self.application),
                notifications: self.notifications.clone(),
                notification_routes: self.notification_routes.clone(),
                appearance: self.appearance.clone(),
                config_dir: self.config_dir.clone(),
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
