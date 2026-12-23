//! The one stage-state classifier and the marks every stage surface draws: ticket dots, flow pills, gate
//! diamonds, the compact track and the drag grip.

use std::sync::Arc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Div, ElementId, InteractiveElement as _, IntoElement, ParentElement as _, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, div, px, svg,
};
use gpui_kit::component::{ActiveTheme as _, tooltip::Tooltip};

use crate::application::theme::mono_text;
use crate::labels::{dashboard as labels, tickets_ui as ticket_labels};
use hades::gate::{DecisionKind, GateEvaluation, GatePolicySelection};
use hades::tasks::TaskProgress;
use hades::ticket::{CurrentFactKind, EntryStatus, FinishedStage, GateReadView, SequenceDefinition, TicketReadView};

/// Dashboard-local state and label key for solid marks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MarkState {
    Upcoming,
    Running,
    Waiting,
    ApprovalDue,
    DecisionDue,
    Failed,
    Landed,
    CancelledNeverStarted,
    Warning,
    Unavailable,
}

/// Stage status summary order, matching the strip's state order.
pub(crate) const MARK_LEGEND_ORDER: [MarkState; 10] = [
    MarkState::Upcoming,
    MarkState::Running,
    MarkState::Waiting,
    MarkState::Failed,
    MarkState::CancelledNeverStarted,
    MarkState::Warning,
    MarkState::Unavailable,
    MarkState::DecisionDue,
    MarkState::ApprovalDue,
    MarkState::Landed,
];

impl MarkState {
    /// The one role colour for this state, shared by every mark, pill, diamond and caption.
    #[expect(
        clippy::disallowed_types,
        reason = "Every stage surface shares this one state-to-role mapping"
    )]
    pub(crate) fn color(self, cx: &App) -> gpui::Hsla {
        let theme = cx.theme();
        match self {
            Self::Upcoming => theme.magenta,
            Self::Running => theme.cyan,
            Self::Waiting | Self::CancelledNeverStarted | Self::Unavailable => theme.muted_foreground,
            Self::ApprovalDue => theme.primary,
            Self::DecisionDue => theme.yellow,
            Self::Failed => theme.danger,
            Self::Landed => theme.colors.success,
            Self::Warning => theme.colors.warning,
        }
    }

    /// Build a solid mark using the active Kit theme.
    pub(crate) fn mark(self, cx: &App) -> Div {
        div().bg(self.color(cx))
    }

    /// Sort extra states alongside the nearest legend category without losing their own label keys.
    pub(crate) fn order_key(self) -> u8 {
        match self {
            Self::Upcoming => 0,
            Self::Running
            | Self::Waiting
            | Self::Failed
            | Self::CancelledNeverStarted
            | Self::Warning
            | Self::Unavailable => 1,
            Self::DecisionDue => 2,
            Self::ApprovalDue => 3,
            Self::Landed => 4,
        }
    }
}

/// Classify a gate independently of its flow: an override reads as passed, a decline as failed.
pub(crate) fn gate_mark_state(gate: Option<&GateReadView>) -> MarkState {
    match gate
        .and_then(|gate| gate.history.last())
        .map(|decision| decision.kind)
    {
        Some(DecisionKind::Override) => return MarkState::Landed,
        Some(DecisionKind::Decline) => return MarkState::Failed,
        _ => {}
    }
    match gate.and_then(|gate| gate.state) {
        Some(GateEvaluation::WaitingForWork) => MarkState::Waiting,
        // A quorum still collecting votes waits on its reviewers; only a gate the user opens is theirs to approve.
        Some(GateEvaluation::WaitingForApproval)
            if gate.is_some_and(|gate| matches!(gate.rule, GatePolicySelection::Quorum { .. })) =>
        {
            MarkState::Waiting
        }
        Some(GateEvaluation::WaitingForApproval) => MarkState::ApprovalDue,
        Some(GateEvaluation::Blocked) => MarkState::DecisionDue,
        Some(GateEvaluation::Open) => MarkState::Landed,
        None => MarkState::Upcoming,
    }
}

