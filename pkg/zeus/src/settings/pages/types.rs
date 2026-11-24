use gpui::{App, Div, IntoElement, SharedString, div, prelude::*, px, rems};
use gpui_kit::component::ActiveTheme as _;

use crate::labels::identity as identity_labels;
use crate::labels::notifications as notification_labels;
use crate::labels::settings as labels;

pub(crate) type AreaView = gpui::AnyView;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Area {
    Desktop,
    Flow,
    Appearance,
    Knowledge,
    Discuss,
    Accounts,
    Identity,
    Terminal,
    Notifications,
}

// Mounted composition is Flow, Desktop, Terminal, Knowledge, Discuss, Accounts, Appearance, Identity, Notifications.
// ORDER, per-area arrays, and mounting grow together; existing indices are never reshuffled.

impl Area {
    /// Stable array position for per-area view state.
    pub(super) const fn index(self) -> usize {
        match self {
            Self::Desktop => 0,
            Self::Flow => 1,
            Self::Appearance => 2,
            Self::Knowledge => 3,
            Self::Discuss => 4,
            Self::Accounts => 5,
            Self::Identity => 6,
            Self::Terminal => 7,
            Self::Notifications => 8,
        }
    }

    /// Non-translatable element identity, separate from its display label.
    pub(super) const fn id(self) -> &'static str {
        match self {
            Self::Desktop => "settings-area-desktop",
            Self::Flow => "settings-area-flow",
            Self::Appearance => "settings-area-appearance",
            Self::Knowledge => "settings-area-knowledge",
            Self::Discuss => "settings-area-discuss",
            Self::Accounts => "settings-area-accounts",
            Self::Identity => "settings-area-identity",
            Self::Terminal => "settings-area-terminal",
            Self::Notifications => "settings-area-notifications",
        }
    }

    /// Non-translatable identity for the local jump control.
    pub(super) const fn jump_id(self) -> &'static str {
        match self {
            Self::Desktop => "settings-jump-desktop",
            Self::Flow => "settings-jump-flow",
            Self::Appearance => "settings-jump-appearance",
            Self::Knowledge => "settings-jump-knowledge",
            Self::Discuss => "settings-jump-discuss",
            Self::Accounts => "settings-jump-accounts",
            Self::Identity => "settings-jump-identity",
            Self::Terminal => "settings-jump-terminal",
            Self::Notifications => "settings-jump-notifications",
        }
    }

    pub(super) const fn title(self) -> &'static str {
        match self {
            Self::Desktop => labels::DESKTOP,
            Self::Flow => labels::FLOW,
            Self::Appearance => labels::APPEARANCE,
            Self::Knowledge => labels::KNOWLEDGE,
            Self::Discuss => labels::DISCUSS,
            Self::Accounts => labels::ACCOUNTS,
            Self::Identity => identity_labels::AREA_TITLE,
            Self::Terminal => labels::TERMINAL_TITLE,
            Self::Notifications => notification_labels::SETTINGS_AREA,
        }
    }
}

/// Supporting text beneath a label or after a change: smaller and muted.
pub(super) fn hint(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_size(rems(0.875))
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

/// Keeps an action at its own width, left-aligned, inside a stacked column.
pub(super) fn action(button: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(button)
}

/// One aligned preference row: label and optional hint on the left, control on the right.
pub(super) fn preference_row(
    label: &'static str,
    hint_text: Option<&'static str>,
    control: impl IntoElement,
    cx: &App,
) -> Div {
    div()
        .w_full()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(24.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(label)
                .when_some(hint_text, |column, text| column.child(hint(text, cx))),
        )
        .child(div().flex_shrink_0().child(control))
}

/// A label above its control, for stacked form fields.
pub(super) fn labeled(label: &'static str, control: impl IntoElement, cx: &App) -> Div {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(hint(label, cx))
        .child(control)
}

/// Inset surface for an inline form opened inside an area: darker, square, thin edge.
pub(super) fn form_panel(cx: &App) -> Div {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .p(px(20.0))
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().background)
}

/// Right-aligned closing actions of a form.
pub(super) fn form_actions() -> Div {
    div()
        .w_full()
        .flex()
        .flex_row()
        .justify_end()
        .gap(px(8.0))
        .pt(px(4.0))
}
