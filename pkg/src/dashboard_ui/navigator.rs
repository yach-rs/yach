use std::{cell::RefCell, rc::Rc, sync::Arc};

use gpui::{
    Context, ElementId, EventEmitter, InteractiveElement as _, IntoElement, ParentElement as _, Render, ScrollHandle,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_kit::component::{ActiveTheme as _, IconName, Selectable as _, button::ButtonVariants as _};

use crate::application_ui::{
    components::Button,
    labels::{dashboard as labels, tickets_ui as ticket_labels},
};
use crate::ticket::{TicketId, TicketReadView};

pub(super) enum NavigatorEvent {
    OpenTicket(TicketId),
    Start,
}

pub(super) struct ProjectNavigator {
    selected: Rc<RefCell<Option<TicketId>>>,
    tickets: Vec<TicketReadView>,
    open: bool,
    scroll: ScrollHandle,
}

impl EventEmitter<NavigatorEvent> for ProjectNavigator {}

impl ProjectNavigator {
    pub(super) fn new(selected: Rc<RefCell<Option<TicketId>>>) -> Self {
        Self {
            selected,
            tickets: Vec::new(),
            open: false,
            scroll: ScrollHandle::new(),
        }
    }
    pub(super) fn set_tickets(&mut self, tickets: Vec<TicketReadView>, cx: &mut Context<Self>) {
        self.tickets = tickets;
        cx.notify();
    }
}

impl Render for ProjectNavigator {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut root = div().absolute().top_0().left_0().child(
            div().absolute().top(px(56.0)).left(px(16.0)).child(
                Button::new("delivery-project-navigator-trigger")
                    .debug_selector(|| "delivery-project-navigator-trigger".into())
                    .ghost()
                    .compact()
                    .rounded(px(2.0))
                    .shadow_none()
                    .icon(IconName::Menu)
                    .accessibility_label(labels::NAVIGATOR)
                    .selected(self.open)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.open = !this.open;
                        cx.notify();
                    })),
            ),
        );
        if self.open {
            let mut panel = div()
                .id("delivery-project-navigator-panel")
                .debug_selector(|| "delivery-project-navigator-panel".into())
                .absolute()
                .top_0()
                .left_0()
                .h(window.bounds().size.height)
                .w(px(280.0))
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .bg(cx.theme().sidebar)
                .border_r_1()
                .border_color(cx.theme().border)
                .p_4()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    Button::new("navigator-close")
                        .label(labels::CLOSE_NAVIGATOR)
                        .ghost()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.open = false;
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("navigator-start")
                        .label(ticket_labels::JUST_DO_IT)
                        .ghost()
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(NavigatorEvent::Start))),
                );
            let mut projects = Vec::new();
            for ticket in &self.tickets {
                if !projects.contains(&ticket.ticket.project_id) {
                    projects.push(ticket.ticket.project_id.clone());
                }
            }
            for project in projects {
                let Some(first) = self
                    .tickets
                    .iter()
                    .find(|ticket| ticket.ticket.project_id == project)
                else {
                    continue;
                };
                panel = panel.child(first.project_name.clone());
                for ticket in self
                    .tickets
                    .iter()
                    .filter(|ticket| ticket.ticket.project_id == project)
                {
                    let id = ticket.ticket.id.clone();
                    let label = ticket.ticket.title.clone();
                    let selected = self.selected.borrow().as_ref() == Some(&id);
                    panel = panel.child(
                        Button::new(ElementId::NamedChild(
                            Arc::new(id.0.clone().into()),
                            "navigator-ticket".into(),
                        ))
                        .label(label)
                        .ghost()
                        .selected(selected)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open = false;
                            cx.emit(NavigatorEvent::OpenTicket(id.clone()));
                            cx.notify();
                        })),
                    );
                }
            }
            root = root.child(panel);
        }
        root
    }
}