/// Classify a flow on its own, for a pill: a finished stage reads as its settled outcome, a running one by
/// its flow's completion evidence.
pub(crate) fn flow_mark_state(status: &EntryStatus, gate: Option<&GateReadView>) -> MarkState {
    match status {
        EntryStatus::Running
            if gate.is_some_and(|gate| gate.flow_failed && gate_mark_state(Some(gate)) != MarkState::Landed) =>
        {
            MarkState::Failed
        }
        EntryStatus::Running if gate.is_some_and(|gate| gate.flow_completed) => MarkState::Landed,
        EntryStatus::Running => MarkState::Running,
        status => entry_mark_state(status, gate),
    }
}

/// Classify one entry, using the gate once its running flow has completed.
pub(crate) fn entry_mark_state(status: &EntryStatus, gate: Option<&GateReadView>) -> MarkState {
    match status {
        EntryStatus::Upcoming => MarkState::Upcoming,
        EntryStatus::Running if gate.is_some_and(GateReadView::unresolved_flow_failure) => MarkState::Failed,
        EntryStatus::Running
            if gate.is_some_and(|gate| {
                matches!(
                    gate.state,
                    Some(GateEvaluation::WaitingForApproval | GateEvaluation::Blocked)
                )
            }) =>
        {
            gate_mark_state(gate)
        }
        EntryStatus::Running if gate.is_some_and(|gate| gate.flow_completed) => match gate_mark_state(gate) {
            MarkState::Upcoming => MarkState::Waiting,
            state => state,
        },
        EntryStatus::Running => MarkState::Running,
        EntryStatus::Finished {
            outcome: FinishedStage::Completed | FinishedStage::OverrideSettled,
        } => MarkState::Landed,
        EntryStatus::Finished {
            outcome: FinishedStage::Declined | FinishedStage::Failed,
        }
        | EntryStatus::LaunchFailed => MarkState::Failed,
        EntryStatus::NeverStartedDeclined | EntryStatus::NeverStartedCancelled => MarkState::CancelledNeverStarted,
    }
}

/// Classify a ticket from its current fact and matching current-stage evidence.
pub(crate) fn ticket_mark_state(view: &TicketReadView) -> MarkState {
    let current = view
        .ticket
        .entries
        .iter()
        .position(|entry| entry.stage_number == view.ticket.current_stage);
    let stage = current.map(|index| {
        entry_mark_state(
            &view.ticket.entries[index].status,
            view.gates.get(index).and_then(Option::as_ref),
        )
    });
    match view.current_fact.kind {
        CurrentFactKind::Failure => MarkState::Failed,
        CurrentFactKind::Closed => stage.unwrap_or(MarkState::Landed),
        // A phase that has not started yet but needs you (workspace setup approval) reads as a decision.
        CurrentFactKind::DecisionDue => match stage {
            Some(MarkState::Upcoming) | None => MarkState::DecisionDue,
            Some(state) => state,
        },
        CurrentFactKind::ActiveWork => MarkState::Running,
        CurrentFactKind::Waiting => match stage {
            Some(state @ (MarkState::Upcoming | MarkState::CancelledNeverStarted | MarkState::Landed)) => state,
            _ => MarkState::Waiting,
        },
    }
}

pub(crate) const DIAMOND_OUTLINE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 9 9"><path d="M4.5 0.7 8.3 4.5 4.5 8.3 0.7 4.5Z" fill="none" stroke="currentColor"/></svg>"#;
const REVIEW_CHECK: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4"><circle cx="8" cy="8" r="6.5"/><path d="m4.7 8 2.2 2.2 4.4-4.5"/></svg>"#;

/// The shared file-review mark, separate from a completed task's blue check.
pub(crate) fn file_review_mark(accepted: bool, cx: &App) -> Div {
    let mark = div().size(px(14.0)).flex_shrink_0();
    if accepted {
        mark.child(
            svg()
                .data(REVIEW_CHECK)
                .size(px(14.0))
                .text_color(cx.theme().colors.success),
        )
    } else {
        mark.rounded_full()
            .border_1()
            .border_color(cx.theme().muted_foreground)
    }
}

const NOTE_BUBBLE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round"><path d="M8 2.2a5.8 5.8 0 0 0-5.1 8.6l-.7 3 3-.7A5.8 5.8 0 1 0 8 2.2Z"/></svg>"#;

