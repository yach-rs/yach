use std::collections::BTreeMap;
use std::fs::{canonicalize, create_dir_all};
use std::future::Future;
use std::path::PathBuf;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use tokio::sync::watch;

use aves::bus::BusRpcContext;
use aves::bus::SetPeerConnectivityInput;
use aves::config::{
    ConfigError, GetConfigSectionInput, RegisterSectionInput, SaveConfigSectionInput, SectionRegistration,
    dispatch_get_config_section, dispatch_save_config_section,
};
use corv::DiscussSessionId;

use crate::backend::YachBackend;
use crate::ticket::{CAPABILITIES_SECTION, CapabilitySettings, ProjectId, TicketId};
use crate::utils::error::YachError;

const KEYBINDING_OVERRIDES_VERSION: u32 = 1;

const SECTION: &str = "desktop";
const APPEARANCE_SECTION: &str = "appearance";
const ASSISTANT_READING_SECTION: &str = "assistant_reading";
const KEYBINDING_OVERRIDES_SECTION: &str = "keybinding_overrides";
const SHELL_STATE_SECTION: &str = "shell_state";
const CONTINUE_IN_SECTION: &str = "continue_in";
const CHAT_PROVIDER_SECTION: &str = "chat_provider";
const TERMINAL_SECTION: &str = "terminal";
static DESKTOP_SETTINGS_WRITE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
pub(crate) const RECORD_RETENTION_SECTION: &str = "record_retention";
static CHAT_PROVIDER_WRITE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
struct ChatProviderSettings {
    last_used: Option<String>,
    /// Per provider, the folder its sessions save images in; chat shows images from there as thumbnails.
    provider_image_dirs: BTreeMap<String, PathBuf>,
}

async fn load_chat_provider_settings(context: &BusRpcContext) -> Result<ChatProviderSettings, ConfigError> {
    let result = dispatch_get_config_section(
        context,
        GetConfigSectionInput {
            section: CHAT_PROVIDER_SECTION.to_owned(),
        },
    )
    .await?;
    Ok(serde_json::from_value(result.value)?)
}

/// Reads, changes and writes the whole section so one setting never drops the others.
async fn update_chat_provider_settings(
    context: &BusRpcContext,
    change: impl FnOnce(&mut ChatProviderSettings),
) -> Result<(), ConfigError> {
    let _guard = CHAT_PROVIDER_WRITE.lock().await;
    let mut settings = load_chat_provider_settings(context).await?;
    change(&mut settings);
    dispatch_save_config_section(
        context,
        SaveConfigSectionInput {
            section: CHAT_PROVIDER_SECTION.to_owned(),
            value: serde_json::to_value(&settings)?,
        },
    )
    .await?;
    Ok(())
}

pub(crate) async fn load_last_chat_provider(context: &BusRpcContext) -> Result<Option<String>, ConfigError> {
    Ok(load_chat_provider_settings(context).await?.last_used)
}

pub(crate) async fn save_last_chat_provider(context: &BusRpcContext, provider: &str) -> Result<(), ConfigError> {
    update_chat_provider_settings(context, |settings| settings.last_used = Some(provider.to_owned())).await
}

/// Every provider's image folder, keyed by provider name.
pub(crate) async fn load_provider_image_dirs(
    context: &BusRpcContext,
) -> Result<BTreeMap<String, PathBuf>, ConfigError> {
    Ok(load_chat_provider_settings(context)
        .await?
        .provider_image_dirs)
}

/// Sets or clears (`None`) one provider's image folder.
pub(crate) async fn save_provider_image_dir(
    context: &BusRpcContext,
    provider: &str,
    dir: Option<PathBuf>,
) -> Result<(), ConfigError> {
    update_chat_provider_settings(context, |settings| match dir {
        Some(dir) => {
            settings
                .provider_image_dirs
                .insert(provider.to_owned(), dir);
        }
        None => {
            settings.provider_image_dirs.remove(provider);
        }
    })
    .await
}

/// The destination used by the primary Continue action.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ContinueTarget {
    #[default]
    Harness,
    Editor,
    Forge,
}

/// Editor arguments are stored as individual argv entries, never shell text.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct ContinueSettings {
    pub(crate) target: ContinueTarget,
    pub(crate) editor_argv: Vec<String>,
}

/// Terminal launch and typography preferences; unset typography follows the application theme.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct TerminalSettings {
    pub(crate) shell: String,
    pub(crate) initial_command: String,
    pub(crate) font_family: Option<String>,
    pub(crate) font_size: Option<u16>,
    pub(crate) show_status_bar: bool,
    pub(crate) allow_menu_flyover: bool,
    pub(crate) allow_my_day_flyover: bool,
}

impl Default for TerminalSettings {
    fn default() -> Self {
        Self {
            shell: String::new(),
            initial_command: String::new(),
            font_family: None,
            font_size: None,
            show_status_bar: true,
            allow_menu_flyover: true,
            allow_my_day_flyover: true,
        }
    }
}

