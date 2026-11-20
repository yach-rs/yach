use std::path::PathBuf;
use std::sync::Arc;

use aves::bus::BusRpcContext;
use corv::DiscussSessionId;
use gpui::{App, AppContext as _, Context, Entity, Task, Window};
use tokio::{
    runtime::Handle,
    sync::{broadcast, watch},
};

use crate::application_runtime::{
    AppearanceSettings, AssistantReadingSettings, ConfigWatches, CredentialOwner, CredentialSupplyState,
    KeybindingOverridesSettings, ShellStateSettings, TerminalSettings,
};
use crate::backend::YachBackend;
use crate::bridges::{DiscussBridge, watch_bus};
use crate::chat_ui::ChatPage;
use crate::config_ui::{self, ApplicationSettings, KeyboardShortcuts};
use crate::enclave::{EnclaveCredentialService, EnclaveManagementService};
use crate::gate::GateSudoService;
use crate::project::ProjectSudoService;
use crate::publishing::PublishingSudoService;
use crate::ticket::TicketSudoService;
use crate::user::UserSudoService;
use crate::utils::events::YachBroadcast;
use crate::workshop::WorkshopSudoService;

use super::super::overlays::coordinator::{UserInterfaceStatePersistence, UserInterfaceStateWriter};

use super::view::YachUserInterface;

pub(crate) type SettingsSurfaceClose = Box<dyn Fn(&mut Window, &mut App)>;

/// Prepared inputs for a retained chat bound to an existing Discuss session.
#[derive(Clone)]
pub(crate) struct EmbeddedChatInputs {
    pub(crate) bridge: DiscussBridge,
    pub(crate) reading: watch::Receiver<AssistantReadingSettings>,
    pub(crate) config_dir: PathBuf,
}

impl EmbeddedChatInputs {
    pub(crate) fn bind(
        &self,
        id: DiscussSessionId,
        domains: &DomainServices,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<ChatPage> {
        cx.new(|cx| {
            ChatPage::new_embedded(
                self.bridge.clone(),
                domains,
                self.reading.clone(),
                id,
                false,
                window,
                cx,
            )
        })
    }
}

/// In-process domain authorities and executor for retained UI surfaces.
#[derive(Clone)]
pub(crate) struct DomainServices {
    pub(crate) requests: BusRpcContext,
    pub(crate) project: Arc<dyn ProjectSudoService>,
    pub(crate) ticket: Arc<dyn TicketSudoService>,
    pub(crate) gate: Arc<dyn GateSudoService>,
    pub(crate) user: Arc<dyn UserSudoService>,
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
}

impl DomainServices {
    /// Observe shell-wide invalidation generation; use scoped events for targeted reads.
    pub(crate) fn generation(&self) -> watch::Receiver<u64> {
        self.generation.subscribe()
    }

    pub(super) fn invalidate(&self) {
        self.generation
            .send_modify(|value| *value = value.wrapping_add(1));
    }

    /// Subscribe before an authoritative read; handle lag by rereading affected state.
    pub(crate) fn subscribe(&self) -> broadcast::Receiver<YachBroadcast> {
        (self.subscribe)()
    }

    #[cfg(test)]
    pub(super) fn for_test(requests: BusRpcContext, runtime: Handle) -> Self {
        let (broadcasts, _) = broadcast::channel(16);
        let (generation, _) = watch::channel(0);
        Self {
            requests,
            project: crate::project::unavailable_test_service(),
            ticket: crate::ticket::unavailable_test_service(),
            gate: crate::gate::unavailable_test_service(),
            user: crate::user::unavailable_test_service(),
            workshop: None,
            enclave: Some(crate::enclave::rootless_test_service(&runtime)),
            enclave_credentials: None,
            publishing: None,
            runtime,
            config_dir: PathBuf::new(),
            terminal_settings: watch::channel(None).1,
            subscribe: Arc::new(move || broadcasts.subscribe()),
            generation,
        }
    }
}

/// Shared live inputs for shell initialization and each newly created window.
#[derive(Clone)]
pub(crate) struct UserInterfaceInputs {
    pub(super) application: Arc<YachBackend>,
    pub(super) domains: DomainServices,
    pub(super) discuss: DiscussBridge,
    pub(super) shell_state: watch::Receiver<ShellStateSettings>,
    pub(super) shell_state_writer: UserInterfaceStateWriter,
    pub(super) runtime: Handle,
    pub(super) notifications: watch::Receiver<bool>,
    pub(super) appearance: watch::Receiver<AppearanceSettings>,
    pub(super) assistant_reading: watch::Receiver<AssistantReadingSettings>,
    pub(super) keybinding_overrides: watch::Receiver<KeybindingOverridesSettings>,
    pub(super) credential_owner: Arc<CredentialOwner>,
    pub(super) credential_supply: CredentialSupplyState,
    pub(super) config_dir: PathBuf,
}

impl UserInterfaceInputs {
    pub(crate) fn new(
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
        };
        Self {
            application,
            domains,
            discuss,
            shell_state,
            shell_state_writer,
            runtime,
            notifications,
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

pub(super) struct UserInterfaceRuntime {
    pub(super) shell_state_writer: Arc<dyn UserInterfaceStatePersistence>,
    pub(super) domains: Option<DomainServices>,
}

pub(crate) struct UserInterfaceEventTasks {
    pub(super) discuss: Task<()>,
    pub(super) bus: Task<()>,
}

pub(super) struct LiveSettingsSurfaceFactory {
    pub(super) application: Arc<YachBackend>,
    pub(super) domains: DomainServices,
    pub(super) discuss: DiscussBridge,
    pub(super) runtime: Handle,
    pub(super) notifications: watch::Receiver<bool>,
    pub(super) appearance: watch::Receiver<AppearanceSettings>,
    pub(super) credential_owner: Arc<CredentialOwner>,
    pub(super) credential_supply: CredentialSupplyState,
    pub(super) config_dir: PathBuf,
}

impl UserInterfaceSurfaces for LiveSettingsSurfaceFactory {
    fn domains(&self) -> Option<DomainServices> {
        Some(self.domains.clone())
    }
    fn watch_events(&self, cx: &mut Context<YachUserInterface>) -> UserInterfaceEventTasks {
        UserInterfaceEventTasks {
            discuss: self
                .discuss
                .watch_view_with(cx, |shell, cx| shell.welcome_bridge_changed(cx)),
            bus: watch_bus(&self.application, cx, |view, event| view.record_domain_event(event)),
        }
    }

    fn settings(&self, cx: &mut App, close: SettingsSurfaceClose) -> Entity<ApplicationSettings> {
        config_ui::build_application_settings(
            cx,
            config_ui::SettingsInputs {
                runtime: self.runtime.clone(),
                application: Arc::clone(&self.application),
                notifications: self.notifications.clone(),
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
