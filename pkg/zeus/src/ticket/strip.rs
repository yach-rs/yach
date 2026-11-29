use gpui::{
    AnyElement, Context, IntoElement, ParentElement as _, ScrollHandle, SharedString, Styled as _, div, prelude::*, px,
};
use gpui_kit::component::ActiveTheme as _;

use crate::labels::tickets_ui as labels;
use hades::gate::{DecisionKind, DecisionSigner, GateEvaluation, GatePolicySelection};
use hades::project::canvas::{CanvasSelection, CanvasSelectionKind};
use hades::ticket::{EntryStatus, FinishedStage, GateReadView, SequenceDefinition, TicketDetail};
use {
    crate::components::marks::MarkSize, crate::components::marks::MarkState, crate::components::marks::flow_mark_state,
    crate::components::marks::gate_mark, crate::components::marks::gate_mark_state,
    crate::components::marks::line_gate, crate::components::marks::line_join, crate::components::marks::line_mark,
    crate::components::marks::line_point, crate::components::marks::stage_line, crate::components::marks::stage_pill,
};

use super::page::TicketPage;
use crate::project::page::ProjectView;

/// Navigate the captured shape with the shared stage marks, uncoloured: archived gate evidence was not captured,
/// so no point claims a state.
pub(crate) fn archived(detail: &TicketDetail, selected: &CanvasSelection, cx: &mut Context<ProjectView>) -> AnyElement {
    let mut strip = div()
        .id("archived-stage-strip")
        .w_full()
        .min_w_0()
        .overflow_x_scroll()
        .flex()
        .items_center()
        .gap_3();
    let (primary, muted) = (cx.theme().primary, cx.theme().muted_foreground);
    for entry in &detail.view.ticket.entries {
        let number = entry.stage_number as usize;
        let flow = CanvasSelection {
            stage_number: number,
            kind: CanvasSelectionKind::Flow,
        };
        let flow_selected = selected == &flow;
        let mut unit = div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_2()
            .child(entry.stage_number.to_string())
            .child(
                stage_pill(
                    &entry.definition.step_name(entry.stage_number),
                    MarkState::Waiting,
                    MarkSize::Full,
                    cx,
                )
                .id(("archived-flow", number))
                .cursor_pointer()
                .when(flow_selected, |pill| pill.border_2().border_color(primary))
                .on_click(cx.listener(move |view, _, _, cx| view.select_archived(flow.clone(), cx))),
            );
        if matches!(entry.definition, SequenceDefinition::Stage { .. }) {
            let gate = CanvasSelection {
                stage_number: number,
                kind: CanvasSelectionKind::Gate,
            };
            let gate_selected = selected == &gate;
            unit = unit
                .child(
                    gate_mark(MarkState::Waiting, MarkSize::Full, cx)
                        .id(("archived-gate", number))
                        .cursor_pointer()
                        .when(gate_selected, |pill| pill.border_2().border_color(primary))
                        .on_click(cx.listener(move |view, _, _, cx| view.select_archived(gate.clone(), cx))),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(muted)
                        .child(crate::labels::project_view::RECORDS_GATE_UNAVAILABLE),
                );
        } else {
            unit = unit.child(labels::PUBLICATION);
        }
        strip = strip.child(unit);
    }
    strip.into_any_element()
}

/// A flow's status text; its colour comes from the shared classifier every stage surface uses.
fn flow_state(status: &EntryStatus, gate: Option<&GateReadView>) -> (&'static str, MarkState) {
    let state = flow_mark_state(status, gate);
    let text = match status {
        EntryStatus::Upcoming => labels::UPCOMING,
        EntryStatus::Running => match state {
            MarkState::Failed => labels::FAILED,
            MarkState::Landed => labels::PASSED,
            _ => labels::ACTIVE,
        },
        EntryStatus::Finished {
            outcome: FinishedStage::OverrideSettled,
        } => labels::OVERRIDDEN,
        EntryStatus::Finished {
            outcome: FinishedStage::Declined,
        } => labels::DECLINED,
        EntryStatus::Finished { .. } | EntryStatus::LaunchFailed => match state {
            MarkState::Landed => labels::PASSED,
            _ => labels::FAILED,
        },
        EntryStatus::NeverStartedDeclined | EntryStatus::NeverStartedCancelled => labels::NEVER_STARTED,
    };
    (text, state)
}