/// The shared review-note bubble, with its count when one is given.
pub(crate) fn note_bubble(count: Option<usize>, cx: &App) -> Div {
    div()
        .flex()
        .items_center()
        .flex_shrink_0()
        .gap_1()
        .child(
            svg()
                .data(NOTE_BUBBLE)
                .size(px(14.0))
                .text_color(cx.theme().muted_foreground),
        )
        .children(count.map(|count| count.to_string()))
}

pub(crate) const DIAMOND_FILLED: &[u8] =
    br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 9 9"><path d="M4.5 0 9 4.5 4.5 9 0 4.5Z"/></svg>"#;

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

/// The six-dot drag handle shared by every reorderable ticket list.
pub(crate) fn grip_dots(cx: &App) -> Div {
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

/// The ticket's state dot with its accessible name and tooltip.
pub(crate) fn ticket_dot(view: &TicketReadView, cx: &App) -> Stateful<Div> {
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
    state
        .mark(cx)
        .id(ElementId::NamedChild(
            Arc::new(view.ticket.id.0.clone().into()),
            "dot".into(),
        ))
        .focusable()
        .tab_stop(true)
        .aria_label(name)
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .size(px(8.0))
        .rounded_full()
        .flex_shrink_0()
}

/// The sizes of the shared stage marks: rows, sidebars and the chat overview; the Workshop's phase editor; and the
/// ticket page's stage line, the Work tab's lead.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum MarkSize {
    Compact,
    Full,
    Large,
}

/// The one flow pill every stage surface draws: outlined and named in its state colour, filled while running;
/// the full size adds a ✓ or ✗ for its result. Callers add identity, focus and clicks.
pub(crate) fn stage_pill(name: &str, state: MarkState, size: MarkSize, cx: &App) -> Div {
    let color = state.color(cx);
    let running = state == MarkState::Running;
    let pill = div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap_2()
        .rounded_full()
        .border_1()
        .border_color(color)
        .text_color(if running { cx.theme().background } else { color })
        .when(running, |pill| pill.bg(color))
        .child(mono_text(name.to_owned()));
    match size {
        MarkSize::Compact => pill.h(px(24.0)).px(px(10.0)).text_size(px(12.0)),
        MarkSize::Full => pill.px(px(16.0)).py(px(4.0)).children(result_glyph(state)),
        MarkSize::Large => pill.h(px(36.0)).px(px(18.0)).text_size(px(15.0)),
    }
}

/// The one gate mark every stage surface draws: a diamond in its state colour, filled once decided and ringed
/// while your approval is due; the full size sits in a pill named `gate` with a ✓ or ✗ for its result.
pub(crate) fn gate_mark(state: MarkState, size: MarkSize, cx: &App) -> Div {
    let color = state.color(cx);
    let diamond = svg()
        .data(if matches!(state, MarkState::Landed | MarkState::Failed) {
            DIAMOND_FILLED
        } else {
            DIAMOND_OUTLINE
        })
        .size(px(if size == MarkSize::Large { 14.0 } else { 9.0 }))
        .text_color(color);
    let mark = div().flex().flex_shrink_0().items_center().justify_center();
    match size {
        MarkSize::Compact | MarkSize::Large => mark
            .when(state == MarkState::ApprovalDue, |mark| {
                mark.rounded_full()
                    .border_1()
                    .border_color(color)
                    .p(px(2.0))
            })
            .child(diamond),
        MarkSize::Full => mark
            .gap_2()
            .px(px(14.0))
            .py(px(4.0))
            .rounded_full()
            .border_1()
            .border_color(color)
            .text_color(color)
            .child(diamond)
            .child(mono_text(ticket_labels::GATE_NAME))
            .children(result_glyph(state)),
    }
}

/// The one stage line every editable or navigable stage surface draws: points joined left to right, scrolling
/// sideways when they outrun the width. Callers add points with [`line_point`] and joins with [`line_join`].
pub(crate) fn stage_line(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id.into())
        .w_full()
        .min_w_0()
        .overflow_x_scroll()
        .flex()
        .items_start()
}

