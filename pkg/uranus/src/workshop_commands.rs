//! Drafts and host operations for the Workshop's saved commands.

use hades::user::{CreateResponse, SavedResponse, UpdateResponse};
use hermes::{PipeClient, Store};
use slint::{ModelRc, VecModel};
use std::{cell::RefCell, rc::Rc};
use uuid::Uuid;

use crate::common::{HostReason, HostStatus, status_reason};
use crate::shell::{Interaction, host_call, host_store};
use crate::workshop::Workshop;
use crate::{CommandActions, CommandRow, MobileApp};
use slint::ComponentHandle;

thread_local! {
    static COMMANDS: RefCell<WorkshopCommands> = RefCell::new(WorkshopCommands::default());
}

/// The retained list and the unsaved editor contents.
#[derive(Default)]
pub(crate) struct WorkshopCommands {
    rows: Rc<VecModel<CommandRow>>,
    pub(crate) draft: Option<CommandDraft>,
    pub(crate) outcome: HostStatus,
    generation: u64,
}

/// A response being edited. Renaming changes only this draft until Save.
#[derive(Clone, Default)]
pub(crate) struct CommandDraft {
    pub(crate) id: Option<Uuid>,
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) message: String,
}

impl WorkshopCommands {
    /// Build the retained list from the host store, which follows user broadcasts.
    pub(crate) fn model(&mut self, store: Option<&Store>, search: &str) -> (HostStatus, ModelRc<CommandRow>) {
        let state = store.and_then(Store::user_state);
        let access = match state.as_ref() {
            Some(Ok(state)) => Workshop::destination(Some(state.as_ref()), true),
            Some(Err(())) => HostStatus::Unavailable(HostReason::HostError),
            None => HostStatus::Loading,
        };
        let held = store.and_then(Store::saved_responses);
        let status = if access != HostStatus::Populated {
            access
        } else {
            match &held {
                Some(Ok(_)) => HostStatus::Populated,
                Some(Err(())) => HostStatus::ErrorWithRetry(HostReason::HostError),
                None => HostStatus::Loading,
            }
        };
        let needle = search.to_lowercase();
        let rows: Vec<CommandRow> = held
            .as_ref()
            .and_then(|result| result.as_ref().ok())
            .filter(|_| status == HostStatus::Populated)
            .into_iter()
            .flat_map(|responses| responses.iter())
            .filter(|response| {
                response.name.to_lowercase().contains(&needle)
                    || response
                        .description
                        .as_deref()
                        .unwrap_or_default()
                        .to_lowercase()
                        .contains(&needle)
            })
            .map(|response| CommandRow {
                id: response.id.to_string().into(),
                title: response.name.clone().into(),
                detail: response.description.clone().unwrap_or_default().into(),
            })
            .collect();
        self.rows.set_vec(rows);
        (status, ModelRc::from(self.rows.clone()))
    }

    pub(crate) fn open(&mut self, response: Option<&SavedResponse>) {
        self.draft = Some(response.map_or_else(CommandDraft::default, |response| CommandDraft {
            id: Some(response.id),
            name: response.name.clone(),
            description: response.description.clone().unwrap_or_default(),
            message: response.message.clone(),
        }));
        self.outcome = HostStatus::Idle;
    }

    pub(crate) fn close(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.draft = None;
        self.outcome = HostStatus::Idle;
    }
}

/// Republish held state after a store notification; never performs a read.
pub(crate) fn refresh(app: &MobileApp) {
    let actions = app.global::<CommandActions>();
    COMMANDS.with(|state| {
        let mut state = state.borrow_mut();
        let (status, rows) = state.model(host_store().as_ref(), actions.get_search().as_str());
        let (load, reason) = status_reason(&status);
        actions.set_status(load);
        actions.set_reason(reason);
        actions.set_rows(rows);
        let (outcome, reason) = status_reason(&state.outcome);
        actions.set_outcome(outcome);
        actions.set_outcome_reason(reason);
        if status != HostStatus::Populated {
            state.close();
        }
        actions.set_editing(state.draft.is_some());
    });
}

/// Opens the list for the shell. The store supplies its current host and access.
pub(crate) fn open(app: &MobileApp) {
    COMMANDS.with(|state| state.borrow_mut().close());
    app.global::<CommandActions>()
        .set_search(Default::default());
    refresh(app);
}

/// Discards any draft when the shell leaves this tab.
pub(crate) fn close(app: &MobileApp) {
    COMMANDS.with(|state| state.borrow_mut().close());
    refresh(app);
}

fn permitted() -> bool {
    host_store()
        .and_then(|store| store.user_state())
        .and_then(Result::ok)
        .is_some_and(|state| Workshop::destination(Some(state.as_ref()), true) == HostStatus::Populated)
}

fn edit(app: &MobileApp, id: Option<Uuid>) {
    if !permitted() {
        return;
    }
    let response = id.and_then(|id| {
        host_store()
            .and_then(|store| store.saved_responses())
            .and_then(Result::ok)
            .and_then(|items| items.iter().find(|item| item.id == id).cloned())
    });
    if id.is_some() && response.is_none() {
        return;
    }
    COMMANDS.with(|state| state.borrow_mut().open(response.as_ref()));
    let actions = app.global::<CommandActions>();
    COMMANDS.with(|state| {
        if let Some(draft) = &state.borrow().draft {
            actions.set_name(draft.name.clone().into());
            actions.set_description(draft.description.clone().into());
            actions.set_message(draft.message.clone().into());
            actions.set_existing(draft.id.is_some());
        }
    });
    refresh(app);
}

