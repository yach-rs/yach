//! Workshop shell contract: `Workshop` builds `WorkshopViewModel` and checks access.
//! `bind` installs the `WorkshopActions` callbacks; the shell supplies the handlers.

use std::cell::RefCell;

use corv::DiscussSessionId;
use hades::user::{UserState, WorkshopRoom};
use hermes::{HostBinding, Store};
use slint::ComponentHandle;

use crate::common::{HostReason, HostStatus, status_reason};
use crate::shell::{Interaction, host_store, reshow};
use crate::{MobileApp, WorkshopActions, WorkshopViewModel};

/// Host-derived access to Workshop destinations; never assumes an unread state is open.
#[derive(Default)]
pub(crate) struct Workshop;

#[derive(Default)]
struct Conversations {
    binding: Option<HostBinding>,
    sessions: [Option<DiscussSessionId>; 4],
    outcomes: [HostStatus; 4],
    pane: Option<usize>,
}

thread_local! {
    static CONVERSATIONS: RefCell<Conversations> = RefCell::new(Conversations::default());
}

fn access(store: Option<&Store>, pane: usize) -> HostStatus {
    let held = store.and_then(Store::user_state);
    match &held {
        Some(Err(())) => HostStatus::Unavailable(HostReason::HostError),
        _ => Workshop::destination(
            held.as_ref()
                .and_then(|value| value.as_ref().ok())
                .map(AsRef::as_ref),
            pane != 0,
        ),
    }
}

impl Workshop {
    /// Sonya needs Workshop visibility; tabs, researchers and room links need both facts.
    pub(crate) fn destination(state: Option<&UserState>, protected: bool) -> HostStatus {
        match state {
            None => HostStatus::Loading,
            Some(state) if state.workshop_visible() && (!protected || state.tabs_unlocked()) => HostStatus::Populated,
            Some(_) => HostStatus::Unavailable(HostReason::Locked),
        }
    }

    /// Builds the view from the user state held by the currently followed host.
    pub(crate) fn model(&self, store: Option<&Store>) -> WorkshopViewModel {
        let held = store.and_then(Store::user_state);
        let state = held
            .as_ref()
            .and_then(|result| result.as_ref().ok())
            .map(AsRef::as_ref);
        let status = |protected| match &held {
            Some(Err(())) => HostStatus::Unavailable(HostReason::HostError),
            _ => Self::destination(state, protected),
        };
        let (sonya_status, sonya_reason) = status_reason(&status(false));
        let (researchers_status, researchers_reason) = status_reason(&status(true));
        let (conversation, resolved) = CONVERSATIONS.with(|conversations| {
            let conversations = conversations.borrow();
            conversations
                .pane
                .map_or((HostStatus::Idle, false), |pane| {
                    (conversations.outcomes[pane], conversations.sessions[pane].is_some())
                })
        });
        let (conversation_status, conversation_reason) = status_reason(&conversation);
        WorkshopViewModel {
            sonya_status,
            sonya_reason,
            researchers_status,
            researchers_reason,
            conversation_status,
            conversation_reason,
            rename_enabled: resolved && conversation == HostStatus::Populated,
            reset_enabled: resolved && conversation == HostStatus::Populated,
        }
    }
}

impl Interaction {
    /// Open Workshop on a pane after its host state is held.
    pub(crate) fn open_workshop(&self, app: &MobileApp, pane: i32) {
        self.workshop_pane_changed(app, pane);
    }

    /// Stop following Workshop's conversation without discarding resolved sessions.
    pub(crate) fn close_workshop(&self) {
        CONVERSATIONS.with(|state| {
            let mut state = state.borrow_mut();
            state.pane = None;
        });
        self.close_chat();
    }

