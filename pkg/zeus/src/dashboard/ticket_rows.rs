use std::sync::Arc;

use aves::flow::FlowExecutionId;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Context, Div, ElementId, InteractiveElement as _, IntoElement, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, Window, div, px,
};
use gpui_kit::component::{ActiveTheme as _, button::ButtonVariants as _};

use super::page::{Dashboard, DashboardEvent};
use crate::components::frame::cycled;
use crate::components::marks::{compact_track, ticket_dot};
use crate::project::workspace_setup;
use hades::gate::GateEvaluation;
use hades::ticket::{
    ApproveStageInput, CurrentFactKind, EntryStatus, LaunchCurrentStageInput, ProjectId, TicketError, TicketId,
    TicketReadView, TicketState, dispatch_launch_current_stage,
};
use hermes::merge_ticket_order;
use {
    crate::components::Button, crate::components::layout::section_header, crate::labels::dashboard as labels,
    crate::labels::project_view as project_labels, crate::ticket::commands::gate_controls,
    crate::ticket::commands::stage_run,
};

pub(crate) struct TicketRow {
    pub(crate) view: TicketReadView,
}

impl Dashboard {
    /// Takes the selected project's saved order from the store; Needs you and In flight segment it.
    pub(crate) fn refresh_order(&mut self, _: &mut Context<Self>) {
        let (Some(domains), Some(project), Some(tickets)) =
            (&self.domains, self.selected_project.clone(), &self.tickets)
        else {
            self.order.clear();
            self.order_read_failed = false;
            return;
        };
        match domains.store.ticket_order(&project.0) {
            Some(Ok(saved)) => {
                let listed = tickets
                    .iter()
                    .filter(|row| row.view.ticket.project_id == project)
                    .map(|row| row.view.ticket.id.clone())
                    .collect::<Vec<_>>();
                self.order = merge_ticket_order(&saved, &listed);
                self.order_read_failed = false;
            }
            Some(Err(())) => self.order_read_failed = true,
            None => {}
        }
    }

    pub(super) fn ticket_groups_slot(&self, compact_empty: bool, cx: &mut Context<Self>) -> Div {
        let mut groups = div().flex().flex_col();
        if self.tickets.is_none() || self.selected_project.is_none() || !matches!(self.projects, Some(Ok(_))) {
            return groups;
        }
        if self.order_read_failed {
            return groups.child(
                div()
                    .text_size(px(12.0))
                    .text_color(cx.theme().danger)
                    .child(crate::labels::tickets_ui::LOAD_FAILED),
            );
        }
        for (needs_you, title, empty) in [
            (true, labels::NEEDS_YOU, labels::NEEDS_YOU_EMPTY),
            (false, labels::IN_FLIGHT, labels::IN_FLIGHT_EMPTY),
        ] {
            if compact_empty && !needs_you {
                groups = groups.child(div().text_size(px(12.0)).text_color(cx.theme().muted_foreground).child(empty));
                continue;
            }
            groups = groups.child(div().mt(px(24.0)).child(section_header(title, cx)));
            let ids = self.group_order(needs_you);
            if ids.is_empty() {
                groups = groups.child(
                    div()
                        .py(px(12.0))
                        .text_size(px(12.0))
                        .text_color(cx.theme().muted_foreground)
                        .child(empty),
                );
            }
            for id in ids {
                if let Some(row) = self
                    .tickets
                    .as_ref()
                    .and_then(|rows| rows.iter().find(|row| row.view.ticket.id == id))
                {
                    groups = groups.child(self.ticket_line(&row.view, cx));
                }
            }
        }
        groups
    }

    fn group_order(&self, needs_you: bool) -> Vec<TicketId> {
        self.order
            .iter()
            .filter(|id| {
                self.tickets.as_ref().is_some_and(|rows| {
                    rows.iter().any(|row| {
                        &row.view.ticket.id == *id
                            && self.selected_project.as_ref() == Some(&row.view.ticket.project_id)
                            && matches!(
                                row.view.ticket.state,
                                TicketState::Active | TicketState::Cancelling { .. }
                            )
                            && matches!(row.view.current_fact.kind, CurrentFactKind::DecisionDue) == needs_you
                    })
                })
            })
            .cloned()
            .collect()
    }

