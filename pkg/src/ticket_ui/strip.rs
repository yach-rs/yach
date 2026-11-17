use std::rc::Rc;

use gpui::{
    AnyElement, App, Context, IntoElement, ParentElement as _, ScrollHandle, Styled as _, Window, div, prelude::*,
};
use gpui_kit::component::{ActiveTheme as _, button::ButtonVariants as _};

use crate::application_ui::{components::Button, labels::tickets_ui as labels};
use crate::gate::{DecisionKind, DecisionSigner, GateEvaluation, GatePolicySelection};
use crate::project::canvas::{CanvasSelection, CanvasSelectionKind};
use crate::ticket::{EntryStatus, FinishedStage, SequenceDefinition, TicketDetail, TicketReadView};

use super::page::TicketPage;
use super::project_view::ProjectView;

pub(super) type OpenTicket = Rc<dyn Fn(&mut Window, &mut App)>;

/// Navigate the captured shape without interpreting missing gate evidence as upcoming work.
pub(super) fn archived(detail: &TicketDetail, selected: &CanvasSelection, cx: &mut Context<ProjectView>) -> AnyElement {
    let mut strip = div()
        .id("archived-stage-strip")
        .w_full()
        .min_w_0()
        .overflow_x_scroll()
        .flex()
        .gap_3();
    for entry in &detail.view.ticket.entries {
        let number = entry.stage_number as usize;
        let mut unit = div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_2()
            .child(entry.stage_number.to_string())
            .child(
                Button::new(("archived-flow", number))
                    .label(labels::FLOW)
                    .ghost()
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.select_archived(
                            CanvasSelection {
                                stage_number: number,
                                kind: CanvasSelectionKind::Flow,
                            },
                            cx,
                        )
                    })),
            );
        if selected.stage_number == number && selected.kind == CanvasSelectionKind::Flow {
            unit = unit.child(labels::SELECTED);
        }
        if matches!(entry.definition, SequenceDefinition::Stage { .. }) {
            unit = unit
                .child(
                    Button::new(("archived-gate", number))
                        .label(labels::GATE_POINT)
                        .ghost()
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.select_archived(
                                CanvasSelection {
                                    stage_number: number,
                                    kind: CanvasSelectionKind::Gate,
                                },
                                cx,
                            )
                        })),
                )
                .child(crate::application_ui::labels::project_view::RECORDS_GATE_UNAVAILABLE);
            if selected.stage_number == number && selected.kind == CanvasSelectionKind::Gate {
                unit = unit.child(labels::SELECTED);
            }
        } else {
            unit = unit.child(labels::PUBLICATION);
        }
        strip = strip.child(unit);
    }
    strip.into_any_element()
}

