//! Provider commands: the Commands flyover, slash completion and command filtering.

use gpui::{AnyElement, Context, Entity, Focusable as _, IntoElement, ParentElement as _, Window, div, prelude::*, px};
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _,
    input::{Input, InputEvent, InputState},
};

use super::Composer;
use crate::chat::view_model::AdvertisedCommand;
use crate::labels::chat as labels;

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
                    self.selected_command = 0;
                    cx.notify();
                }
            }
            InputEvent::PressEnter { .. } => {
                self.choose_command(window, cx);
            }
            _ => {}
        }
    }

    /// Applies the selected provider command; message Enter dispatch stays owned by this entity.
    pub(super) fn choose_command(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let commands = self.matching_commands(cx);
        let Some(command) = commands.get(self.selected_command).copied() else {
            let index = self.selected_command.saturating_sub(commands.len());
            if let Some((action, _, _)) = self.workshop_matching_actions().get(index).copied() {
                self.choose_workshop_action(action, cx);
                return true;
            }
            return false;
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

    pub(super) fn matching_commands(&self, cx: &Context<Self>) -> Vec<&AdvertisedCommand> {
        let input = self.input.read(cx).value().to_string();
        let query = command_query(&input, &self.command_search_text, self.commands_open);
        filter_commands(&self.commands, &query)
    }

    /// Flyover body: search (when opened from the button), the command list and a key legend.
    pub(super) fn render_command_picker(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, selected_bg, border) = (theme.muted_foreground, theme.selection, theme.border);
        let commands = self.matching_commands(cx);
        let mut list = div()
            .id("chat-command-list")
            .flex()
            .flex_col()
            .gap_1()
            .max_h(px(320.0))
            .overflow_y_scroll();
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
        if self.commands_open {
            list = list.children(self.workshop_command_rows(cx));
        }
        if commands.is_empty() && self.workshop_matching_actions().is_empty() {
            list = list.child(
                div()
                    .px(px(12.0))
                    .py(px(8.0))
                    .text_size(px(12.0))
                    .text_color(muted)
                    .child(labels::NO_ADVERTISED_COMMANDS),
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
        let mut picker = div().flex().flex_col().gap_2().w(px(360.0));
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
    (value.starts_with('/') && value.split_whitespace().nth(1).is_none())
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
    commands
        .iter()
        .filter(|command| {
            query.is_empty()
                || command.name.to_lowercase().contains(query)
                || command
                    .description
                    .as_ref()
                    .is_some_and(|text| text.to_lowercase().contains(query))
                || command
                    .input_hint
                    .as_ref()
                    .is_some_and(|text| text.to_lowercase().contains(query))
        })
        .collect()
}

pub(super) fn command_button_id(name: &str) -> String {
    let mut id = String::from("chat-provider-command:");
    id.push_str(name);
    id
}
