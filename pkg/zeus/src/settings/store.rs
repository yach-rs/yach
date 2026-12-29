//! Desktop UI Config sections and their live watches: appearance, reading, terminal, keybindings, shell
//! state, notification routes and the desktop toggles.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::time::{SystemTime, UNIX_EPOCH};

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

use hades::app::YachBackend;

use hades::ticket::{ProjectId, TicketId};

const KEYBINDING_OVERRIDES_VERSION: u32 = 1;

const SECTION: &str = "desktop";
const APPEARANCE_SECTION: &str = "appearance";
const ASSISTANT_READING_SECTION: &str = "assistant_reading";

#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub(crate) enum ReadingScope {
    #[default]
    Primary,
    Sidebar,
}

impl ReadingScope {
    fn section(self) -> &'static str {
        match self {
            Self::Primary => ASSISTANT_READING_SECTION,
            // Retain the saved section for the Workshop's formerly shared chat style.
            Self::Sidebar => "workshop_assistant_reading",
        }
    }
}

/// Independent preferences for each file-reading surface.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReaderScope {
    Files,
    WorkshopVault,
    SidebarViewer,
}

impl ReaderScope {
    fn section(self) -> &'static str {
        match self {
            Self::Files => "files_reader",
            Self::WorkshopVault => "workshop_vault_reader",
            Self::SidebarViewer => "sidebar_viewer_reader",
        }
    }
}

/// Persisted display preferences for a file reader.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub(crate) struct ReaderSettings {
    pub(crate) show_line_numbers: bool,
    pub(crate) show_blame: bool,
    #[serde(deserialize_with = "reader_width_percent")]
    pub(crate) content_width_percent: u8,
}

#[derive(Clone)]
pub(crate) struct ReaderWatches {
    files: watch::Receiver<ReaderSettings>,
    workshop_vault: watch::Receiver<ReaderSettings>,
    sidebar_viewer: watch::Receiver<ReaderSettings>,
}

impl ReaderWatches {
    pub(crate) fn watch(&self, scope: ReaderScope) -> watch::Receiver<ReaderSettings> {
        match scope {
            ReaderScope::Files => self.files.clone(),
            ReaderScope::WorkshopVault => self.workshop_vault.clone(),
            ReaderScope::SidebarViewer => self.sidebar_viewer.clone(),
        }
    }

    #[cfg(test)]
    pub(crate) fn for_test() -> Self {
        Self {
            files: watch::channel(ReaderSettings::default()).1,
            workshop_vault: watch::channel(ReaderSettings::default()).1,
            sidebar_viewer: watch::channel(ReaderSettings::default()).1,
        }
    }
}

impl Default for ReaderSettings {
    fn default() -> Self {
        Self {
            show_line_numbers: true,
            show_blame: false,
            content_width_percent: 100,
        }
    }
}

fn reader_width_percent<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u8, D::Error> {
    Ok(u64::deserialize(deserializer)?.clamp(5, 100) as u8)
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(transparent)]
struct SidebarReadingSettings(AssistantReadingSettings);

impl Default for SidebarReadingSettings {
    fn default() -> Self {
        Self(AssistantReadingSettings {
            content_width: 0.95,
            ..AssistantReadingSettings::default()
        })
    }
}
const KEYBINDING_OVERRIDES_SECTION: &str = "keybinding_overrides";
const SHELL_STATE_SECTION: &str = "shell_state";
const WORKSHOP_ORDER_SECTION: &str = "workshop_order";
const TERMINAL_SECTION: &str = "terminal";
pub(crate) const NOTIFICATIONS_SECTION: &str = "notifications";
const MACHINE_NAMES_SECTION: &str = "machine_names";
const TICKET_FILES_SECTION: &str = "ticket_files";
const TICKET_FILES_LIMIT: usize = 200;
static TICKET_FILES_WRITE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The selected presentation of a ticket's files.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) enum FilesViewMode {
    /// Also reads the removed Map mode from saved state.
    #[default]
    #[serde(alias = "Map")]
    Overview,
    Tree,
    Feedback,
}

/// Machine-local file presentation and repository-relative collapsed folders.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub(crate) struct TicketFilesState {
    pub(crate) mode: FilesViewMode,
    pub(crate) collapsed: BTreeSet<String>,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
