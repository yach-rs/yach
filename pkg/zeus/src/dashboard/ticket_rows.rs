use std::sync::Arc;

use aves::flow::FlowExecutionId;
use gpui::{
    AppContext as _, Context, Div, ElementId, InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _,
    Render, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_kit::component::{ActiveTheme as _, button::ButtonVariants as _};

use super::page::{Dashboard, DashboardEvent};
use crate::components::marks::{compact_track, grip_dots, ticket_dot};
use crate::project::workspace_setup;
use hades::gate::GateEvaluation;
use hades::ticket::{
    ApproveStageInput, CurrentFactKind, EntryStatus, GetTicketDetailInput, LaunchCurrentStageInput,
    ListTicketOrderInput, ProjectId, SetTicketOrderInput, TicketError, TicketGroup, TicketId, TicketOrders,
    TicketReadView, TicketState, dispatch_get_ticket_detail, dispatch_launch_current_stage, dispatch_list_ticket_order,
    dispatch_set_ticket_order,
};
use {
    crate::components::Button, crate::components::layout::section_header, crate::labels::dashboard as labels,
    crate::labels::project_view as project_labels, crate::ticket::commands::gate_controls,
    crate::ticket::commands::stage_run,
};

pub(crate) struct TicketRow {
    pub(crate) view: TicketReadView,
}

struct TicketDrag {
    id: TicketId,
    title: String,
}

impl Render for TicketDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().child(self.title.clone())
    }
}

fn move_ticket_before(order: &mut Vec<TicketId>, dragged: &TicketId, target: &TicketId) -> bool {
    if dragged == target {
        return false;
    }
    let Some(source) = order.iter().position(|id| id == dragged) else {
        return false;
    };
    let Some(mut destination) = order.iter().position(|id| id == target) else {
        return false;
    };
    if source < destination {
        destination -= 1;
    }
    let ticket = order.remove(source);
    order.insert(destination, ticket);
    true
}

fn move_ticket_by(order: &mut [TicketId], id: &TicketId, offset: isize) -> bool {
    let Some(position) = order.iter().position(|candidate| candidate == id) else {
        return false;
    };
    let target = match offset {
        -1 => position.checked_sub(1),
        1 => position
            .checked_add(1)
            .filter(|target| *target < order.len()),
        _ => None,
    };
    if let Some(target) = target {
        order.swap(position, target);
        true
    } else {
        false
    }
}

/// Merge stored positions with current group members in their view order.
fn merge_ticket_order(stored: &[TicketId], members: &[TicketId]) -> Vec<TicketId> {
    let mut merged = Vec::with_capacity(members.len());
    for id in stored.iter().chain(members) {
        if members.contains(id) && !merged.contains(id) {
            merged.push(id.clone());
        }
    }
    merged
}

