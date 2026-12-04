//! The Chat pickers: the provider options, modes, agents and commands a conversation offers,
//! and the taps that choose among them.

use std::{ops::Range, sync::Arc};

use corv::DiscussSessionId;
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
                let builtins = hades::utils::agents::library();
                let mut choices = values(self.option(kind));
                choices.retain(|(id, ..)| {
                    !builtins
                        .agents_for()
                        .any(|agent| agent.id.as_ref() == id.as_str())
                });
                if choices.is_empty() {
                    return choices;
                }
                let teams = self
                    .teams
                    .iter()
                    .flat_map(|catalog| &catalog.entries)
                    .filter(|team| team.definition_kind == "custom")
                    .map(|team| (&team.leader_id, team.name.as_ref().unwrap_or(&team.leader_id)));
                for (id, name) in teams {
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
