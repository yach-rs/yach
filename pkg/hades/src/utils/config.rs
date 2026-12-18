//! Backend-owned Config sections for chat, Continue in, record retention, and execution workspaces.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use aves::bus::BusRpcContext;
use aves::config::{
    ConfigError, GetConfigSectionInput, SaveConfigSectionInput, dispatch_get_config_section,
    dispatch_save_config_section,
};
use corv::{DebateRoomId, DiscussSessionId};

use crate::utils::error::YachError;

pub const CONTINUE_IN_SECTION: &str = "continue_in";
pub const CHAT_PROVIDER_SECTION: &str = "chat_provider";
pub const PLUGIN_SECTION: &str = "plugins";
pub const RECORD_RETENTION_SECTION: &str = "record_retention";
pub const EXECUTION_WORKSPACE_SECTION: &str = "execution_workspace";
static CHAT_PROVIDER_WRITE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// One explicitly registered machine-local plugin executable.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct PluginRegistration {
    pub id: String,
    pub path: String,
    pub enabled: bool,
}

/// Plugin registrations in user-defined precedence order.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct PluginSettings {
    pub plugins: Vec<PluginRegistration>,
}

/// Loads the ordered plugin registrations without masking Config errors.
pub async fn load_plugin_settings(context: &BusRpcContext) -> Result<PluginSettings, ConfigError> {
    let result = dispatch_get_config_section(
        context,
        GetConfigSectionInput {
            section: PLUGIN_SECTION.to_owned(),
        },
    )
    .await?;
    Ok(serde_json::from_value(result.value)?)
}

/// Saves the ordered plugin registrations.
pub async fn save_plugin_settings(context: &BusRpcContext, settings: &PluginSettings) -> Result<(), ConfigError> {
    dispatch_save_config_section(
        context,
        SaveConfigSectionInput {
            section: PLUGIN_SECTION.to_owned(),
            value: serde_json::to_value(settings)?,
        },
    )
    .await?;
    Ok(())
}

/// Managed execution workspace parent; unset uses the data directory's default.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ExecutionWorkspaceSettings {
    pub parent: Option<PathBuf>,
}

/// Loads the managed execution workspace preference without masking Config errors.
pub async fn load_execution_workspace_settings(
    context: &BusRpcContext,
) -> Result<ExecutionWorkspaceSettings, ConfigError> {
    let result = dispatch_get_config_section(
        context,
        GetConfigSectionInput {
            section: EXECUTION_WORKSPACE_SECTION.to_owned(),
        },
    )
    .await?;
    Ok(serde_json::from_value(result.value)?)
}

