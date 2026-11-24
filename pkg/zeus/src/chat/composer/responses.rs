//! Personal saved Responses listed in the Command picker after the provider commands.

use aves::bus::BusRpcContext;
use gpui::{Context, Focusable as _, Window};

use super::Composer;
use crate::application::shell::services::DomainServices;
use hades::user::{ListSavedResponsesInput, SavedResponse, dispatch_list_saved_responses};

#[derive(Default)]
pub(super) struct ResponsesList {
    /// Bus context for the public saved-response operations.
    pub(super) user: Option<BusRpcContext>,
    pub(super) entries: Vec<SavedResponse>,
    generation: u64,
    pub(super) loading: bool,
    pub(super) failed: bool,
}

impl Composer {
    /// Supplies the bus context the saved-response reads use.
    pub(in crate::chat) fn set_domains(&mut self, domains: Option<DomainServices>) {
        self.responses.user = domains.map(|domains| domains.requests);
    }

    /// Re-reads Responses; a stale read is dropped when a newer one starts.
    pub(crate) fn refresh_responses(&mut self, cx: &mut Context<Self>) {
        self.responses.generation = self.responses.generation.wrapping_add(1);
        let generation = self.responses.generation;
        let Some(user) = self.responses.user.clone() else {
            self.responses.loading = false;
            self.responses.failed = false;
            cx.notify();
            return;
        };
        self.responses.loading = true;
        self.responses.failed = false;
        let task = self
            .runtime
            .spawn(async move { dispatch_list_saved_responses(&user, ListSavedResponsesInput {}).await });
        cx.spawn(async move |weak, app| {
            let result = task.await;
            let _ = weak.update(app, |this, cx| {
                if this.responses.generation != generation {
                    return;
                }
                this.responses.loading = false;
                match result {
                    Ok(Ok(output)) => this.responses.entries = output.responses,
                    _ => this.responses.failed = true,
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Saved responses whose name or message matches the picker query.
    pub(super) fn matching_responses(&self, query: &str) -> Vec<&SavedResponse> {
        self.responses
            .entries
            .iter()
            .filter(|response| {
                query.is_empty()
                    || response.name.to_lowercase().contains(query)
                    || response.message.to_lowercase().contains(query)
                    || response
                        .description
                        .as_ref()
                        .is_some_and(|text| text.to_lowercase().contains(query))
            })
            .collect()
    }

    /// Puts a response into the draft: it replaces a typed `/query`, otherwise it goes in at the cursor.
    pub(super) fn apply_response(&mut self, message: String, window: &mut Window, cx: &mut Context<Self>) {
        let replace = !self.commands_open;
        self.input.update(cx, |state, cx| {
            if replace {
                state.set_value(String::new(), window, cx);
            }
            state.insert(message, window, cx);
        });
        self.commands_open = false;
        window.focus(&self.input.read(cx).focus_handle(cx), cx);
        cx.notify();
    }
}
