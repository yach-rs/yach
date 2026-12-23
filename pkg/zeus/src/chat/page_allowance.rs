//! Visibility-scoped allowance readings for one chat occurrence.

use std::collections::HashMap;

use corv::DiscussSessionId;
use gpui::{Context, Task};
use hades::project::SonyaScopeSession;
use hades::ticket::{ChildSource, SequenceDefinition};
use hades::utils::allowance::{Pace, PaceTone, session_windows};
use hermes::{CurrentAllowanceReply, PollLease, current_allowance_key, current_allowance_read};

use super::page::ChatPage;
use crate::components::allowance::window_display_name;

#[derive(Default)]
pub(super) struct AllowanceState {
    shown: bool,
    selected: Option<(DiscussSessionId, String)>,
    lease: Option<PollLease<CurrentAllowanceReply>>,
    watch: Option<Task<()>>,
    associations: HashMap<DiscussSessionId, String>,
}

pub(in crate::chat) struct IndicatorWindow {
    pub name: String,
    pub pace: Pace,
}

impl ChatPage {
    /// Tell this retained occurrence whether its host currently displays it.
    pub(crate) fn set_workspace_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        if !shown {
            if let Some(id) = self.session_id
                && let Some(composer) = self.composers.get(&id)
            {
                composer
                    .view
                    .update(cx, |composer, cx| composer.cancel_voice(cx));
            }
            self.stop_read_aloud(cx);
        }
        self.allowance.shown = shown;
        if shown {
            if let Some(id) = self.session_id {
                self.bridge.prioritize_session_load(id);
            }
            self.allowance.selected = None;
        }
        self.reconcile_allowance(cx);
    }

    pub(in crate::chat) fn set_allowance_associations_if_present(
        &mut self,
        associations: Option<&[SonyaScopeSession]>,
    ) {
        if let Some(associations) = associations {
            self.allowance.associations = associations
                .iter()
                .map(|item| (item.session_id, item.provider.clone()))
                .collect();
        }
    }

    /// The harness the session actually runs on; a phase's pinned flow does not name one.
    fn allowance_provider(&self, id: DiscussSessionId) -> Option<String> {
        let running = self
            .session_info(id)
            .map(|info| &info.agent_name)
            .filter(|name| {
                self.bridge.installed_providers().is_some_and(|providers| {
                    providers
                        .iter()
                        .any(|provider| provider.provider_name == **name)
                })
            });
        if let Some(name) = running {
            return Some(name.clone());
        }
        let configured = self.session_links.get(&id).and_then(|link| {
            match &link.view().ticket.entries.get(link.here()?)?.definition {
                SequenceDefinition::Stage { stage } => match &stage.child {
                    ChildSource::Interactive { config } => Some(config.provider.clone()),
                    _ => None,
                },
                _ => None,
            }
        });
        configured.or_else(|| self.allowance.associations.get(&id).cloned())
    }

    pub(in crate::chat) fn reconcile_allowance(&mut self, cx: &mut Context<Self>) {
        let selected = self
            .allowance
            .shown
            .then_some(self.session_id)
            .flatten()
            .and_then(|id| self.allowance_provider(id).map(|provider| (id, provider)));
        if selected == self.allowance.selected && (selected.is_none() || self.allowance.lease.is_some()) {
            return;
        }
        self.allowance.selected = selected.clone();
        self.allowance.watch = None;
        self.allowance.lease = None;
        if selected.is_none() {
            return;
        }
        let Some(domains) = &self.workshop_domains else { return };
        let lease = domains.poller.register(
            current_allowance_key(),
            current_allowance_read(domains.requests.clone()),
        );
        let mut changes = lease.subscribe();
        self.allowance.watch = Some(cx.spawn(async move |weak, cx| {
            while changes.changed().await.is_ok() {
                if weak.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        }));
        self.allowance.lease = Some(lease);
        cx.notify();
    }

    /// The most pressing pace for a named `provider/model` on this chat's harness, as the header ring reads it.
    pub(in crate::chat) fn model_allowance_tone(
        &self,
        id: DiscussSessionId,
        model: &str,
        now_ms: i64,
    ) -> Option<PaceTone> {
        let provider = self.allowance_provider(id)?;
        let reading = self
            .allowance
            .lease
            .as_ref()
            .and_then(PollLease::latest)?
            .value?;
        session_windows(&reading.entries, &provider, Some(model), now_ms)
            .into_iter()
            .map(|window| window.pace.tone())
            .max_by_key(|tone| match tone {
                PaceTone::Warning => 2,
                PaceTone::Success => 1,
                PaceTone::Cold => 0,
            })
    }

    /// Display the user's own single-account reading; unlike model-facing myAllocation,
    /// this does not claim that an account label proves the session's credential scope.
    pub(in crate::chat) fn indicator_windows(&self, id: DiscussSessionId, now_ms: i64) -> Vec<IndicatorWindow> {
        let Some(provider) = self.allowance_provider(id) else {
            return Vec::new();
        };
        let Some(reading) = self
            .allowance
            .lease
            .as_ref()
            .and_then(PollLease::latest)
            .and_then(|reading| reading.value)
        else {
            return Vec::new();
        };
        let model = self
            .option_selects
            .iter()
            .find(|select| {
                self.options_session_id == Some(id) && (select.category == "model" || select.option_id == "model")
            })
            .map(|select| select.current.as_str());
        session_windows(&reading.entries, &provider, model, now_ms)
            .into_iter()
            .map(|window| IndicatorWindow {
                name: window_display_name(&window.entry),
                pace: window.pace,
            })
            .collect()
    }
}
