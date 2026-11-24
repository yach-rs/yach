use gpui::{AnyElement, App, Context, IntoElement, ParentElement as _, ScrollHandle, Styled as _, div, prelude::*, px};
use gpui_kit::component::ActiveTheme as _;

use crate::application::theme::mono_text;
use crate::labels::tickets_ui as labels;
use hades::gate::{DecisionKind, DecisionSigner, GateEvaluation, GatePolicySelection};
use hades::project::canvas::{CanvasSelection, CanvasSelectionKind};
use hades::ticket::{EntryStatus, FinishedStage, GateReadView, SequenceDefinition, TicketDetail};
use {
    crate::components::marks::MarkSize, crate::components::marks::MarkState, crate::components::marks::flow_mark_state,
    crate::components::marks::gate_mark, crate::components::marks::gate_mark_state,
    crate::components::marks::stage_pill,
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
        Some(GateEvaluation::WaitingForApproval) if quorum => labels::REVIEW_BLOCKED.to_owned(),
        Some(GateEvaluation::WaitingForApproval) => labels::APPROVAL_DUE.to_owned(),
        Some(GateEvaluation::Blocked) => labels::REVIEW_BLOCKED.to_owned(),
        Some(GateEvaluation::Open) => labels::GATE_OPENED.to_owned(),
        None => labels::UPCOMING.to_owned(),
    };
    (text, state)
}

/// Text in the role colour of `state`.
fn tone_text(state: MarkState, cx: &App) -> gpui::Div {
    div().text_color(state.color(cx))
}