/// A mark on the stage line made choosable: a ring while chosen, its status on hover. Callers add the click.
pub(crate) fn line_mark(
    id: impl Into<ElementId>,
    mark: Div,
    status: impl Into<SharedString>,
    chosen: bool,
    cx: &App,
) -> Stateful<Div> {
    let status = status.into();
    div()
        .id(id.into())
        .flex_shrink_0()
        .p(px(2.0))
        .rounded_full()
        .border_1()
        .border_color(if chosen {
            cx.theme().primary
        } else {
            gpui::transparent_black()
        })
        .cursor_pointer()
        .tooltip(move |window, cx| Tooltip::new(status.clone()).build(window, cx))
        .child(mark)
}

/// The stage line's gate diamond at the line's size.
pub(crate) fn line_gate(state: MarkState, size: MarkSize, cx: &App) -> Div {
    gate_mark(state, size, cx).size(px(if size == MarkSize::Large { 36.0 } else { 22.0 }))
}

/// One point on the stage line, with an optional caption using the supplied status role.
pub(crate) fn line_point(control: impl IntoElement, caption: Option<(SharedString, MarkState)>, cx: &App) -> Div {
    div()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .items_center()
        .gap_1()
        .child(control)
        .children(caption.map(|(text, state)| {
            div()
                .text_size(px(12.0))
                .text_color(state.color(cx))
                .child(text)
        }))
}

/// The line joining two points, in the active colour once work has reached it; it meets each mark at its middle,
/// under the choice ring's clearance.
pub(crate) fn line_join(reached: bool, size: MarkSize, cx: &App) -> Div {
    let large = size == MarkSize::Large;
    div()
        .flex_shrink_0()
        .mt(px(if large { 21.0 } else { 15.0 }))
        .mx(px(-3.0))
        .w(px(if large { 42.0 } else { 30.0 }))
        .h(px(1.0))
        .bg(if reached {
            MarkState::Running.color(cx)
        } else {
            cx.theme().border
        })
}

fn result_glyph(state: MarkState) -> Option<&'static str> {
    match state {
        MarkState::Landed => Some(ticket_labels::GLYPH_PASSED),
        MarkState::Failed => Some(ticket_labels::GLYPH_FAILED),
        _ => None,
    }
}

/// The compact flow-and-gate track drawn on the shared ticket row; the current flow's hover carries the
/// ticket's current fact.
pub(crate) fn compact_track(view: &TicketReadView, cx: &App) -> Div {
    join_track(
        track_nodes(view, true, cx)
            .into_iter()
            .map(|node| node.element),
        cx,
    )
}

/// The track around the entry at `here`: one flow before it with its gate, the entry's own flow and gate, and
/// one flow after, as far as the ticket has them. Gates never count as the flow before or after. No tooltips;
/// `wrap` receives each visible flow and its entry index, including `here`.
pub(crate) fn compact_track_window(
    view: &TicketReadView,
    here: usize,
    wrap: &dyn Fn(usize, AnyElement) -> AnyElement,
    cx: &App,
) -> Div {
    let first = here.saturating_sub(1);
    let last = here + 1;
    let nodes = track_nodes(view, false, cx)
        .into_iter()
        .filter(|node| (first..=last).contains(&node.entry))
        // The flow after ends the window; its own gate is not shown.
        .filter(|node| !(node.entry == last && node.gate))
        .map(|node| {
            if node.gate {
                node.element
            } else {
                wrap(node.entry, node.element)
            }
        });
    join_track(nodes, cx)
}

fn join_track(nodes: impl Iterator<Item = AnyElement>, cx: &App) -> Div {
    let mut track = div().flex().items_center().flex_shrink_0();
    for (index, node) in nodes.enumerate() {
        if index > 0 {
            track = track.child(connector(cx));
        }
        track = track.child(node);
    }
    track
}

/// One node of the compact track: the entry it belongs to, whether it is that entry's gate, and its mark.
struct TrackNode {
    entry: usize,
    gate: bool,
    element: AnyElement,
}