/// Render a read-only stage strip whose controls open the owning ticket.
pub(crate) fn row_strip(view: &TicketReadView, on_open: OpenTicket) -> AnyElement {
    let mut strip = div().flex().items_center().gap_3();
    for (index, entry) in view.ticket.entries.iter().enumerate() {
        let gate = view.gates.get(index).and_then(Option::as_ref);
        let status = match entry.status {
            EntryStatus::Upcoming => labels::UPCOMING,
            EntryStatus::Running if gate.is_some_and(|gate| gate.flow_failed) => labels::FAILED,
            EntryStatus::Running if gate.is_some_and(|gate| gate.flow_completed) => labels::PASSED,
            EntryStatus::Running => labels::ACTIVE,
            EntryStatus::Finished {
                outcome: FinishedStage::Completed,
            } if gate.is_some_and(|gate| gate.flow_failed) => labels::FAILED,
            EntryStatus::Finished {
                outcome: FinishedStage::Completed,
            } => labels::PASSED,
            EntryStatus::Finished {
                outcome: FinishedStage::OverrideSettled,
            } => labels::OVERRIDDEN,
            EntryStatus::Finished {
                outcome: FinishedStage::Declined,
            } => labels::DECLINED,
            EntryStatus::Finished {
                outcome: FinishedStage::Failed,
            } => labels::FAILED,
            EntryStatus::LaunchFailed => labels::FAILED,
            EntryStatus::NeverStartedDeclined | EntryStatus::NeverStartedCancelled => labels::NEVER_STARTED,
        };
        let open = Rc::clone(&on_open);
        let id = (
            gpui::SharedString::from(view.ticket.id.0.clone()),
            entry.stage_number as usize,
        );
        let flow = Button::new(id)
            .label(labels::FLOW)
            .ghost()
            .on_click(move |_, window, cx| open(window, cx));
        let mut unit = div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_1()
            .child(entry.stage_number.to_string())
            .child(div().rounded_full().border_1().child(flow))
            .child(status);
        if matches!(entry.definition, SequenceDefinition::Stage { .. }) {
            let gate_status = gate
                .and_then(|gate| gate.history.last())
                .and_then(|decision| match decision.kind {
                    DecisionKind::Override => Some(match decision.signer {
                        DecisionSigner::User => labels::OVERRIDE_USER,
                        DecisionSigner::Agent => labels::OVERRIDE_AGENT,
                    }),
                    DecisionKind::Decline => Some(labels::DECLINED),
                    DecisionKind::Approval => None,
                })
                .unwrap_or_else(|| match gate.and_then(|gate| gate.state) {
                    Some(GateEvaluation::WaitingForWork) => labels::WAITING,
                    Some(GateEvaluation::WaitingForApproval)
                        if gate.is_some_and(|gate| matches!(gate.rule, GatePolicySelection::Quorum { .. })) =>
                    {
                        labels::REVIEW_BLOCKED
                    }
                    Some(GateEvaluation::WaitingForApproval) => labels::DECISION,
                    Some(GateEvaluation::Blocked) => labels::REVIEW_BLOCKED,
                    Some(GateEvaluation::Open) => labels::PASSED,
                    None => labels::UPCOMING,
                });
            let open = Rc::clone(&on_open);
            let id = (
                gpui::SharedString::from(view.ticket.id.0.clone()),
                (entry.stage_number as usize) + view.ticket.entries.len(),
            );
            unit = unit
                .child(
                    Button::new(id)
                        .label(labels::GATE_POINT)
                        .ghost()
                        .on_click(move |_, window, cx| open(window, cx)),
                )
                .child(gate_status);
        } else {
            unit = unit.child(labels::PUBLICATION);
        }
        strip = strip.child(unit);
    }
    strip.into_any_element()
}

