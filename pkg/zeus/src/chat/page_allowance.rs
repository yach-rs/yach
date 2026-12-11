//! Visibility-scoped allowance readings for one chat occurrence.

use std::collections::HashMap;

use corv::DiscussSessionId;
use gpui::{Context, Task};
use hades::project::SonyaScopeSession;
use hades::ticket::{ChildSource, SequenceDefinition};
use hades::utils::allowance::{Pace, parse_time, renderable_windows, unavailable};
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
        self.allowance.shown = shown;
        if shown {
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

    fn allowance_provider(&self, id: DiscussSessionId) -> Option<String> {
        if let Some(link) = self.session_links.get(&id) {
            let entry = link.view().ticket.entries.get(link.here()?)?;
            return match &entry.definition {
                SequenceDefinition::Stage { stage } => match &stage.child {
                    ChildSource::Interactive { config } => Some(config.provider.clone()),
                    _ => None,
                },
                _ => None,
            };
        }
        if let Some(provider) = self.allowance.associations.get(&id) {
            return Some(provider.clone());
        }
        let name = &self.session_info(id)?.agent_name;
        self.bridge
            .installed_providers()?
            .iter()
            .any(|provider| provider.provider_name == *name)
            .then(|| name.clone())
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
        let mut accounts = HashMap::new();
        for entry in &reading.entries {
            if entry.provider != provider || unavailable(entry) {
                continue;
            }
            let Some(at) = entry
                .fetched_at
                .as_deref()
                .and_then(parse_time)
                .map(|at| at.timestamp_millis())
            else {
                continue;
            };
            if now_ms.saturating_sub(at) > 86_400_000 {
                continue;
            }
            let current = accounts
                .entry(entry.account.as_deref())
                .or_insert((at, entry));
            if at > current.0 {
                *current = (at, entry);
            }
        }
        if accounts.len() != 1 {
            return Vec::new();
        }
        let Some((_, entry)) = accounts.into_values().next() else {
            return Vec::new();
        };
        renderable_windows(entry, now_ms)
            .into_iter()
            .map(|window| IndicatorWindow {
                name: window_display_name(&window.entry),
                pace: window.pace,
            })
            .collect()
    }
}