struct TicketFilesSettings {
    tickets: BTreeMap<String, TicketFilesEntry>,
}

#[derive(Deserialize, Serialize)]
struct TicketFilesEntry {
    state: TicketFilesState,
    last_written: u64,
}

impl TicketFilesSettings {
    fn save(&mut self, ticket_id: &str, state: TicketFilesState, now: u64) {
        if state == TicketFilesState::default() {
            self.tickets.remove(ticket_id);
            return;
        }
        // Break clock ties and handle clock adjustments without evicting a just-written entry.
        let last_written = self
            .tickets
            .values()
            .map(|entry| entry.last_written)
            .max()
            .map_or(now, |latest| now.max(latest.saturating_add(1)));
        self.tickets
            .insert(ticket_id.to_owned(), TicketFilesEntry { state, last_written });
        while self.tickets.len() > TICKET_FILES_LIMIT {
            if let Some(oldest) = self
                .tickets
                .iter()
                .min_by_key(|(_, entry)| entry.last_written)
                .map(|(id, _)| id.clone())
            {
                self.tickets.remove(&oldest);
            }
        }
    }
}

async fn load_ticket_files_settings(bus: &BusRpcContext) -> Result<TicketFilesSettings, ConfigError> {
    let result = dispatch_get_config_section(
        bus,
        GetConfigSectionInput {
            section: TICKET_FILES_SECTION.to_owned(),
        },
    )
    .await?;
    Ok(serde_json::from_value(result.value)?)
}

/// Reads a ticket's remembered view, or the default for an unknown ticket.
pub(crate) async fn read_ticket_files_state(
    bus: &BusRpcContext,
    ticket_id: &str,
) -> Result<TicketFilesState, ConfigError> {
    Ok(load_ticket_files_settings(bus)
        .await?
        .tickets
        .remove(ticket_id)
        .map(|entry| entry.state)
        .unwrap_or_default())
}

/// Persists one ticket's view without overwriting other tickets' changes.
pub(crate) async fn save_ticket_files_state(
    bus: &BusRpcContext,
    ticket_id: &str,
    state: TicketFilesState,
) -> Result<(), ConfigError> {
    let _guard = TICKET_FILES_WRITE.lock().await;
    let mut settings = load_ticket_files_settings(bus).await?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u64::MAX as u128) as u64;
    settings.save(ticket_id, state, now);
    dispatch_save_config_section(
        bus,
        SaveConfigSectionInput {
            section: TICKET_FILES_SECTION.to_owned(),
            value: serde_json::to_value(settings)?,
        },
    )
    .await?;
    Ok(())
}

/// The names the user gave paired machines, by lowercase hex machine key.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct MachineNameSettings {
    names: BTreeMap<String, String>,
}

impl MachineNameSettings {
    /// The given name for a machine key in either hex case, if the user named it.
    pub(crate) fn name(&self, key: &str) -> Option<&str> {
        self.names
            .get(&key.to_ascii_lowercase())
            .map(String::as_str)
    }
}

/// Names one paired machine; an empty name returns it to its key.
pub(crate) async fn save_machine_name(context: &BusRpcContext, key: &str, name: &str) -> Result<(), ConfigError> {
    let current = dispatch_get_config_section(
        context,
        GetConfigSectionInput {
            section: MACHINE_NAMES_SECTION.to_owned(),
        },
    )
    .await?;
    let mut settings: MachineNameSettings = serde_json::from_value(current.value)?;
    let key = key.to_ascii_lowercase();
    if name.is_empty() {
        settings.names.remove(&key);
    } else {
        settings.names.insert(key, name.to_owned());
    }
    dispatch_save_config_section(
        context,
        SaveConfigSectionInput {
            section: MACHINE_NAMES_SECTION.to_owned(),
            value: serde_json::to_value(settings)?,
        },
    )
    .await?;
    Ok(())
}
static DESKTOP_SETTINGS_WRITE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static WORKSHOP_ORDER_WRITE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Machine-local positions for ordered lists: the Workshop libraries and the dashboard's project tabs, keyed by
/// their stable IDs.
#[derive(Default, Deserialize, Serialize)]
pub(crate) struct WorkshopOrderSettings {
    #[serde(default)]
    pub(crate) tabs: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub(crate) icon_tones: BTreeMap<String, crate::components::library::IconTone>,
    #[serde(default)]
    pub(crate) library_last_opened: BTreeMap<String, i64>,
}