/// Render the durable ordered stage shape, keeping publication ungated.
pub(super) fn render(
    detail: &TicketDetail,
    selected: Option<&CanvasSelection>,
    scroll: &ScrollHandle,
    cx: &mut Context<TicketPage>,
) -> impl IntoElement + use<> {
    let border = cx.theme().border;
    let mut strip = div()
        .id("ticket-stage-scroll")
        .w_full()
        .min_w_0()
        .overflow_x_scroll()
        .track_scroll(scroll)
        .flex()
        .gap_3()
        .child(
            Button::new("ticket-overview")
                .label(labels::SELECT_NONE)
                .ghost()
                .on_click(cx.listener(|page, _, _, cx| page.select(None, cx))),
        );
    for (index, entry) in detail.view.ticket.entries.iter().enumerate() {
        let number = entry.stage_number as usize;
        let name = detail
            .stages
            .as_ref()
            .and_then(|stages| {
                stages
                    .iter()
                    .find(|stage| stage.stage_number == entry.stage_number)
            })
            .and_then(|stage| stage.flow_name.clone())
            .unwrap_or_else(|| labels::FLOW.to_owned());
        let flow = Button::new(("ticket-flow", number))
            .label(name)
            .ghost()
            .on_click(cx.listener(move |page, _, _, cx| {
                page.select(
                    Some(CanvasSelection {
                        stage_number: number,
                        kind: CanvasSelectionKind::Flow,
                    }),
                    cx,
                )
            }));
        let gate = detail.view.gates.get(index).and_then(Option::as_ref);
        let status = match entry.status {
            EntryStatus::Upcoming => labels::UPCOMING,
            EntryStatus::Running if gate.is_some_and(|gate| gate.flow_failed) => labels::FAILED,
            EntryStatus::Running if gate.is_some_and(|gate| gate.flow_completed) => labels::PASSED,
            EntryStatus::Running => labels::ACTIVE,
            EntryStatus::Finished {
                outcome: FinishedStage::Completed,
            } if gate.is_some_and(|gate| gate.flow_failed) => labels::FAILED,
            EntryStatus::Finished {
                outcome: FinishedStage::Completed,
            } => labels::PASSED,
            EntryStatus::Finished {
                outcome: FinishedStage::OverrideSettled,
            } => labels::OVERRIDDEN,
            EntryStatus::Finished {
                outcome: FinishedStage::Declined,
            } => labels::DECLINED,
            EntryStatus::Finished {
                outcome: FinishedStage::Failed,
            } => labels::FAILED,
            EntryStatus::LaunchFailed => labels::FAILED,
            EntryStatus::NeverStartedDeclined | EntryStatus::NeverStartedCancelled => labels::NEVER_STARTED,
        };
        let selected_flow = selected
            .is_some_and(|selection| selection.stage_number == number && selection.kind == CanvasSelectionKind::Flow);
        let current = detail.view.ticket.current_stage as usize == number;
        let pill = div()
            .rounded_full()
            .border_1()
            .border_color(border)
            .child(flow);
        let mut line = div()
            .flex()
            .items_center()
            .gap_2()
            .child(pill)
            .child(status);
        if selected_flow {
            line = line.child(labels::SELECTED);
        }
        let mut unit = div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .border_t_1()
            .border_l_1()
            .border_r_1()
            .border_color(border)
            .px_2()
            .gap_1()
            .child(entry.stage_number.to_string());
        if matches!(entry.definition, SequenceDefinition::Stage { .. }) {
            let gate_status = gate
                .and_then(|gate| gate.state)
                .map(|state| match state {
                    GateEvaluation::WaitingForWork => labels::WAITING,
                    GateEvaluation::WaitingForApproval
                        if gate.is_some_and(|gate| matches!(gate.rule, GatePolicySelection::Quorum { .. })) =>
                    {
                        labels::REVIEW_BLOCKED
                    }
                    GateEvaluation::WaitingForApproval => labels::DECISION,
                    GateEvaluation::Blocked => labels::REVIEW_BLOCKED,
                    GateEvaluation::Open => labels::PASSED,
                })
                .unwrap_or(labels::UPCOMING);
            let decision = gate.and_then(|gate| gate.history.last());
            let recorded_status = decision.and_then(|decision| match decision.kind {
                DecisionKind::Override => Some(match decision.signer {
                    DecisionSigner::User => labels::OVERRIDE_USER,
                    DecisionSigner::Agent => labels::OVERRIDE_AGENT,
                }),
                DecisionKind::Decline => Some(labels::DECLINED),
                DecisionKind::Approval => None,
            });
            let point = Button::new(("ticket-gate", number))
                .label(labels::GATE_POINT)
                .ghost()
                .on_click(cx.listener(move |page, _, _, cx| {
                    page.select(
                        Some(CanvasSelection {
                            stage_number: number,
                            kind: CanvasSelectionKind::Gate,
                        }),
                        cx,
                    )
                }));
            line = line
                .child(
                    div()
                        .rounded_full()
                        .border_1()
                        .border_color(border)
                        .child(point),
                )
                .child(recorded_status.unwrap_or(gate_status));
            if selected.is_some_and(|selection| {
                selection.stage_number == number && selection.kind == CanvasSelectionKind::Gate
            }) {
                line = line.child(labels::SELECTED);
            }
        } else {
            line = line.child(labels::PUBLICATION);
        }
        unit = unit.child(line);
        if current {
            unit = unit.child(labels::CURRENT);
        }
        strip = strip.child(unit);
    }
    strip
}
