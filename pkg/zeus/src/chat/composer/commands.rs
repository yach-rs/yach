//! The Command flyover: provider commands and saved responses in one list, opened by the button or a leading `/`.

use gpui::{AnyElement, Context, Entity, Focusable as _, IntoElement, ParentElement as _, Window, div, prelude::*, px};
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _,
    input::{Input, InputEvent, InputState, MoveDown, MoveUp},
};

use super::Composer;
use crate::chat::view_model::AdvertisedCommand;
use crate::labels::chat as labels;
use hades::user::SavedResponse;

impl Composer {
    pub(super) fn handle_command_search_event(
        &mut self,
        state: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Change => {
                let query = state.read(cx).value().to_string();
                if query != self.command_search_text {
                    self.command_search_text = query;
                    self.select_command_row(0);
                    cx.notify();
                }
            }
            InputEvent::PressEnter { .. } => {
                self.choose_command(window, cx);
            }
            _ => {}
        }
    }

    /// Applies the selected command or response; message Enter dispatch stays owned by this entity.
    pub(super) fn choose_command(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let query = self.picker_query(cx);
        let commands = filter_commands(&self.commands, &query);
        let Some(command) = commands.get(self.selected_command).copied() else {
            let index = self.selected_command.saturating_sub(commands.len());
            let Some(message) = self
                .matching_responses(&query)
                .get(index)
                .map(|response| response.message.clone())
            else {
                return false;
            };
            self.apply_response(message, window, cx);
            return true;
        };
        let mut value = String::from("/");
        value.push_str(&command.name);
        value.push(' ');
        if self.input.read(cx).value() == value {
            return false;
        }
        self.apply_command(value, window, cx);
        true
    }

    /// Writes the chosen command into the message input, closes the flyover and returns focus.
    pub(super) fn apply_command(&mut self, value: String, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |state, cx| {
            state.set_value(String::new(), window, cx);
            state.insert(value, window, cx);
        });
        self.commands_open = false;
        let focus = self.input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    fn picker_query(&self, cx: &Context<Self>) -> String {
        let input = self.input.read(cx).value().to_string();
        command_query(&input, &self.command_search_text, self.commands_open)
    }

    /// Number of selectable rows: matching commands, then matching responses.
    pub(super) fn picker_row_count(&self, cx: &Context<Self>) -> usize {
        let query = self.picker_query(cx);
        filter_commands(&self.commands, &query).len() + self.matching_responses(&query).len()
    }

    /// Flyover body: search (when opened from the button), commands, responses and a key legend.
    pub(super) fn render_command_picker(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, selected_bg, border) = (theme.muted_foreground, theme.selection, theme.border);
        let query = self.picker_query(cx);
        let commands = filter_commands(&self.commands, &query);
        let responses = self.matching_responses(&query);
        let mut list = div()
            .id("chat-command-list")
            .flex()
            .flex_col()
            .gap_1()
            .max_h(px(320.0))
            .overflow_y_scroll()
            .track_scroll(&self.command_scroll);
        for (index, command) in commands.iter().enumerate() {
            let name = command.name.clone();
            let detail = command
                .description
                .clone()
                .or_else(|| command.input_hint.clone());
            list = list.child(
                div()
                    .id(command_button_id(&name))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .px(px(12.0))
                    .py(px(8.0))
                    .rounded(px(2.0))
                    .cursor_pointer()
                    .when(index == self.selected_command, |row| row.bg(selected_bg))
                    .hover(|row| row.bg(selected_bg))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child(labels::slash_command(&name)),
                    )
                    .children(detail.map(|detail| {
                        div()
                            .text_size(px(12.0))
                            .text_color(muted)
                            .truncate()
                            .child(detail)
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let mut value = labels::slash_command(&name);
                        value.push(' ');
                        this.apply_command(value, window, cx);
                    })),
            );
        }
        let offset = commands.len();
        for (index, response) in responses.iter().enumerate() {
            let message = response.message.clone();
            list = list.child(
                div()
                    .id(("chat-response", index))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .px(px(12.0))
                    .py(px(8.0))
                    .rounded(px(2.0))
                    .cursor_pointer()
                    .when(offset + index == self.selected_command, |row| row.bg(selected_bg))
                    .hover(|row| row.bg(selected_bg))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child(response.name.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(muted)
                            .truncate()
                            .child(response_detail(response)),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.apply_response(message.clone(), window, cx);
                    })),
            );
        }
        let status = if self.responses.user.is_none() {
            Some(labels::RESPONSES_UNAVAILABLE)
        } else if self.responses.loading {
            Some(labels::RESPONSES_LOADING)
        } else if self.responses.failed {
            Some(labels::RESPONSES_FAILED)
        } else if commands.is_empty() && responses.is_empty() {
            Some(labels::NO_PICKER_MATCHES)
        } else {
            None
        };
        if let Some(status) = status {
            list = list.child(
                div()
                    .px(px(12.0))
                    .py(px(8.0))
                    .text_size(px(12.0))
                    .text_color(muted)
                    .child(status),
            );
        }
        let key = |glyph: IconName| {
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(18.0))
                .border_1()
                .border_color(border)
                .rounded(px(2.0))
                .child(Icon::new(glyph).xsmall())
        };
        let legend = div()
            .flex()
            .items_center()
            .justify_between()
            .pt(px(8.0))
            .border_t_1()
            .border_color(border)
            .text_size(px(12.0))
            .text_color(muted)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(key(IconName::ArrowUp))
                    .child(key(IconName::ArrowDown))
                    .child(labels::COMMANDS_NAVIGATE),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(18.0))
                            .border_1()
                            .border_color(border)
                            .rounded(px(2.0))
                            .child(labels::KEY_ENTER),
                    )
                    .child(labels::COMMANDS_SELECT),
            );
        let mut picker = div()
            .flex()
            .flex_col()
            .gap_2()
            .w(px(360.0))
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| this.move_command_selection(false, cx)))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| this.move_command_selection(true, cx)))
            .capture_key_down(cx.listener(Self::handle_key_down))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" && this.commands_open {
                    this.commands_open = false;
                    this.slash_query = None;
                    window.focus(&this.input.read(cx).focus_handle(cx), cx);
                    cx.stop_propagation();
                    cx.notify();
                }
            }));
        if self.commands_open {
            picker = picker.child(
                Input::new(&self.command_search)
                    .focus_bordered(false)
                    .aria_label(labels::COMMAND_SEARCH)
                    .prefix(Icon::new(IconName::Search).small().text_color(muted))
                    .w_full(),
            );
        }
        picker.child(list).child(legend).into_any_element()
    }
}