pub(crate) async fn read_workshop_order(bus: &BusRpcContext) -> Result<WorkshopOrderSettings, ConfigError> {
    let result = dispatch_get_config_section(
        bus,
        GetConfigSectionInput {
            section: WORKSHOP_ORDER_SECTION.to_owned(),
        },
    )
    .await?;
    Ok(serde_json::from_value(result.value)?)
}

pub(crate) async fn save_workshop_order(bus: &BusRpcContext, tab: &str, ids: Vec<String>) -> Result<(), ConfigError> {
    let _guard = WORKSHOP_ORDER_WRITE.lock().await;
    let mut settings = read_workshop_order(bus).await?;
    settings.tabs.insert(tab.to_owned(), ids);
    save_workshop_library(bus, &settings).await
}

/// Saves the colour the user picked for one library item's icon, keyed `<list>/<item id>`.
pub(crate) async fn save_library_icon_tone(
    bus: &BusRpcContext,
    key: String,
    tone: crate::components::library::IconTone,
) -> Result<(), ConfigError> {
    let _guard = WORKSHOP_ORDER_WRITE.lock().await;
    let mut settings = read_workshop_order(bus).await?;
    settings.icon_tones.insert(key, tone);
    save_workshop_library(bus, &settings).await
}

async fn save_workshop_library(bus: &BusRpcContext, settings: &WorkshopOrderSettings) -> Result<(), ConfigError> {
    dispatch_save_config_section(
        bus,
        SaveConfigSectionInput {
            section: WORKSHOP_ORDER_SECTION.to_owned(),
            value: serde_json::to_value(settings)?,
        },
    )
    .await?;
    Ok(())
}

use hades::utils::config::{
    CHAT_PROVIDER_SECTION, CONTINUE_IN_SECTION, ChatProviderSettings, ContinueSettings, EXECUTION_WORKSPACE_SECTION,
    ExecutionWorkspaceSettings, PLUGIN_SECTION, PluginSettings, RECORD_RETENTION_SECTION, RecordRetentionSettings,
};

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
    /// Retired; accepted on load and never written back.
    #[serde(skip_serializing)]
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

/// The user's per-route notification choices; a route the user never changed keeps its catalog default.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct NotificationRouteSettings {
    pub(crate) routes: BTreeMap<String, bool>,
}

/// Unknown keys are ignored so files written before the workspace-switcher style was removed still load.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub(crate) struct AppearanceSettings {
    pub(crate) selected_theme: String,
    pub(crate) selected_typography: String,
    pub(crate) custom_typography: Option<CustomTypography>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct CustomTypography {
    pub(crate) header: String,
    pub(crate) body: String,
    pub(crate) code: String,
}

impl CustomTypography {
    pub(crate) const ID: &str = "custom";

    pub(crate) fn families(&self) -> [&str; 3] {
        [&self.header, &self.body, &self.code]
    }
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        Self {
            selected_theme: "kit_dark".to_owned(),
            selected_typography: "readable".to_owned(),
            custom_typography: None,
        }
    }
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

