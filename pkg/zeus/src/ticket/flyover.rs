use std::path::PathBuf;

use gpui::StatefulInteractiveElement;
use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Styled as _, Subscription, Window, div, px,
};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, button::ButtonVariants as _};
use tokio::sync::watch;

use super::page::{TicketPage, TicketPageEvent};
use crate::settings::store::AssistantReadingSettings;
use hades::ticket::{Ticket, TicketId};
use hermes::DiscussBridge;
use {
    crate::application::shell::services::DomainServices, crate::components::Button, crate::labels::tickets_ui as labels,
};

pub(crate) enum TicketFlyoverEvent {
    DismissRequested,
    OpenTicket(Ticket),
    Page(TicketPageEvent),
}

pub(crate) struct TicketFlyover {
    ticket_id: TicketId,
    page: Entity<TicketPage>,
    /// Rendered inside a page's sidebar instead of as a full-height overlay.
    docked: bool,
    focus: FocusHandle,
    _events: Subscription,
}

impl EventEmitter<TicketFlyoverEvent> for TicketFlyover {}

impl TicketFlyover {
    pub(crate) fn new(
        ticket_id: TicketId,
        domains: DomainServices,
        bridge: DiscussBridge,
        reading: watch::Receiver<AssistantReadingSettings>,
        config_dir: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let page = cx.new(|cx| {
            let mut page = TicketPage::new(ticket_id.clone(), domains, bridge, reading, config_dir, window, cx);
            page.set_flyover(cx);
            page
        });
        let events = cx.subscribe(&page, |_, _, event, cx| {
            let event = match event {
                TicketPageEvent::Chat(event) => TicketPageEvent::Chat(event.clone()),
                TicketPageEvent::Dashboard => TicketPageEvent::Dashboard,
                TicketPageEvent::ExecuteCommand(id, context) => TicketPageEvent::ExecuteCommand(id, context.clone()),
                TicketPageEvent::OpenProject(id) => TicketPageEvent::OpenProject(id.clone()),
                TicketPageEvent::NavigateProject(id) => TicketPageEvent::NavigateProject(id.clone()),
                TicketPageEvent::OpenSession(id) => TicketPageEvent::OpenSession(*id),
            };
            cx.emit(TicketFlyoverEvent::Page(event));
        });
        Self {
            ticket_id,
            page,
            docked: false,
            focus: cx.focus_handle(),
            _events: events,
        }
    }

    /// Renders the ticket inside a page's sidebar: no backdrop and no fixed width.
    pub(crate) fn dock(&mut self, cx: &mut Context<Self>) {
        self.docked = true;
        cx.notify();
    }

    pub(crate) fn ticket_id(&self) -> &TicketId {
        &self.ticket_id
    }

    pub(crate) fn open_share_panel(&mut self, ticket_id: &TicketId, cx: &mut Context<Self>) {
        if &self.ticket_id == ticket_id {
            self.page
                .update(cx, |page, cx| page.open_share_panel(ticket_id, cx));
        }
    }

    pub(crate) fn ticket(&self, cx: &App) -> Option<Ticket> {
        self.page.read(cx).ticket()
    }

    pub(crate) fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
    }
}

impl Render for TicketFlyover {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The flyover's own actions sit at the right end of the page's tab row.
        let inset = if self.docked { 0.0 } else { 24.0 };
        // Small controls, centred in the 32px tab row like every other page bar's actions.
        let actions = div()
            .absolute()
            .top(px(inset))
            .right(px(inset))
            .h(px(31.0))
            .flex()
            .items_center()
            .gap_2()
            .child(
                Button::new("ticket-flyover-full-page")
                    .label(labels::OPEN_FULL_PAGE)
                    .outline()
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(ticket) = this.page.read(cx).ticket() {
                            cx.emit(TicketFlyoverEvent::OpenTicket(ticket));
                        }
                    })),
            )
            .child(
                Button::new("ticket-flyover-close")
                    .icon(IconName::Close)
                    .accessibility_label(labels::CLOSE_FLYOVER)
                    .ghost()
                    .small()
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(TicketFlyoverEvent::DismissRequested))),
            );
        if self.docked {
            return div()
                .id("ticket-flyover-docked")
                .relative()
                .size_full()
                .min_h_0()
                .flex()
                .flex_col()
                .child(div().flex_1().min_h_0().child(self.page.clone()))
                .child(actions);
        }
        let width = (window.bounds().size.width.as_f32() * 0.4)
            .clamp(540.0, 800.0)
            .min(window.bounds().size.width.as_f32() * 0.92);
        div()
            .absolute()
            .size_full()
            .top_0()
            .left_0()
            .id("ticket-flyover-backdrop")
            .bg(cx.theme().background.opacity(0.38))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(TicketFlyoverEvent::DismissRequested)))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right_0()
                    .w(px(width))
                    .flex()
                    .flex_col()
                    .bg(cx.theme().background)
                    .border_l_1()
                    .border_color(cx.theme().border)
                    .p(px(24.0))
                    .track_focus(&self.focus)
                    .id("ticket-flyover-panel")
                    .debug_selector(|| "ticket-flyover-panel".to_owned())
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(div().flex_1().min_h_0().child(self.page.clone()))
                    .child(actions),
            )
    }
}
