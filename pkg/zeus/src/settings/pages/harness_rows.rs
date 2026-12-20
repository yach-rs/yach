//! Harness row presentation and its caller-owned confirmation state.

use std::rc::Rc;

use corv::{DiscussSessionInfo, ProviderRuntimeState, ProviderRuntimeStatus};
use gpui::prelude::*;
use gpui::{AnyElement, App, ElementId, IntoElement, Window, div};
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, button::ButtonVariants as _, popover::Popover, switch::Switch,
};

use crate::{
    components::{Button, ProviderIcon},
    labels::harness_list as labels,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RowConfirm {
    Stop,
    Remove,
}

pub(super) type RowCallback = Rc<dyn Fn(&mut Window, &mut App)>;
pub(super) type ToggleCallback = Rc<dyn Fn(bool, &mut Window, &mut App)>;
pub(super) type ConfirmCallback = Rc<dyn Fn(Option<RowConfirm>, &mut Window, &mut App)>;

pub(super) struct HarnessRowProps {
    pub name: String,
    pub command: String,
    pub state: Option<ProviderRuntimeState>,
    pub working_chats: usize,
    pub expanded: bool,
    pub confirm: Option<RowConfirm>,
    pub on_toggle: ToggleCallback,
    pub on_retry: RowCallback,
    pub on_remove: RowCallback,
    pub on_expand: RowCallback,
    pub on_confirm: ConfirmCallback,
}

/// Counts active turns for this harness in the durable session inventory.
pub(super) fn working_chats(sessions: &[DiscussSessionInfo], provider: &str) -> usize {
    sessions
        .iter()
        .filter(|session| session.agent_name == provider && session.active_turn)
        .count()
}

/// Shared right-hand disclosure caret for every row on the Harnesses and Plugins page.
pub(super) fn row_disclosure_button(
    id: impl Into<ElementId>,
    expanded: bool,
    accessibility_label: &'static str,
) -> Button {
    Button::new(id)
        .ghost()
        .icon(if expanded {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        })
        .accessibility_label(accessibility_label)
}

/// Shared bottom adder row (`+ Add harness`, `+ Add plugin`) with the page's aligned right caret.
pub(super) fn render_adder_row(
    id: &'static str,
    disclosure_id: &'static str,
    label: &'static str,
    on_open: RowCallback,
    cx: &App,
) -> impl IntoElement {
    let hover = cx.theme().secondary;
    let open_row = on_open.clone();
    div()
        .id(id)
        .flex()
        .items_center()
        .gap_2()
        .py_2()
        .border_b_1()
        .border_color(cx.theme().border)
        .cursor_pointer()
        .hover(move |row| row.bg(hover))
        .on_click(move |_, window, cx| open_row(window, cx))
        .child(Icon::new(IconName::Plus).small())
        .child(div().flex_1().min_w_0().child(label))
        .child(row_disclosure_button(disclosure_id, false, label).on_click(move |_, window, cx| on_open(window, cx)))
}

/// Renders one row; the parent owns operations, confirmation and accordion state.
pub(super) fn render_harness_row(
    props: HarnessRowProps,
    panel: Option<AnyElement>,
    _window: &mut Window,
    cx: &mut App,
) -> impl IntoElement {
    let status = props.state.as_ref().map(|state| state.status);
    let running = status.is_some_and(|status| !matches!(status, ProviderRuntimeStatus::Stopped));
    let failure = props
        .state
        .as_ref()
        .and_then(|state| state.last_failure.as_ref());
    let (mark, color) = if failure.is_some() && !running {
        ("×", cx.theme().danger)
    } else if running {
        ("●", cx.theme().cyan)
    } else {
        ("○", cx.theme().muted_foreground)
    };
    let state_label = match status {
        Some(ProviderRuntimeStatus::Running) => labels::RUNNING,
        Some(ProviderRuntimeStatus::Starting) => labels::STARTING,
        Some(ProviderRuntimeStatus::AutoRestarting) => labels::RESTARTING,
        _ => labels::STOPPED,
    };
    let failure = failure.filter(|_| !running);
    let detail = failure.map_or_else(
        || labels::detail(&props.command, state_label),
        |failure| failure.message.clone(),
    );
    let id = |control| labels::control_id(&props.name, control);
    let confirm_menu = props.on_confirm.clone();
    let menu = Popover::new(id("menu"))
        .trigger(
            Button::new(id("menu-trigger"))
                .ghost()
                .label("⋮")
                .accessibility_label(labels::ACTIONS),
        )
        .content(move |_, _, _| {
            let confirm = confirm_menu.clone();
            div().child(
                Button::new("harness-remove-menu")
                    .ghost()
                    .label(labels::REMOVE_HARNESS)
                    .on_click(move |_, window, cx| confirm(Some(RowConfirm::Remove), window, cx)),
            )
        });
    let toggle = props.on_toggle.clone();
    let confirm_toggle = props.on_confirm.clone();
    let working = props.working_chats;
    let expand = props.on_expand.clone();
    let expand_row = props.on_expand.clone();
    let mut header = div()
        .id(id("row"))
        .flex()
        .items_center()
        .gap_2()
        .py_2()
        .cursor_pointer()
        .on_click(move |_, window, cx| expand_row(window, cx))
        .child(div().text_color(color).child(mark))
        .child(ProviderIcon::new(hades::utils::acp_registry::icon(&props.name)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(crate::labels::providers::registry_name(&props.name))
                .child(
                    div()
                        .text_color(if failure.is_some() {
                            cx.theme().danger
                        } else {
                            cx.theme().muted_foreground
                        })
                        .child(detail),
                ),
        );
    if failure.is_some() {
        let retry = props.on_retry.clone();
        header = header.child(
            Button::new(id("retry"))
                .text()
                .label(labels::RETRY)
                .on_click(move |_, window, cx| retry(window, cx)),
        );
    }
    header = header
        .child(
            div()
                .id(id("toggle-slot"))
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(
                    Switch::new(id("toggle"))
                        .checked(running)
                        .on_change(move |checked, window, cx| {
                            if !*checked && working > 0 {
                                confirm_toggle(Some(RowConfirm::Stop), window, cx);
                            } else {
                                toggle(*checked, window, cx);
                            }
                        }),
                ),
        )
        .child(menu)
        .child(
            row_disclosure_button(id("disclosure"), props.expanded, labels::DETAILS)
                .on_click(move |_, window, cx| expand(window, cx)),
        );
    let mut row = div()
        .flex()
        .flex_col()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(header);
    if let Some(confirm) = props.confirm {
        let cancel = props.on_confirm.clone();
        let done = props.on_confirm.clone();
        let toggle = props.on_toggle.clone();
        let remove = props.on_remove.clone();
        let (message, action) = match confirm {
            RowConfirm::Stop => (labels::stop_confirm(&props.name, working), labels::STOP),
            RowConfirm::Remove => (labels::remove_confirm(&props.name), labels::REMOVE),
        };
        row = row.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(message)
                .child(
                    Button::new(id("cancel"))
                        .label(labels::CANCEL)
                        .on_click(move |_, window, cx| cancel(None, window, cx)),
                )
                .child(
                    Button::new(id("confirm"))
                        .label(action)
                        .on_click(move |_, window, cx| {
                            match confirm {
                                RowConfirm::Stop => toggle(false, window, cx),
                                RowConfirm::Remove => remove(window, cx),
                            }
                            done(None, window, cx);
                        }),
                ),
        );
    }
    if props.expanded {
        row = row.children(panel);
    }
    row
}
