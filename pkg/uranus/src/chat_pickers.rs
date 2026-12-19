//! The Chat pickers: the provider options, modes, agents and commands a conversation offers,
//! and the taps that choose among them.

use std::{ops::Range, sync::Arc};

use corv::DiscussSessionId;
use hermes::plugins::SessionPlugins;
use hermes::{Store, UserUnit};
use slint::{ComponentHandle, Weak};

use crate::shell::{Interaction, SCREENS, chat, host_store};
use crate::store;
use crate::{ChatPickerKind, MobileApp};

fn mention_range(draft: &str, caret: i32) -> Option<Range<usize>> {
    let caret = usize::try_from(caret).ok()?;
    let before = draft.get(..caret)?;
    let start = before.rfind(char::is_whitespace).map_or(0, |index| {
        index + before[index..].chars().next().map_or(0, char::len_utf8)
    });
    before[start..].starts_with('@').then_some(start..caret)
}

/// The provider options and lists behind the pickers, as the store holds them.
pub(crate) struct Pickers {
    pub(crate) options: Option<Arc<corv::ConfigOptionsOutput>>,
    pub(crate) modes: Option<Arc<store::SessionModes>>,
    teams: Option<Arc<store::TeamCatalog>>,
}

impl Pickers {
    pub(crate) fn held(store: Option<&Store>, session: DiscussSessionId) -> Self {
        Self {
            options: store.and_then(|store| store::config_options(session).held(store)),
            modes: store.and_then(|store| store::session_modes(session).held(store)),
            teams: store.and_then(|store| store::team_catalog().held(store)),
        }
    }

