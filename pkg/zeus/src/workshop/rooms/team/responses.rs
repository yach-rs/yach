use gpui::prelude::FluentBuilder as _;
use gpui::{
    AppContext as _, Context, Div, Entity, IntoElement as _, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _,
    button::ButtonVariants as _,
    input::{Editor, EditorState, Input, InputState},
};
use uuid::Uuid;

use crate::workshop::WorkshopPage;
use hades::user::{
    CreateResponse, CreateSavedResponseInput, DeleteSavedResponseInput, ListSavedResponsesInput, SavedResponse,
    UpdateResponse, UpdateSavedResponseInput, UserError, dispatch_create_saved_response,
    dispatch_delete_saved_response, dispatch_list_saved_responses, dispatch_update_saved_response,
};
use {
    crate::application::theme, crate::components::Button, crate::components::library, crate::labels::workshop as labels,
};

#[derive(Default)]
pub(super) struct ResponseState {
    pub(super) entries: Vec<SavedResponse>,
    selected: Option<Uuid>,
    form: Option<Form>,
    generation: u64,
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
    pub(super) fn refresh_team_responses(&mut self, cx: &mut Context<Self>) {
        self.team.responses.generation = self.team.responses.generation.wrapping_add(1);
        let generation = self.team.responses.generation;
        let Some(domains) = self.data.domains.clone() else {
            self.team.responses.error = Some(labels::TEAM_RESPONSE_FAILED);
            self.team.responses.loading = false;
            cx.notify();
            return;
        };
        self.team.responses.loading = true;
        let task = domains
            .runtime
            .spawn(async move { dispatch_list_saved_responses(&domains.requests, ListSavedResponsesInput {}).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |page, cx| {
                let state = &mut page.team.responses;
                if state.generation != generation {
                    return;
                }
                state.loading = false;
                match result {
                    Ok(Ok(output)) => {
                        state.entries = output.responses;
                        state.error = None;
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
        state.generation = state.generation.wrapping_add(1);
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
    let mut cards = library::Cards::default();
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
        let target = cx.weak_entity();
        let mark = gpui::svg()
            .data(crate::components::YACH_MARK)
            .size(gpui::rems(1.0))
            .text_color(cx.theme().green);
        cards.push_with_action(
            id.to_string(),
            entry.name.clone(),
            library::marked_card(
                gpui::ElementId::Name(id.to_string().into()),
                div().child(entry.name.clone()).into_any_element(),
                meta,
                state.selected == Some(id),
                None,
                (mark, entry.updated_at.checked_mul(1000)),
                cx,
            )
            .on_click(cx.listener(move |page, _, window, cx| page.select_team_response(id, window, cx))),
            move || {
                let target = target.clone();
                Button::new("team-response-delete")
                    .ghost()
                    .label(labels::TEAM_RESPONSE_DELETE)
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        let _ = target.update(cx, |page, cx| page.delete_team_response(id, cx));
                    })
            },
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
    let rail = page.render_library_cards(cards, rail, cx);
    let mut editor = div().flex_1().min_w_0().min_h_0().flex().flex_col().p_3();
    if state.loading {
        editor = editor.child(labels::TEAM_LOADING);
    }
    if let Some(error) = state.error {
        editor = editor.child(error);
    }
    if let Some(form) = &state.form {
        let entry = state
            .selected
            .and_then(|id| state.entries.iter().find(|entry| entry.id == id));
        let title = entry
            .map(|entry| entry.name.clone())
            .unwrap_or_else(|| labels::TEAM_RESPONSE_NEW.to_owned());
        let unchanged = entry.is_some_and(|entry| {
            form.name.read(cx).value().as_ref() == entry.name.as_str()
                && form.description.read(cx).value().trim() == entry.description.as_deref().unwrap_or_default()
                && form.message.read(cx).value().as_ref() == entry.message.as_str()
        });
        let muted = cx.theme().muted_foreground;
        editor = editor.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .p_3()
                .border_b_1()
                .border_color(cx.theme().border)
                .child(theme::section_heading(title))
                .when(unchanged && !state.saving, |row| {
                    row.child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(labels::TEAM_RESPONSE_SAVED),
                    )
                }),
        );
        let mut fields = div()
            .flex_1()
            .min_h_0()
            .p_3()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().text_xs().text_color(muted).child(labels::TEAM_NAME))
            .child(Input::new(&form.name).disabled(state.saving).w_full())
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(labels::TEAM_RESPONSE_DESCRIPTION),
            )
            .child(
                Input::new(&form.description)
                    .disabled(state.saving)
                    .w_full(),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(labels::TEAM_RESPONSE_MESSAGE),
            )
            .child(
                div().h(gpui::rems(20.0)).flex_none().child(
                    Editor::new(&form.message)
                        .disabled(state.saving)
                        .w_full()
                        .h_full(),
                ),
            );
        if let Some(source) = entry.and_then(|entry| entry.source_session.as_ref()) {
            fields = fields.child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(labels::team_response_source(&source.title)),
            );
        }
        let footer = div()
            .flex()
            .items_center()
            .gap_2()
            .p_3()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(
                Button::new("team-response-save")
                    .label(labels::TEAM_SAVE)
                    .primary()
                    .disabled(state.saving)
                    .on_click(cx.listener(|page, _, _, cx| page.write_team_response(cx))),
            )
            .child(
                Button::new("team-response-discard")
                    .label(labels::TEAM_RESPONSE_DISCARD)
                    .outline()
                    .disabled(state.saving)
                    .on_click(cx.listener(|page, _, window, cx| {
                        if let Some(id) = page.team.responses.selected {
                            page.select_team_response(id, window, cx);
                        } else {
                            page.new_team_response(window, cx);
                        }
                    })),
            )
            .child(div().flex_1());
        editor = editor.child(fields).child(footer);
    } else {
        editor = editor.child(labels::TEAM_SELECT);
    }
    let create = library::new_button("team-response-new", labels::TEAM_RESPONSE_NEW)
        .on_click(cx.listener(|page, _, window, cx| page.new_team_response(window, cx)));
    library::frame(
        library::sidebar(
            "team-responses-scroll",
            labels::TEAM_RESPONSES,
            create,
            search,
            rail,
            cx,
        ),
        library::detail("team-responses-detail", editor),
        cx,
    )
}
