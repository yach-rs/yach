//! Personal saved Responses listed in the Command picker after the provider commands.

use gpui::{Context, Focusable as _, Subscription, Window};
use hermes::{SharedProjects, UserUnit};

use super::Composer;
use crate::application::shell::services::DomainServices;
use crate::components::project_store::ProjectStore;
use hades::user::SavedResponse;
use hades::utils::response_template::{ResponseContext, expand};

#[derive(Default)]
pub(super) struct ResponsesList {
    /// The store the saved responses are read from.
    pub(super) user: Option<SharedProjects>,
    pub(super) entries: Vec<SavedResponse>,
    pub(super) loading: bool,
    pub(super) failed: bool,
    _watch: Option<Subscription>,
}

impl Composer {
    /// Supplies the store the saved responses are read from.
    pub(in crate::chat) fn set_domains(&mut self, domains: Option<DomainServices>, cx: &mut Context<Self>) {
        self.responses.user = domains.map(|domains| domains.store);
        self.responses._watch = ProjectStore::watch_user(UserUnit::SavedResponses, cx, |this: &mut Self, cx| {
            this.refresh_responses(cx)
        });
    }

    /// Takes the saved responses the store holds now; a failed read is asked for again.
    pub(crate) fn refresh_responses(&mut self, cx: &mut Context<Self>) {
        let Some(store) = &self.responses.user else {
            self.responses.loading = false;
            self.responses.failed = false;
            cx.notify();
            return;
        };
        match store.saved_responses() {
            None => {
                self.responses.loading = true;
                self.responses.failed = false;
            }
            Some(Ok(responses)) => {
                self.responses.loading = false;
                self.responses.failed = false;
                self.responses.entries = responses.as_ref().clone();
            }
            Some(Err(())) => {
                self.responses.loading = false;
                self.responses.failed = true;
                store.refresh_user(UserUnit::SavedResponses);
            }
        }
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
        let store = self.responses.user.as_ref();
        let ticket = self.ticket_id.as_ref().and_then(|id| store?.ticket(id));
        let projects = store
            .and_then(|store| store.projects())
            .and_then(Result::ok);
        let project = self
            .project_id
            .as_ref()
            .and_then(|id| projects.as_ref()?.iter().find(|project| project.id == id.0));
        let message = expand(
            &message,
            &ResponseContext {
                ticket: ticket.as_ref().map(|ticket| &ticket.view.ticket),
                project,
            },
        );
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
