//! Presentation for a link to a ticket or another Yach destination.

use gpui::{App, Div, ElementId, ParentElement as _, Styled as _, div, px};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, button::ButtonVariants as _};

use crate::components::Button;
use crate::components::library::MenuRun;

/// The host resolves the destination and supplies its current display and activation.
pub(crate) struct TicketLinkRow {
    pub(crate) title: String,
    pub(crate) secondary: String,
    pub(crate) action: &'static str,
    pub(crate) unavailable: Option<&'static str>,
    pub(crate) on_open: MenuRun,
}

/// Draws the compact, ruled link row; the host owns resolution and navigation.
pub(crate) fn ticket_link_row(id: impl Into<ElementId>, row: TicketLinkRow, cx: &App) -> Div {
    let mut content = div()
        .flex()
        .items_center()
        .gap(px(12.0))
        .w_full()
        .border_t_1()
        .border_b_1()
        .border_color(cx.theme().border)
        .py(px(8.0))
        .child(Icon::default().data(TICKET).with_size(px(20.0)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(row.title)
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(row.secondary),
                ),
        );
    if let Some(reason) = row.unavailable {
        content = content.child(div().text_color(cx.theme().muted_foreground).child(reason));
    } else {
        let on_open = row.on_open;
        content = content.child(
            Button::new(id)
                .ghost()
                .label(row.action)
                .on_click(move |_, window, cx| on_open(window, cx)),
        );
    }
    content
}

// Phosphor Icons, Copyright (c) 2023 Phosphor Icons, MIT License.
const TICKET: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" fill="currentColor"><path d="M232,112a8,8,0,0,0,8-8V64a16,16,0,0,0-16-16H32A16,16,0,0,0,16,64v40a8,8,0,0,0,8,8,16,16,0,0,1,0,32,8,8,0,0,0-8,8v40a16,16,0,0,0,16,16H224a16,16,0,0,0,16-16V152a8,8,0,0,0-8-8,16,16,0,0,1,0-32Zm-8-14.12a32,32,0,0,0,0,60.24V192H32V158.12a32,32,0,0,0,0-60.24V64H224ZM96,96v64a8,8,0,0,0,16,0V96a8,8,0,0,0-16,0Z"/></svg>"#;
