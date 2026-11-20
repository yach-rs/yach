use std::sync::Arc;

use aves::flow::FlowExecutionId;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext as _, Context, Div, ElementId, InteractiveElement as _, IntoElement, KeyDownEvent,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Window, div, px, svg,
};
use gpui_kit::component::{ActiveTheme as _, button::ButtonVariants as _, tooltip::Tooltip};

use super::dashboard::{
    DIAMOND_FILLED, DIAMOND_OUTLINE, Dashboard, DashboardEvent, MarkState, entry_mark_state, gate_mark_state,
    ticket_mark_state,
};
use crate::application_ui::{
    commands::ticket::{gate_controls, stage_run},
    components::Button,
    labels::dashboard as labels,
    theme::mono_text,
    ticket_heading,
};
use crate::gate::GateEvaluation;
use crate::ticket::{
    ApproveStageInput, CurrentFactKind, EntryStatus, GetTicketDetailInput, LaunchCurrentStageInput,
    ListTicketOrderInput, ProjectId, SequenceDefinition, SetTicketOrderInput, TicketGroup, TicketId, TicketOrders,
    TicketReadView, TicketState, dispatch_get_ticket_detail, dispatch_launch_current_stage, dispatch_list_ticket_order,
    dispatch_set_ticket_order,
};

pub(super) struct TicketRow {
    pub(super) view: TicketReadView,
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

fn state_label(state: MarkState) -> &'static str {
    match state {
        MarkState::Upcoming => labels::STATE_UPCOMING,
        MarkState::Running => labels::STATE_CURRENT,
        MarkState::Waiting => labels::STATE_WAITING,
        MarkState::ApprovalDue => labels::STATE_APPROVAL,
        MarkState::DecisionDue => labels::STATE_DECISION,
        MarkState::Failed => labels::STATE_FAILED,
        MarkState::Landed => labels::STATE_COMPLETED,
        MarkState::CancelledNeverStarted => labels::STATE_CANCELLED,
        MarkState::Warning => labels::STATE_WARNING,
        MarkState::Unavailable => labels::STATE_UNAVAILABLE,
    }
}

fn mark_name(view: &TicketReadView, stage: &str, state: MarkState) -> String {
    labels::mark_accessible_name(&view.project_name, &view.ticket.title, stage, state_label(state))
}

fn connector(cx: &App) -> Div {
    div()
        .w(px(14.0))
        .h(px(1.0))
        .flex_shrink_0()
        .bg(cx.theme().border)
}