/// Saves the managed execution workspace preference for the next boot.
pub async fn save_execution_workspace_settings(
    context: &BusRpcContext,
    settings: &ExecutionWorkspaceSettings,
) -> Result<(), ConfigError> {
    dispatch_save_config_section(
        context,
        SaveConfigSectionInput {
            section: EXECUTION_WORKSPACE_SECTION.to_owned(),
            value: serde_json::to_value(settings)?,
        },
    )
    .await?;
    Ok(())
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ChatProviderSettings {
    last_used: Option<String>,
    /// Per provider, the folder its sessions save images in; chat shows images from there as thumbnails.
    provider_image_dirs: BTreeMap<String, PathBuf>,
    pub open_tabs: Vec<DiscussSessionId>,
    /// Open debate room tabs, independent of the Discuss session inventory.
    #[serde(default)]
    pub debate_tabs: Vec<DebateRoomId>,
    /// The selected room, separate from the last selected conversation.
    pub selected_debate: Option<DebateRoomId>,
    /// Rooms created by the user through supervised debate setup.
    #[serde(default)]
    pub supervised_debates: Vec<DebateRoomId>,
    /// Retired tab pinning: an older saved value is read and dropped on the next write.
    #[serde(rename = "pinned_tabs", skip_serializing)]
    retired_pinned_tabs: serde::de::IgnoredAny,
    pub selected_tab: Option<DiscussSessionId>,
    pub provider_agents: BTreeMap<String, String>,
    pub session_agents: HashMap<DiscussSessionId, String>,
    pub provider_model_efforts: BTreeMap<String, BTreeMap<String, BTreeMap<String, String>>>,
    /// Per provider, the model each agent or team leader last ran on.
    pub provider_agent_models: BTreeMap<String, BTreeMap<String, String>>,
}

pub async fn load_chat_provider_settings(context: &BusRpcContext) -> Result<ChatProviderSettings, ConfigError> {
    let result = dispatch_get_config_section(
        context,
        GetConfigSectionInput {
            section: CHAT_PROVIDER_SECTION.to_owned(),
        },
    )
    .await?;
    let settings: ChatProviderSettings = serde_json::from_value(result.value)?;
    settings.validate_tabs()?;
    Ok(settings)
}

impl ChatProviderSettings {
    /// Opens a room without treating its identity as a Discuss session.
    pub fn open_debate_tab(&mut self, id: DebateRoomId) {
        if !self.debate_tabs.contains(&id) {
            self.debate_tabs.push(id);
        }
        self.selected_debate = Some(id);
    }

    /// Hides a room tab without changing its provenance or the room itself.
    pub fn close_debate_tab(&mut self, id: DebateRoomId) {
        self.debate_tabs.retain(|open| *open != id);
        if self.selected_debate == Some(id) {
            self.selected_debate = None;
        }
    }

    /// Records a room created by supervised setup, preserving existing provenance.
    pub fn record_supervised_debate(&mut self, id: DebateRoomId) {
        if !self.supervised_debates.contains(&id) {
            self.supervised_debates.push(id);
        }
    }

    fn validate_tabs(&self) -> Result<(), ConfigError> {
        let duplicate = |ids: &[DiscussSessionId]| {
            ids.iter()
                .enumerate()
                .any(|(index, id)| ids[..index].contains(id))
        };
        if duplicate(&self.open_tabs)
            || self
                .selected_tab
                .as_ref()
                .is_some_and(|id| !self.open_tabs.contains(id))
        {
            return Err(<serde_json::Error as serde::de::Error>::custom("invalid chat tab state").into());
        }
        Ok(())
    }

    /// Opens or selects a conversation without changing any other tab's order.
    pub fn open_tab(&mut self, id: DiscussSessionId) {
        self.selected_debate = None;
        if !self.open_tabs.contains(&id) {
            let index = self
                .selected_tab
                .as_ref()
                .and_then(|selected| self.open_tabs.iter().position(|tab| tab == selected))
                .map_or(0, |index| index + 1);
            self.open_tabs.insert(index, id);
        }
        self.selected_tab = Some(id);
    }

    /// Hides a tab and selects its right, then left neighbor when necessary.
    pub fn close_tab(&mut self, id: &DiscussSessionId) {
        if let Some(index) = self.open_tabs.iter().position(|tab| tab == id) {
            self.open_tabs.remove(index);
            if self.selected_tab.as_ref() == Some(id) {
                self.selected_tab = self
                    .open_tabs
                    .get(index)
                    .or_else(|| index.checked_sub(1).and_then(|i| self.open_tabs.get(i)))
                    .copied();
            }
        }
    }

    /// Moves a tab before another tab.
    pub fn reorder_tab(&mut self, id: &DiscussSessionId, before: &DiscussSessionId) {
        if id == before {
            return;
        }
        if let (Some(from), Some(_)) = (
            self.open_tabs.iter().position(|tab| tab == id),
            self.open_tabs.iter().position(|tab| tab == before),
        ) {
            let tab = self.open_tabs.remove(from);
            if let Some(to) = self.open_tabs.iter().position(|tab| tab == before) {
                self.open_tabs.insert(to, tab);
            }
        }
    }
}

/// Writes only the tab working set, preserving independently updated provider memories.
/// Tabs whose session is not in `existing` are dropped; the caller supplies the sessions it holds.
pub async fn save_chat_tabs(
    context: &BusRpcContext,
    settings: &ChatProviderSettings,
    existing: &HashSet<DiscussSessionId>,
) -> Result<(), YachError> {
    settings.validate_tabs()?;
    update_chat_provider_settings(context, async |current: &mut ChatProviderSettings| {
        let mut tabs = settings.clone();
        for id in settings
            .open_tabs
            .iter()
            .filter(|id| !existing.contains(id))
        {
            tabs.close_tab(id);
        }
        current.open_tabs = tabs.open_tabs;
        current.selected_tab = tabs.selected_tab;
        current.debate_tabs = tabs.debate_tabs;
        current.selected_debate = tabs.selected_debate;
        current.supervised_debates = tabs.supervised_debates;
        Ok::<(), YachError>(())
    })
    .await
}

/// Removes only settings owned by a successfully deleted conversation.
pub async fn remove_chat_session_settings(context: &BusRpcContext, id: DiscussSessionId) -> Result<(), ConfigError> {
    update_chat_provider_settings(context, async |settings: &mut ChatProviderSettings| {
        settings.session_agents.remove(&id);
        settings.close_tab(&id);
        Ok(())
    })
    .await
}

/// Records a successfully selected agent for a provider.
pub async fn save_provider_agent(
    context: &BusRpcContext,
    provider: &str,
    session: DiscussSessionId,
    agent: &str,
) -> Result<(), ConfigError> {
    update_chat_provider_settings(context, async |settings: &mut ChatProviderSettings| {
        settings
            .provider_agents
            .insert(provider.to_owned(), agent.to_owned());
        settings.session_agents.insert(session, agent.to_owned());
        Ok(())
    })
    .await
}

/// Records the model an agent or team leader was last switched to on a provider.
pub async fn save_provider_agent_model(
    context: &BusRpcContext,
    provider: &str,
    agent: &str,
    model: &str,
) -> Result<(), ConfigError> {
    update_chat_provider_settings(context, async |settings: &mut ChatProviderSettings| {
        settings
            .provider_agent_models
            .entry(provider.to_owned())
            .or_default()
            .insert(agent.to_owned(), model.to_owned());
        Ok(())
    })
    .await
}

/// Records a successfully selected model option for a provider and model.
pub async fn save_provider_model_effort(
    context: &BusRpcContext,
    provider: &str,
    model: &str,
    option: &str,
    value: &str,
) -> Result<(), ConfigError> {
    update_chat_provider_settings(context, async |settings: &mut ChatProviderSettings| {
        settings
            .provider_model_efforts
            .entry(provider.to_owned())
            .or_default()
            .entry(model.to_owned())
            .or_default()
            .insert(option.to_owned(), value.to_owned());
        Ok(())
    })
    .await
}

/// Reads, changes and writes the whole section so one setting never drops the others.
async fn update_chat_provider_settings<E>(
    context: &BusRpcContext,
    change: impl AsyncFnOnce(&mut ChatProviderSettings) -> Result<(), E>,
) -> Result<(), E>
where
    E: From<ConfigError>,
{
    let _guard = CHAT_PROVIDER_WRITE.lock().await;
    let mut settings = load_chat_provider_settings(context).await?;
    change(&mut settings).await?;
    dispatch_save_config_section(
        context,
        SaveConfigSectionInput {
            section: CHAT_PROVIDER_SECTION.to_owned(),
            value: serde_json::to_value(&settings).map_err(ConfigError::from)?,
        },
    )
    .await?;
    Ok(())
}

pub async fn load_last_chat_provider(context: &BusRpcContext) -> Result<Option<String>, ConfigError> {
    Ok(load_chat_provider_settings(context).await?.last_used)
}

pub async fn save_last_chat_provider(context: &BusRpcContext, provider: &str) -> Result<(), ConfigError> {
    update_chat_provider_settings(context, async |settings: &mut ChatProviderSettings| {
        settings.last_used = Some(provider.to_owned());
        Ok(())
    })
    .await
}

/// Every provider's image folder, keyed by provider name.
pub async fn load_provider_image_dirs(context: &BusRpcContext) -> Result<BTreeMap<String, PathBuf>, ConfigError> {
    Ok(load_chat_provider_settings(context)
        .await?
        .provider_image_dirs)
}

/// Sets or clears (`None`) one provider's image folder.
pub async fn save_provider_image_dir(
    context: &BusRpcContext,
    provider: &str,
    dir: Option<PathBuf>,
) -> Result<(), ConfigError> {
    update_chat_provider_settings(context, async |settings: &mut ChatProviderSettings| {
        match dir {
            Some(dir) => {
                settings
                    .provider_image_dirs
                    .insert(provider.to_owned(), dir);
            }
            None => {
                settings.provider_image_dirs.remove(provider);
            }
        }
        Ok(())
    })
    .await
}

/// The destination used by the primary Continue action.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ContinueTarget {
    #[default]
    Harness,
    Editor,
    Forge,
}

