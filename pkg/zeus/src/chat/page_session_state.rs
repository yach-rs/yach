use std::mem;

use corv::{DiscussSessionId, SetSessionModeInput, dispatch_set_session_mode};
use gpui::{AnyView, Context, Entity, Window, prelude::*};
use gpui_kit::component::select::{SearchableVec, SelectEvent, SelectState};
use hades::ticket::{ProjectId, TicketId};
use hermes::plugins::SessionPlugins;

use crate::chat::{
    composer::{Composer, ComposerEvent},
    page::{ChatPage, ComposerEntry, OptionSelect, RetainedOptions},
    transcript::TranscriptExpansion,
    view_model::{AdvertisedCommand, DispatchProjection, TranscriptItem, TranscriptProjection},
};
use crate::components::model_menu::OptionChoice;
use crate::labels::chat as labels;

impl ChatPage {
    pub(super) fn retain_session_state(&mut self, id: DiscussSessionId) {
        self.retained_options.insert(
            id,
            RetainedOptions {
                connection_generation: self.options_connection_generation.or_else(|| {
                    self.bridge
                        .session_snapshot(id)
                        .ok()
                        .flatten()
                        .map(|session| session.connection_generation)
                }),
                options: mem::take(&mut self.options),
                agent_config_option_id: self.agent_config_option_id.take(),
                option_selects: mem::take(&mut self.option_selects),
                options_generation: self.options_generation,
                options_session_id: self.options_session_id.take(),
                pending_session_agent: self.pending_session_agent.take(),
                session_agent_settings_ready: mem::take(&mut self.session_agent_settings_ready),
                action_error: self.action_error.take(),
                provider_save_failed: mem::take(&mut self.provider_save_failed),
            },
        );
    }

    pub(super) fn retained_generation_changed(&self, id: DiscussSessionId) -> bool {
        if self.history_requests.contains_key(&id) {
            return false;
        }
        let previous = self.restored_session_agents.get(&id).copied().or_else(|| {
            self.retained_options
                .get(&id)
                .and_then(|state| state.connection_generation)
        });
        previous.is_some_and(|generation| {
            self.bridge
                .session_snapshot(id)
                .ok()
                .flatten()
                .is_some_and(|session| session.connection_generation != generation)
        })
    }

    pub(super) fn bind_session_state(&mut self, id: DiscussSessionId) -> bool {
        let Some(state) = self.retained_options.remove(&id) else {
            return false;
        };
        self.options = state.options;
        self.agent_config_option_id = state.agent_config_option_id;
        self.option_selects = state.option_selects;
        self.options_generation = state.options_generation;
        self.options_connection_generation = state.connection_generation;
        self.options_session_id = state.options_session_id;
        self.pending_session_agent = state.pending_session_agent;
        self.session_agent_settings_ready = state.session_agent_settings_ready;
        self.action_error = state.action_error;
        self.provider_save_failed = state.provider_save_failed;
        true
    }

