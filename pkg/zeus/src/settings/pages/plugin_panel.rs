use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, Div, ElementId, Entity, IntoElement, PathPromptOptions, Window, div, px};
use gpui_kit::component::{
    ActiveTheme as _,
    button::ButtonVariants as _,
    input::{Input, InputState},
};
use hermes::plugins::{PluginState, PluginStatus};

use crate::{components::Button, labels::plugin_manage as labels};

pub(super) type PanelAction = Rc<dyn Fn(&mut Window, &mut App)>;
pub(super) type SavePathAction = Rc<dyn Fn(String, &mut Window, &mut App)>;

/// The owner retains the input for the lifetime of the expanded row.
pub(super) struct PluginPanelProps {
    pub status: PluginStatus,
    pub path_input: Entity<InputState>,
    pub on_toggle_retry: PanelAction,
    pub on_save_path: SavePathAction,
    pub on_cancel: PanelAction,
}

fn row(label: &'static str, value: impl IntoElement, cx: &App) -> Div {
    div()
        .flex()
        .w_full()
        .gap_4()
        .child(
            div()
                .w(px(130.0))
                .flex_shrink_0()
                .text_color(cx.theme().muted_foreground)
                .child(label),
        )
        .child(div().flex_1().min_w_0().child(value))
}

/// Renders one plugin's management details without owning the service or draft.
pub(super) fn render_plugin_panel(props: PluginPanelProps, _window: &mut Window, cx: &mut App) -> impl IntoElement {
    let PluginPanelProps {
        status,
        path_input,
        on_toggle_retry,
        on_save_path,
        on_cancel,
    } = props;
    let known = matches!(status.state, PluginState::Running)
        && (status.attached != 0 || !status.commands.is_empty() || status.has_space);
    let picker_input = path_input.clone();
    let save_input = path_input.clone();
    let initial_path = status.path.clone();
    let executable = div()
        .flex()
        .items_center()
        .gap_2()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(Input::new(&path_input).aria_label(labels::EXECUTABLE)),
        )
        .child(
            Button::new((ElementId::from("plugin-panel-choose"), status.id.clone()))
                .outline()
                .label(labels::CHOOSE_FILE)
                .on_click(move |_, window, cx| {
                    let receiver = cx.prompt_for_paths(PathPromptOptions {
                        files: true,
                        directories: false,
                        multiple: false,
                        prompt: Some(labels::CHOOSE_FILE.into()),
                    });
                    let input = picker_input.clone();
                    let handle = window.window_handle();
                    cx.spawn(async move |cx| {
                        if let Ok(Ok(Some(paths))) = receiver.await
                            && let Some(path) = paths.into_iter().next()
                        {
                            let _ = cx.update_window(handle, |_, window, cx| {
                                input.update(cx, |input, cx| {
                                    input.set_value(path.to_string_lossy().into_owned(), window, cx)
                                });
                            });
                        }
                    })
                    .detach();
                }),
        );
    let supports = if !known {
        labels::NOT_YET_KNOWN.to_owned()
    } else if status.harnesses.is_empty() {
        labels::NONE.to_owned()
    } else {
        status.harnesses.join(", ")
    };
    let mut commands = div().flex().flex_col().gap_1();
    if !known {
        commands = commands.child(labels::NOT_YET_KNOWN);
    } else if status.commands.is_empty() {
        commands = commands.child(labels::NONE);
    } else {
        for command in &status.commands {
            let mut item = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(command.command.label.clone())
                .child(command.command.slash.clone());
            if let Some(claim) = &command.claim {
                item = item
                    .child(labels::REPLACES_HARNESS_COMMAND)
                    .child(if claim.winning_sessions > 0 {
                        labels::CLAIM_ACTIVE
                    } else {
                        labels::CLAIM_INACTIVE
                    });
            }
            commands = commands.child(item);
        }
    }
    let sidebar = if !known {
        labels::NOT_YET_KNOWN
    } else if status.has_space {
        labels::SIDEBAR_AVAILABLE
    } else {
        labels::NONE
    };
    let mut panel = div()
        .w_full()
        .flex()
        .flex_col()
        .gap_3()
        .child(row(labels::EXECUTABLE, executable, cx))
        .child(row(labels::SUPPORTS, supports, cx))
        .child(row(labels::COMMANDS, commands, cx))
        .child(row(labels::SIDEBAR, sidebar, cx))
        .child(row(labels::CHATS, labels::open_in_chats(status.attached), cx));
    let failure = match &status.state {
        PluginState::Failed(error) => Some(error.clone()),
        PluginState::Incompatible { plugin, .. } => Some(labels::protocol_error(*plugin)),
        _ => None,
    };
    if let Some(error) = failure {
        panel = panel.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_color(cx.theme().danger)
                .child(error)
                .child(
                    Button::new((ElementId::from("plugin-panel-retry"), status.id.clone()))
                        .text()
                        .label(labels::RETRY)
                        .on_click(move |_, window, cx| on_toggle_retry(window, cx)),
                ),
        );
    }
    panel.child(
        div()
            .flex()
            .justify_end()
            .gap_2()
            .child(
                Button::new((ElementId::from("plugin-panel-cancel"), status.id.clone()))
                    .outline()
                    .label(labels::CANCEL)
                    .on_click(move |_, window, cx| on_cancel(window, cx)),
            )
            .child(
                Button::new((ElementId::from("plugin-panel-save"), status.id))
                    .primary()
                    .label(labels::SAVE)
                    .on_click(move |_, window, cx| {
                        let value = save_input.read(cx).value().to_string();
                        if value != initial_path {
                            on_save_path(value, window, cx);
                        }
                    }),
            ),
    )
}