/// A gate's status text; its colour comes from the shared classifier every stage surface uses.
fn gate_state(gate: Option<&GateReadView>, flow: &str) -> (String, MarkState) {
    let state = gate_mark_state(gate);
    let recorded = gate
        .and_then(|gate| gate.history.last())
        .and_then(|decision| match decision.kind {
            DecisionKind::Override => Some(match decision.signer {
                DecisionSigner::User => labels::OVERRIDE_USER,
                DecisionSigner::Agent => labels::OVERRIDE_AGENT,
            }),
            DecisionKind::Decline => Some(labels::DECLINED),
            DecisionKind::Approval => None,
        });
    if let Some(recorded) = recorded {
        return (recorded.to_owned(), state);
    }
    let quorum = gate.is_some_and(|gate| matches!(gate.rule, GatePolicySelection::Quorum { .. }));
    let text = match gate.and_then(|gate| gate.state) {
        Some(GateEvaluation::WaitingForWork) => labels::waiting_on(flow),
        Some(GateEvaluation::WaitingForApproval) if quorum => labels::WAITING_FOR_REVIEWERS.to_owned(),
        Some(GateEvaluation::WaitingForApproval) => labels::APPROVAL_DUE.to_owned(),
        Some(GateEvaluation::Blocked) => labels::REVIEW_BLOCKED.to_owned(),
        Some(GateEvaluation::Open) => labels::GATE_OPENED.to_owned(),
        None => labels::UPCOMING.to_owned(),
    };
    (text, state)
}

/// Clicking a point selects it; clicking the selected point again returns to the whole ticket.
fn toggle(
    selected: Option<&CanvasSelection>,
    stage_number: usize,
    kind: CanvasSelectionKind,
) -> Option<CanvasSelection> {
    let next = CanvasSelection { stage_number, kind };
    (selected != Some(&next)).then_some(next)
}

/// The selected stage's status word, for the stage heading's `stage N of M · passed` line.
pub(crate) fn stage_status(detail: &TicketDetail, stage_number: u32) -> Option<&'static str> {
    let index = detail
        .view
        .ticket
        .entries
        .iter()
        .position(|entry| entry.stage_number == stage_number)?;
    let entry = &detail.view.ticket.entries[index];
    let gate = detail.view.gates.get(index).and_then(Option::as_ref);
    Some(flow_state(&entry.status, gate).0)
}

/// The ticket's stages on one line, in the same marks the ticket rows draw: each flow pill joined to its gate
/// diamond, publication as its end mark. Every point is selectable; the current flow says "You are here" under it,
/// and each point's hover carries its status.
pub(crate) fn render(
    detail: &TicketDetail,
    selected: Option<&CanvasSelection>,
    scroll: &ScrollHandle,
    size: MarkSize,
    cx: &mut Context<TicketPage>,
) -> impl IntoElement + use<> {
    let mut strip = stage_line("ticket-stage-scroll").track_scroll(scroll);
    let entries = &detail.view.ticket.entries;
    for (index, entry) in entries.iter().enumerate() {
        let number = entry.stage_number as usize;
        let name = entry.definition.step_name(entry.stage_number);
        let gate = detail.view.gates.get(index).and_then(Option::as_ref);
        let current = detail.view.ticket.current_stage as usize == number;
        if index > 0 {
            strip = strip.child(line_join(
                !matches!(entries[index - 1].status, EntryStatus::Upcoming),
                size,
                cx,
            ));
        }
        let (status, state) = flow_state(&entry.status, gate);
        let is_selected =
            |kind| selected.is_some_and(|selection| selection.stage_number == number && selection.kind == kind);
        let publication = !matches!(entry.definition, SequenceDefinition::Stage { .. });
        let pill_name = if publication {
            labels::PUBLISH_MARK
        } else {
            name.as_str()
        };
        let next = toggle(selected, number, CanvasSelectionKind::Flow);
        let flow = line_mark(
            ("ticket-flow", number),
            stage_pill(pill_name, state, size, cx),
            status,
            is_selected(CanvasSelectionKind::Flow),
            cx,
        )
        .on_click(cx.listener(move |page, _, _, cx| page.select(next.clone(), cx)));
        let here = current.then(|| (SharedString::from(labels::YOU_ARE_HERE), state));
        strip = strip.child(line_point(flow, here, cx));
        if !publication {
            let (gate_status, gate_state) = gate_state(gate, &name);
            let next = toggle(selected, number, CanvasSelectionKind::Gate);
            let diamond = line_mark(
                ("ticket-gate", number),
                line_gate(gate_state, size, cx),
                gate_status,
                is_selected(CanvasSelectionKind::Gate),
                cx,
            )
            .on_click(cx.listener(move |page, _, _, cx| page.select(next.clone(), cx)));
            strip = strip
                .child(line_join(!matches!(entry.status, EntryStatus::Upcoming), size, cx))
                .child(line_point(diamond, None, cx));
        }
    }
    strip
}