/// Editor arguments are stored as individual argv entries, never shell text.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ContinueSettings {
    pub target: ContinueTarget,
    pub editor_argv: Vec<String>,
}

pub async fn load_continue_settings(context: &BusRpcContext) -> Result<ContinueSettings, ConfigError> {
    let result = dispatch_get_config_section(
        context,
        GetConfigSectionInput {
            section: CONTINUE_IN_SECTION.to_owned(),
        },
    )
    .await?;
    Ok(serde_json::from_value(result.value)?)
}

pub async fn save_continue_settings(context: &BusRpcContext, settings: &ContinueSettings) -> Result<(), ConfigError> {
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
pub struct RecordRetentionSettings {
    pub discarded_record_retention_days: u32,
}

impl Default for RecordRetentionSettings {
    fn default() -> Self {
        Self {
            discarded_record_retention_days: 7,
        }
    }
}

pub async fn load_record_retention(context: &BusRpcContext) -> Result<RecordRetentionSettings, ConfigError> {
    let result = dispatch_get_config_section(
        context,
        GetConfigSectionInput {
            section: RECORD_RETENTION_SECTION.to_owned(),
        },
    )
    .await?;
    Ok(serde_json::from_value(result.value)?)
}

#[cfg(test)]
mod debate_tab_tests {
    use corv::DebateRoomId;

    use super::ChatProviderSettings;

    #[test]
    fn closing_a_room_tab_preserves_supervised_provenance_and_allows_reopening() {
        let room = DebateRoomId::new();
        let mut settings = ChatProviderSettings::default();
        settings.record_supervised_debate(room);
        settings.open_debate_tab(room);
        settings.open_debate_tab(room);
        settings.close_debate_tab(room);
        assert!(settings.debate_tabs.is_empty());
        assert_eq!(settings.supervised_debates, vec![room]);
        settings.open_debate_tab(room);
        assert_eq!(settings.debate_tabs, vec![room]);
    }

    #[test]
    fn old_settings_default_to_no_rooms_or_provenance() {
        let settings: ChatProviderSettings = serde_json::from_str("{}").unwrap();
        assert!(settings.debate_tabs.is_empty());
        assert!(settings.supervised_debates.is_empty());
        assert!(settings.selected_debate.is_none());
    }

    #[test]
    fn selected_room_round_trips_and_conversation_overrides_it() {
        let room = DebateRoomId::new();
        let mut settings = ChatProviderSettings::default();
        settings.open_debate_tab(room);
        let encoded = serde_json::to_string(&settings).unwrap();
        let mut restored: ChatProviderSettings = serde_json::from_str(&encoded).unwrap();
        assert_eq!(restored.selected_debate, Some(room));
        restored.open_tab(corv::DiscussSessionId::new());
        assert_eq!(restored.selected_debate, None);
        restored.open_debate_tab(room);
        restored.close_debate_tab(room);
        assert_eq!(restored.selected_debate, None);
    }
}
