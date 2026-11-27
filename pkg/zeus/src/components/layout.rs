//! Shared page structure: page headers, section headers and the inline loading line.

use gpui::{App, Div, IntoElement, ParentElement as _, SharedString, Styled as _, div, px, rems};
use gpui_kit::component::ActiveTheme as _;

use crate::application::theme::ticket_heading;

/// Total inset from the inner window edge for full-page sheets and onboarding screens.
pub(crate) const PAGE_GUTTER: f32 = 48.0;

/// Every workspace's inset from the left and right window edges; tops and bottoms run flush to the bars.
pub(crate) const PAGE_PADDING: f32 = 16.0;

/// Supporting text beneath a label or after a change: smaller and muted.
pub(crate) fn hint(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_size(rems(0.875))
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

/// Keeps an action at its own width, left-aligned inside a stacked column.
pub(crate) fn action(button: impl IntoElement) -> Div {
    div().flex().flex_row().items_center().gap(px(8.0)).child(button)
}

/// A titled section on delivery pages: the dashboard's group heading resting on a 1px rule.
pub(crate) fn section_header(text: impl Into<SharedString>, cx: &App) -> gpui::Div {
    section_header_with(text, None::<gpui::Div>, cx)
}

/// A section header whose controls (filters, a details toggle) sit right of the heading, above the full rule.
pub(crate) fn section_header_with(
    text: impl Into<SharedString>,
    trailing: Option<impl IntoElement>,
    cx: &App,
) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .child(
            div()
                .mb(px(6.0))
                .flex()
                .items_end()
                .justify_between()
                .gap(px(12.0))
                .child(ticket_heading(text))
                .children(trailing),
        )
        .child(div().h(px(1.0)).bg(cx.theme().border))
}

/// Every page's own bar under the app row: 32px with its 1px rule, matching the app row; pages put 28px under it.
pub(crate) fn page_header(content: impl IntoElement, cx: &App) -> gpui::Div {
    div()
        .w_full()
        .flex_none()
        .flex()
        .flex_col()
        .child(
            div()
                .w_full()
                .h(px(31.0))
                .flex()
                .items_center()
                .gap(px(16.0))
                .child(content),
        )
        .child(div().h(px(1.0)).bg(cx.theme().border))
}

/// Chat's info bar under its tabs: 44px with its 1px rule, Zed's toolbar height.
pub(crate) fn info_bar(content: impl IntoElement, cx: &App) -> gpui::Div {
    div()
        .w_full()
        .flex_none()
        .flex()
        .flex_col()
        .child(
            div()
                .w_full()
                .h(px(44.0))
                .flex()
                .items_center()
                .child(content),
        )
        .child(div().h(px(1.0)).bg(cx.theme().border))
}

/// An inline wait: Kit's spinner in the Active role beside a line naming what is loading.
pub(crate) fn loading_line(text: impl Into<SharedString>, cx: &App) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .py(px(12.0))
        .text_size(px(12.0))
        .text_color(cx.theme().muted_foreground)
        .child(gpui_kit::component::spinner::Spinner::new().color(cx.theme().cyan))
        .child(text.into())
}