pub(crate) async fn load_continue_settings(context: &BusRpcContext) -> Result<ContinueSettings, ConfigError> {
    let result = dispatch_get_config_section(
        context,
        GetConfigSectionInput {
            section: CONTINUE_IN_SECTION.to_owned(),
        },
    )
    .await?;
    Ok(serde_json::from_value(result.value)?)
}

pub(crate) async fn load_terminal_settings(context: &BusRpcContext) -> Result<TerminalSettings, ConfigError> {
    let result = dispatch_get_config_section(
        context,
        GetConfigSectionInput {
            section: TERMINAL_SECTION.to_owned(),
        },
    )
    .await?;
    Ok(serde_json::from_value(result.value)?)
}

pub(crate) async fn save_continue_settings(
    context: &BusRpcContext,
    settings: &ContinueSettings,
) -> Result<(), ConfigError> {
    dispatch_save_config_section(
        context,
        SaveConfigSectionInput {
            section: CONTINUE_IN_SECTION.to_owned(),
            value: serde_json::to_value(settings)?,
        },
    )
    .await?;
    Ok(())
}

/// Discarded-record retention preference; each discard freezes its deadline from this value.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct RecordRetentionSettings {
    pub(crate) discarded_record_retention_days: u32,
}

impl Default for RecordRetentionSettings {
    fn default() -> Self {
        Self {
            discarded_record_retention_days: 7,
        }
    }
}

pub(crate) async fn load_record_retention(context: &BusRpcContext) -> Result<RecordRetentionSettings, ConfigError> {
    let result = dispatch_get_config_section(
        context,
        GetConfigSectionInput {
            section: RECORD_RETENTION_SECTION.to_owned(),
        },
    )
    .await?;
    Ok(serde_json::from_value(result.value)?)
}

