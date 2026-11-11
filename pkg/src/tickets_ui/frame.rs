use gpui::{Context, IntoElement, ParentElement as _, Styled as _, div};
use gpui_kit::component::{Disableable as _, button::ButtonVariants as _};

use super::page::{TicketPage, TicketPageEvent};
use crate::application_ui::{components::Button, labels::tickets_ui as labels};

/// Navigation actions without an implementation remain visibly unavailable.
pub(super) fn toolbar(cx: &mut Context<TicketPage>) -> impl IntoElement {
    div()
        .flex()
        .gap_4()
        .child(
            Button::new("ticket-dashboard")
                .label(labels::DASHBOARD)
                .on_click(cx.listener(|_, _, _, cx| cx.emit(TicketPageEvent::Dashboard))),
        )
        .child(
            Button::new("ticket-workshop-pending")
                .label(labels::WORKSHOP)
                .disabled(true),
        )
        .child(
            Button::new("ticket-start")
                .label(labels::JUST_DO_IT)
                .primary()
                .on_click(cx.listener(|page, _, _, cx| {
                    if let Some(ticket) = page.ticket() {
                        cx.emit(TicketPageEvent::ExecuteCommand(
                            crate::application_ui::commands::just_do_it::ID,
                            crate::application_ui::commands::CommandContext::Project(ticket.project_id),
                        ));
                    }
                })),
        )
        .child(
            Button::new("ticket-commands")
                .label(labels::COMMANDS)
                .on_click(cx.listener(|_, _, _, cx| cx.emit(TicketPageEvent::Commands))),
        )
}

pub(super) fn sonya() -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap_3()
        .child(labels::SONYA_UNAVAILABLE)
        .child(
            Button::new("ticket-sonya-disabled")
                .label(labels::SONYA_STEER)
                .disabled(true),
        )
}
