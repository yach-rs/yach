//! The list-and-detail library every Workshop lens draws: a bordered frame filling the page, a ruled side list
//! and a detail panel with one heading row, meta line and sections.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Div, ElementId, Fill, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    Stateful, Styled as _, div, rems,
};
use gpui_kit::component::{ActiveTheme as _, scroll::ScrollableElement as _};

use crate::application::theme::section_heading;

/// The bordered frame holding the side list and the detail pane; it grows to the bottom of the page.
pub(crate) fn frame(list: impl IntoElement, detail: impl IntoElement, cx: &App) -> Div {
    div()
        .flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .border_1()
        .border_color(cx.theme().border)
        .child(list)
        .child(detail)
}

/// The side list: a fixed-width, scrolling column of rows.
pub(crate) fn list<I: Into<ElementId>>(id: I, rows: Div, cx: &App) -> impl IntoElement + use<I> {
    div()
        .flex()
        .flex_col()
        .w(rems(19.0))
        .flex_shrink_0()
        .min_w_0()
        .min_h_0()
        .border_r_1()
        .border_color(cx.theme().border)
        .child(rows)
        .id(id.into())
        .overflow_y_scrollbar()
}

/// A list row: the name over a muted meta line, with optional trailing pills; ruled, tinted when chosen.
pub(crate) fn row(
    id: impl Into<ElementId>,
    name: AnyElement,
    meta: impl Into<SharedString>,
    chosen: bool,
    trailing: Option<Div>,
    cx: &App,
) -> Stateful<Div> {
    div()
        .id(id)
        .w_full()
        .flex()
        .items_center()
        .gap_2()
        .px_3()
        .py_2()
        .border_b_1()
        .border_color(cx.theme().border)
        .when(chosen, |row| row.bg(cx.theme().list_active))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(name)
                .child(
                    div()
                        .when(trailing.is_some(), |meta| meta.truncate())
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(meta.into()),
                ),
        )
        .children(trailing.map(|trailing| trailing.flex_none()))
}

/// The quiet line a list shows when it has no rows, or while it loads.
pub(crate) fn list_note(text: impl Into<SharedString>, cx: &App) -> Div {
    div().px_3().py_2().child(muted(text, cx))
}

/// A state pill: a coloured dot and a short label.
pub(crate) fn pill(label: impl Into<SharedString>, color: impl Into<Fill>, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex()
        .items_center()
        .gap_1()
        .px_2()
        .rounded_full()
        .bg(theme.secondary)
        .text_color(theme.foreground)
        .text_xs()
        .child(div().size(rems(0.3)).flex_none().rounded_full().bg(color))
        .child(label.into())
}

/// The scrolling detail pane beside the list.
pub(crate) fn detail(id: impl Into<ElementId>, panel: Div) -> impl IntoElement {
    div()
        .id(id.into())
        .flex_1()
        .min_w_0()
        .min_h_0()
        .child(panel)
        .overflow_y_scrollbar()
}

/// The detail pane's contents column.
pub(crate) fn panel() -> Div {
    div().flex().flex_col().gap_4().p_3()
}

/// The detail heading: the title on the left, its actions on the right.
pub(crate) fn heading(title: impl Into<SharedString>, actions: Option<Div>) -> Div {
    div()
        .flex()
        .items_end()
        .justify_between()
        .gap_3()
        .child(section_heading(title.into()))
        .children(actions.map(|actions| actions.flex().items_center().gap_2()))
}

/// A section of the detail pane: its heading, then its contents.
pub(crate) fn section(title: impl Into<SharedString>, actions: Option<Div>, body: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(heading(title, actions))
        .child(body)
}

/// Muted small text: meta lines, notes and field labels.
pub(crate) fn muted(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

/// A labelled form field: the muted label over its control.
pub(crate) fn field(label: impl Into<SharedString>, control: impl IntoElement, cx: &App) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(muted(label, cx))
        .child(control)
}
