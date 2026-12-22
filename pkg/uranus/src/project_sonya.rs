//! Host-resolved project conversations, retained across visits to the pane.

use std::cell::RefCell;

use corv::DiscussSessionId;
use hermes::{HostBinding, PipeClient};
use slint::ComponentHandle;

use crate::common::{HostReason, HostStatus, status_reason};
use crate::shell::{Interaction, SCREENS, reshow};
use crate::sonya_scope;
use crate::{MobileApp, MobileView, ProjectSonyaModel};

thread_local! {
    static SONYA: RefCell<ProjectSonya> = RefCell::new(ProjectSonya::default());
}

#[derive(Default)]
struct ProjectSonya {
    binding: Option<HostBinding>,
    project: String,
    session: Option<DiscussSessionId>,
    status: HostStatus,
    generation: u64,
    active: bool,
}

/// The shell publishes this alongside its existing chat model.
pub(crate) fn model() -> ProjectSonyaModel {
    SONYA.with(|state| {
        let state = state.borrow();
        let (status, reason) = status_reason(&state.status);
        ProjectSonyaModel {
            status,
            reason,
            ..Default::default()
        }
    })
}

/// Select this pane, resolving on the host only when there is no retained answer.
pub(crate) fn open(interaction: &Interaction, app: &MobileApp) {
    let project = app.get_current_project_id().to_string();
    let client = interaction.client();
    let binding = client.as_ref().and_then(PipeClient::proven_binding);
    let (generation, session, start) = SONYA.with(|state| {
        let mut state = state.borrow_mut();
        if state.project != project || state.binding != binding {
            state.project = project.clone();
            state.binding = binding.clone();
            state.session = None;
            state.status = HostStatus::Idle;
        }
        state.active = true;
        let start = state.status == HostStatus::Idle;
        if start {
            state.generation = state.generation.wrapping_add(1);
            state.status = if binding.is_some() {
                HostStatus::Loading
            } else {
                HostStatus::ErrorWithRetry(HostReason::TransportUnavailable)
            };
        }
        (state.generation, state.session, start)
    });
    if let Some(session) = session {
        interaction.open_chat(app, &project, "", &session.to_string());
    }
    reshow(app);
    if !start {
        return;
    }
    let (Some(client), Some(binding)) = (client, binding) else {
        return;
    };
    let weak = app.as_weak();
    let interaction = interaction.clone();
    interaction.runtime.clone().spawn(async move {
        let result = sonya_scope::project_session(&client, &binding, project.clone()).await;
        let _ = weak.upgrade_in_event_loop(move |app| {
            let session = SONYA.with(|state| {
                let mut state = state.borrow_mut();
                if state.generation != generation
                    || state.project != project
                    || state.binding.as_ref() != Some(&binding)
                    || client.proven_binding().as_ref() != Some(&binding)
                {
                    return None;
                }
                match result {
                    Ok(session) => {
                        state.session = Some(session);
                        state.status = HostStatus::Populated;
                        (state.active
                            && app.get_current_view() == MobileView::Project
                            && app.get_current_project_id().as_str() == project)
                            .then_some(session)
                    }
                    Err(status) => {
                        state.status = status;
                        None
                    }
                }
            });
            if let Some(session) = session {
                interaction.open_chat(&app, &project, "", &session.to_string());
            }
            reshow(&app);
        });
    });
}

/// Retry only definite failures, never an unknown outcome.
pub(crate) fn retry(interaction: &Interaction, app: &MobileApp) {
    let retry = SONYA.with(|state| {
        let mut state = state.borrow_mut();
        if !matches!(state.status, HostStatus::ErrorWithRetry(_)) {
            return false;
        }
        state.status = HostStatus::Idle;
        true
    });
    if retry {
        open(interaction, app);
    }
}

/// Release this conversation's follow when leaving the pane.
pub(crate) fn close(interaction: &Interaction) {
    let session = SONYA.with(|state| {
        let mut state = state.borrow_mut();
        state.active = false;
        state.session
    });
    let current = SCREENS.with(|screens| screens.borrow().chat.open.as_ref().map(|open| open.session));
    if session.is_some() && session == current {
        interaction.close_chat();
    }
}
