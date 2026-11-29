//! Shared page structure: page headers, section headers and the inline loading line.

use gpui::prelude::FluentBuilder as _;
use gpui::{App, Div, ElementId, IntoElement, ParentElement as _, SharedString, Styled as _, div, px, rems};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, button::ButtonVariants as _};

use crate::application::theme::ticket_heading;
use crate::components::Button;

/// The one single-column page layout for views without a library sidebar: a bordered panel of sections divided
/// by 1px rules, each built by [`settings_section`].
pub(crate) fn settings_page(sections: impl IntoIterator<Item = gpui::AnyElement>, cx: &App) -> Div {
    let border = cx.theme().border;
    div()
        .w_full()
        .flex()
        .flex_col()
        .border_1()
        .border_color(border)
        .rounded(px(4.0))
        .children(sections.into_iter().enumerate().map(|(index, section)| {
            div()
                .w_full()
                .when(index > 0, |row| row.border_t_1().border_color(border))
                .child(section)
        }))
}

/// One settings section: its title and a one-line muted description in a fixed left column, its controls to the
/// right.
pub(crate) fn settings_section(
    title: impl Into<SharedString>,
    description: Option<SharedString>,
    body: impl IntoElement,
    cx: &App,
) -> gpui::AnyElement {
    div()
        .w_full()
        .flex()
        .flex_row()
        .gap(px(32.0))
        .px(px(24.0))
        .py(px(20.0))
        .child(
            div()
                .w(px(280.0))
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .child(title.into()),
                )
                .children(description.map(|text| {
                    div()
                        .text_size(rems(0.8125))
                        .text_color(cx.theme().muted_foreground)
                        .child(text)
                })),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(body),
        )
        .into_any_element()
}

/// Total inset from the inner window edge for full-page sheets and onboarding screens.
pub(crate) const PAGE_GUTTER: f32 = 48.0;

/// Every workspace's inset from the left and right window edges; tops and bottoms run flush to the bars.
pub(crate) const PAGE_PADDING: f32 = 16.0;

/// One row of a ⋯ menu: a full-width quiet button whose label reads from the left edge, as menus do. Kit
/// centres a button's own label, so the label is a growing child instead.
pub(crate) fn menu_item(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    Button::new(id)
        .ghost()
        .small()
        .w_full()
        .child(div().flex_1().min_w_0().truncate().child(label.into()))
}

/// Supporting text beneath a label or after a change: smaller and muted.
pub(crate) fn hint(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_size(rems(0.875))
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

/// Keeps an action at its own width, left-aligned inside a stacked column.
pub(crate) fn action(button: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(button)
}

/// The one width every flyover takes over the page (ticket, project): two fifths of the window, between 540 and
/// 800px, never wider than the window leaves room for.
pub(crate) fn flyover_width(window: &gpui::Window) -> f32 {
    let window = window.bounds().size.width.as_f32();
    (window * 0.4).clamp(540.0, 800.0).min(window * 0.92)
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
        .child(section_title(text, trailing).mb(px(6.0)))
        .child(div().h(px(1.0)).bg(cx.theme().border))
}

/// A section header with a short fact beside its heading ("23 of 23 completed"), in the stage heading's quiet
/// 13px metadata, resting on the same rule.
pub(crate) fn section_header_meta(text: impl Into<SharedString>, meta: impl Into<SharedString>, cx: &App) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .child(
            div()
                .mb(px(6.0))
                .flex()
                .items_center()
                .gap_3()
                .child(ticket_heading(text))
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(cx.theme().muted_foreground)
                        .child(meta.into()),
                ),
        )
        .child(div().h(px(1.0)).bg(cx.theme().border))
}

/// A section header's heading and controls without the rule beneath, for a folded section.
pub(crate) fn section_title(text: impl Into<SharedString>, trailing: Option<impl IntoElement>) -> gpui::Div {
    div()
        .flex()
        .items_end()
        .justify_between()
        .gap(px(12.0))
        .child(ticket_heading(text))
        .children(trailing)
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
