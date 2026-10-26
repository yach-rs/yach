use std::path::PathBuf;
use std::sync::Arc;

use gpui::{App, AppContext as _, Context, Entity, Task, Window};
use tokio::{runtime::Handle, sync::watch};

use crate::application_runtime::{
    AppearanceSettings, AssistantReadingSettings, ConfigWatches, CredentialOwner, CredentialSupplyState,
    KeybindingOverridesSettings, ShellStateSettings,
};
use crate::backend::YachBackend;
use crate::bridges::{DiscussBridge, watch_bus};
use crate::config_ui::{self, ApplicationSettings, KeyboardShortcuts};

use super::super::overlays::coordinator::{UserInterfaceStatePersistence, UserInterfaceStateWriter};

use super::view::YachUserInterface;

pub(crate) type SettingsSurfaceClose = Box<dyn Fn(&mut Window, &mut App)>;

/// Shared live inputs for shell initialization and each newly created window.
#[derive(Clone)]
pub(crate) struct UserInterfaceInputs {
    pub(super) application: Arc<YachBackend>,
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
            _keybinding_overrides: keybinding_overrides,
            _shell_state: shell_state,
            ..
        } = config_watches;
        let shell_state_writer = UserInterfaceStateWriter::new(Arc::clone(&application), &runtime);
        Self {
            application,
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
    fn watch_events(&self, cx: &mut Context<YachUserInterface>) -> UserInterfaceEventTasks;
    fn settings(&self, cx: &mut App, close: SettingsSurfaceClose) -> Entity<ApplicationSettings>;
    fn shortcuts(&self, close: SettingsSurfaceClose, window: &mut Window, cx: &mut App) -> Entity<KeyboardShortcuts>;
}

pub(super) struct UserInterfaceRuntime {
    pub(super) shell_state_writer: Arc<dyn UserInterfaceStatePersistence>,
}

pub(crate) struct UserInterfaceEventTasks {
    pub(super) discuss: Task<()>,
    pub(super) bus: Task<()>,
}

pub(super) struct LiveSettingsSurfaceFactory {
    pub(super) application: Arc<YachBackend>,
    pub(super) discuss: DiscussBridge,
    pub(super) runtime: Handle,
    pub(super) notifications: watch::Receiver<bool>,
    pub(super) appearance: watch::Receiver<AppearanceSettings>,
    pub(super) credential_owner: Arc<CredentialOwner>,
    pub(super) credential_supply: CredentialSupplyState,
    pub(super) config_dir: PathBuf,
}

impl UserInterfaceSurfaces for LiveSettingsSurfaceFactory {
    fn watch_events(&self, cx: &mut Context<YachUserInterface>) -> UserInterfaceEventTasks {
        UserInterfaceEventTasks {
            discuss: self.discuss.watch_view(cx),
            bus: watch_bus(&self.application, cx),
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
