//! The project panel: what needs you in one project, at a glance. It lists the tickets that need you and the
//! ones in flight, the project folder's checked-out branch and this machine, and the next routine, then offers
//! Open project and New ticket. Everything else is one click away on the project page.

use aves::machine::MachineStatus;
use gpui::{
    App, Context, Div, EventEmitter, FocusHandle, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, button::ButtonVariants as _};

use crate::components::machine_row;
use crate::components::marks::ticket_mark_state;
use crate::components::masthead::next_task;
use crate::components::rail::{RailRow, rail_empty, rail_section};
use hades::project::ProjectDirtyCount;
use hades::ticket::{CurrentFactKind, ProjectId, Ticket, TicketReadView, TicketState};
use hermes::merge_ticket_order;
use {
    crate::application::shell::services::DomainServices, crate::application::theme, crate::components::Button,
    crate::components::project_store::ProjectStore, crate::labels::dashboard as dashboard_labels,
    crate::labels::project_view,
};

/// Stable identity reserved for the project flyover command.
pub(crate) const OPEN_PROJECT_FLYOVER_ID: &str = "yach.open-project-flyover";

pub(crate) enum ProjectFlyoverEvent {
    DismissRequested,
    /// Open one of the project's tickets.
    OpenTicket(Box<Ticket>),
    /// Open the project page.
    OpenProject(ProjectId),
    /// Open the project page with its New ticket dialog.
    NewTicket(ProjectId),
}

/// The project panel, as an overlay or docked in a page's sidebar.
pub(crate) struct ProjectFlyover {
    project_id: ProjectId,
    domains: DomainServices,
    /// This machine, from the last successful read; absence shows nothing rather than offline.
    machine: Option<MachineStatus>,
    generation: u64,
    /// Rendered inside a page's sidebar, whose header carries the title and close.
    docked: bool,
    focus: FocusHandle,
    _watch: Option<Subscription>,
}

impl EventEmitter<ProjectFlyoverEvent> for ProjectFlyover {}

impl ProjectFlyover {
    pub(crate) fn new(project_id: ProjectId, domains: DomainServices, cx: &mut Context<Self>) -> Self {
        // The panel follows its own project's unit of the store: tickets, order and context.
        let watch = ProjectStore::watch_project(&project_id.0, cx, |_: &mut Self, cx| cx.notify());
        let mut view = Self {
            project_id,
            domains,
            machine: None,
            generation: 0,
            docked: false,
            focus: cx.focus_handle(),
            _watch: watch,
        };
        view.refresh(cx);
        view
    }

    pub(crate) fn project_id(&self) -> &ProjectId {
        &self.project_id
    }

    /// The project's name, or the loading line until the store holds it.
    pub(crate) fn title(&self) -> String {
        match self.domains.store.projects() {
            Some(Ok(projects)) => projects
                .into_iter()
                .find(|project| project.id == self.project_id.0)
                .map_or_else(|| project_view::FAILED.to_owned(), |project| project.name),
            Some(Err(_)) => project_view::FAILED.to_owned(),
            None => project_view::LOADING.to_owned(),
        }
    }