/// Each entry's track nodes in order: a flow pill then its gate diamond, or a publication's single mark. With
/// `tooltips` off the marks keep their accessible names but show nothing on hover.
fn track_nodes(view: &TicketReadView, tooltips: bool, cx: &App) -> Vec<TrackNode> {
    let mut track = Vec::new();
    for (index, entry) in view.ticket.entries.iter().enumerate() {
        let gate = view.gates.get(index).and_then(Option::as_ref);
        let flow_state = flow_mark_state(&entry.status, gate);
        let name = entry.definition.step_name(entry.stage_number);
        let accessible = mark_name(view, &name, flow_state);
        // Rows carry no status sentence: the current flow's hover says what the ticket is doing.
        let tooltip = if entry.stage_number == view.ticket.current_stage {
            [
                name.as_str(),
                labels::INLINE_SEPARATOR,
                &crate::labels::ticket::current_fact(view.current_fact.text, view.current_fact.instruction_uncertain),
            ]
            .concat()
        } else {
            accessible.clone()
        };
        let id = ElementId::NamedChild(
            Arc::new(ElementId::NamedChild(
                Arc::new(view.ticket.id.0.clone().into()),
                "flow".into(),
            )),
            index.to_string().into(),
        );
        if matches!(entry.definition, SequenceDefinition::Publication { .. }) {
            let mark = div()
                .id(id)
                .focusable()
                .tab_stop(true)
                .aria_label(accessible)
                .when(tooltips, |mark| {
                    mark.tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
                })
                .size(px(9.0))
                .rounded_full()
                .border_1()
                .border_color(cx.theme().muted_foreground);
            track.push(TrackNode {
                entry: index,
                gate: false,
                element: mark.into_any_element(),
            });
            continue;
        }
        let flow = stage_pill(&name, flow_state, MarkSize::Compact, cx)
            .id(id)
            .focusable()
            .tab_stop(true)
            .aria_label(accessible)
            .when(tooltips, |flow| {
                flow.tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
            });
        let gate_state = gate_mark_state(gate);
        let gate_name = mark_name(view, &name, gate_state);
        let gate_tip = gate_name.clone();
        let gate_id = ElementId::NamedChild(
            Arc::new(ElementId::NamedChild(
                Arc::new(view.ticket.id.0.clone().into()),
                "gate".into(),
            )),
            index.to_string().into(),
        );
        let diamond = gate_mark(gate_state, MarkSize::Compact, cx)
            .id(gate_id)
            .focusable()
            .tab_stop(true)
            .aria_label(gate_name)
            .when(tooltips, |diamond| {
                diamond.tooltip(move |window, cx| Tooltip::new(gate_tip.clone()).build(window, cx))
            })
            .mx(px(3.0));
        track.push(TrackNode {
            entry: index,
            gate: false,
            element: flow.into_any_element(),
        });
        track.push(TrackNode {
            entry: index,
            gate: true,
            element: diamond.into_any_element(),
        });
    }
    track
}

/// A task's progress in the stage states every surface shares: not started is upcoming, claimed is current,
/// submitted waits for approval, and approved or completed reads as done.
pub(super) fn task_mark_state(progress: TaskProgress) -> MarkState {
    match progress {
        TaskProgress::Pending => MarkState::Upcoming,
        TaskProgress::Claimed => MarkState::Running,
        TaskProgress::Submitted => MarkState::ApprovalDue,
        TaskProgress::Approved | TaskProgress::Completed => MarkState::Landed,
        TaskProgress::Cancelled => MarkState::CancelledNeverStarted,
    }
}

/// Resolves the current semantic color for a task's progress, from the shared stage states.
#[expect(
    clippy::disallowed_types,
    reason = "Every task surface shares this one progress-to-role mapping"
)]
pub(crate) fn task_progress_color(progress: TaskProgress, cx: &App) -> gpui::Hsla {
    if progress == TaskProgress::Cancelled {
        MarkState::Warning.color(cx)
    } else {
        task_mark_state(progress).color(cx)
    }
}

/// One legend entry: a mark exactly as drawn, then its label, as in the status bar's legend.
pub(crate) fn legend_entry(mark: impl IntoElement, label: impl Into<SharedString>) -> Div {
    let label: SharedString = label.into();
    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .flex_none()
        .child(mark)
        .child(label)
}