pub(super) fn slash_completion_active(value: &str) -> bool {
    slash_completion_query(value).is_some()
}

pub(super) fn slash_completion_query(value: &str) -> Option<String> {
    let value = value.trim_start();
    (value.starts_with('/') && !value.contains(char::is_whitespace))
        .then(|| value.trim_start_matches('/').to_lowercase())
}

pub(super) fn command_query(message: &str, search: &str, picker_open: bool) -> String {
    if picker_open {
        search.trim().to_lowercase()
    } else if slash_completion_active(message) {
        message.trim_start().trim_start_matches('/').to_lowercase()
    } else {
        String::new()
    }
}

pub(super) fn filter_commands<'a>(commands: &'a [AdvertisedCommand], query: &str) -> Vec<&'a AdvertisedCommand> {
    if query.is_empty() {
        return commands.iter().collect();
    }
    let mut matches: Vec<_> = commands
        .iter()
        .filter_map(|command| {
            let name = command.name.to_lowercase();
            let rank = if name == query {
                0
            } else if name.starts_with(query) {
                1
            } else if name.contains(query) {
                2
            } else if [command.description.as_deref(), command.input_hint.as_deref()]
                .into_iter()
                .flatten()
                .any(|text| text.to_lowercase().contains(query))
            {
                3
            } else {
                return None;
            };
            Some((rank, command))
        })
        .collect();
    matches.sort_by_key(|(rank, _)| *rank);
    matches.into_iter().map(|(_, command)| command).collect()
}

/// One line under a response's name: its description, else the message's first non-blank line.
fn response_detail(response: &SavedResponse) -> String {
    response.description.clone().unwrap_or_else(|| {
        response
            .message
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or_default()
            .to_owned()
    })
}

pub(super) fn command_button_id(name: &str) -> String {
    let mut id = String::from("chat-provider-command:");
    id.push_str(name);
    id
}