    pub(crate) fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
    }

    /// Renders the panel inside a page's sidebar: no backdrop, no fixed width and no header of its own.
    pub(crate) fn dock(&mut self, cx: &mut Context<Self>) {
        self.docked = true;
        cx.notify();
    }

    /// Reads this machine's status; everything else comes from the store as it changes.
    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let domains = self.domains.clone();
        let task = self
            .domains
            .runtime
            .spawn(async move { machine_row::read_machine_facts(&domains).await.0 });
        cx.spawn(async move |weak, cx| {
            let machine = task.await.ok().flatten();
            let _ = weak.update(cx, |view, cx| {
                if view.generation == generation {
                    view.machine = machine;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The project's active tickets in its saved order.
    fn active_tickets(&self) -> Option<Vec<TicketReadView>> {
        let store = &self.domains.store;
        let tickets = store.project_tickets(&self.project_id.0)?.ok()?;
        let active = tickets
            .into_iter()
            .map(|ticket| ticket.view)
            .filter(|view| matches!(view.ticket.state, TicketState::Active | TicketState::Cancelling { .. }))
            .collect::<Vec<_>>();
        let listed = active
            .iter()
            .map(|view| view.ticket.id.clone())
            .collect::<Vec<_>>();
        let order = match store.ticket_order(&self.project_id.0) {
            Some(Ok(saved)) => merge_ticket_order(&saved, &listed),
            _ => listed,
        };
        Some(
            order
                .iter()
                .filter_map(|id| active.iter().find(|view| &view.ticket.id == id).cloned())
                .collect(),
        )
    }

    /// One ticket row: its state mark, title and current fact; a click opens the ticket.
    fn ticket_row(&self, index: usize, view: &TicketReadView, cx: &mut Context<Self>) -> impl IntoElement {
        let ticket = Box::new(view.ticket.clone());
        RailRow::new(("project-panel-ticket", index), view.ticket.title.clone())
            .mark(ticket_mark_state(view))
            .meta(crate::labels::ticket::current_fact(
                view.current_fact.text,
                view.current_fact.instruction_uncertain,
            ))
            .opens()
            .render(cx)
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(ProjectFlyoverEvent::OpenTicket(ticket.clone()))))
    }

    /// Needs you, then In flight.
    fn tickets(&self, cx: &mut Context<Self>) -> Div {
        let mut body = div().flex().flex_col();
        let Some(tickets) = self.active_tickets() else {
            return body.child(rail_empty(project_view::LOADING_TICKETS, cx));
        };
        let (needs_you, in_flight): (Vec<_>, Vec<_>) = tickets
            .into_iter()
            .partition(|view| matches!(view.current_fact.kind, CurrentFactKind::DecisionDue));
        let mut index = 0;
        for (title, empty, views) in [
            (dashboard_labels::NEEDS_YOU, dashboard_labels::NEEDS_YOU_EMPTY, needs_you),
            (dashboard_labels::IN_FLIGHT, dashboard_labels::IN_FLIGHT_EMPTY, in_flight),
        ] {
            body = body.child(rail_section(title, cx));
            if views.is_empty() {
                body = body.child(rail_empty(empty, cx));
            }
            for view in &views {
                body = body.child(self.ticket_row(index, view, cx));
                index += 1;
            }
        }
        body
    }

    /// The project folder: its checked-out branch with any uncommitted changes, then this machine.
    fn folder(&self, cx: &mut Context<Self>) -> Div {
        let mut body = div()
            .flex()
            .flex_col()
            .child(rail_section(project_view::THIS_FOLDER, cx));
        if let Some(Ok(context)) = self.domains.store.canvas_context(&self.project_id.0) {
            let history = &context.history;
            let branch = history.checked_out.clone().or_else(|| {
                history
                    .branch_ref
                    .as_deref()
                    .map(|base| base.trim_start_matches("refs/heads/").to_owned())
            });
            if let Some(branch) = branch {
                let files = match context.dirty_count {
                    ProjectDirtyCount::Available { files } => files,
                    ProjectDirtyCount::Truncated { at_least } => at_least,
                    ProjectDirtyCount::Unavailable => 0,
                };
                let mut meta = project_view::CHECKED_OUT.to_owned();
                if files > 0 {
                    meta = [meta.as_str(), " · ", &project_view::branch_dirty_line(files)].concat();
                }
                body = body.child(
                    RailRow::new("project-panel-branch", theme::mono_text(branch))
                        .meta(meta)
                        .render(cx),
                );
            }
        }
        if let Some(status) = &self.machine {
            body = body.child(
                RailRow::new("project-panel-machine", status.inventory.local.name.clone())
                    .mark(machine_row::reachability_mark(status))
                    .meta(
                        [
                            project_view::HERE,
                            " · ",
                            machine_row::reachability(status),
                        ]
                        .concat(),
                    )
                    .render(cx),
            );
        }
        body
    }

    /// The next scheduled routine, or that there are none yet.
    fn routine(&self, cx: &mut Context<Self>) -> Div {
        let body = div()
            .flex()
            .flex_col()
            .child(rail_section(dashboard_labels::NEXT_ROUTINE, cx));
        match self.domains.store.canvas_context(&self.project_id.0) {
            Some(Ok(context)) if context.tasks.is_empty() => body.child(rail_empty(project_view::NO_ROUTINES, cx)),
            Some(Ok(context)) => body.child(div().py_2().text_size(px(13.0)).child(next_task(Some(context.tasks.as_slice()), cx))),
            _ => body.child(rail_empty(project_view::LOADING_ROUTINES, cx)),
        }
    }

    /// Open project and New ticket, at the panel's foot.
    fn actions(&self, cx: &mut Context<Self>) -> Div {
        let (open, create) = (self.project_id.clone(), self.project_id.clone());
        div()
            .flex()
            .flex_none()
            .gap_2()
            .pt_3()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(
                Button::new("project-panel-open")
                    .label(dashboard_labels::OPEN_PROJECT)
                    .outline()
                    .small()
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(ProjectFlyoverEvent::OpenProject(open.clone())))),
            )
            .child(
                Button::new("project-panel-new-ticket")
                    .label(project_view::NEW_TICKET)
                    .outline()
                    .small()
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(ProjectFlyoverEvent::NewTicket(create.clone())))),
            )
    }
}

impl Render for ProjectFlyover {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = div()
            .flex()
            .flex_col()
            .child(self.tickets(cx))
            .child(self.folder(cx))
            .child(self.routine(cx));
        if self.docked {
            return div()
                .id("project-panel-docked")
                .w_full()
                .flex()
                .flex_col()
                .gap_4()
                .child(body)
                .child(self.actions(cx));
        }
        let width = (window.bounds().size.width.as_f32() * 0.4)
            .clamp(480.0, 640.0)
            .min(window.bounds().size.width.as_f32() * 0.92);
        div()
            .absolute()
            .size_full()
            .top_0()
            .left_0()
            .id("project-flyover-backdrop")
            .bg(cx.theme().background.opacity(0.38))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(ProjectFlyoverEvent::DismissRequested)))
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right_0()
                    .w(px(width))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .bg(cx.theme().background)
                    .border_l_1()
                    .border_color(cx.theme().border)
                    .p_6()
                    .track_focus(&self.focus)
                    .id("project-flyover-panel")
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap_2()
                            .pb_3()
                            .border_b_1()
                            .border_color(cx.theme().border)
                            .child(div().flex_1().min_w_0().truncate().child(theme::section_heading(self.title())))
                            .child(
                                Button::new("project-flyover-close")
                                    .icon(IconName::Close)
                                    .accessibility_label(project_view::CLOSE_PROJECT_FLYOVER)
                                    .ghost()
                                    .small()
                                    .on_click(
                                        cx.listener(|_, _, _, cx| cx.emit(ProjectFlyoverEvent::DismissRequested)),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .id("project-flyover-body")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .child(body),
                    )
                    .child(self.actions(cx)),
            )
    }
}