    /// Needs you then In flight, in the order the two groups show them.
    fn shown_ticket_ids(&self) -> Vec<TicketId> {
        let mut ids = self.group_order(true);
        ids.extend(self.group_order(false));
        ids
    }

    /// Moves the keyboard selection `step` rows along the shown tickets.
    pub(crate) fn move_ticket_selection(&mut self, step: isize, cx: &mut Context<Self>) {
        self.selected_ticket = cycled(&self.shown_ticket_ids(), self.selected_ticket.as_ref(), step);
        cx.notify();
    }

    /// Opens the selected ticket's page, or its flyover when `flyover` is set; with no ticket selected, Enter
    /// opens the selected project.
    pub(crate) fn open_selected_ticket(&mut self, flyover: bool, cx: &mut Context<Self>) {
        match self
            .selected_ticket
            .clone()
            .filter(|id| self.shown_ticket_ids().contains(id))
        {
            Some(id) if flyover => cx.emit(DashboardEvent::OpenTicket(id)),
            Some(id) => cx.emit(DashboardEvent::OpenTicketPage(id)),
            None if !flyover => self.open_selected_project(cx),
            None => {}
        }
    }

    /// Opens the project of the selected project tab.
    pub(crate) fn open_selected_project(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.selected_project.clone() {
            cx.emit(DashboardEvent::OpenProject(id));
        }
    }

