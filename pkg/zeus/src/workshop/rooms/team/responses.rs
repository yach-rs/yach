use gpui::{
    AppContext as _, Context, Div, Entity, ParentElement as _, Styled as _, Subscription, Window, div, px, rems,
};
use gpui_kit::component::{
    Disableable as _,
    input::{Editor, EditorState, Input, InputState},
};
use uuid::Uuid;

use crate::workshop::WorkshopPage;
use hades::user::{
    CreateResponse, CreateSavedResponseInput, DeleteSavedResponseInput, SavedResponse, UpdateResponse,
    UpdateSavedResponseInput, UserError, dispatch_create_saved_response, dispatch_delete_saved_response,
    dispatch_update_saved_response,
};
use hermes::UserUnit;
use {crate::components::library, crate::labels::workshop as labels};

#[derive(Default)]
pub(super) struct ResponseState {
    pub(super) entries: Vec<SavedResponse>,
    selected: Option<Uuid>,
    form: Option<Form>,
    editing_generation: u64,
    loading: bool,
    saving: bool,
    error: Option<&'static str>,
}

struct Form {
    name: Entity<InputState>,
    description: Entity<InputState>,
    message: Entity<EditorState>,
    _subscriptions: [Subscription; 3],
}

fn form(
    name: String,
    description: String,
    message: String,
    window: &mut Window,
    cx: &mut Context<WorkshopPage>,
) -> Form {
    let name = cx.new(|cx| {
        let mut state = InputState::new(window, cx);
        state.set_value(name, window, cx);
        state
    });
    let description = cx.new(|cx| {
        let mut state = InputState::new(window, cx).placeholder(labels::TEAM_RESPONSE_DESCRIPTION_HINT);
        state.set_value(description, window, cx);
        state
    });
    let message = cx.new(|cx| {
        let mut state = EditorState::new(window, cx).language("markdown");
        state.set_value(message, window, cx);
        state
    });
    let subscriptions = [
        cx.observe(&name, |_, _, cx| cx.notify()),
        cx.observe(&description, |_, _, cx| cx.notify()),
        cx.observe(&message, |_, _, cx| cx.notify()),
    ];
    Form {
        name,
        description,
        message,
        _subscriptions: subscriptions,
    }
}

fn error_label(error: &UserError) -> &'static str {
    match error {
        UserError::ResponseNameBlank => labels::TEAM_RESPONSE_NAME_BLANK,
        UserError::ResponseMessageBlank => labels::TEAM_RESPONSE_MESSAGE_BLANK,
        UserError::ResponseNotFound => labels::TEAM_RESPONSE_NOT_FOUND,
        UserError::ResponseDataInvalid => labels::TEAM_RESPONSE_INVALID,
        _ => labels::TEAM_RESPONSE_FAILED,
    }
}

impl WorkshopPage {
    pub(in crate::workshop) fn refresh_team_responses(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.team.responses;
        let held = self
            .data
            .domains
            .as_ref()
            .map(|domains| domains.store.saved_responses());
        match held {
            None => {
                state.error = Some(labels::TEAM_RESPONSE_FAILED);
                state.loading = false;
            }
            Some(None) => state.loading = true,
            Some(Some(Ok(responses))) => {
                state.loading = false;
                state.entries = responses.as_ref().clone();
                state.error = None;
            }
            Some(Some(Err(()))) => {
                state.loading = false;
                state.error = Some(labels::TEAM_RESPONSE_FAILED);
                if let Some(domains) = &self.data.domains {
                    domains.store.refresh_user(UserUnit::SavedResponses);
                }
            }
        }
        cx.notify();
    }

    pub(super) fn new_team_response(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.team.responses.saving {
            return;
        }
        let state = &mut self.team.responses;
        state.editing_generation = state.editing_generation.wrapping_add(1);
        state.selected = None;
        state.error = None;
        state.form = Some(form(String::new(), String::new(), String::new(), window, cx));
        cx.notify();
    }

    fn select_team_response(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        if self.team.responses.saving {
            return;
        }
        let Some(entry) = self
            .team
            .responses
            .entries
            .iter()
            .find(|entry| entry.id == id)
        else {
            return;
        };
        let new_form = form(
            entry.name.clone(),
            entry.description.clone().unwrap_or_default(),
            entry.message.clone(),
            window,
            cx,
        );
        let state = &mut self.team.responses;
        state.editing_generation = state.editing_generation.wrapping_add(1);
        state.selected = Some(id);
        state.form = Some(new_form);
        state.error = None;
        cx.notify();
    }