/// Override for per-reply content visibility.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AssistantDisplayPreference {
    #[default]
    Default,
    AlwaysShow,
    AlwaysHide,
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
    pub(crate) tool_calls: AssistantDisplayPreference,
    pub(crate) subagents: AssistantDisplayPreference,
    pub(crate) thinking: AssistantDisplayPreference,
    /// The width, in pixels, the user last dragged Chat's file viewer to.
    pub(crate) file_viewer_width: f32,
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
            tool_calls: AssistantDisplayPreference::default(),
            subagents: AssistantDisplayPreference::default(),
            thinking: AssistantDisplayPreference::default(),
            file_viewer_width: 640.0,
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
pub struct ConfigWatches {
    pub(crate) terminal: watch::Receiver<Option<TerminalSettings>>,
    pub(crate) appearance: watch::Receiver<AppearanceSettings>,
    pub(crate) assistant_reading: watch::Receiver<AssistantReadingSettings>,
    pub(crate) workshop_reading: watch::Receiver<AssistantReadingSettings>,
    pub(crate) readers: ReaderWatches,
    pub peer_connectivity: watch::Receiver<bool>,
    pub(crate) _keybinding_overrides: watch::Receiver<KeybindingOverridesSettings>,
    pub(crate) _shell_state: watch::Receiver<ShellStateSettings>,
    pub notification_routes: watch::Receiver<NotificationRouteSettings>,
    pub plugins: watch::Receiver<PluginSettings>,
    pub(crate) machine_names: watch::Receiver<MachineNameSettings>,
    machine_names_sender: watch::Sender<MachineNameSettings>,
    notification_routes_sender: watch::Sender<NotificationRouteSettings>,
    plugins_sender: watch::Sender<PluginSettings>,
    appearance_sender: watch::Sender<AppearanceSettings>,
    assistant_reading_sender: watch::Sender<AssistantReadingSettings>,
    workshop_reading_sender: watch::Sender<AssistantReadingSettings>,
    files_reader_sender: watch::Sender<ReaderSettings>,
    workshop_vault_reader_sender: watch::Sender<ReaderSettings>,
    sidebar_viewer_reader_sender: watch::Sender<ReaderSettings>,
    keybinding_sender: watch::Sender<KeybindingOverridesSettings>,
    shell_state_sender: watch::Sender<ShellStateSettings>,
    peer_connectivity_sender: watch::Sender<bool>,
}

pub async fn register(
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
    service
        .register_section(RegisterSectionInput {
            registration: SectionRegistration::new::<WorkshopOrderSettings>(WORKSHOP_ORDER_SECTION)?,
        })
        .await?;
    service
        .register_section(RegisterSectionInput {
            registration: SectionRegistration::new::<TicketFilesSettings>(TICKET_FILES_SECTION)?,
        })
        .await?;
    let registration = SectionRegistration::new::<ContinueSettings>(CONTINUE_IN_SECTION)?;
    service
        .register_section(RegisterSectionInput { registration })
        .await?;
    let registration = SectionRegistration::new::<ExecutionWorkspaceSettings>(EXECUTION_WORKSPACE_SECTION)?;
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
    let (workshop_reading_sender, workshop_reading) = watch::channel(SidebarReadingSettings::default().0);
    let (files_reader_sender, files_reader) = watch::channel(ReaderSettings::default());
    let (workshop_vault_reader_sender, workshop_vault_reader) = watch::channel(ReaderSettings::default());
    let (sidebar_viewer_reader_sender, sidebar_viewer_reader) = watch::channel(ReaderSettings::default());
    for (scope, sender) in [
        (ReaderScope::Files, files_reader_sender.clone()),
        (ReaderScope::WorkshopVault, workshop_vault_reader_sender.clone()),
        (ReaderScope::SidebarViewer, sidebar_viewer_reader_sender.clone()),
    ] {
        register_section(app, scope.section(), sender).await?;
    }
    let (keybinding_sender, keybinding_overrides) = watch::channel(KeybindingOverridesSettings::current());
    let (shell_state_sender, shell_state) = watch::channel(ShellStateSettings::default());
    register_appearance_section(app, appearance_sender.clone()).await?;
    register_section::<AssistantReadingSettings>(app, ASSISTANT_READING_SECTION, assistant_reading_sender.clone())
        .await?;
    let sender = workshop_reading_sender.clone();
    let registration = SectionRegistration::new::<SidebarReadingSettings>(ReadingScope::Sidebar.section())?
        .on_change::<SidebarReadingSettings, _, _>(move |_, after| {
        let sender = sender.clone();
        async move {
            sender.send_replace(after.0);
            Ok(())
        }
    });
    service
        .register_section(RegisterSectionInput { registration })
        .await?;
    register_keybinding_section(app, keybinding_sender.clone()).await?;
    register_section::<ShellStateSettings>(app, SHELL_STATE_SECTION, shell_state_sender.clone()).await?;
    let (notification_routes_sender, notification_routes) = watch::channel(NotificationRouteSettings::default());
    register_section::<NotificationRouteSettings>(app, NOTIFICATIONS_SECTION, notification_routes_sender.clone())
        .await?;
    let (plugins_sender, plugins) = watch::channel(PluginSettings::default());
    register_section::<PluginSettings>(app, PLUGIN_SECTION, plugins_sender.clone()).await?;
    let (machine_names_sender, machine_names) = watch::channel(MachineNameSettings::default());
    register_section::<MachineNameSettings>(app, MACHINE_NAMES_SECTION, machine_names_sender.clone()).await?;
    Ok(ConfigWatches {
        machine_names,
        machine_names_sender,
        notification_routes,
        notification_routes_sender,
        plugins,
        plugins_sender,
        terminal,
        appearance,
        assistant_reading,
        workshop_reading,
        readers: ReaderWatches {
            files: files_reader,
            workshop_vault: workshop_vault_reader,
            sidebar_viewer: sidebar_viewer_reader,
        },
        peer_connectivity: peer_connectivity_receiver,
        _keybinding_overrides: keybinding_overrides,
        _shell_state: shell_state,
        appearance_sender,
        assistant_reading_sender,
        workshop_reading_sender,
        files_reader_sender,
        workshop_vault_reader_sender,
        sidebar_viewer_reader_sender,
        keybinding_sender,
        shell_state_sender,
        peer_connectivity_sender: peer_connectivity,
    })
}

