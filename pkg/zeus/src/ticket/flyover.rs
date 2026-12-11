use gpui::StatefulInteractiveElement;
use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Styled as _, Subscription, Window, div, px,
};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, button::ButtonVariants as _};
use tokio::sync::watch;

use super::page::{TicketPage, TicketPageEvent};
use crate::chat::ChatPageEvent;
use crate::settings::store::AssistantReadingSettings;
use hades::ticket::{Ticket, TicketId};
use hermes::DiscussBridge;
use {
    crate::application::shell::services::DomainServices, crate::application::theme::section_heading,
    crate::components::Button, crate::components::rail::rail_header, crate::labels::tickets_ui as labels,
};

pub(crate) enum TicketFlyoverEvent {
    DismissRequested,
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
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let page = cx.new(|cx| {
            let mut page = TicketPage::new(ticket_id.clone(), domains, bridge, reading, window, cx);
            page.set_flyover(cx);
            page.set_shown(true, cx);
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
                TicketPageEvent::OpenFile(source) => TicketPageEvent::OpenFile(source.clone()),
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
        self.page.update(cx, |page, cx| page.dock(cx));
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
        // Docked, the host draws the shared panel header around the page.
        if self.docked {
            return div()
                .id("ticket-flyover-docked")
                .w_full()
                .flex()
                .flex_col()
                .child(self.page.clone());
        }
        // As an overlay, the panel heads itself; its expand control opens the ticket page.
        let ticket = self.ticket(cx);
        let title = ticket
            .as_ref()
            .map(|ticket| ticket.title.clone())
            .unwrap_or_default();
        let actions = div()
            .flex()
            .items_center()
            .gap_1()
            .children(ticket.map(|ticket| {
                Button::new("ticket-flyover-expand")
                    .icon(IconName::Maximize)
                    .tooltip(labels::OPEN_FULL_PAGE)
                    .accessibility_label(labels::OPEN_FULL_PAGE)
                    .ghost()
                    .small()
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(TicketFlyoverEvent::Page(TicketPageEvent::Chat(
                            ChatPageEvent::OpenTicket(Box::new(ticket.clone())),
                        )));
                    }))
            }))
            .child(
                Button::new("ticket-flyover-close")
                    .icon(IconName::Close)
                    .tooltip(labels::CLOSE_FLYOVER)
                    .accessibility_label(labels::CLOSE_FLYOVER)
                    .ghost()
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.page.update(cx, |page, cx| page.set_shown(false, cx));
                        cx.emit(TicketFlyoverEvent::DismissRequested)
                    })),
            );
        let header = rail_header(div().min_w_0().truncate().child(section_heading(title)), actions)
            .pb_3()
            .border_b_1()
            .border_color(cx.theme().border);
        let width = crate::components::layout::flyover_width(window);
        div()
            .absolute()
            .size_full()
            .top_0()
            .left_0()
            .id("ticket-flyover-backdrop")
            .bg(cx.theme().background.opacity(0.38))
            .on_click(cx.listener(|this, _, _, cx| {
                this.page.update(cx, |page, cx| page.set_shown(false, cx));
                cx.emit(TicketFlyoverEvent::DismissRequested)
            }))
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
                    .child(header)
                    .child(div().flex_1().min_h_0().child(self.page.clone())),
            )
    }
}