    /// Reconcile the selected pane after navigation or a host-state update.
    pub(crate) fn workshop_pane_changed(&self, app: &MobileApp, pane: i32) {
        let Ok(pane) = usize::try_from(pane) else { return };
        if pane >= 4 {
            return;
        }
        let client = self.client();
        let binding = client.as_ref().and_then(|client| client.proven_binding());
        let permitted = access(host_store().as_ref(), pane);
        let (session, outcome) = CONVERSATIONS.with(|state| {
            let mut state = state.borrow_mut();
            if state.binding != binding {
                state.binding = binding.clone();
                state.sessions = [None; 4];
                state.outcomes = [HostStatus::Idle; 4];
            }
            state.pane = Some(pane);
            (state.sessions[pane], state.outcomes[pane])
        });
        self.close_chat();
        if permitted != HostStatus::Populated {
            reshow(app);
            return;
        }
        let (Some(client), Some(binding)) = (client, binding) else {
            CONVERSATIONS.with(|state| {
                state.borrow_mut().outcomes[pane] = HostStatus::ErrorWithRetry(HostReason::TransportUnavailable)
            });
            reshow(app);
            return;
        };
        if let Some(session) = session {
            self.open_chat(app, "", "", &session.to_string());
            return;
        }
        if !matches!(outcome, HostStatus::Idle) {
            reshow(app);
            return;
        }
        CONVERSATIONS.with(|state| state.borrow_mut().outcomes[pane] = HostStatus::Loading);
        reshow(app);
        let weak = app.as_weak();
        let this = self.clone();
        self.runtime.spawn(async move {
            let result = match pane {
                0 => crate::sonya_scope::application_session(&client, &binding).await,
                1 => crate::sonya_scope::researcher_session(&client, &binding, WorkshopRoom::Stages).await,
                2 => crate::sonya_scope::researcher_session(&client, &binding, WorkshopRoom::Context).await,
                _ => crate::sonya_scope::researcher_session(&client, &binding, WorkshopRoom::Terrain).await,
            };
            let _ = weak.upgrade_in_event_loop(move |app| {
                let current = client.proven_binding().as_ref() == Some(&binding);
                let selected = CONVERSATIONS.with(|state| {
                    let mut state = state.borrow_mut();
                    if !current || state.binding.as_ref() != Some(&binding) {
                        return false;
                    }
                    match result {
                        Ok(session) => {
                            state.sessions[pane] = Some(session);
                            state.outcomes[pane] = HostStatus::Populated;
                        }
                        Err(status) => state.outcomes[pane] = status,
                    }
                    state.pane == Some(pane)
                });
                if selected
                    && access(host_store().as_ref(), pane) == HostStatus::Populated
                    && let Ok(session) = result
                {
                    this.open_chat(&app, "", "", &session.to_string());
                }
                reshow(&app);
            });
        });
    }

    /// Retry only a definite opening failure, never an unknown outcome.
    pub(crate) fn retry_workshop(&self, app: &MobileApp, pane: i32) {
        let Ok(index) = usize::try_from(pane) else { return };
        if index >= 4 {
            return;
        }
        let retry = CONVERSATIONS.with(|state| {
            let mut state = state.borrow_mut();
            if state.pane == Some(index) && matches!(state.outcomes[index], HostStatus::ErrorWithRetry(_)) {
                state.outcomes[index] = HostStatus::Idle;
                true
            } else {
                false
            }
        });
        if retry {
            self.workshop_pane_changed(app, pane);
        }
    }
}

/// Installs shell-owned navigation and conversation actions on the UI thread.
pub(crate) fn bind(
    app: &MobileApp,
    back: impl Fn() + 'static,
    pane_changed: impl Fn(i32) + 'static,
    open_tab: impl Fn(i32) + 'static,
    rename: impl Fn(i32) + 'static,
    reset: impl Fn(i32) + 'static,
    retry: impl Fn(i32) + 'static,
) {
    let actions = app.global::<WorkshopActions>();
    actions.on_back(back);
    actions.on_pane_changed(pane_changed);
    actions.on_open_tab(open_tab);
    actions.on_rename(rename);
    actions.on_reset(reset);
    actions.on_retry(retry);
}
