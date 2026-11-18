use std::rc::Rc;

use gpui::{
    AnyElement, App, Context, IntoElement, ParentElement as _, ScrollHandle, Styled as _, Window, div, prelude::*, px,
};
use gpui_kit::component::{ActiveTheme as _, button::ButtonVariants as _};

use crate::application_ui::{components::Button, labels::tickets_ui as labels, theme::mono_text};
use crate::gate::{DecisionKind, DecisionSigner, GateEvaluation, GatePolicySelection};
use crate::project::canvas::{CanvasSelection, CanvasSelectionKind};
use crate::ticket::{EntryStatus, FinishedStage, GateReadView, SequenceDefinition, TicketDetail, TicketReadView};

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
                    .label(entry.definition.step_name(entry.stage_number))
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
            .label(entry.definition.step_name(entry.stage_number))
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

/// How a point on the map reads: its status text and the role colour that carries it.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Tone {
    Muted,
    Active,
    Passed,
    Failed,
    Decision,
}

fn flow_state(status: &EntryStatus, gate: Option<&GateReadView>) -> (&'static str, Tone) {
    let failed = gate.is_some_and(|gate| gate.flow_failed);
    match status {
        EntryStatus::Upcoming => (labels::UPCOMING, Tone::Muted),
        EntryStatus::Running if failed => (labels::FAILED, Tone::Failed),
        EntryStatus::Running if gate.is_some_and(|gate| gate.flow_completed) => (labels::PASSED, Tone::Passed),
        EntryStatus::Running => (labels::ACTIVE, Tone::Active),
        EntryStatus::Finished {
            outcome: FinishedStage::Completed,
        } if failed => (labels::FAILED, Tone::Failed),
        EntryStatus::Finished {
            outcome: FinishedStage::Completed,
        } => (labels::PASSED, Tone::Passed),
        EntryStatus::Finished {
            outcome: FinishedStage::OverrideSettled,
        } => (labels::OVERRIDDEN, Tone::Passed),
        EntryStatus::Finished {
            outcome: FinishedStage::Declined,
        } => (labels::DECLINED, Tone::Failed),
        EntryStatus::Finished {
            outcome: FinishedStage::Failed,
        }
        | EntryStatus::LaunchFailed => (labels::FAILED, Tone::Failed),
        EntryStatus::NeverStartedDeclined | EntryStatus::NeverStartedCancelled => (labels::NEVER_STARTED, Tone::Muted),
    }
}

fn gate_state(gate: Option<&GateReadView>, flow: &str) -> (String, Tone) {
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
        return (recorded.to_owned(), Tone::Passed);
    }
    let quorum = gate.is_some_and(|gate| matches!(gate.rule, GatePolicySelection::Quorum { .. }));
    match gate.and_then(|gate| gate.state) {
        Some(GateEvaluation::WaitingForWork) => (labels::waiting_on(flow), Tone::Muted),
        Some(GateEvaluation::WaitingForApproval) if quorum => (labels::REVIEW_BLOCKED.to_owned(), Tone::Decision),
        Some(GateEvaluation::WaitingForApproval) => (labels::APPROVAL_DUE.to_owned(), Tone::Decision),
        Some(GateEvaluation::Blocked) => (labels::REVIEW_BLOCKED.to_owned(), Tone::Decision),
        Some(GateEvaluation::Open) => (labels::GATE_OPENED.to_owned(), Tone::Passed),
        None => (labels::UPCOMING.to_owned(), Tone::Muted),
    }
}

