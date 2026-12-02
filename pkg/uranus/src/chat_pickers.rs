//! The Chat pickers: the provider options, modes, agents and commands a conversation offers,
//! and the taps that choose among them.

use std::sync::Arc;

use corv::DiscussSessionId;
use hermes::Store;
use slint::{ComponentHandle, Weak};

use crate::shell::{Interaction, SCREENS, chat, host_store};
use crate::store;
use crate::{ChatPickerKind, MobileApp};

/// The provider options and lists behind the pickers, as the store holds them.
pub(crate) struct Pickers {
    pub(crate) options: Option<Arc<corv::ConfigOptionsOutput>>,
    pub(crate) modes: Option<Arc<store::SessionModes>>,
    teams: Option<Arc<store::TeamCatalog>>,
    agents: Option<Arc<store::CustomAgents>>,
}

impl Pickers {
    pub(crate) fn held(store: Option<&Store>, session: DiscussSessionId) -> Self {
        Self {
            options: store.and_then(|store| store::config_options(session).held(store)),
            modes: store.and_then(|store| store::session_modes(session).held(store)),
            teams: store.and_then(|store| store::team_catalog().held(store)),
            agents: store.and_then(|store| store::custom_agents().held(store)),
        }
    }

    /// The provider option that selects the agent or the model.
    pub(crate) fn option(&self, kind: ChatPickerKind) -> Option<&corv::DiscussConfigOption> {
        let output = self.options.as_ref()?;
        output.options.iter().find(|option| match kind {
            ChatPickerKind::Agent => output.agent_config_option_id.as_ref() == Some(&option.id),
            ChatPickerKind::Model => option.category == "model" || option.id == "model",
            _ => false,
        })
    }

    /// The provider options the Config picker offers: neither the agent's nor the model's.
    pub(crate) fn configs(&self) -> impl Iterator<Item = &corv::DiscussConfigOption> {
        let agent = self.option(ChatPickerKind::Agent).map(|option| &option.id);
        self.options
            .iter()
            .flat_map(|output| &output.options)
            .filter(move |option| option.category != "model" && option.id != "model" && Some(&option.id) != agent)
    }

    /// One picker's choices: ID, label and detail.
    pub(crate) fn choices(
        &self,
        kind: ChatPickerKind,
        commands: &[(String, Option<String>)],
    ) -> Vec<(String, String, String)> {
        let values = |option: Option<&corv::DiscussConfigOption>| {
            option
                .into_iter()
                .flat_map(|option| &option.options)
                .map(|value| (value.value.clone(), value.label.clone(), String::new()))
                .collect::<Vec<_>>()
        };
        match kind {
            ChatPickerKind::Agent => {
                let mut choices = values(self.option(kind));
                let teams = self
                    .teams
                    .iter()
                    .flat_map(|catalog| &catalog.entries)
                    .filter(|team| team.definition_kind == "custom")
                    .map(|team| (&team.leader_id, team.name.as_ref().unwrap_or(&team.leader_id)));
                let agents = self
                    .agents
                    .iter()
                    .flat_map(|agents| &agents.entries)
                    .map(|agent| (&agent.id, &agent.name));
                for (id, name) in teams.chain(agents) {
                    if !choices.iter().any(|(held, ..)| held == id) {
                        choices.push((id.clone(), name.clone(), String::new()));
                    }
                }
                choices
            }
            ChatPickerKind::Model => values(self.option(kind)),
            ChatPickerKind::Command => commands
                .iter()
                .map(|(name, description)| (name.clone(), name.clone(), description.clone().unwrap_or_default()))
                .collect(),
            ChatPickerKind::Mode => self
                .modes
                .iter()
                .flat_map(|modes| &modes.modes)
                .flat_map(|modes| &modes.available)
                .map(|mode| {
                    (
                        mode.id.clone(),
                        mode.name.clone(),
                        mode.description.clone().unwrap_or_default(),
                    )
                })
                .collect(),
            _ => Vec::new(),
        }
    }
}

impl Interaction {
    pub(crate) fn bind_chat_pickers(&self, app: &MobileApp) {
        let weak = app.as_weak();
        app.on_chat_picker_opened(move |kind| {
            if let Some(app) = weak.upgrade() {
                SCREENS.with(|screens| screens.borrow_mut().set_picker_kind(&app, kind));
            }
        });
        let weak = app.as_weak();
        app.on_chat_picker_search(move |_, search| {
            if let Some(app) = weak.upgrade() {
                SCREENS.with(|screens| {
                    screens
                        .borrow_mut()
                        .set_picker_search(&app, search.as_str())
                });
            }
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_chat_picker_selected(move |kind, id| {
            let held = host_store();
            let Some(pickers) = chat(|open| Pickers::held(held.as_ref(), open.session)) else {
                return;
            };
            let value = id.to_string();
            if kind == ChatPickerKind::Mode {
                let offered = pickers
                    .modes
                    .iter()
                    .flat_map(|modes| &modes.modes)
                    .flat_map(|modes| &modes.available)
                    .any(|mode| mode.id == value);
                if offered {
                    this.discuss(&weak, "setSessionMode", |discuss_session_id| {
                        corv::SetSessionModeInput {
                            discuss_session_id,
                            mode_id: value,
                        }
                    });
                }
            } else if let Some(option) = pickers
                .option(kind)
                .filter(|option| option.options.iter().any(|offered| offered.value == value))
            {
                this.set_config_option(&weak, option.id.clone(), value);
            }
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_chat_config_selected(move |option_id, value_id| {
            let held = host_store();
            let Some(pickers) = chat(|open| Pickers::held(held.as_ref(), open.session)) else {
                return;
            };
            let mut options = pickers
                .configs()
                .filter(|option| option.id == option_id.as_str());
            let offered = options.next().is_some_and(|option| {
                option
                    .options
                    .iter()
                    .any(|value| value.value == value_id.as_str())
            });
            if offered && options.next().is_none() {
                this.set_config_option(&weak, option_id.to_string(), value_id.to_string());
            }
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_chat_picker_retry(move |_| {
            if let Some(app) = weak.upgrade() {
                this.refresh_chat(app.get_current_chat_tab());
            }
        });
    }

    fn set_config_option(&self, app: &Weak<MobileApp>, config_id: String, value: String) {
        self.discuss(app, "setConfigOption", |discuss_session_id| {
            corv::SetConfigOptionInput {
                discuss_session_id,
                config_id,
                value,
            }
        });
    }
}