    /// Launches the row's current phase; one waiting on unapproved workspace setup asks for approval instead.
    fn start_row(&mut self, id: TicketId, project: ProjectId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(domains) = self.domains.clone() else {
            self.row_errors.insert(id, labels::START_FAILED);
            cx.notify();
            return;
        };
        self.row_errors.remove(&id);
        let ticket = id.clone();
        let requests = domains.requests.clone();
        let task = domains.runtime.spawn(async move {
            dispatch_launch_current_stage(&requests, LaunchCurrentStageInput { ticket_id: ticket }).await
        });
        cx.spawn_in(window, async move |weak, cx| {
            let result = task.await;
            let _ = weak.update_in(cx, |this, window, cx| {
                match result {
                    Ok(Ok(_)) => {}
                    Ok(Err(TicketError::SetupNotApproved)) => {
                        workspace_setup::open(window, cx, domains, project, Some(id));
                    }
                    _ => {
                        this.row_errors.insert(id, labels::START_FAILED);
                    }
                }
                this.refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn approve_row(
        &mut self,
        id: TicketId,
        project: ProjectId,
        stage: u32,
        execution: Option<FlowExecutionId>,
        cx: &mut Context<Self>,
    ) {
        let Some(domains) = self.domains.clone() else {
            self.row_errors.insert(id, labels::APPROVE_FAILED);
            cx.notify();
            return;
        };
        self.row_errors.remove(&id);
        let ticket = id.clone();
        let runtime = domains.runtime.clone();
        let task = runtime.spawn(async move {
            // A fresh read: the approval must not rest on a held ticket.
            let detail = domains
                .store
                .fresh_ticket_detail(&ticket)
                .await
                .map_err(|_| ())?;
            let controls = gate_controls(&detail);
            let current = detail
                .view
                .ticket
                .entries
                .iter()
                .find(|entry| entry.stage_number == stage);
            if detail.view.ticket.project_id != project
                || !controls.approve_enabled
                || controls.stage_number != stage
                || current.and_then(|entry| entry.execution_id) != execution
            {
                return Err(());
            }
            let run = stage_run(current.ok_or(())?).ok_or(())?;
            domains
                .ticket
                .approve_stage(ApproveStageInput {
                    ticket_id: ticket,
                    stage_number: stage,
                    run,
                })
                .await
                .map_err(|_| ())?;
            Ok::<(), ()>(())
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                if !matches!(result, Ok(Ok(()))) {
                    this.row_errors.insert(id, labels::APPROVE_FAILED);
                }
                this.refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn row_action(&self, view: &TicketReadView, cx: &mut Context<Self>) -> Button {
        let current = view
            .ticket
            .entries
            .iter()
            .position(|entry| entry.stage_number == view.ticket.current_stage);
        let entry = current.and_then(|index| view.ticket.entries.get(index));
        let gate = current
            .and_then(|index| view.gates.get(index))
            .and_then(Option::as_ref);
        let decision = matches!(view.current_fact.kind, CurrentFactKind::DecisionDue);
        let approval = decision && gate.is_some_and(|gate| gate.state == Some(GateEvaluation::WaitingForApproval));
        let blocked = decision && gate.is_some_and(|gate| gate.state == Some(GateEvaluation::Blocked));
        let failure = matches!(view.current_fact.kind, CurrentFactKind::Failure);
        let setup = view.ticket.setup_approval_due();
        let session = entry.and_then(|entry| entry.session_id);
        let start = matches!(view.ticket.state, TicketState::Active)
            && entry.is_some_and(|entry| entry.status == EntryStatus::Upcoming && entry.execution_id.is_none());
        let label = if setup {
            project_labels::SETUP_APPROVE_SETUP
        } else if approval {
            labels::APPROVE
        } else if blocked {
            labels::GIVE_DIRECTION
        } else if failure {
            labels::INSPECT
        } else if session.is_some() {
            labels::OPEN_CHAT
        } else if start {
            labels::START
        } else {
            labels::INSPECT
        };
        let id = view.ticket.id.clone();
        let project = view.ticket.project_id.clone();
        let stage = view.ticket.current_stage;
        let execution = entry.and_then(|entry| entry.execution_id);
        let mut button = Button::new(ElementId::NamedChild(Arc::new(id.0.clone().into()), "action".into()))
            .label(label)
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                if setup {
                    if let Some(domains) = this.domains.clone() {
                        workspace_setup::open(window, cx, domains, project.clone(), Some(id.clone()));
                    }
                } else if approval {
                    this.approve_row(id.clone(), project.clone(), stage, execution, cx);
                } else if blocked || failure {
                    cx.emit(DashboardEvent::OpenTicket(id.clone()));
                } else if let Some(session) = session {
                    cx.emit(DashboardEvent::OpenSession(session));
                } else if start {
                    this.start_row(id.clone(), project.clone(), window, cx);
                } else {
                    cx.emit(DashboardEvent::OpenTicket(id.clone()));
                }
            }));
        button = if approval || setup {
            button.primary()
        } else {
            button.outline()
        };
        button
    }

    fn ticket_line(&self, view: &TicketReadView, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let id = view.ticket.id.clone();
        let dot = ticket_dot(view, cx);
        let open = id.clone();
        let page = id.clone();
        let error = self.row_errors.get(&id).copied();
        let selector = id.0.clone();
        div()
            .id(ElementId::NamedChild(Arc::new(id.0.clone().into()), "row".into()))
            .debug_selector(move || selector)
            .flex()
            .items_center()
            .gap(px(14.0))
            .h(px(50.0))
            .border_b_1()
            .border_color(cx.theme().border)
            .when(self.selected_ticket.as_ref() == Some(&id), |row| {
                row.bg(cx.theme().secondary)
            })
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(DashboardEvent::OpenTicket(open.clone()))))
            .child(dot)
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(view.ticket.title.clone()),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_shrink_0()
                    .max_w(px(240.0))
                    .truncate()
                    .text_size(px(12.0))
                    .text_color(cx.theme().muted_foreground)
                    .child(crate::labels::ticket::current_fact(
                        view.current_fact.text,
                        view.current_fact.instruction_uncertain,
                    )),
            )
            .children(error.map(|error| {
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.0))
                    .text_color(cx.theme().danger)
                    .child(error)
            }))
            .child(div().flex_1().min_w_0())
            .child(compact_track(view, cx))
            .child(
                div()
                    .w(px(120.0))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child(self.row_action(view, cx)),
            )
            .child(
                div()
                    .w(px(112.0))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child(
                        Button::new(ElementId::NamedChild(Arc::new(id.0.clone().into()), "open-page".into()))
                            .outline()
                            .label(labels::OPEN_TICKET)
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.stop_propagation();
                                cx.emit(DashboardEvent::OpenTicketPage(page.clone()));
                            })),
                    ),
            )
    }
}