/// Text in the role colour that carries `tone`.
fn tone_text(tone: Tone, cx: &App) -> gpui::Div {
    let theme = cx.theme();
    div().text_color(match tone {
        Tone::Muted => theme.muted_foreground,
        Tone::Active => theme.colors.info,
        Tone::Passed => theme.colors.success,
        Tone::Failed => theme.danger,
        Tone::Decision => theme.yellow,
    })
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
pub(super) fn render(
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
        let (status, tone) = flow_state(&entry.status, gate);
        let is_selected =
            |kind| selected.is_some_and(|selection| selection.stage_number == number && selection.kind == kind);
        let flow_selected = is_selected(CanvasSelectionKind::Flow);
        let flow = flow_pill(
            FlowPoint {
                number,
                name: name.clone(),
                status,
                tone,
                current,
                is_selected: flow_selected,
                next: toggle(selected, number, CanvasSelectionKind::Flow),
            },
            cx,
        );
        if matches!(entry.definition, SequenceDefinition::Stage { .. }) {
            let (gate_status, gate_tone) = gate_state(gate, &name);
            let gate_pill = gate_pill(
                number,
                gate_status,
                gate_tone,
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
            strip = strip.child(publication_mark(status, tone, cx));
        }
    }
    strip
}

/// A numbered outline around one (flow, gate) pair; the current pair's outline takes the active colour.
fn bracket(number: usize, pair: impl IntoElement, current: bool, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let edge = if current { theme.colors.info } else { theme.border };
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
    tone: Tone,
    current: bool,
    is_selected: bool,
    next: Option<CanvasSelection>,
}

/// The flow as a named pill: a glyph for its result, filled with the active colour while it is the current step.
fn flow_pill(point_facts: FlowPoint, cx: &mut Context<TicketPage>) -> impl IntoElement + use<> {
    let FlowPoint {
        number,
        name,
        status,
        tone,
        current,
        is_selected,
        next,
    } = point_facts;
    let theme = cx.theme();
    let (primary, border, background, info) = (theme.primary, theme.border, theme.background, theme.colors.info);
    let glyph = match tone {
        Tone::Passed => Some(labels::GLYPH_PASSED),
        Tone::Failed => Some(labels::GLYPH_FAILED),
        _ => None,
    };
    let active = current && tone == Tone::Active;
    let pill = div()
        .id(("ticket-flow", number))
        .cursor_pointer()
        .flex()
        .items_center()
        .gap_2()
        .px(px(16.0))
        .py(px(4.0))
        .rounded_full()
        .border_1()
        .border_color(if active { info } else { border })
        .when(active, |pill| pill.bg(info).text_color(background))
        .when(is_selected, |pill| pill.border_2().border_color(primary))
        .child(mono_text(name))
        .children(glyph.map(|glyph| tone_text(tone, cx).child(glyph)))
        .on_click(cx.listener(move |page, _, _, cx| page.select(next.clone(), cx)));
    let caption = if current {
        labels::here(status)
    } else {
        status.to_owned()
    };
    point(
        pill,
        caption_text(caption, if current { tone } else { Tone::Muted }, cx),
    )
}

/// The gate as a diamond pill; its caption says whose move it is.
fn gate_pill(
    number: usize,
    status: String,
    tone: Tone,
    is_selected: bool,
    selected: Option<&CanvasSelection>,
    cx: &mut Context<TicketPage>,
) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let (primary, border, decision) = (theme.primary, theme.border, theme.yellow);
    let next = toggle(selected, number, CanvasSelectionKind::Gate);
    let pill = div()
        .id(("ticket-gate", number))
        .cursor_pointer()
        .flex()
        .items_center()
        .gap_2()
        .px(px(14.0))
        .py(px(4.0))
        .rounded_full()
        .border_1()
        .border_color(if tone == Tone::Decision { decision } else { border })
        .when(is_selected, |pill| pill.border_2().border_color(primary))
        .child(tone_text(tone, cx).child(labels::GATE_DIAMOND))
        .child(mono_text(labels::GATE_NAME))
        .children((tone == Tone::Passed).then(|| tone_text(tone, cx).child(labels::GLYPH_PASSED)))
        .on_click(cx.listener(move |page, _, _, cx| page.select(next.clone(), cx)));
    let caption_tone = if tone == Tone::Decision { tone } else { Tone::Muted };
    point(pill, caption_text(status, caption_tone, cx))
}

/// The publication: a distinct `publish ↗` end mark with an end bar, no gate after it.
fn publication_mark(status: &'static str, tone: Tone, cx: &App) -> impl IntoElement {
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
                .border_color(theme.border)
                .child(mono_text(labels::PUBLISH_MARK)),
        )
        .child(div().w(px(12.0)).h(px(1.0)).bg(theme.border))
        .child(div().w(px(2.0)).h(px(20.0)).bg(theme.foreground));
    point(mark, caption_text(status.to_owned(), tone, cx))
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

fn caption_text(text: String, tone: Tone, cx: &App) -> gpui::Div {
    tone_text(tone, cx).text_size(px(12.0)).child(text)
}

/// The straight track joining two points, drawn in the active colour once work has reached it.
fn track(width: f32, reached: bool, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    div()
        .flex_shrink_0()
        .mt(px(14.0))
        .w(px(width))
        .h(px(1.0))
        .bg(if reached { theme.colors.info } else { theme.border })
}