pub async fn load_config(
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
    watches.assistant_reading_sender.send_replace(
        load_assistant_reading_section(&app.harness_connection().bus_requests, ReadingScope::Primary).await?,
    );
    watches.workshop_reading_sender.send_replace(
        load_section::<SidebarReadingSettings>(app, ReadingScope::Sidebar.section())
            .await?
            .0,
    );
    for (scope, sender) in [
        (ReaderScope::Files, &watches.files_reader_sender),
        (ReaderScope::WorkshopVault, &watches.workshop_vault_reader_sender),
        (ReaderScope::SidebarViewer, &watches.sidebar_viewer_reader_sender),
    ] {
        sender.send_replace(load_section::<ReaderSettings>(app, scope.section()).await?);
    }
    watches
        .keybinding_sender
        .send_replace(load_keybinding_section(app).await?);
    watches
        .shell_state_sender
        .send_replace(load_section::<ShellStateSettings>(app, SHELL_STATE_SECTION).await?);
    watches
        .notification_routes_sender
        .send_replace(load_section::<NotificationRouteSettings>(app, NOTIFICATIONS_SECTION).await?);
    watches
        .plugins_sender
        .send_replace(load_section::<PluginSettings>(app, PLUGIN_SECTION).await?);
    watches
        .machine_names_sender
        .send_replace(load_section::<MachineNameSettings>(app, MACHINE_NAMES_SECTION).await?);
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

async fn load_assistant_reading_section(
    context: &BusRpcContext,
    scope: ReadingScope,
) -> Result<AssistantReadingSettings, ConfigError> {
    load_assistant_reading_with(|| async {
        Ok(dispatch_get_config_section(
            context,
            GetConfigSectionInput {
                section: scope.section().to_owned(),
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
    save_reading_settings(context, ReadingScope::Primary, settings).await
}

pub(crate) async fn save_reading_settings(
    context: &BusRpcContext,
    scope: ReadingScope,
    settings: &AssistantReadingSettings,
) -> Result<(), ConfigError> {
    save_assistant_reading_with(settings, |value| async {
        dispatch_save_config_section(
            context,
            SaveConfigSectionInput {
                section: scope.section().to_owned(),
                value,
            },
        )
        .await?;
        Ok(())
    })
    .await
}

/// Saves one reader's settings without changing the other readers.
pub(crate) async fn save_reader_settings(
    context: &BusRpcContext,
    scope: ReaderScope,
    settings: &ReaderSettings,
) -> Result<(), ConfigError> {
    let mut settings = settings.clone();
    settings.content_width_percent = settings.content_width_percent.clamp(5, 100);
    dispatch_save_config_section(
        context,
        SaveConfigSectionInput {
            section: scope.section().to_owned(),
            value: serde_json::to_value(settings)?,
        },
    )
    .await?;
    Ok(())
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
        ReaderScope, ReaderSettings, ShellStateSettings, TerminalSettings, TicketId, Workspace,
        load_assistant_reading_with, publish_registered_change, reset_legacy_keybinding_settings,
        save_assistant_reading_with, update_keybinding_settings,
    };

    #[test]
    fn ticket_files_modes_preserve_saved_names_and_default() {
        use super::FilesViewMode;

        for (name, mode) in [
            ("Overview", FilesViewMode::Overview),
            ("Tree", FilesViewMode::Tree),
            ("Feedback", FilesViewMode::Feedback),
        ] {
            assert_eq!(serde_json::from_value::<FilesViewMode>(name.into()).unwrap(), mode);
            assert_eq!(serde_json::to_value(mode).unwrap(), name);
        }
        assert_eq!(
            serde_json::from_value::<FilesViewMode>("Map".into()).unwrap(),
            FilesViewMode::Overview
        );
        assert_eq!(super::TicketFilesState::default().mode, FilesViewMode::Overview);
        assert!(
            super::TicketFilesSettings::default()
                .tickets
                .get("unknown")
                .is_none()
        );
    }

    #[test]
    fn ticket_files_evicts_oldest_and_refreshes_written_entry() {
        let mut settings = super::TicketFilesSettings::default();
        let state = super::TicketFilesState {
            mode: super::FilesViewMode::Tree,
            ..Default::default()
        };
        for index in 0..super::TICKET_FILES_LIMIT {
            settings.save(&index.to_string(), state.clone(), index as u64);
        }
        settings.save("0", state.clone(), 0);
        settings.save("new", state, 0);
        assert_eq!(settings.tickets.len(), super::TICKET_FILES_LIMIT);
        assert!(!settings.tickets.contains_key("1"));
        assert!(settings.tickets.contains_key("0"));
        assert!(settings.tickets.contains_key("new"));
    }

    #[test]
    fn ticket_files_default_removes_entry() {
        let mut settings = super::TicketFilesSettings::default();
        let state = super::TicketFilesState {
            mode: super::FilesViewMode::Tree,
            ..Default::default()
        };
        settings.save("ticket", state, 1);
        settings.save("ticket", super::TicketFilesState::default(), 2);
        assert!(!settings.tickets.contains_key("ticket"));
    }

    #[test]
    fn reader_defaults_and_partial_sections_are_backward_compatible() {
        let defaults: ReaderSettings = serde_json::from_str("{}").unwrap();
        assert!(defaults.show_line_numbers);
        assert!(!defaults.show_blame);
        assert_eq!(defaults.content_width_percent, 100);
        let partial: ReaderSettings = serde_json::from_str(r#"{"show_blame":true}"#).unwrap();
        assert!(partial.show_line_numbers);
        assert!(partial.show_blame);
        assert_eq!(partial.content_width_percent, 100);
        for (value, expected) in [(0, 5), (75, 75), (999, 100)] {
            let settings: ReaderSettings =
                serde_json::from_value(serde_json::json!({"content_width_percent": value})).unwrap();
            assert_eq!(settings.content_width_percent, expected);
        }
    }

    #[test]
    fn reader_scopes_have_independent_sections() {
        assert_ne!(ReaderScope::Files.section(), ReaderScope::WorkshopVault.section());
        assert_ne!(ReaderScope::Files.section(), ReaderScope::SidebarViewer.section());
        assert_ne!(
            ReaderScope::WorkshopVault.section(),
            ReaderScope::SidebarViewer.section()
        );
    }

    #[test]
    fn terminal_chrome_defaults_and_round_trips() {
        let settings: TerminalSettings = serde_json::from_str("{\"shell\":\"sh\"}").unwrap();
        assert!(settings.show_status_bar);
        assert!(settings.allow_menu_flyover);
        let disabled = TerminalSettings {
            show_status_bar: false,
            allow_menu_flyover: false,
            ..settings
        };
        let restored: TerminalSettings = serde_json::from_value(serde_json::to_value(&disabled).unwrap()).unwrap();
        assert_eq!(restored, disabled);

        let stored: TerminalSettings = serde_json::from_str(r#"{"allow_my_day_flyover":false}"#).unwrap();
        let serialized = serde_json::to_value(stored).unwrap();
        assert!(serialized.get("allow_my_day_flyover").is_none());
        assert!(serde_json::from_str::<TerminalSettings>(r#"{"unrelated":true}"#).is_err());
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
                ..AssistantReadingSettings::default()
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
            ..AssistantReadingSettings::default()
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