fn grip_dots(cx: &App) -> Div {
    let mut grip = div()
        .w(px(8.0))
        .h(px(14.0))
        .flex()
        .flex_col()
        .justify_between();
    for _ in 0..3 {
        let dot = || {
            div()
                .size(px(2.0))
                .rounded_full()
                .bg(cx.theme().muted_foreground)
        };
        grip = grip.child(div().flex().justify_between().child(dot()).child(dot()));
    }
    grip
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

fn compact_track(view: &TicketReadView, cx: &App) -> Div {
    let mut track = div().flex().items_center().flex_shrink_0();
    for (index, entry) in view.ticket.entries.iter().enumerate() {
        if index > 0 {
            track = track.child(connector(cx));
        }
        let gate = view.gates.get(index).and_then(Option::as_ref);
        let state = entry_mark_state(&entry.status, gate);
        let name = entry.definition.step_name(entry.stage_number);
        let flow_state = if gate.is_some_and(|gate| gate.flow_failed) {
            MarkState::Failed
        } else if gate.is_some_and(|gate| gate.flow_completed) {
            MarkState::Landed
        } else {
            state
        };
        let accessible = mark_name(view, &name, flow_state);
        let tooltip = accessible.clone();
        let id = ElementId::NamedChild(
            Arc::new(ElementId::NamedChild(
                Arc::new(view.ticket.id.0.clone().into()),
                "flow".into(),
            )),
            index.to_string().into(),
        );
        if matches!(entry.definition, SequenceDefinition::Publication { .. }) {
            track = track.child(
                div()
                    .id(id)
                    .focusable()
                    .tab_stop(true)
                    .aria_label(accessible)
                    .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
                    .size(px(9.0))
                    .rounded_full()
                    .border_1()
                    .border_color(cx.theme().muted_foreground),
            );
            continue;
        }
        let color = match flow_state {
            MarkState::Landed => cx.theme().colors.success,
            MarkState::Running => cx.theme().cyan,
            MarkState::Failed => cx.theme().danger,
            _ => cx.theme().muted_foreground,
        };
        let flow = div()
            .id(id)
            .focusable()
            .tab_stop(true)
            .aria_label(accessible)
            .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
            .flex()
            .items_center()
            .h(px(24.0))
            .px(px(10.0))
            .rounded(px(12.0))
            .border_1()
            .border_color(color)
            .text_color(color)
            .text_size(px(12.0))
            .when(flow_state == MarkState::Running, |flow| {
                flow.bg(color).text_color(cx.theme().background)
            })
            .child(mono_text(name.clone()));
        let gate_state = gate_mark_state(gate);
        let gate_name = mark_name(view, &name, gate_state);
        let gate_tip = gate_name.clone();
        let gate_color = match gate_state {
            MarkState::Landed => cx.theme().colors.success,
            MarkState::ApprovalDue => cx.theme().primary,
            _ => cx.theme().muted_foreground,
        };
        let gate_id = ElementId::NamedChild(
            Arc::new(ElementId::NamedChild(
                Arc::new(view.ticket.id.0.clone().into()),
                "gate".into(),
            )),
            index.to_string().into(),
        );
        let diamond = div()
            .id(gate_id)
            .focusable()
            .tab_stop(true)
            .aria_label(gate_name)
            .tooltip(move |window, cx| Tooltip::new(gate_tip.clone()).build(window, cx))
            .mx(px(3.0))
            .flex()
            .items_center()
            .justify_center()
            .when(gate_state == MarkState::ApprovalDue, |diamond| {
                diamond
                    .rounded_full()
                    .border_1()
                    .border_color(gate_color)
                    .p(px(2.0))
            })
            .child(
                svg()
                    .data(if gate_state == MarkState::Landed {
                        DIAMOND_FILLED
                    } else {
                        DIAMOND_OUTLINE
                    })
                    .size(px(9.0))
                    .text_color(gate_color),
            );
        track = track.child(flow).child(connector(cx)).child(diamond);
    }
    track
}

impl Dashboard {
    pub(super) fn refresh_order(&mut self, cx: &mut Context<Self>) {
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

    pub(super) fn ticket_groups_slot(&self, cx: &mut Context<Self>) -> Div {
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
                    .child(crate::application_ui::labels::tickets_ui::LOAD_FAILED),
            );
        }
        for (needs_you, title, empty) in [
            (true, labels::NEEDS_YOU, labels::NEEDS_YOU_EMPTY),
            (false, labels::IN_FLIGHT, labels::IN_FLIGHT_EMPTY),
        ] {
            groups = groups
                .child(div().mt(px(24.0)).mb(px(6.0)).child(ticket_heading(title)))
                .child(div().h(px(1.0)).bg(cx.theme().border));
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

    fn start_row(&mut self, id: TicketId, cx: &mut Context<Self>) {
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
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                if !matches!(result, Ok(Ok(_))) {
                    this.row_errors.insert(id, labels::START_FAILED);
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
        let session = entry.and_then(|entry| entry.session_id);
        let start = matches!(view.ticket.state, TicketState::Active)
            && entry.is_some_and(|entry| entry.status == EntryStatus::Upcoming && entry.execution_id.is_none());
        let label = if approval {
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
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                if approval {
                    this.approve_row(id.clone(), project.clone(), stage, execution, cx);
                } else if blocked || failure {
                    cx.emit(DashboardEvent::OpenTicket(id.clone()));
                } else if let Some(session) = session {
                    cx.emit(DashboardEvent::OpenSession(session));
                } else if start {
                    this.start_row(id.clone(), cx);
                } else {
                    cx.emit(DashboardEvent::OpenTicket(id.clone()));
                }
            }));
        button = if approval { button.primary() } else { button.outline() };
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
        let state = ticket_mark_state(view);
        let stage = view
            .ticket
            .entries
            .iter()
            .find(|entry| entry.stage_number == view.ticket.current_stage)
            .map(|entry| entry.definition.step_name(entry.stage_number))
            .unwrap_or_default();
        let name = mark_name(view, &stage, state);
        let tip = name.clone();
        let dot = state
            .mark(cx)
            .id(ElementId::NamedChild(Arc::new(id.0.clone().into()), "dot".into()))
            .focusable()
            .tab_stop(true)
            .aria_label(name)
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .size(px(8.0))
            .rounded_full()
            .flex_shrink_0();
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
                    .child(view.current_fact.text.clone()),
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