    /// Temporarily binds the owning session and restores the selected presentation before returning.
    pub(super) fn with_session_state(
        &mut self,
        id: DiscussSessionId,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Self, &mut Context<Self>),
    ) {
        if self.session_id == Some(id) {
            f(self, cx);
            return;
        }
        if !self.retained_options.contains_key(&id) {
            return;
        }
        let active = self.session_id;
        if let Some(active) = active {
            self.retain_session_state(active);
        }
        self.session_id = Some(id);
        self.bind_session_state(id);
        f(self, cx);
        self.retain_session_state(id);
        self.session_id = active;
        if let Some(active) = active {
            self.bind_session_state(active);
        }
    }

    fn response_context(&self, id: DiscussSessionId) -> (Option<TicketId>, Option<ProjectId>, Option<u32>) {
        let ticket = self.session_links.get(&id).map(|link| link.ticket());
        let project = ticket.map(|ticket| ticket.project_id.clone()).or_else(|| {
            self.project_links
                .get(&id)
                .map(|(project, _)| project.clone())
        });
        let stage = self.session_links.get(&id).and_then(|link| {
            link.here()
                .and_then(|index| link.ticket().entries.get(index))
                .map(|entry| entry.stage_number)
        });
        (ticket.map(|ticket| ticket.id.clone()), project, stage)
    }

    pub(super) fn refresh_composer_contexts(&self, cx: &mut Context<Self>) {
        for (id, entry) in &self.composers {
            let (ticket, project, stage) = self.response_context(*id);
            entry.view.update(cx, |composer, cx| {
                composer.set_response_context(ticket, project, stage, cx)
            });
        }
    }

    pub(super) fn ensure_composer(
        &mut self,
        id: DiscussSessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<Composer> {
        if let Some(entry) = self.composers.get(&id) {
            return entry.view.clone();
        }
        let mut plugin_changes = self.bridge.plugins().map(|plugins| plugins.subscribe());
        let commands = self.advertised_commands(id);
        let bridge = self.bridge.clone();
        let runtime = self.runtime.clone();
        let settings = self.surface.assistant_reading.clone();
        let model_menu: AnyView = self.model_menu.clone().into();
        let agent_menu: AnyView = self.agent_menu.clone().into();
        let workshop_domains = self.workshop_domains.clone();
        let (ticket, project, stage) = self.response_context(id);
        let restoring_agent = self
            .pending_session_agent
            .as_ref()
            .is_some_and(|(session, _)| *session == id);
        let restored_generation = self.restored_session_agents.get(&id).copied();
        let page = cx.weak_entity();
        let view = cx.new(|cx| {
            let mut composer = Composer::new(id, bridge, runtime, commands, settings, window, cx);
            if restoring_agent {
                composer.hold_agent_admission();
            } else if let Some(generation) = restored_generation {
                composer.admit_agent_generation(generation, cx);
            }
            composer.set_domains(workshop_domains, cx);
            composer.set_response_context(ticket, project, stage, cx);
            composer.set_recall_reader(move |cx| {
                page.upgrade()
                    .and_then(|page| {
                        page.read(cx)
                            .transcripts
                            .get(&id)
                            .map(TranscriptProjection::recall_history)
                    })
                    .unwrap_or_default()
            });
            composer.set_leading(vec![agent_menu, model_menu]);
            composer
        });
        let subscription = cx.subscribe(&view, move |this, _, event: &ComposerEvent, cx| match event {
            ComposerEvent::OpenPluginLayers(session, outcome) => {
                this.plugin_rail
                    .clear_command_error(*session, &outcome.plugin_id, &outcome.command_id);
                cx.emit(crate::chat::page::ChatPageEvent::OpenPluginLayers {
                    session: *session,
                    outcome: outcome.clone(),
                })
            }
            ComposerEvent::PluginCommandFailed(session, failure) => {
                this.plugin_rail.set_command_error(
                    *session,
                    failure.plugin_id.clone(),
                    failure.command_id.clone(),
                    failure.message.clone(),
                );
                cx.notify();
            }
            ComposerEvent::LoadTicketLink(ticket) => {
                let handler = Self::transcript_handler(cx.weak_entity(), id);
                let ticket = ticket.clone();
                cx.defer(move |cx| handler(crate::chat::transcript::TranscriptUiAction::LoadTicketLink(ticket), cx));
            }
            ComposerEvent::OpenYachLink(link) => {
                let handler = Self::transcript_handler(cx.weak_entity(), id);
                let link = link.clone();
                cx.defer(move |cx| handler(crate::chat::transcript::TranscriptUiAction::OpenYachLink(link), cx));
            }
            ComposerEvent::Expand(expansion) => {
                let owner = match expansion {
                    TranscriptExpansion::Table { session, .. }
                    | TranscriptExpansion::Image { session, .. }
                    | TranscriptExpansion::Diagram { session, .. } => *session,
                };
                this.surface.content_expansion(owner, expansion.clone(), cx);
            }
            ComposerEvent::RetireSession(session_id) => this.remove_session(*session_id, cx),
            ComposerEvent::Acknowledge(turn) => this.acknowledge_transcript(turn.clone(), cx),
            ComposerEvent::Timing(timing) => {
                this.transcripts
                    .entry(timing.session)
                    .or_default()
                    .record_timing(timing.clone());
                cx.notify();
            }
            ComposerEvent::TimingStart(start) => {
                this.sync_transcript(start.session);
                this.transcripts
                    .entry(start.session)
                    .or_default()
                    .record_start(start.clone());
                cx.notify();
            }
            ComposerEvent::TimingDiscard(session, generation, dispatch_id) => {
                if let Some(projection) = this.transcripts.get_mut(session) {
                    projection.discard_start(*generation, *dispatch_id);
                }
                cx.notify();
            }
            ComposerEvent::SaveResponse(identity, text) => this.open_response_save(identity.clone(), text.clone(), cx),
            ComposerEvent::Compact(compact) => {
                let compact = *compact;
                this.agent_menu.update(cx, |menu, cx| {
                    menu.compact = compact;
                    cx.notify();
                });
                this.model_menu.update(cx, |menu, cx| {
                    menu.compact = compact;
                    cx.notify();
                });
            }
        });
        self.composers.insert(
            id,
            ComposerEntry {
                view: view.clone(),
                _events: subscription,
            },
        );
        if let Some(mut changes) = plugin_changes.take() {
            let composer = view.downgrade();
            cx.spawn(async move |page, cx| {
                while changes.changed().await.is_ok() {
                    if composer.upgrade().is_none()
                        || !page
                            .update(cx, |page, cx| {
                                let commands = page.advertised_commands(id);
                                let Some(entry) = page.composers.get(&id) else {
                                    return false;
                                };
                                entry
                                    .view
                                    .update(cx, |composer, cx| composer.update_advertised_commands(id, commands, cx));
                                true
                            })
                            .unwrap_or(false)
                    {
                        break;
                    }
                }
            })
            .detach();
        }
        view
    }

    pub(super) fn advertised_commands(&self, id: DiscussSessionId) -> Vec<AdvertisedCommand> {
        let commands = self
            .transcripts
            .get(&id)
            .and_then(|transcript| {
                transcript.items().iter().rev().find_map(|item| match item {
                    TranscriptItem::Metadata(DispatchProjection::Commands(commands)) => Some(commands.clone()),
                    _ => None,
                })
            })
            .unwrap_or_default();
        if self
            .bridge
            .session_snapshot(id)
            .ok()
            .flatten()
            .is_some_and(|session| session.is_inspector)
        {
            return commands;
        }
        self.bridge.plugins().map_or(commands.clone(), |plugins| {
            merge_plugin_commands(commands, &plugins.session(id))
        })
    }

    /// Keep the provider mode select aligned with the latest stream update.
    pub(super) fn sync_mode_select(&mut self, id: DiscussSessionId, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, Some(modes))) = self.mode_cache.get(&id) else {
            self.mode_select = None;
            return;
        };
        if modes.available.is_empty() {
            self.mode_select = None;
            return;
        }
        let current = self
            .transcripts
            .get(&id)
            .and_then(TranscriptProjection::current_mode)
            .unwrap_or(&modes.current_mode_id)
            .to_owned();
        if self.mode_select.as_ref().is_some_and(|(session, select)| {
            *session == id && select.current == current && select.choice_count == modes.available.len()
        }) {
            return;
        }
        let choices: Vec<OptionChoice> = modes
            .available
            .iter()
            .map(|mode| OptionChoice {
                value: mode.id.clone(),
                label: mode.name.clone().into(),
            })
            .collect();
        let current_label = modes
            .available
            .iter()
            .find(|mode| mode.id == current)
            .map_or_else(|| current.clone(), |mode| mode.name.clone());
        let count = modes.available.len();
        let state = cx.new(|cx| SelectState::new(SearchableVec::new(choices), None, window, cx).searchable(true));
        state.update(cx, |state, cx| state.set_selected_value(&current, window, cx));
        let selected = current.clone();
        let events = cx.subscribe(
            &state,
            move |this, _, event: &SelectEvent<SearchableVec<OptionChoice>>, cx| {
                if let SelectEvent::Confirm(Some(value)) = event
                    && *value != selected
                {
                    let value = value.clone();
                    let bus = this.bus.clone();
                    let spawned = this.runtime.spawn(async move {
                        dispatch_set_session_mode(
                            &bus,
                            SetSessionModeInput {
                                discuss_session_id: id,
                                mode_id: value.clone(),
                            },
                        )
                        .await
                        .map(|_| value)
                    });
                    cx.spawn(async move |weak, app| {
                        let result = spawned.await;
                        let _ = weak.update(app, |this, cx| {
                            match result {
                                Ok(Ok(value)) => {
                                    if let Some((_, Some(modes))) = this.mode_cache.get_mut(&id) {
                                        modes.current_mode_id = value;
                                    }
                                }
                                Ok(Err(error)) => tracing::warn!(%error, %id, "Could not set session mode"),
                                Err(error) => tracing::warn!(%error, %id, "Could not set session mode"),
                            }
                            this.mode_select = None;
                            cx.notify();
                        });
                    })
                    .detach();
                }
            },
        );
        self.mode_select = Some((
            id,
            OptionSelect {
                option_id: "session-mode".to_owned(),
                name: labels::SESSION_MODE.to_owned(),
                category: String::new(),
                current,
                current_label,
                choice_count: count,
                state,
                _events: events,
            },
        ));
    }

    /// Rebuild the Kit selects only when the provider's advertised options change.
    pub(super) fn sync_option_selects(&mut self, id: DiscussSessionId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(options) = &self.options.options else {
            return;
        };
        let unchanged = self.option_selects.len() == options.len()
            && self
                .option_selects
                .iter()
                .zip(options)
                .all(|(select, option)| {
                    select.option_id == option.id
                        && select.current == option.value
                        && select.choice_count == option.options.len()
                });
        if unchanged {
            return;
        }
        let options = options.clone();
        self.option_selects = options
            .into_iter()
            .map(|option| {
                let choices: Vec<OptionChoice> = option
                    .options
                    .iter()
                    .map(|choice| OptionChoice {
                        value: choice.value.clone(),
                        label: choice.label.clone().into(),
                    })
                    .collect();
                let current_label = option
                    .options
                    .iter()
                    .find(|choice| choice.value == option.value)
                    .map_or_else(|| option.value.clone(), |choice| choice.label.clone());
                let state =
                    cx.new(|cx| SelectState::new(SearchableVec::new(choices), None, window, cx).searchable(true));
                let current = option.value.clone();
                state.update(cx, |state, cx| state.set_selected_value(&current, window, cx));
                let config_id = option.id.clone();
                let events = cx.subscribe(
                    &state,
                    move |this, _, event: &SelectEvent<SearchableVec<OptionChoice>>, cx| {
                        if let SelectEvent::Confirm(Some(value)) = event
                            && *value != current
                        {
                            this.set_config_option(id, config_id.clone(), value.clone(), cx);
                        }
                    },
                );
                OptionSelect {
                    choice_count: option.options.len(),
                    option_id: option.id,
                    name: option.name,
                    category: option.category,
                    current: option.value,
                    current_label,
                    state,
                    _events: events,
                }
            })
            .collect();
    }

    /// Inline failures for the bound session; healthy sessions report none.
    pub(super) fn session_issues(&self, id: DiscussSessionId) -> Vec<String> {
        let mut issues = Vec::new();
        if self.embedded_session.is_some()
            && let Some(error) = &self.action_error
        {
            issues.push(labels::SESSION_ACTION_FAILED.to_owned());
            issues.push(error.to_string());
        }
        if let Some(error) = self.reconnect_errors.get(&id) {
            issues.push(labels::RECONNECT_FAILED.to_owned());
            issues.push(error.to_string());
        }
        if let Some(session) = self.session_facts.get(&id) {
            issues.extend(session.command_error.clone());
            issues.extend(session.warning.as_ref().map(labels::session_issue));
        }
        issues.extend(self.bridge_issue.as_ref().map(labels::session_issue));
        issues
    }

    pub(super) fn is_disconnected(&self, id: DiscussSessionId) -> bool {
        self.reconnect_errors.contains_key(&id)
            || self
                .session_facts
                .get(&id)
                .is_some_and(|session| session.connection_failed)
    }

    pub(super) fn reconnect(&mut self, id: DiscussSessionId, cx: &mut Context<Self>) {
        if self.phase_read_only(id) {
            return;
        }
        if let Some(session) = self.session_info(id).cloned() {
            self.reconnect_errors.remove(&id);
            self.retained_options.remove(&id);
            self.history_requests.remove(&id);
            self.restored_session_agents.remove(&id);
            self.session_id = None;
            self.select_session(session, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hermes::plugins::{ClaimWinner, CommandDescriptor, PluginCommand};

    fn command(plugin: &str, id: &str, slash: &str) -> PluginCommand {
        PluginCommand {
            plugin_id: plugin.into(),
            command: CommandDescriptor {
                id: id.into(),
                label: id.into(),
                slash: slash.into(),
                choice: None,
                icon_color: None,
            },
        }
    }

    #[test]
    fn merges_winners_by_identity_and_keeps_independent_commands() {
        let original = AdvertisedCommand {
            name: "change".into(),
            description: Some("original".into()),
            input_hint: None,
        };
        let plugins = SessionPlugins {
            commands: vec![
                command("loser", "lose", "/change"),
                command("winner", "win", "/other"),
                command("extra", "own", "/own"),
            ],
            winners: vec![ClaimWinner {
                harness_command: "change".into(),
                plugin_id: "winner".into(),
                command_id: "win".into(),
            }],
            ..Default::default()
        };
        let merged = merge_plugin_commands(vec![original], &plugins);
        assert_eq!(
            merged
                .iter()
                .filter(|command| command.name == "change")
                .count(),
            1
        );
        assert_eq!(merged[0].description.as_deref(), Some("win"));
        assert!(merged.iter().any(|command| command.name == "other"));
        assert!(merged.iter().any(|command| command.name == "own"));
        assert_eq!(merge_plugin_commands(Vec::new(), &plugins).len(), 3);
    }
}

fn merge_plugin_commands(mut commands: Vec<AdvertisedCommand>, plugins: &SessionPlugins) -> Vec<AdvertisedCommand> {
    for winner in &plugins.winners {
        let Some(command) = plugins
            .commands
            .iter()
            .find(|command| command.plugin_id == winner.plugin_id && command.command.id == winner.command_id)
        else {
            continue;
        };
        commands.retain(|existing| existing.name != winner.harness_command);
        commands.push(AdvertisedCommand {
            name: winner.harness_command.clone(),
            description: Some(command.command.label.clone()),
            input_hint: None,
        });
    }
    for command in &plugins.commands {
        let Some(name) = command.command.slash.strip_prefix('/') else {
            continue;
        };
        if plugins
            .winners
            .iter()
            .any(|winner| winner.harness_command == name)
        {
            continue;
        }
        commands.push(AdvertisedCommand {
            name: name.to_owned(),
            description: Some(command.command.label.clone()),
            input_hint: None,
        });
    }
    commands
}