impl Dashboard {
    pub(crate) fn refresh_order(&mut self, cx: &mut Context<Self>) {
        self.order_generation = self.order_generation.wrapping_add(1);
        self.order_ready = false;
        if self.order_loading || self.order_writing {
            self.order_dirty = true;
            return;
        }
        let (Some(domains), Some(project), Some(_)) =
            (self.domains.clone(), self.selected_project.clone(), &self.tickets)
        else {
            self.order.clear();
            self.order_read_failed = false;
            return;
        };
        self.order_loading = true;
        self.order_dirty = false;
        self.order_read_failed = false;
        let generation = self.order_generation;
        let requests = domains.requests.clone();
        let project_id = project.0.clone();
        let task = domains
            .runtime
            .spawn(async move { dispatch_list_ticket_order(&requests, ListTicketOrderInput { project_id }).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                this.order_loading = false;
                if this.order_generation == generation && this.selected_project.as_ref() == Some(&project) {
                    match result {
                        Ok(Ok(output)) => {
                            this.apply_ticket_order(&project, &output.orders);
                            this.order_ready = true;
                            this.order_read_failed = false;
                        }
                        _ => {
                            this.order_read_failed = true;
                        }
                    }
                }
                if this.order_dirty {
                    this.refresh_order(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_ticket_order(&mut self, project: &ProjectId, orders: &TicketOrders) {
        let Some(tickets) = &self.tickets else { return };
        let members = |needs_you| {
            tickets
                .iter()
                .filter(|row| {
                    &row.view.ticket.project_id == project
                        && matches!(
                            row.view.ticket.state,
                            TicketState::Active | TicketState::Cancelling { .. }
                        )
                        && matches!(row.view.current_fact.kind, CurrentFactKind::DecisionDue) == needs_you
                })
                .map(|row| row.view.ticket.id.clone())
                .collect::<Vec<_>>()
        };
        self.order = merge_ticket_order(&orders.needs_you, &members(true));
        self.order
            .extend(merge_ticket_order(&orders.in_flight, &members(false)));
    }

    pub(crate) fn ticket_groups_slot(&self, cx: &mut Context<Self>) -> Div {
        let mut groups = div().flex().flex_col();
        if self.tickets.is_none() || self.selected_project.is_none() || !matches!(self.projects, Some(Ok(_))) {
            return groups;
        }
        if self.order_write_failed.as_ref() == self.selected_project.as_ref() && self.order_write_failed.is_some() {
            groups = groups.child(
                div()
                    .text_size(px(12.0))
                    .text_color(cx.theme().danger)
                    .child(labels::ORDER_WRITE_FAILED),
            );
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
                    groups = groups.child(self.ticket_line(&row.view, needs_you, cx));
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

    fn reorder_group(
        &mut self,
        needs_you: bool,
        source: &TicketId,
        target: Option<&TicketId>,
        offset: isize,
        cx: &mut Context<Self>,
    ) {
        if !self.order_ready || self.order_loading || self.order_writing {
            return;
        }
        let mut group = self.group_order(needs_you);
        let changed = if let Some(target) = target {
            if !group.contains(source) || !group.contains(target) {
                false
            } else {
                move_ticket_before(&mut group, source, target)
            }
        } else {
            move_ticket_by(&mut group, source, offset)
        };
        if changed {
            let mut reordered = group.iter();
            for id in &mut self.order {
                if group.contains(id)
                    && let Some(next) = reordered.next()
                {
                    *id = next.clone();
                }
            }
            self.write_ticket_order(needs_you, group, cx);
            cx.notify();
        }
    }

    fn write_ticket_order(&mut self, needs_you: bool, ticket_ids: Vec<TicketId>, cx: &mut Context<Self>) {
        let (Some(domains), Some(project)) = (self.domains.clone(), self.selected_project.clone()) else {
            return;
        };
        self.order_writing = true;
        self.order_ready = false;
        self.order_generation = self.order_generation.wrapping_add(1);
        self.order_write_failed = None;
        let requests = domains.requests.clone();
        let project_id = project.0.clone();
        let group = if needs_you {
            TicketGroup::NeedsYou
        } else {
            TicketGroup::InFlight
        };
        let task = domains.runtime.spawn(async move {
            dispatch_set_ticket_order(
                &requests,
                SetTicketOrderInput {
                    project_id,
                    group,
                    ticket_ids,
                },
            )
            .await
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                this.order_writing = false;
                if !matches!(result, Ok(Ok(_))) {
                    this.order_write_failed = Some(project);
                }
                this.refresh_order(cx);
                cx.notify();
            });
        })
        .detach();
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
            let detail = dispatch_get_ticket_detail(
                &domains.requests,
                GetTicketDetailInput {
                    ticket_id: ticket.clone(),
                },
            )
            .await
            .map_err(|_| ())?
            .detail;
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

    fn ticket_line(&self, view: &TicketReadView, needs_you: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let id = view.ticket.id.clone();
        let focus = self.focus.get(&id).cloned();
        let focus_click = focus.clone();
        let key_id = id.clone();
        let mut grip = Button::new(ElementId::NamedChild(Arc::new(id.0.clone().into()), "grip".into()))
            .ghost()
            .accessibility_label(labels::DRAG_TO_REORDER)
            .w(px(8.0))
            .h(px(14.0))
            .p_0()
            .child(grip_dots(cx))
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                let offset = match event.keystroke.key.as_str() {
                    "up" => -1,
                    "down" => 1,
                    _ => return,
                };
                cx.stop_propagation();
                this.reorder_group(needs_you, &key_id, None, offset, cx);
            }))
            .on_click(cx.listener(move |_, _, window, cx| {
                cx.stop_propagation();
                if let Some(focus) = &focus_click {
                    window.focus(focus, cx);
                }
            }));
        if let Some(focus) = focus {
            grip = grip.track_focus(&focus);
        }
        let drag = TicketDrag {
            id: id.clone(),
            title: view.ticket.title.clone(),
        };
        let drag_grip = div()
            .id(ElementId::NamedChild(Arc::new(id.0.clone().into()), "drag".into()))
            .flex_shrink_0()
            .on_drag(drag, |drag, _, _, cx| {
                cx.new(|_| TicketDrag {
                    id: drag.id.clone(),
                    title: drag.title.clone(),
                })
            })
            .child(grip);
        let dot = ticket_dot(view, cx);
        let target = id.clone();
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
            .on_drop(cx.listener(move |this, drag: &TicketDrag, _, cx| {
                this.reorder_group(needs_you, &drag.id, Some(&target), 0, cx)
            }))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(DashboardEvent::OpenTicket(open.clone()))))
            .child(drag_grip)
            .child(dot)
            .child(
                div()
                    .w(px(230.0))
                    .min_w_0()
                    .truncate()
                    .child(view.ticket.title.clone()),
            )
            .child(compact_track(view, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_right()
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
