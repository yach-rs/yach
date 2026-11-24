//! Personal saved Responses in the composer's utility footer.

use aves::bus::BusRpcContext;
use gpui::{
    Anchor, AnyElement, Context, Entity, Focusable as _, IntoElement, KeyDownEvent, ParentElement as _, Window, div,
    prelude::*, px, rems,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _,
    button::ButtonVariants as _,
    input::{Input, InputEvent, InputState},
    popover::Popover,
};
use uuid::Uuid;

use super::{Composer, ComposerEvent};
use hades::user::{ListSavedResponsesInput, SavedResponse, dispatch_list_saved_responses};
use {crate::components::Button, crate::labels::chat as labels};

pub(super) struct ResponsesPicker {
    /// Bus context for the public saved-response operations.
    pub(super) user: Option<BusRpcContext>,
    search: Entity<InputState>,
    query: String,
    entries: Vec<SavedResponse>,
    selected: Option<Uuid>,
    generation: u64,
    open: bool,
    loading: bool,
    failed: bool,
    workshop_visible: bool,
}

impl ResponsesPicker {
    pub(super) fn new(search: Entity<InputState>) -> Self {
        Self {
            user: None,
            search,
            query: String::new(),
            entries: Vec::new(),
            selected: None,
            generation: 0,
            open: false,
            loading: false,
            failed: false,
            workshop_visible: false,
        }
    }

    fn matching(&self) -> Vec<&SavedResponse> {
        let query = self.query.trim().to_lowercase();
        self.entries
            .iter()
            .filter(|response| {
                response.name.to_lowercase().contains(&query) || response.message.to_lowercase().contains(&query)
            })
            .collect()
    }

    fn reconcile_selection(&mut self) {
        let matches = self.matching();
        let selected = self
            .selected
            .filter(|id| matches.iter().any(|entry| entry.id == *id))
            .or_else(|| matches.first().map(|entry| entry.id));
        self.selected = selected;
    }
}

impl Composer {
    /// Enables the Workshop link without restricting access to the picker.
    pub(crate) fn set_workshop_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        self.responses.workshop_visible = visible;
        cx.notify();
    }

    /// Re-reads Responses, retaining the search and any still-matching selection.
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
                    Ok(Ok(output)) => {
                        this.responses.entries = output.responses;
                        this.responses.reconcile_selection();
                    }
                    _ => this.responses.failed = true,
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn response_search_changed(
        &mut self,
        state: &Entity<InputState>,
        event: &InputEvent,
        cx: &mut Context<Self>,
    ) {
        if matches!(event, InputEvent::Change) {
            self.responses.query = state.read(cx).value().to_string();
            self.responses.reconcile_selection();
            cx.notify();
        }
    }

    fn choose_response(&mut self, send: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.responses.loading || self.responses.failed || self.responses.user.is_none() {
            return;
        }
        let Some(message) = self
            .responses
            .matching()
            .into_iter()
            .find(|response| Some(response.id) == self.responses.selected)
            .map(|response| response.message.clone())
        else {
            return;
        };
        if send {
            self.send_standalone_text(&message, cx);
        } else {
            self.input
                .update(cx, |state, cx| state.insert(message, window, cx));
        }
        self.responses.open = false;
        window.focus(&self.input.read(cx).focus_handle(cx), cx);
        cx.notify();
    }

    fn response_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "up" | "down" => {
                let matching = self.responses.matching();
                let index = matching
                    .iter()
                    .position(|entry| Some(entry.id) == self.responses.selected)
                    .unwrap_or(0);
                let next = if event.keystroke.key == "up" {
                    index.saturating_sub(1)
                } else {
                    (index + 1).min(matching.len().saturating_sub(1))
                };
                self.responses.selected = matching.get(next).map(|entry| entry.id);
                cx.stop_propagation();
                cx.notify();
            }
            "enter" => {
                let modifiers = event.keystroke.modifiers;
                if modifiers.secondary(cx) && modifiers.number_of_modifiers() == 1 {
                    self.choose_response(true, window, cx);
                } else if !modifiers.modified() {
                    self.choose_response(false, window, cx);
                } else {
                    return;
                }
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    pub(super) fn render_responses_popover(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let composer = cx.weak_entity();
        let on_close = cx.weak_entity();
        let focus = self.responses.search.read(cx).focus_handle(cx);
        Popover::new("chat-responses-menu")
            .anchor(Anchor::BottomLeft)
            .open(self.responses.open)
            .track_focus(&focus)
            .on_open_change(move |open, _, cx| {
                if !*open {
                    let _ = on_close.update(cx, |this, cx| {
                        this.responses.open = false;
                        cx.notify();
                    });
                }
            })
            .trigger(
                Button::new("chat-responses")
                    .label(labels::RESPONSES)
                    .selected(self.responses.open)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.responses.open = !this.responses.open;
                        if this.responses.open {
                            this.commands_open = false;
                            this.refresh_responses(cx);
                            window.focus(&this.responses.search.read(cx).focus_handle(cx), cx);
                        }
                        cx.notify();
                    })),
            )
            .content(move |_, _, cx| {
                composer
                    .update(cx, |this, cx| this.render_responses_picker(cx))
                    .unwrap_or_else(|_| div().into_any_element())
            })
    }

    fn render_responses_picker(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, selected, border, primary) = (theme.muted_foreground, theme.selection, theme.border, theme.primary);
        let mut list = div()
            .id("chat-responses-list")
            .flex()
            .flex_col()
            .max_h(px(320.0))
            .overflow_y_scroll();
        let entries = self.responses.matching();
        if self.responses.user.is_none() {
            list = list.child(labels::RESPONSES_UNAVAILABLE);
        } else if self.responses.loading {
            list = list.child(labels::RESPONSES_LOADING);
        } else if self.responses.failed {
            list = list.child(labels::RESPONSES_FAILED);
        } else if entries.is_empty() {
            list = list.child(labels::RESPONSES_EMPTY);
        } else {
            for (index, entry) in entries.into_iter().enumerate() {
                let id = entry.id;
                list = list.child(
                    div()
                        .id(("chat-response", index))
                        .flex()
                        .flex_col()
                        .px(px(12.0))
                        .py(px(8.0))
                        .cursor_pointer()
                        .when(Some(id) == self.responses.selected, |row| row.bg(selected))
                        .hover(|row| row.bg(selected))
                        .child(div().text_size(rems(0.8125)).child(entry.name.clone()))
                        .child(
                            div()
                                .text_size(rems(0.75))
                                .text_color(muted)
                                .truncate()
                                .child(entry.message.clone()),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.responses.selected = Some(id);
                            this.choose_response(false, window, cx);
                        })),
                );
            }
        }
        div()
            .flex()
            .flex_col()
            .gap_2()
            .w(rems(36.0))
            .capture_key_down(cx.listener(Self::response_key_down))
            .child(
                Input::new(&self.responses.search)
                    .focus_bordered(false)
                    .aria_label(labels::RESPONSE_SEARCH)
                    .w_full(),
            )
            .child(list)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .pt(px(8.0))
                    .border_t_1()
                    .border_color(border)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(rems(0.75))
                            .text_color(muted)
                            .child(labels::RESPONSES_KEYS),
                    )
                    .child(
                        Button::new("chat-responses-manage")
                            .link()
                            .xsmall()
                            .when(self.responses.workshop_visible, |button| button.text_color(primary))
                            .label(labels::RESPONSES_MANAGE)
                            .disabled(!self.responses.workshop_visible)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.responses.open = false;
                                cx.emit(ComposerEvent::ManageResponses);
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element()
    }
}