fn act(interaction: &Interaction, app: &MobileApp, deleting: bool) {
    if !permitted() {
        return;
    }
    let actions = app.global::<CommandActions>();
    let draft = COMMANDS.with(|state| {
        let mut state = state.borrow_mut();
        if matches!(state.outcome, HostStatus::Loading | HostStatus::OutcomeUnknown) {
            return None;
        }
        let draft = state.draft.as_mut()?;
        draft.name = actions.get_name().to_string();
        draft.description = actions.get_description().to_string();
        draft.message = actions.get_message().to_string();
        if deleting && draft.id.is_none()
            || !deleting && (draft.name.trim().is_empty() || draft.message.trim().is_empty())
        {
            return None;
        }
        let draft = draft.clone();
        state.generation = state.generation.wrapping_add(1);
        state.outcome = HostStatus::Loading;
        Some((draft, state.generation))
    });
    let Some((draft, generation)) = draft else { return };
    refresh(app);
    let Some(client) = interaction.client() else {
        COMMANDS
            .with(|state| state.borrow_mut().outcome = HostStatus::ErrorWithRetry(HostReason::TransportUnavailable));
        refresh(app);
        return;
    };
    let binding = client.proven_binding();
    let weak = app.as_weak();
    interaction.runtime.spawn(async move {
        let result = if deleting {
            match draft.id {
                Some(id) => delete(&client, id).await,
                None => HostStatus::Unavailable(HostReason::NotAvailable),
            }
        } else {
            save(&client, draft).await
        };
        let _ = weak.upgrade_in_event_loop(move |app| {
            if client.proven_binding() != binding {
                return;
            }
            COMMANDS.with(|state| {
                let mut state = state.borrow_mut();
                if state.generation != generation {
                    return;
                }
                if result == HostStatus::Populated {
                    state.close();
                } else {
                    state.outcome = result;
                }
            });
            refresh(&app);
        });
    });
}

/// Bind every host-facing action; the shell calls this once at startup.
pub(crate) fn bind(interaction: &Interaction, app: &MobileApp) {
    let actions = app.global::<CommandActions>();
    let weak = app.as_weak();
    actions.on_search_changed(move |_| {
        if let Some(app) = weak.upgrade() {
            refresh(&app);
        }
    });
    let weak = app.as_weak();
    actions.on_open_row(move |id| {
        if let (Some(app), Ok(id)) = (weak.upgrade(), id.parse()) {
            edit(&app, Some(id));
        }
    });
    let weak = app.as_weak();
    actions.on_new_command(move || {
        if let Some(app) = weak.upgrade() {
            edit(&app, None);
        }
    });
    let weak = app.as_weak();
    actions.on_cancel(move || {
        if let Some(app) = weak.upgrade() {
            close(&app);
        }
    });
    let weak = app.as_weak();
    let this = interaction.clone();
    actions.on_save(move |_, _, _| {
        if let Some(app) = weak.upgrade() {
            act(&this, &app, false);
        }
    });
    let weak = app.as_weak();
    let this = interaction.clone();
    actions.on_delete(move || {
        if let Some(app) = weak.upgrade() {
            act(&this, &app, true);
        }
    });
    let weak = app.as_weak();
    actions.on_retry(move || {
        if let Some(app) = weak.upgrade() {
            if let Some(store) = host_store() {
                store.refresh_user(hermes::UserUnit::SavedResponses);
            }
            refresh(&app);
        }
    });
}

/// Sends exactly one explicit save; the caller retains the draft on failure or unknown outcome.
pub(crate) async fn save(client: &PipeClient, draft: CommandDraft) -> HostStatus {
    let Some(binding) = client.proven_binding() else {
        return HostStatus::Unavailable(HostReason::TransportUnavailable);
    };
    let description = (!draft.description.trim().is_empty()).then_some(draft.description);
    let operations = hades::user::user_operation_descriptors_with_root_error();
    let status = if let Some(id) = draft.id {
        host_call(
            client,
            operations,
            "updateSavedResponse",
            hades::user::UpdateSavedResponseInput {
                response: UpdateResponse {
                    id,
                    name: draft.name,
                    message: draft.message,
                    description,
                },
            },
        )
        .await
    } else {
        host_call(
            client,
            operations,
            "createSavedResponse",
            hades::user::CreateSavedResponseInput {
                response: CreateResponse {
                    name: draft.name,
                    message: draft.message,
                    description,
                    source_session: None,
                },
            },
        )
        .await
    };
    if client.proven_binding().as_ref() != Some(&binding) {
        HostStatus::Unavailable(HostReason::StaleGeneration)
    } else {
        status
    }
}

/// Sends one explicit delete; a lost reply is never replayed.
pub(crate) async fn delete(client: &PipeClient, id: Uuid) -> HostStatus {
    let Some(binding) = client.proven_binding() else {
        return HostStatus::Unavailable(HostReason::TransportUnavailable);
    };
    let status = host_call(
        client,
        hades::user::user_operation_descriptors_with_root_error(),
        "deleteSavedResponse",
        hades::user::DeleteSavedResponseInput { id },
    )
    .await;
    if client.proven_binding().as_ref() != Some(&binding) {
        HostStatus::Unavailable(HostReason::StaleGeneration)
    } else {
        status
    }
}