    fn delete_team_response(&mut self, id: Uuid, cx: &mut Context<Self>) {
        if self.team.responses.saving {
            return;
        }
        let Some(domains) = self.data.domains.clone() else {
            return;
        };
        self.team.responses.saving = true;
        let task = domains.runtime.spawn(async move {
            dispatch_delete_saved_response(&domains.requests, DeleteSavedResponseInput { id }).await
        });
        cx.spawn(async move |page, cx| {
            let result = task.await;
            let _ = page.update(cx, |page, cx| {
                let state = &mut page.team.responses;
                state.saving = false;
                match result {
                    Ok(Ok(_)) => {
                        if state.selected == Some(id) {
                            state.selected = None;
                            state.form = None;
                        }
                        page.refresh_team_responses(cx);
                    }
                    Ok(Err(error)) => state.error = Some(error_label(&error)),
                    Err(_) => state.error = Some(labels::TEAM_RESPONSE_FAILED),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn write_team_response(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.team.responses;
        if state.saving {
            return;
        }
        let Some(form) = &state.form else {
            return;
        };
        let id = state.selected;
        let name = form.name.read(cx).value().to_string();
        let description = Some(form.description.read(cx).value().to_string());
        let message = form.message.read(cx).value().to_string();
        if name.trim().is_empty() || message.trim().is_empty() {
            state.error = Some(if name.trim().is_empty() {
                labels::TEAM_RESPONSE_NAME_BLANK
            } else {
                labels::TEAM_RESPONSE_MESSAGE_BLANK
            });
            cx.notify();
            return;
        }
        let Some(domains) = self.data.domains.clone() else {
            state.error = Some(labels::TEAM_RESPONSE_FAILED);
            cx.notify();
            return;
        };
        state.saving = true;
        state.error = None;
        state.loading = false;
        let editing_generation = state.editing_generation;
        let task = domains.runtime.spawn(async move {
            if let Some(id) = id {
                dispatch_update_saved_response(
                    &domains.requests,
                    UpdateSavedResponseInput {
                        response: UpdateResponse {
                            id,
                            name,
                            message,
                            description,
                        },
                    },
                )
                .await
                .map(|_| Some(id))
            } else {
                dispatch_create_saved_response(
                    &domains.requests,
                    CreateSavedResponseInput {
                        response: CreateResponse {
                            name,
                            message,
                            description,
                            source_session: None,
                        },
                    },
                )
                .await
                .map(|output| Some(output.response.id))
            }
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |page, cx| {
                page.team.responses.saving = false;
                match result {
                    Ok(Ok(id)) => {
                        if page.team.responses.editing_generation == editing_generation {
                            page.team.responses.selected = id;
                            if id.is_none() {
                                page.team.responses.form = None;
                            }
                        }
                        page.refresh_team_responses(cx);
                    }
                    Ok(Err(error)) => page.team.responses.error = Some(error_label(&error)),
                    Err(_) => page.team.responses.error = Some(labels::TEAM_RESPONSE_FAILED),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

pub(super) fn render(page: &WorkshopPage, cx: &mut Context<WorkshopPage>) -> Div {
    let Some(search) = page.library_search() else {
        return div();
    };
    let query = search.read(cx).value().trim().to_lowercase();
    let state = &page.team.responses;
    let mut rail = div().flex().flex_col();
    let mut cards = page.library_cards();
    cards.drafting(state.form.is_some() && state.selected.is_none());
    let mut matches = 0;
    for entry in &state.entries {
        let id = entry.id;
        let meta = if entry.source_session.is_some() {
            labels::TEAM_RESPONSE_SAVED_FROM_CHAT
        } else {
            labels::TEAM_RESPONSE_YOURS
        };
        if !entry.name.to_lowercase().contains(&query) && !meta.to_lowercase().contains(&query) {
            cards.hidden(id.to_string());
            continue;
        }
        matches += 1;
        let (rename_target, delete_target) = (cx.weak_entity(), cx.weak_entity());
        let menu = library::CardMenu::new(
            library::ItemAction::offered(move |window, cx| {
                let _ = rename_target.update(cx, |page, cx| {
                    if page.team.responses.selected != Some(id) {
                        page.select_team_response(id, window, cx);
                    }
                    if let Some(form) = &page.team.responses.form {
                        library::focus_name(&form.name, window, cx);
                    }
                });
            }),
            library::ItemAction::offered(move |_, cx| {
                let _ = delete_target.update(cx, |page, cx| page.delete_team_response(id, cx));
            }),
        );
        cards.push(
            id.to_string(),
            entry.name.clone(),
            library::workshop_card(
                gpui::ElementId::Name(id.to_string().into()),
                entry.name.clone(),
                entry
                    .description
                    .as_deref()
                    .filter(|description| !description.trim().is_empty())
                    .unwrap_or(meta)
                    .to_owned(),
                state.selected == Some(id),
                library::pill(
                    if entry.source_session.is_some() {
                        labels::CARD_FROM_CHAT
                    } else {
                        labels::CARD_LOCAL
                    },
                    if entry.source_session.is_some() {
                        library::PillTone::Cyan
                    } else {
                        library::PillTone::Green
                    },
                    cx,
                ),
                (
                    library::CardIcon::Glyph(gpui_kit::component::IconName::SquareTerminal),
                    entry.updated_at.checked_mul(1000),
                ),
                cx,
            ),
            cx.listener(move |page, _, window, cx| page.select_team_response(id, window, cx)),
            menu,
        );
    }
    if matches == 0 && !state.loading && state.error.is_none() {
        let note = if query.is_empty() {
            labels::TEAM_EMPTY
        } else {
            labels::LIBRARY_NO_MATCHES
        };
        rail = rail.child(library::list_note(note, cx));
    }
    let actions = state.selected.and_then(|id| cards.actions(&id.to_string()));
    let rail = cards.render(rail, cx);
    let create = library::new_button("team-response-new", labels::TEAM_RESPONSE_NEW)
        .on_click(cx.listener(|page, _, window, cx| page.new_team_response(window, cx)));
    let sidebar = library::sidebar(
        "team-responses-scroll",
        labels::TEAM_RESPONSES,
        create,
        search,
        rail,
        cx,
    );
    let Some(form) = &state.form else {
        let detail = match state.error {
            Some(error) => library::empty_detail(error, cx),
            None if state.loading => library::empty_detail(labels::TEAM_LOADING, cx),
            None => library::empty_detail(labels::TEAM_SELECT, cx),
        };
        return library::frame(sidebar, detail, cx);
    };
    let entry = state
        .selected
        .and_then(|id| state.entries.iter().find(|entry| entry.id == id));
    let unchanged = entry.is_some_and(|entry| {
        form.name.read(cx).value().as_ref() == entry.name.as_str()
            && form.description.read(cx).value().trim() == entry.description.as_deref().unwrap_or_default()
            && form.message.read(cx).value().as_ref() == entry.message.as_str()
    });
    let icon = library::CardIcon::Glyph(gpui_kit::component::IconName::SquareTerminal);
    let header = match (entry, actions) {
        (Some(entry), Some(actions)) => {
            let meta = if entry.source_session.is_some() {
                labels::TEAM_RESPONSE_SAVED_FROM_CHAT
            } else {
                labels::TEAM_RESPONSE_YOURS
            };
            let subtitle = entry
                .description
                .as_deref()
                .filter(|description| !description.trim().is_empty())
                .unwrap_or(meta)
                .to_owned();
            let pill = if entry.source_session.is_some() {
                labels::CARD_FROM_CHAT
            } else {
                labels::CARD_LOCAL
            };
            library::DetailHeader::new(icon, entry.name.clone(), subtitle)
                .pill(library::pill(
                    pill,
                    if entry.source_session.is_some() {
                        library::PillTone::Cyan
                    } else {
                        library::PillTone::Green
                    },
                    cx,
                ))
                .actions(actions)
        }
        _ => library::DetailHeader::new(icon, labels::TEAM_RESPONSE_NEW, labels::LIBRARY_NOT_SAVED)
            .pill(library::pill(labels::LIBRARY_DRAFT, library::PillTone::Yellow, cx)),
    }
    .name(&form.name);
    // The chat a command was saved from rests on the Message rule's right.
    let source = entry
        .and_then(|entry| entry.source_session.as_ref())
        .map(|source| library::muted(labels::team_response_source(&source.title), cx));
    let message = div().flex_1().min_h(rems(16.0)).min_w_0().child(
        Editor::new(&form.message)
            .disabled(state.saving)
            .w_full()
            .h_full(),
    );
    let fields = div()
        .flex_1()
        .min_h_0()
        .px_3()
        .py_4()
        .flex()
        .flex_col()
        .gap(px(28.0))
        .child(library::field(
            labels::TEAM_RESPONSE_DESCRIPTION,
            Input::new(&form.description)
                .disabled(state.saving)
                .w_full(),
            cx,
        ))
        .child(
            library::section(
                labels::TEAM_RESPONSE_MESSAGE,
                source,
                div().flex().flex_col().flex_1().min_h_0().child(message),
                cx,
            )
            .flex_1()
            .min_h_0(),
        );
    // An unchanged command has nothing to save, so both buttons rest disabled.
    let mut footer = library::DetailFooter::new(
        library::cancel_button("team-response-discard")
            .disabled(state.saving || unchanged)
            .on_click(cx.listener(|page, _, window, cx| {
                if let Some(id) = page.team.responses.selected {
                    page.select_team_response(id, window, cx);
                } else {
                    page.new_team_response(window, cx);
                }
            })),
        library::save_button("team-response-save")
            .disabled(state.saving || unchanged)
            .on_click(cx.listener(|page, _, _, cx| page.write_team_response(cx))),
    );
    if let Some(error) = state.error {
        footer = footer.error(error);
    }
    let body = div()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .flex()
        .flex_col()
        .child(fields);
    library::frame(sidebar, library::detail_fill(header, body, footer, cx), cx)
}