pub(crate) fn setup_config(config_dir: Option<PathBuf>) -> Result<PathBuf, YachError> {
    let data_dir = match config_dir {
        Some(path) => path,
        None => dirs::config_dir()
            .ok_or(YachError::DataDirectoryUnavailable)?
            .join("yach"),
    };
    create_dir_all(&data_dir)?;
    Ok(canonicalize(data_dir)?)
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
struct DesktopSettings {
    notifications_enabled: bool,
    peer_connectivity_enabled: bool,
}

impl Default for DesktopSettings {
    fn default() -> Self {
        Self {
            notifications_enabled: true,
            peer_connectivity_enabled: false,
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct AppearanceSettings {
    pub(crate) selected_theme: String,
    pub(crate) selected_typography: String,
    pub(crate) workspace_switcher: WorkspaceSwitcherStyle,
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        Self {
            selected_theme: "kit_dark".to_owned(),
            selected_typography: "readable".to_owned(),
            workspace_switcher: WorkspaceSwitcherStyle::default(),
        }
    }
}

/// How the top-edge workspace switcher draws its choices.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum WorkspaceSwitcherStyle {
    /// Icons only; the current choice is named below.
    Compact,
    /// Each icon carries its name.
    #[default]
    Comfortable,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AssistantColorization {
    Color,
    Mono,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AssistantTypography {
    Default,
    Readable,
    Geist,
    Warm,
    Technical,
}

impl AssistantTypography {
    /// Returns the stable id in the appearance owner's typography catalog.
    pub(crate) const fn pairing_id(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Readable => "readable",
            Self::Geist => "geist",
            Self::Warm => "warm",
            Self::Technical => "technical",
        }
    }

    /// Resolves a stable appearance-catalog id to its assistant-content choice.
    pub(crate) fn from_pairing_id(id: &str) -> Option<Self> {
        match id {
            "default" => Some(Self::Default),
            "readable" => Some(Self::Readable),
            "geist" => Some(Self::Geist),
            "warm" => Some(Self::Warm),
            "technical" => Some(Self::Technical),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AssistantTextAlignment {
    Left,
    Justified,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AssistantLineBreaks {
    Standard,
    Preserve,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct AssistantReadingSettings {
    pub(crate) colorization: AssistantColorization,
    pub(crate) typography: AssistantTypography,
    pub(crate) text_scale: f32,
    pub(crate) table_scale: f32,
    pub(crate) header_scale: f32,
    pub(crate) content_width: f32,
    pub(crate) line_height: f32,
    pub(crate) alignment: AssistantTextAlignment,
    pub(crate) line_breaks: AssistantLineBreaks,
}

impl Default for AssistantReadingSettings {
    fn default() -> Self {
        Self {
            colorization: AssistantColorization::Color,
            typography: AssistantTypography::Readable,
            text_scale: 1.0,
            table_scale: 1.0,
            header_scale: 1.0,
            content_width: 1.0,
            line_height: 1.5,
            alignment: AssistantTextAlignment::Left,
            line_breaks: AssistantLineBreaks::Standard,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub(crate) enum Workspace {
    Global,
    Dashboard,
    Chat,
    Project,
    Ticket,
    Workshop,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BindingOverride {
    #[serde(alias = "action")]
    pub(crate) command_id: String,
    pub(crate) workspace: Workspace,
    pub(crate) binding: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct KeybindingOverridesSettings {
    #[serde(default = "legacy_keybinding_version")]
    pub(crate) version: u32,
    pub(crate) bindings: Vec<BindingOverride>,
}

fn legacy_keybinding_version() -> u32 {
    0
}

impl KeybindingOverridesSettings {
    fn current() -> Self {
        Self {
            version: KEYBINDING_OVERRIDES_VERSION,
            bindings: Vec::new(),
        }
    }

    fn reset_if_legacy(&mut self) -> bool {
        if self.version == KEYBINDING_OVERRIDES_VERSION {
            return false;
        }
        *self = Self::current();
        true
    }

    fn apply_changes(&mut self, changes: Vec<BindingOverride>) {
        for change in changes {
            self.bindings
                .retain(|row| row.command_id != change.command_id || row.workspace != change.workspace);
            self.bindings.push(change);
        }
        self.version = KEYBINDING_OVERRIDES_VERSION;
    }
}

impl Default for KeybindingOverridesSettings {
    fn default() -> Self {
        Self::current()
    }
}

/// The view the shell reopens at launch; chat, project and ticket views name their record.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) enum LastView {
    #[default]
    Dashboard,
    /// The Chat page, with the conversation it showed.
    Chat(Option<DiscussSessionId>),
    Project(ProjectId),
    Ticket(TicketId),
    /// The application-wide Terminal workspace.
    Terminal,
    Workshop,
}

/// Where the shell was; unreadable values reset rather than block startup.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct ShellStateSettings {
    pub(crate) first_launch_complete: bool,
    #[serde(deserialize_with = "last_view_or_dashboard")]
    pub(crate) last_view: LastView,
}

/// A saved view that no longer parses only means there is nowhere to return to.
fn last_view_or_dashboard<'de, D: Deserializer<'de>>(deserializer: D) -> Result<LastView, D::Error> {
    let value = Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).unwrap_or_else(|error| {
        tracing::warn!(%error, "Saved shell view is unreadable; starting on the Dashboard");
        LastView::default()
    }))
}

#[derive(Clone)]
pub(crate) struct ConfigWatches {
    pub(crate) terminal: watch::Receiver<Option<TerminalSettings>>,
    pub(crate) appearance: watch::Receiver<AppearanceSettings>,
    pub(crate) assistant_reading: watch::Receiver<AssistantReadingSettings>,
    pub(crate) peer_connectivity: watch::Receiver<bool>,
    pub(crate) _keybinding_overrides: watch::Receiver<KeybindingOverridesSettings>,
    pub(crate) _shell_state: watch::Receiver<ShellStateSettings>,
    appearance_sender: watch::Sender<AppearanceSettings>,
    assistant_reading_sender: watch::Sender<AssistantReadingSettings>,
    keybinding_sender: watch::Sender<KeybindingOverridesSettings>,
    shell_state_sender: watch::Sender<ShellStateSettings>,
    peer_connectivity_sender: watch::Sender<bool>,
}

pub(crate) async fn register(
    app: &YachBackend,
    enabled: watch::Sender<bool>,
    peer_connectivity: watch::Sender<bool>,
) -> Result<ConfigWatches, ConfigError> {
    let service = app.config_registration_service();
    let live = enabled.clone();
    let peer_connectivity_receiver = peer_connectivity.subscribe();
    let peer_live = peer_connectivity.clone();
    let peer_service = app.bus_sudo_service();
    let registration = SectionRegistration::new::<DesktopSettings>(SECTION)?
        .before_write::<DesktopSettings, _, _>(move |before, after| {
            let service = peer_service.clone();
            async move {
                if before.peer_connectivity_enabled != after.peer_connectivity_enabled {
                    service
                        .set_peer_connectivity(SetPeerConnectivityInput {
                            enabled: after.peer_connectivity_enabled,
                        })
                        .await
                        .map_err(|error| ConfigError::OwnerUpdate {
                            section: SECTION.to_owned(),
                            reason: error.to_string(),
                            code: Some("PeerConnectivityUpdate".to_owned()),
                        })?;
                }
                Ok(())
            }
        })
        .on_change::<DesktopSettings, _, _>(move |_, after| {
            let enabled = live.clone();
            let peer_connectivity = peer_live.clone();
            async move {
                enabled.send_replace(after.notifications_enabled);
                peer_connectivity.send_replace(after.peer_connectivity_enabled);
                Ok(())
            }
        });
    service
        .register_section(RegisterSectionInput { registration })
        .await?;
    let registration = SectionRegistration::new::<CapabilitySettings>(CAPABILITIES_SECTION)?;
    service
        .register_section(RegisterSectionInput { registration })
        .await?;
    let registration = SectionRegistration::new::<ContinueSettings>(CONTINUE_IN_SECTION)?;
    service
        .register_section(RegisterSectionInput { registration })
        .await?;
    let (terminal_sender, terminal) = watch::channel(None);
    let registration = SectionRegistration::new::<TerminalSettings>(TERMINAL_SECTION)?
        .on_change::<TerminalSettings, _, _>(move |_, after| {
            let sender = terminal_sender.clone();
            async move {
                sender.send_replace(Some(after));
                Ok(())
            }
        });
    service
        .register_section(RegisterSectionInput { registration })
        .await?;
    let registration = SectionRegistration::new::<RecordRetentionSettings>(RECORD_RETENTION_SECTION)?;
    service
        .register_section(RegisterSectionInput { registration })
        .await?;
    let registration = SectionRegistration::new::<ChatProviderSettings>(CHAT_PROVIDER_SECTION)?;
    service
        .register_section(RegisterSectionInput { registration })
        .await?;
    let (appearance_sender, appearance) = watch::channel(AppearanceSettings::default());
    let (assistant_reading_sender, assistant_reading) = watch::channel(AssistantReadingSettings::default());
    let (keybinding_sender, keybinding_overrides) = watch::channel(KeybindingOverridesSettings::current());
    let (shell_state_sender, shell_state) = watch::channel(ShellStateSettings::default());
    register_appearance_section(app, appearance_sender.clone()).await?;
    register_section::<AssistantReadingSettings>(app, ASSISTANT_READING_SECTION, assistant_reading_sender.clone())
        .await?;
    register_keybinding_section(app, keybinding_sender.clone()).await?;
    register_section::<ShellStateSettings>(app, SHELL_STATE_SECTION, shell_state_sender.clone()).await?;
    Ok(ConfigWatches {
        terminal,
        appearance,
        assistant_reading,
        peer_connectivity: peer_connectivity_receiver,
        _keybinding_overrides: keybinding_overrides,
        _shell_state: shell_state,
        appearance_sender,
        assistant_reading_sender,
        keybinding_sender,
        shell_state_sender,
        peer_connectivity_sender: peer_connectivity,
    })
}

pub(crate) async fn load_config(
    app: &YachBackend,
    enabled: watch::Sender<bool>,
    watches: ConfigWatches,
) -> Result<ConfigWatches, ConfigError> {
    let result = dispatch_get_config_section(
        &app.harness_connection().bus_requests,
        GetConfigSectionInput {
            section: SECTION.to_owned(),
        },
    )
    .await?;
    let settings: DesktopSettings = serde_json::from_value(result.value)?;
    enabled.send_replace(settings.notifications_enabled);
    app.bus_sudo_service()
        .set_peer_connectivity(SetPeerConnectivityInput {
            enabled: settings.peer_connectivity_enabled,
        })
        .await
        .map_err(|error| ConfigError::OwnerUpdate {
            section: SECTION.to_owned(),
            reason: error.to_string(),
            code: Some("PeerConnectivityUpdate".to_owned()),
        })?;
    watches
        .peer_connectivity_sender
        .send_replace(settings.peer_connectivity_enabled);
    watches
        .appearance_sender
        .send_replace(load_appearance_section(app).await?);
    watches
        .assistant_reading_sender
        .send_replace(load_assistant_reading_section(&app.harness_connection().bus_requests).await?);
    watches
        .keybinding_sender
        .send_replace(load_keybinding_section(app).await?);
    watches
        .shell_state_sender
        .send_replace(load_section::<ShellStateSettings>(app, SHELL_STATE_SECTION).await?);
    Ok(watches)
}

async fn register_appearance_section(
    app: &YachBackend,
    sender: watch::Sender<AppearanceSettings>,
) -> Result<(), ConfigError> {
    let registration = SectionRegistration::new::<AppearanceSettings>(APPEARANCE_SECTION)?
        .on_change::<AppearanceSettings, _, _>(move |_, after| {
            let sender = sender.clone();
            async move {
                sender.send_replace(after);
                Ok(())
            }
        });
    app.config_registration_service()
        .register_section(RegisterSectionInput { registration })
        .await?;
    Ok(())
}

async fn load_appearance_section(app: &YachBackend) -> Result<AppearanceSettings, ConfigError> {
    let result = dispatch_get_config_section(
        &app.harness_connection().bus_requests,
        GetConfigSectionInput {
            section: APPEARANCE_SECTION.to_owned(),
        },
    )
    .await?;
    Ok(serde_json::from_value(result.value)?)
}

async fn load_assistant_reading_section(context: &BusRpcContext) -> Result<AssistantReadingSettings, ConfigError> {
    load_assistant_reading_with(|| async {
        Ok(dispatch_get_config_section(
            context,
            GetConfigSectionInput {
                section: ASSISTANT_READING_SECTION.to_owned(),
            },
        )
        .await?
        .value)
    })
    .await
}

/// Persists a complete typed assistant-reading section through the Config bus.
pub(crate) async fn save_assistant_reading_settings(
    context: &BusRpcContext,
    settings: &AssistantReadingSettings,
) -> Result<(), ConfigError> {
    save_assistant_reading_with(settings, |value| async {
        dispatch_save_config_section(
            context,
            SaveConfigSectionInput {
                section: ASSISTANT_READING_SECTION.to_owned(),
                value,
            },
        )
        .await?;
        Ok(())
    })
    .await
}

async fn save_assistant_reading_with<Save, SaveFuture>(
    settings: &AssistantReadingSettings,
    save: Save,
) -> Result<(), ConfigError>
where
    Save: FnOnce(serde_json::Value) -> SaveFuture,
    SaveFuture: Future<Output = Result<(), ConfigError>>,
{
    save(serde_json::to_value(settings)?).await
}

async fn load_assistant_reading_with<Get, GetFuture>(get: Get) -> Result<AssistantReadingSettings, ConfigError>
where
    Get: FnOnce() -> GetFuture,
    GetFuture: Future<Output = Result<serde_json::Value, ConfigError>>,
{
    Ok(serde_json::from_value(get().await?)?)
}

async fn register_keybinding_section(
    app: &YachBackend,
    sender: watch::Sender<KeybindingOverridesSettings>,
) -> Result<(), ConfigError> {
    let registration = SectionRegistration::new::<KeybindingOverridesSettings>(KEYBINDING_OVERRIDES_SECTION)?
        .on_change::<KeybindingOverridesSettings, _, _>(move |_, after| {
        let sender = sender.clone();
        async move {
            sender.send_replace(after);
            Ok(())
        }
    });
    app.config_registration_service()
        .register_section(RegisterSectionInput { registration })
        .await?;
    Ok(())
}

async fn load_keybinding_section(app: &YachBackend) -> Result<KeybindingOverridesSettings, ConfigError> {
    let result = dispatch_get_config_section(
        &app.harness_connection().bus_requests,
        GetConfigSectionInput {
            section: KEYBINDING_OVERRIDES_SECTION.to_owned(),
        },
    )
    .await?;
    let settings: KeybindingOverridesSettings = serde_json::from_value(result.value)?;
    let settings = reset_legacy_keybinding_settings(settings, |settings| async move {
        // Persist the schema marker with the one-time legacy reset.
        dispatch_save_config_section(
            &app.harness_connection().bus_requests,
            SaveConfigSectionInput {
                section: KEYBINDING_OVERRIDES_SECTION.to_owned(),
                value: serde_json::to_value(settings)?,
            },
        )
        .await?;
        Ok(())
    })
    .await?;
    Ok(settings)
}

async fn reset_legacy_keybinding_settings<Save, SaveFuture>(
    mut settings: KeybindingOverridesSettings,
    save: Save,
) -> Result<KeybindingOverridesSettings, ConfigError>
where
    Save: FnOnce(KeybindingOverridesSettings) -> SaveFuture,
    SaveFuture: Future<Output = Result<(), ConfigError>>,
{
    if settings.reset_if_legacy() {
        save(settings.clone()).await?;
    }
    Ok(settings)
}

async fn update_keybinding_settings<Get, GetFuture, Save, SaveFuture>(
    changes: Vec<BindingOverride>,
    get: Get,
    save: Save,
) -> Result<(), ConfigError>
where
    Get: FnOnce() -> GetFuture,
    GetFuture: Future<Output = Result<serde_json::Value, ConfigError>>,
    Save: FnOnce(serde_json::Value) -> SaveFuture,
    SaveFuture: Future<Output = Result<(), ConfigError>>,
{
    let mut settings: KeybindingOverridesSettings = serde_json::from_value(get().await?)?;
    settings.reset_if_legacy();
    settings.apply_changes(changes);
    save(serde_json::to_value(settings)?).await
}

/// Applies target and conflict-unbind rows in one Config section write.
/// The caller owns conflict detection and supplies all affected command/workspace pairs.
pub(crate) async fn save_keybinding_changes(
    context: &BusRpcContext,
    changes: Vec<BindingOverride>,
) -> Result<(), ConfigError> {
    update_keybinding_settings(
        changes,
        || async {
            Ok(dispatch_get_config_section(
                context,
                GetConfigSectionInput {
                    section: KEYBINDING_OVERRIDES_SECTION.to_owned(),
                },
            )
            .await?
            .value)
        },
        |value| async {
            dispatch_save_config_section(
                context,
                SaveConfigSectionInput {
                    section: KEYBINDING_OVERRIDES_SECTION.to_owned(),
                    value,
                },
            )
            .await?;
            Ok(())
        },
    )
    .await
}

async fn register_section<T>(
    app: &YachBackend,
    section: &'static str,
    sender: watch::Sender<T>,
) -> Result<(), ConfigError>
where
    T: Clone + Default + for<'de> Deserialize<'de> + Serialize + Send + Sync + 'static,
{
    let registration = SectionRegistration::new::<T>(section)?.on_change::<T, _, _>(move |_, after| {
        let sender = sender.clone();
        async move {
            publish_registered_change(&sender, after);
            Ok(())
        }
    });
    app.config_registration_service()
        .register_section(RegisterSectionInput { registration })
        .await?;
    Ok(())
}

fn publish_registered_change<T: Clone>(sender: &watch::Sender<T>, after: T) {
    sender.send_replace(after);
}

async fn load_section<T>(app: &YachBackend, section: &'static str) -> Result<T, ConfigError>
where
    T: Clone + for<'de> Deserialize<'de> + Serialize + Send + Sync + 'static,
{
    let result = dispatch_get_config_section(
        &app.harness_connection().bus_requests,
        GetConfigSectionInput {
            section: section.to_owned(),
        },
    )
    .await?;
    let settings: T = serde_json::from_value(result.value)?;
    Ok(settings)
}

pub(crate) async fn set_notifications(app: &YachBackend, enabled: bool) -> Result<(), ConfigError> {
    update_desktop_settings(app, |settings| settings.notifications_enabled = enabled).await
}

pub(crate) async fn set_peer_connectivity_settings(app: &YachBackend, enabled: bool) -> Result<(), ConfigError> {
    update_desktop_settings(app, |settings| settings.peer_connectivity_enabled = enabled).await
}

async fn update_desktop_settings(
    app: &YachBackend,
    change: impl FnOnce(&mut DesktopSettings),
) -> Result<(), ConfigError> {
    let _guard = DESKTOP_SETTINGS_WRITE.lock().await;
    let context = &app.harness_connection().bus_requests;
    let result = dispatch_get_config_section(
        context,
        GetConfigSectionInput {
            section: SECTION.to_owned(),
        },
    )
    .await?;
    let mut settings: DesktopSettings = serde_json::from_value(result.value)?;
    change(&mut settings);
    dispatch_save_config_section(
        context,
        SaveConfigSectionInput {
            section: SECTION.to_owned(),
            value: serde_json::to_value(settings)?,
        },
    )
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use serde_json::Value;
    use tempfile::tempdir;
    use tokio::sync::watch;

    use super::{
        AssistantColorization, AssistantLineBreaks, AssistantReadingSettings, AssistantTextAlignment,
        AssistantTypography, BindingOverride, DesktopSettings, KeybindingOverridesSettings, LastView, ProjectId,
        ShellStateSettings, TerminalSettings, TicketId, Workspace, load_assistant_reading_with,
        publish_registered_change, reset_legacy_keybinding_settings, save_assistant_reading_with,
        update_keybinding_settings,
    };

    #[test]
    fn terminal_chrome_defaults_and_round_trips() {
        let settings: TerminalSettings = serde_json::from_str("{\"shell\":\"sh\"}").unwrap();
        assert!(settings.show_status_bar);
        assert!(settings.allow_menu_flyover);
        assert!(settings.allow_my_day_flyover);
        let disabled = TerminalSettings {
            show_status_bar: false,
            allow_menu_flyover: false,
            allow_my_day_flyover: false,
            ..settings
        };
        let restored: TerminalSettings = serde_json::from_value(serde_json::to_value(&disabled).unwrap()).unwrap();
        assert_eq!(restored, disabled);
    }

    #[test]
    fn notifications_default_to_enabled() {
        let settings: DesktopSettings = serde_json::from_str("{}").unwrap();
        assert!(settings.notifications_enabled);
        assert!(!settings.peer_connectivity_enabled);
    }

    #[test]
    fn disabled_notifications_survive_serialization() {
        let settings = DesktopSettings {
            notifications_enabled: false,
            peer_connectivity_enabled: true,
        };
        let restored: DesktopSettings = serde_json::from_value(serde_json::to_value(settings).unwrap()).unwrap();
        assert!(!restored.notifications_enabled);
        assert!(restored.peer_connectivity_enabled);
    }

    #[test]
    fn malformed_notification_settings_are_rejected() {
        assert!(serde_json::from_str::<DesktopSettings>(r#"{"notifications_enabled":"yes"}"#).is_err());
    }

    #[test]
    fn assistant_reading_defaults_resolve_for_a_new_user() {
        let settings: AssistantReadingSettings = serde_json::from_str("{}").unwrap();

        assert_eq!(settings.colorization, AssistantColorization::Color);
        assert_eq!(settings.typography, AssistantTypography::Readable);
        assert_eq!(settings.text_scale, 1.0);
        assert_eq!(settings.table_scale, 1.0);
        assert_eq!(settings.header_scale, 1.0);
        assert_eq!(settings.content_width, 1.0);
        assert_eq!(settings.line_height, 1.5);
        assert_eq!(settings.alignment, AssistantTextAlignment::Left);
        assert_eq!(settings.line_breaks, AssistantLineBreaks::Standard);
    }

    #[test]
    fn assistant_reading_settings_round_trip_all_controls_and_typography_ids() {
        for typography in [
            AssistantTypography::Default,
            AssistantTypography::Readable,
            AssistantTypography::Geist,
            AssistantTypography::Warm,
            AssistantTypography::Technical,
        ] {
            let settings = AssistantReadingSettings {
                colorization: AssistantColorization::Mono,
                typography,
                text_scale: 1.12,
                table_scale: 0.94,
                header_scale: 1.18,
                content_width: 0.88,
                line_height: 1.65,
                alignment: AssistantTextAlignment::Justified,
                line_breaks: AssistantLineBreaks::Preserve,
            };
            let saved = serde_json::to_value(&settings).unwrap();
            let loaded: AssistantReadingSettings = serde_json::from_value(saved).unwrap();

            assert_eq!(loaded, settings);
            assert_eq!(loaded.typography.pairing_id(), typography.pairing_id());
            assert_eq!(
                AssistantTypography::from_pairing_id(typography.pairing_id()),
                Some(typography)
            );
        }
    }

    #[tokio::test]
    async fn assistant_reading_config_seam_saves_and_loads_typed_settings() {
        let stored = std::sync::Arc::new(std::sync::Mutex::new(None));
        let settings = AssistantReadingSettings {
            colorization: AssistantColorization::Mono,
            typography: AssistantTypography::Technical,
            text_scale: 1.17,
            table_scale: 0.92,
            header_scale: 1.24,
            content_width: 0.86,
            line_height: 1.62,
            alignment: AssistantTextAlignment::Justified,
            line_breaks: AssistantLineBreaks::Preserve,
        };
        let saved = std::sync::Arc::clone(&stored);

        save_assistant_reading_with(&settings, move |value| async move {
            *saved.lock().unwrap() = Some(value);
            Ok(())
        })
        .await
        .unwrap();

        let loaded = load_assistant_reading_with(|| async { Ok(stored.lock().unwrap().clone().unwrap()) })
            .await
            .unwrap();

        assert_eq!(loaded, settings);
        assert_eq!(loaded.typography.pairing_id(), "technical");
    }

    #[tokio::test]
    async fn assistant_reading_registered_change_publishes_to_watch() {
        let (sender, mut receiver) = watch::channel(AssistantReadingSettings::default());
        let changed = AssistantReadingSettings {
            colorization: AssistantColorization::Mono,
            ..AssistantReadingSettings::default()
        };

        publish_registered_change(&sender, changed.clone());
        receiver.changed().await.unwrap();

        assert_eq!(*receiver.borrow_and_update(), changed);
    }

    #[test]
    fn shell_state_round_trips_the_record_behind_each_view() {
        for view in [
            LastView::Dashboard,
            LastView::Chat(None),
            LastView::Chat(Some(corv::DiscussSessionId::new())),
            LastView::Project(ProjectId("project-1".to_owned())),
            LastView::Ticket(TicketId("ticket-1".to_owned())),
            LastView::Terminal,
        ] {
            let settings = ShellStateSettings {
                first_launch_complete: true,
                last_view: view.clone(),
            };
            let value = serde_json::to_value(&settings).unwrap();
            let restored: ShellStateSettings = serde_json::from_value(value).unwrap();
            assert_eq!(restored.last_view, view);
        }
    }

    #[test]
    fn unreadable_saved_view_starts_on_dashboard() {
        for saved in [
            serde_json::json!("Project"),
            serde_json::json!("Ticket"),
            serde_json::json!("Delivery"),
            serde_json::json!("Read"),
            serde_json::json!(42),
        ] {
            let value = serde_json::json!({ "first_launch_complete": true, "last_view": saved });
            let settings: ShellStateSettings = serde_json::from_value(value).unwrap();
            assert_eq!(settings.last_view, LastView::Dashboard);
            assert!(settings.first_launch_complete);
        }
    }

    #[test]
    fn legacy_last_workspace_beside_last_view_is_ignored() {
        let value = serde_json::json!({
            "first_launch_complete": true,
            "last_workspace": "Delivery",
            "last_view": { "Ticket": "ticket-1" }
        });
        let settings: ShellStateSettings = serde_json::from_value(value).unwrap();
        assert_eq!(settings.last_view, LastView::Ticket(TicketId("ticket-1".to_owned())));
    }

    #[test]
    fn legacy_keybinding_settings_reset_once_and_current_overrides_survive() {
        let mut legacy: KeybindingOverridesSettings =
            serde_json::from_str(r#"{"bindings":[{"action":"OldAction","workspace":"Global","binding":"ctrl+x"}]}"#)
                .unwrap();

        assert!(legacy.reset_if_legacy());
        assert_eq!(legacy.version, 1);
        assert!(legacy.bindings.is_empty());
        assert!(!legacy.reset_if_legacy());

        legacy.bindings.push(BindingOverride {
            command_id: "command.read".to_owned(),
            workspace: Workspace::Global,
            binding: Some("ctrl+r".to_owned()),
        });
        assert!(!legacy.reset_if_legacy());
        assert_eq!(legacy.bindings.len(), 1);
    }

    #[test]
    fn saving_keybinding_changes_replaces_only_same_command_and_workspace() {
        let mut settings = KeybindingOverridesSettings::current();
        settings.bindings = vec![
            BindingOverride {
                command_id: "command.read".to_owned(),
                workspace: Workspace::Global,
                binding: Some("ctrl+r".to_owned()),
            },
            BindingOverride {
                command_id: "command.read".to_owned(),
                workspace: Workspace::Dashboard,
                binding: Some("ctrl+shift+r".to_owned()),
            },
        ];

        settings.apply_changes(vec![BindingOverride {
            command_id: "command.read".to_owned(),
            workspace: Workspace::Global,
            binding: None,
        }]);

        assert_eq!(settings.bindings.len(), 2);
        assert_eq!(settings.bindings[0].binding, Some("ctrl+shift+r".to_owned()));
        assert_eq!(settings.bindings[1].workspace, Workspace::Global);
        assert_eq!(settings.bindings[1].binding, None);
        assert_eq!(settings.version, 1);
    }

    #[tokio::test]
    async fn legacy_action_overrides_are_reset_and_version_marker_is_persisted_once() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("keybindings.json");
        let writes = Arc::new(AtomicUsize::new(0));
        let legacy: KeybindingOverridesSettings =
            serde_json::from_str(r#"{"bindings":[{"action":"OldAction","workspace":"Global","binding":"ctrl+x"}]}"#)
                .unwrap();
        let write_count = Arc::clone(&writes);
        let write_path = path.clone();

        let settings = reset_legacy_keybinding_settings(legacy, move |settings| {
            let path = write_path.clone();
            async move {
                write_count.fetch_add(1, Ordering::SeqCst);
                std::fs::write(path, serde_json::to_vec(&settings).unwrap()).unwrap();
                Ok(())
            }
        })
        .await
        .unwrap();

        assert_eq!(settings.version, 1);
        assert!(settings.bindings.is_empty());
        let restored: KeybindingOverridesSettings = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let write_count = Arc::clone(&writes);
        let restored = reset_legacy_keybinding_settings(restored, move |_| async move {
            write_count.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
        .await
        .unwrap();

        assert_eq!(restored.version, 1);
        assert_eq!(writes.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn stable_id_overrides_round_trip_and_replace_batch_writes_once() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("keybindings.json");
        let existing = serde_json::json!({
            "version": 1,
            "bindings": [
                {"command_id":"read.open","workspace":"Global","binding":"ctrl+o"},
                {"command_id":"read.open","workspace":"Dashboard","binding":"ctrl+shift+o"},
                {"command_id":"write.save","workspace":"Dashboard","binding":"ctrl+s"}
            ]
        });
        std::fs::write(&path, serde_json::to_vec(&existing).unwrap()).unwrap();
        let writes = Arc::new(AtomicUsize::new(0));
        let read_path = path.clone();
        let write_path = path.clone();
        let write_count = Arc::clone(&writes);

        update_keybinding_settings(
            vec![
                BindingOverride {
                    command_id: "read.open".to_owned(),
                    workspace: Workspace::Global,
                    binding: Some("ctrl+p".to_owned()),
                },
                BindingOverride {
                    command_id: "write.save".to_owned(),
                    workspace: Workspace::Dashboard,
                    binding: None,
                },
            ],
            move || async move { Ok(serde_json::from_slice::<Value>(&std::fs::read(read_path).unwrap()).unwrap()) },
            move |value| async move {
                write_count.fetch_add(1, Ordering::SeqCst);
                std::fs::write(write_path, serde_json::to_vec(&value).unwrap()).unwrap();
                Ok(())
            },
        )
        .await
        .unwrap();

        assert_eq!(writes.load(Ordering::SeqCst), 1);
        let restored: KeybindingOverridesSettings = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(restored.bindings.len(), 3);
        assert_eq!(restored.bindings[0].binding.as_deref(), Some("ctrl+shift+o"));
        assert_eq!(restored.bindings[1].binding.as_deref(), Some("ctrl+p"));
        assert_eq!(restored.bindings[2].command_id, "write.save");
        assert_eq!(restored.bindings[2].binding, None);
    }

    #[tokio::test]
    async fn failed_keybinding_write_is_returned_as_failure() {
        let value = serde_json::json!({"version":1,"bindings":[]});
        let result = update_keybinding_settings(
            vec![BindingOverride {
                command_id: "read.open".to_owned(),
                workspace: Workspace::Global,
                binding: None,
            }],
            || async { Ok(value) },
            |_| async { Err(aves::config::ConfigError::Io(std::io::Error::other("disk unavailable"))) },
        )
        .await;

        assert!(matches!(result, Err(aves::config::ConfigError::Io(_))));
    }
}