    /// The provider option that selects the agent or the model.
    pub(crate) fn option(&self, kind: ChatPickerKind) -> Option<&corv::DiscussConfigOption> {
        let output = self.options.as_ref()?;
        output.options.iter().find(|option| match kind {
            ChatPickerKind::Agent => output.agent_config_option_id.as_ref() == Some(&option.id),
            ChatPickerKind::Model => option.category == "model" || option.id == "model",
            ChatPickerKind::Mode => {
                output.agent_config_option_id.as_ref() != Some(&option.id)
                    && (option.category == "mode" || option.id == "mode")
            }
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

    pub(crate) fn effort(&self) -> Option<&corv::DiscussConfigOption> {
        ["thought_level", "model_config", "effort"]
            .into_iter()
            .find_map(|key| {
                self.configs()
                    .find(|option| option.category == key || option.id == key)
            })
    }

    fn custom_team_leaders(&self) -> impl Iterator<Item = (&String, &String)> {
        self.teams
            .iter()
            .flat_map(|catalog| &catalog.entries)
            .filter(|team| team.definition_kind == "custom")
            .map(|team| (&team.leader_id, team.name.as_ref().unwrap_or(&team.leader_id)))
    }

    fn config_selection(&self, kind: ChatPickerKind, value: &str) -> Option<&str> {
        let option = self.option(kind)?;
        let advertised = option.options.iter().any(|offered| offered.value == value);
        let team = kind == ChatPickerKind::Agent && self.custom_team_leaders().any(|(id, _)| id == value);
        (advertised || team).then_some(option.id.as_str())
    }

    pub(crate) fn mode_label(&self) -> Option<&str> {
        if let Some(option) = self.option(ChatPickerKind::Mode) {
            return Some(
                option
                    .options
                    .iter()
                    .find(|choice| choice.value == option.value)
                    .map_or(option.value.as_str(), |choice| choice.label.as_str()),
            );
        }
        let modes = self.modes.as_ref()?.modes.as_ref()?;
        Some(
            modes
                .available
                .iter()
                .find(|mode| mode.id == modes.current_mode_id)
                .map_or(modes.current_mode_id.as_str(), |mode| mode.name.as_str()),
        )
    }

    pub(crate) fn has_mode_choices(&self) -> bool {
        self.option(ChatPickerKind::Mode).map_or_else(
            || {
                self.modes
                    .as_ref()
                    .and_then(|output| output.modes.as_ref())
                    .is_some_and(|modes| !modes.available.is_empty())
            },
            |option| !option.options.is_empty(),
        )
    }

    /// One picker's choices: ID, label and detail.
    pub(crate) fn choices(
        &self,
        kind: ChatPickerKind,
        commands: &[(String, Option<String>)],
        plugins: Option<&SessionPlugins>,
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
                let builtins = hades::utils::agents::library();
                let mut choices = values(self.option(kind));
                choices.retain(|(id, ..)| {
                    !builtins
                        .agents_for()
                        .any(|agent| agent.id.as_ref() == id.as_str())
                });
                if self.option(kind).is_none() {
                    return choices;
                }
                for (id, name) in self.custom_team_leaders() {
                    if !choices.iter().any(|(held, ..)| held == id) {
                        choices.push((id.clone(), name.clone(), String::new()));
                    }
                }
                choices
            }
            ChatPickerKind::Model => values(self.option(kind)),
            ChatPickerKind::Command => command_choices(commands, plugins),
            ChatPickerKind::Mode if self.option(kind).is_some() => values(self.option(kind)),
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

fn command_choices(
    commands: &[(String, Option<String>)],
    plugins: Option<&SessionPlugins>,
) -> Vec<(String, String, String)> {
    let mut rows: Vec<_> = commands
        .iter()
        .filter(|(name, _)| !plugins.is_some_and(|p| p.winners.iter().any(|w| w.harness_command == *name)))
        .map(|(name, description)| (name.clone(), name.clone(), description.clone().unwrap_or_default()))
        .collect();
    if let Some(plugins) = plugins {
        for winner in &plugins.winners {
            if let Some(entry) = plugins
                .commands
                .iter()
                .find(|entry| entry.plugin_id == winner.plugin_id && entry.command.id == winner.command_id)
            {
                rows.push((
                    winner.harness_command.clone(),
                    winner.harness_command.clone(),
                    entry.command.label.clone(),
                ));
            }
        }
        for entry in &plugins.commands {
            let name = entry
                .command
                .slash
                .strip_prefix('/')
                .unwrap_or(&entry.command.slash);
            if !plugins
                .winners
                .iter()
                .any(|winner| winner.harness_command == name)
            {
                rows.push((name.to_owned(), name.to_owned(), entry.command.label.clone()));
            }
        }
    }
    rows
}

impl Interaction {
    pub(crate) fn bind_chat_pickers(&self, app: &MobileApp) {
        app.on_chat_mention_query(|draft, caret| {
            mention_range(&draft, caret).map_or_else(Default::default, |range| draft.as_str()[range].into())
        });
        app.on_chat_mention_edit(|draft, caret, value| {
            let Some(range) = mention_range(&draft, caret) else {
                return crate::MentionEdit { draft, caret };
            };
            let end = range.start + value.len();
            let mut draft = draft.to_string();
            draft.replace_range(range, &value);
            crate::MentionEdit {
                draft: draft.into(),
                caret: i32::try_from(end).unwrap_or(i32::MAX),
            }
        });
        app.on_chat_slash_query(|draft| {
            let draft = draft.trim_start();
            if draft.starts_with('/') && !draft.contains(char::is_whitespace) {
                draft.into()
            } else {
                Default::default()
            }
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_chat_picker_opened(move |kind| {
            if let Some(app) = weak.upgrade() {
                let target = SCREENS.with(|screens| {
                    let mut screens = screens.borrow_mut();
                    screens.set_picker_kind(&app, kind);
                    let open = screens.chat.open.as_ref()?;
                    (kind == ChatPickerKind::Mention).then(|| {
                        (
                            open.session,
                            open.instance,
                            open.project.clone(),
                            open.ticket.clone(),
                            open.stage,
                            screens.chat.picker_generation,
                        )
                    })
                });
                if kind == ChatPickerKind::Mention {
                    this.refresh_chat(1);
                }
                if let (Some((session, instance, project, ticket, stage, generation)), Some(client)) =
                    (target, this.client())
                {
                    let weak = app.as_weak();
                    this.runtime.spawn(async move {
                        let files = file_lane(
                            client
                                .list_chat_files(session, (!project.is_empty()).then_some(project), ticket, stage)
                                .await,
                        );
                        let _ = weak.upgrade_in_event_loop(move |app| {
                            SCREENS.with(|screens| {
                                let mut screens = screens.borrow_mut();
                                if accepts_files(&screens.chat, session, instance, generation) {
                                    screens.chat.picker_files = files;
                                    screens.reshow(&app);
                                }
                            });
                        });
                    });
                }
            }
        });
        let weak = app.as_weak();
        app.on_chat_picker_search(move |kind, search| {
            if let Some(app) = weak.upgrade() {
                let search = if kind == ChatPickerKind::Command {
                    search.trim_start_matches('/')
                } else if kind == ChatPickerKind::Mention {
                    search.strip_prefix('@').unwrap_or(search.as_str())
                } else {
                    search.as_str()
                };
                SCREENS.with(|screens| screens.borrow_mut().set_picker_search(&app, search));
            }
        });
        let (this, weak) = (self.clone(), app.as_weak());
        app.on_chat_picker_selected(move |kind, id| {
            let held = host_store();
            let Some(pickers) = chat(|open| Pickers::held(held.as_ref(), open.session)) else {
                return;
            };
            let value = id.to_string();
            if let Some(option_id) = pickers.config_selection(kind, &value) {
                this.set_config_option(&weak, option_id.to_owned(), value);
            } else if kind == ChatPickerKind::Mode && pickers.option(kind).is_none() {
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
        app.on_chat_picker_retry(move |kind| {
            if let Some(app) = weak.upgrade() {
                if kind == ChatPickerKind::Command {
                    if let Some(store) = host_store() {
                        store.refresh_user(UserUnit::SavedResponses);
                    }
                } else {
                    this.refresh_chat(app.get_current_chat_tab());
                }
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

fn accepts_files(chat: &crate::chat::Chat, session: DiscussSessionId, instance: uuid::Uuid, generation: u64) -> bool {
    chat.picker_kind == ChatPickerKind::Mention
        && chat.picker_generation == generation
        && chat
            .open
            .as_ref()
            .is_some_and(|open| open.session == session && open.instance == instance)
}

fn file_lane<E>(result: Result<hermes::ChatWorkspaceFiles, E>) -> hermes::ChatWorkspaceFiles {
    result.unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::{Chat, OpenChat};
    use hermes::plugins::{ClaimWinner, CommandDescriptor, PluginCommand};

    #[test]
    fn commands_use_typed_winner_and_keep_unclaimed_entries() {
        let command = |plugin: &str, id: &str, slash: &str, label: &str| PluginCommand {
            plugin_id: plugin.into(),
            command: CommandDescriptor {
                id: id.into(),
                slash: slash.into(),
                label: label.into(),
                choice: None,
                icon_color: None,
            },
        };
        let plugins = SessionPlugins {
            commands: vec![
                command("loser", "a", "/captured", "Loser"),
                command("winner", "b", "/own", "Winner"),
            ],
            winners: vec![ClaimWinner {
                harness_command: "captured".into(),
                plugin_id: "winner".into(),
                command_id: "b".into(),
            }],
            ..Default::default()
        };
        let harness = vec![("captured".into(), Some("Original".into())), ("other".into(), None)];
        assert_eq!(
            command_choices(&harness, Some(&plugins)),
            vec![
                ("other".into(), "other".into(), String::new()),
                ("captured".into(), "captured".into(), "Winner".into()),
                ("own".into(), "own".into(), "Winner".into()),
            ]
        );
        assert_eq!(command_choices(&harness, None).len(), 2);
    }

    #[test]
    fn custom_leader_visible_in_picker_can_be_selected() {
        let pickers = Pickers {
            options: Some(Arc::new(corv::ConfigOptionsOutput {
                agent_config_option_id: Some("agent".into()),
                options: vec![corv::DiscussConfigOption {
                    id: "agent".into(),
                    name: "Agent".into(),
                    category: "mode".into(),
                    value: "build".into(),
                    options: Vec::new(),
                }],
            })),
            modes: None,
            teams: Some(Arc::new(store::TeamCatalog {
                entries: vec![store::CatalogTeam {
                    leader_id: "reviewer".into(),
                    name: Some("Reviewer".into()),
                    definition_kind: "custom".into(),
                }],
            })),
        };
        assert_eq!(pickers.choices(ChatPickerKind::Agent, &[], None)[0].0, "reviewer");
        assert_eq!(
            pickers.config_selection(ChatPickerKind::Agent, "reviewer"),
            Some("agent")
        );
        assert_eq!(pickers.config_selection(ChatPickerKind::Agent, "unknown"), None);
        assert!(!pickers.has_mode_choices());
    }

    #[test]
    fn reply_is_fenced_by_open_instance_and_kind() {
        let session = DiscussSessionId::new();
        let mut state = Chat::default();
        state.open = Some(OpenChat::new(session, String::new(), None, None));
        state.picker_kind = ChatPickerKind::Mention;
        state.picker_generation = 4;
        let instance = state.open.as_ref().unwrap().instance;
        assert!(accepts_files(&state, session, instance, 4));
        assert!(!accepts_files(&state, session, instance, 3));
        state.picker_kind = ChatPickerKind::Command;
        assert!(!accepts_files(&state, session, instance, 4));
        state.picker_kind = ChatPickerKind::Mention;
        state.open = Some(OpenChat::new(session, String::new(), None, None));
        assert!(!accepts_files(&state, session, instance, 4));
    }

    #[test]
    fn failed_and_empty_lanes_are_empty_and_partial_results_survive() {
        let failed = file_lane::<()>(Err(()));
        assert!(failed.paths.is_empty());
        assert!(!failed.truncated);
        let empty = file_lane::<()>(Ok(Default::default()));
        assert!(empty.paths.is_empty());
        let partial = file_lane::<()>(Ok(hermes::ChatWorkspaceFiles {
            paths: vec!["src/a.rs".into()],
            truncated: true,
        }));
        assert_eq!(partial.paths.len(), 1);
        assert!(partial.truncated);
    }
}