/// A gate whose move is yours keeps its colour on the border and caption.
fn your_move(state: MarkState) -> bool {
    matches!(state, MarkState::ApprovalDue | MarkState::DecisionDue)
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

/// Render the durable ordered stage shape: each (flow, gate) pair in a numbered bracket, publication as an end mark.
pub(crate) fn render(
    detail: &TicketDetail,
    selected: Option<&CanvasSelection>,
    scroll: &ScrollHandle,
    cx: &mut Context<TicketPage>,
) -> impl IntoElement + use<> {
    let mut strip = div()
        .id("ticket-stage-scroll")
        .w_full()
        .min_w_0()
        .overflow_x_scroll()
        .track_scroll(scroll)
        .flex()
        .items_center()
        .gap_0();
    let entries = &detail.view.ticket.entries;
    for (index, entry) in entries.iter().enumerate() {
        let number = entry.stage_number as usize;
        let name = entry.definition.step_name(entry.stage_number);
        let gate = detail.view.gates.get(index).and_then(Option::as_ref);
        let current = detail.view.ticket.current_stage as usize == number;
        if index > 0 {
            let reached = !matches!(entries[index - 1].status, EntryStatus::Upcoming);
            strip = strip.child(track(48.0, reached, cx));
        }
        let (status, state) = flow_state(&entry.status, gate);
        let is_selected =
            |kind| selected.is_some_and(|selection| selection.stage_number == number && selection.kind == kind);
        let flow_selected = is_selected(CanvasSelectionKind::Flow);
        let flow = flow_pill(
            FlowPoint {
                number,
                name: name.clone(),
                status,
                state,
                current,
                is_selected: flow_selected,
                next: toggle(selected, number, CanvasSelectionKind::Flow),
            },
            cx,
        );
        if matches!(entry.definition, SequenceDefinition::Stage { .. }) {
            let (gate_status, gate_state) = gate_state(gate, &name);
            let gate_pill = gate_pill(
                number,
                gate_status,
                gate_state,
                is_selected(CanvasSelectionKind::Gate),
                selected,
                cx,
            );
            let pair = div()
                .flex()
                .items_start()
                .gap_0()
                .child(flow)
                .child(track(32.0, !matches!(entry.status, EntryStatus::Upcoming), cx))
                .child(gate_pill);
            strip = strip.child(bracket(number, pair, current, cx));
        } else {
            strip = strip.child(publication_mark(status, state, cx));
        }
    }
    strip
}

/// A numbered outline around one (flow, gate) pair; the current pair's outline takes the active colour.
fn bracket(number: usize, pair: impl IntoElement, current: bool, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let edge = if current {
        MarkState::Running.color(cx)
    } else {
        theme.border
    };
    div()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .gap_1()
        .px(px(12.0))
        .pt(px(4.0))
        .pb(px(8.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(edge)
        .child(
            div()
                .text_size(px(12.0))
                .text_color(theme.muted_foreground)
                .child(number.to_string()),
        )
        .child(pair)
}

/// One flow's facts as the map draws them.
struct FlowPoint {
    number: usize,
    name: String,
    status: &'static str,
    state: MarkState,
    current: bool,
    is_selected: bool,
    next: Option<CanvasSelection>,
}

/// The shared full-size flow pill, selectable, with its status caption.
fn flow_pill(point_facts: FlowPoint, cx: &mut Context<TicketPage>) -> impl IntoElement + use<> {
    let FlowPoint {
        number,
        name,
        status,
        state,
        current,
        is_selected,
        next,
    } = point_facts;
    let primary = cx.theme().primary;
    let pill = stage_pill(&name, state, MarkSize::Full, cx)
        .id(("ticket-flow", number))
        .cursor_pointer()
        .when(is_selected, |pill| pill.border_2().border_color(primary))
        .on_click(cx.listener(move |page, _, _, cx| page.select(next.clone(), cx)));
    let caption = if current {
        labels::here(status)
    } else {
        status.to_owned()
    };
    point(
        pill,
        caption_text(caption, if current { state } else { MarkState::Waiting }, cx),
    )
}

/// The shared full-size gate mark, selectable; its caption says whose move it is.
fn gate_pill(
    number: usize,
    status: String,
    state: MarkState,
    is_selected: bool,
    selected: Option<&CanvasSelection>,
    cx: &mut Context<TicketPage>,
) -> impl IntoElement + use<> {
    let primary = cx.theme().primary;
    let next = toggle(selected, number, CanvasSelectionKind::Gate);
    let pill = gate_mark(state, MarkSize::Full, cx)
        .id(("ticket-gate", number))
        .cursor_pointer()
        .when(is_selected, |pill| pill.border_2().border_color(primary))
        .on_click(cx.listener(move |page, _, _, cx| page.select(next.clone(), cx)));
    let caption_state = if your_move(state) { state } else { MarkState::Waiting };
    point(pill, caption_text(status, caption_state, cx))
}

/// The publication: a distinct `publish ↗` end mark with an end bar, no gate after it.
fn publication_mark(status: &'static str, state: MarkState, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let mark = div()
        .flex()
        .items_center()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .px(px(16.0))
                .py(px(4.0))
                .rounded_full()
                .border_1()
                .border_color(state.color(cx))
                .child(mono_text(labels::PUBLISH_MARK)),
        )
        .child(div().w(px(12.0)).h(px(1.0)).bg(theme.border))
        .child(div().w(px(2.0)).h(px(20.0)).bg(theme.foreground));
    point(mark, caption_text(status.to_owned(), state, cx))
}

/// One point on the map: its control on the track, with a caption below.
fn point(control: impl IntoElement, caption: gpui::Div) -> gpui::Div {
    div()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .items_center()
        .gap_1()
        .child(control)
        .child(caption)
}

fn caption_text(text: String, state: MarkState, cx: &App) -> gpui::Div {
    tone_text(state, cx).text_size(px(12.0)).child(text)
}

/// The straight track joining two points, drawn in the active colour once work has reached it.
fn track(width: f32, reached: bool, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    div()
        .flex_shrink_0()
        .mt(px(14.0))
        .w(px(width))
        .h(px(1.0))
        .bg(if reached {
            MarkState::Running.color(cx)
        } else {
            theme.border
        })
}
