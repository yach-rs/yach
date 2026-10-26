//! Full-height ticket summary surface retained by the application overlay manager.

use gpui::prelude::Styled as _;
use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, Focusable as _, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Window, div, px, relative,
};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, IconName, button::ButtonVariants as _};

use super::fixtures::{
    ActivityTone, AgentActivity, Destination, DestinationKind, DocumentState, EvidenceLimit, FIXTURES, Phase,
    ProgressComposition, ReviewCounts, SessionActivity, Ticket, TicketId, WaitKind,
};
use crate::application_ui::{components, labels::flyover as labels, page_heading};

const EXPLORE_BAR_ID: &str = "ticket-flyover-explore-bar";
const PLAN_REVIEW_BAR_ID: &str = "ticket-flyover-plan-review-bar";
const ENGINEER_BAR_ID: &str = "ticket-flyover-engineer-bar";
const REVIEW_BAR_ID: &str = "ticket-flyover-effective-review-bar";

/// Events requested by the flyover and handled by the retained overlay owner.
pub(crate) enum TicketFlyoverEvent {
    DismissRequested,
}

/// A retained summary surface for one fixed delivery ticket.
pub(crate) struct TicketFlyover {
    ticket_id: TicketId,
    quick_steer: Entity<components::InputState>,
    reader_unavailable: bool,
}

impl EventEmitter<TicketFlyoverEvent> for TicketFlyover {}

impl TicketFlyover {
    pub(crate) fn new(ticket_id: TicketId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let quick_steer =
            cx.new(|cx| components::InputState::new(window, cx).placeholder(labels::QUICK_STEER_PLACEHOLDER));
        Self {
            ticket_id,
            quick_steer,
            reader_unavailable: false,
        }
    }

    pub(crate) fn select_ticket(&mut self, ticket_id: TicketId, window: &mut Window, cx: &mut Context<Self>) {
        if self.ticket_id == ticket_id {
            return;
        }
        self.ticket_id = ticket_id;
        self.reader_unavailable = false;
        self.quick_steer
            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        cx.notify();
    }

    pub(crate) fn focus(&self, window: &mut Window, cx: &mut App) {
        let focus_handle = self.quick_steer.read(cx).focus_handle(cx).clone();
        window.focus(&focus_handle, cx);
    }
}

impl Render for TicketFlyover {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ticket = ticket(self.ticket_id);
        let backdrop = cx.theme().background.opacity(0.38);
        let dismiss = cx.listener(|_, _, _, cx| cx.emit(TicketFlyoverEvent::DismissRequested));
        let panel_width = flyover_panel_width(window.bounds().size.width.as_f32());

        div()
            .size_full()
            .absolute()
            .top_0()
            .left_0()
            .debug_selector(|| "ticket-flyover-capture".to_owned())
            .bg(backdrop)
            .id("ticket-flyover-backdrop")
            .on_click(dismiss)
            .child(
                div()
                    .absolute()
                    .top_0()
                    .right_0()
                    .bottom_0()
                    .w(px(panel_width))
                    .flex()
                    .flex_col()
                    .bg(cx.theme().background)
                    .text_color(cx.theme().foreground)
                    .border_l_1()
                    .border_color(cx.theme().border)
                    .debug_selector(|| "ticket-flyover-panel".to_owned())
                    .id("ticket-flyover-panel")
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(document_section(ticket, self.reader_unavailable, cx))
                    .child(summary_section(ticket, cx))
                    .child(quick_steer_section(ticket, &self.quick_steer, cx)),
            )
    }
}

fn flyover_panel_width(window_width: f32) -> f32 {
    (window_width * 0.4)
        .clamp(540.0, 800.0)
        .min(window_width * 0.92)
}

fn document_section(
    ticket: Ticket,
    reader_unavailable: bool,
    cx: &mut Context<TicketFlyover>,
) -> impl IntoElement + use<> {
    let border = cx.theme().border;
    let muted = cx.theme().muted_foreground;
    div()
        .id("ticket-flyover-documents")
        .debug_selector(|| "ticket-flyover-documents".to_owned())
        .flex()
        .flex_col()
        .flex_shrink_0()
        .gap(px(8.0))
        .px(px(20.0))
        .pt(px(16.0))
        .pb(px(12.0))
        .border_b_1()
        .border_color(border)
        .child(div().text_sm().child(labels::DOCUMENTS))
        .child(
            div()
                .w_full()
                .flex()
                .gap(px(8.0))
                .child(document_item(
                    "ticket-flyover-requirements",
                    "ticket-flyover-requirements-control",
                    labels::REQUIREMENTS,
                    ticket.documents.requirements,
                    cx,
                ))
                .child(document_item(
                    "ticket-flyover-plan",
                    "ticket-flyover-plan-control",
                    labels::PLAN,
                    ticket.documents.plan,
                    cx,
                ))
                .child(document_item(
                    "ticket-flyover-context",
                    "ticket-flyover-context-control",
                    labels::CONTEXT,
                    ticket.documents.context,
                    cx,
                )),
        )
        .children(reader_unavailable.then(|| {
            div()
                .debug_selector(|| "ticket-flyover-reader-unavailable".to_owned())
                .text_xs()
                .text_color(muted)
                .child(labels::READER_UNAVAILABLE)
        }))
}

fn document_item(
    id: &'static str,
    selector: &'static str,
    name: &'static str,
    state: DocumentState,
    cx: &mut Context<TicketFlyover>,
) -> impl IntoElement + use<> {
    let muted = cx.theme().muted_foreground;
    let (status, color, disabled) = match state {
        DocumentState::Draft => (labels::STATE_DRAFT, cx.theme().primary, false),
        DocumentState::Approved => (labels::STATE_APPROVED, cx.theme().primary, false),
        DocumentState::NotCreated => (labels::UNCREATED, muted, true),
    };
    div()
        .flex_1()
        .min_w_0()
        .debug_selector(move || selector.to_owned())
        .child(
            components::Button::new(id)
                .icon(components::Icon::new(IconName::FileText))
                .label(name)
                .text_color(color)
                .disabled(disabled)
                .ghost()
                .compact()
                .shadow_none()
                .rounded(px(2.0))
                .w_full()
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.reader_unavailable = true;
                    cx.notify();
                })),
        )
        .child(div().text_xs().text_color(muted).child(status))
}

fn summary_section(ticket: Ticket, cx: &mut Context<TicketFlyover>) -> impl IntoElement + use<> {
    let muted = cx.theme().muted_foreground;
    let title = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            div()
                .flex()
                .items_start()
                .justify_between()
                .gap(px(8.0))
                .child(div().flex_1().min_w_0().child(page_heading(ticket.title)))
                .child(
                    components::Button::new("ticket-flyover-open-chat")
                        .label(labels::OPEN_CHAT)
                        .disabled(ticket.chat_session_id.is_none())
                        .compact()
                        .rounded(px(2.0)),
                ),
        )
        .child(div().text_sm().text_color(muted).child(ticket.project_name))
        .child(
            div()
                .text_sm()
                .text_color(cx.theme().primary)
                .child(ticket.phase.label()),
        )
        .child(
            div()
                .text_size(px(13.0))
                .text_color(muted)
                .child(ticket.summary.text),
        );
    let actions = div().flex().items_start().child(
        components::Button::new("ticket-flyover-close")
            .icon(IconName::Close)
            .accessibility_label(labels::CLOSE_FLYOVER)
            .ghost()
            .compact()
            .shadow_none()
            .rounded(px(2.0))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(TicketFlyoverEvent::DismissRequested))),
    );
    div()
        .id("ticket-flyover-summary")
        .debug_selector(|| "ticket-flyover-summary".to_owned())
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap_4()
        .px(px(20.0))
        .py(px(18.0))
        .child(
            div()
                .flex()
                .items_start()
                .gap_3()
                .child(title)
                .child(actions),
        )
        .child(phase_middle(ticket, cx))
        .child(
            div()
                .text_xs()
                .text_color(muted)
                .child(labels::CHAT_UNAVAILABLE),
        )
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum BarPlacement {
    ExploreSummary,
    Destination(DestinationKind),
    None,
}

#[derive(Clone, Copy)]
struct DiscoveryScene {
    settled: u8,
    open: u8,
}

const DISCOVERY_SCENE: DiscoveryScene = DiscoveryScene { settled: 3, open: 2 };

#[derive(Clone, Copy)]
struct PlanReviewScene {
    unresolved: u8,
    dismissed: u8,
}

const PLAN_REVIEW_SCENE: PlanReviewScene = PlanReviewScene {
    unresolved: 1,
    dismissed: 2,
};

const fn bar_placement(ticket: Ticket) -> BarPlacement {
    match (ticket.phase, ticket.summary.progress) {
        (Phase::Explore, Some(ProgressComposition::SmoothSummary)) => BarPlacement::ExploreSummary,
        (Phase::Plan | Phase::Document, Some(ProgressComposition::None)) => BarPlacement::None,
        (Phase::Architect, Some(ProgressComposition::DestinationRow)) => {
            BarPlacement::Destination(DestinationKind::PlanReview)
        }
        (Phase::Engineer, Some(ProgressComposition::EngineerSegments)) => {
            BarPlacement::Destination(DestinationKind::TaskDag)
        }
        (Phase::Verify, Some(ProgressComposition::EffectiveReview)) if ticket.summary.review_counts.is_some() => {
            BarPlacement::Destination(DestinationKind::Review)
        }
        _ => BarPlacement::None,
    }
}

fn phase_middle(ticket: Ticket, cx: &mut Context<TicketFlyover>) -> impl IntoElement + use<> {
    let mut content = div()
        .id("ticket-flyover-phase-content")
        .debug_selector(|| "ticket-flyover-phase-content".to_owned())
        .flex()
        .flex_col()
        .gap_4();
    if bar_placement(ticket) == BarPlacement::ExploreSummary {
        content = content.child(explore_progress(cx));
    }
    content = content.child(destinations_section(ticket, cx));
    if ticket.phase == Phase::Verify {
        content = content.child(verify_evidence(ticket, cx));
    }
    content
        .child(activity_section(ticket, cx))
        .child(next_step_section(ticket, cx))
}

fn explore_progress(cx: &mut Context<TicketFlyover>) -> impl IntoElement + use<> {
    let primary = cx.theme().primary;
    let muted = cx.theme().muted_foreground;
    let progress_track = cx.theme().border;
    let total = DISCOVERY_SCENE.settled + DISCOVERY_SCENE.open;
    let settled_share = f32::from(DISCOVERY_SCENE.settled) / f32::from(total);
    div()
        .id(EXPLORE_BAR_ID)
        .flex()
        .flex_col()
        .gap_1()
        .child(div().text_sm().child(labels::DISCOVERY_PROGRESS))
        .child(
            div()
                .h(px(4.0))
                .w_full()
                .rounded(px(2.0))
                .bg(progress_track)
                .child(
                    div()
                        .h_full()
                        .w(relative(settled_share))
                        .rounded(px(2.0))
                        .bg(primary),
                ),
        )
        .child(
            div()
                .text_xs()
                .text_color(muted)
                .child(labels::discovery_counts(
                    DISCOVERY_SCENE.settled,
                    DISCOVERY_SCENE.open,
                    total,
                )),
        )
}

fn activity_section(ticket: Ticket, cx: &mut Context<TicketFlyover>) -> impl IntoElement + use<> {
    let activity = ticket.displayed_activity();
    let primary = cx.theme().primary;
    let muted = cx.theme().muted_foreground;
    let attention = cx.theme().colors.warning;
    let border = cx.theme().border;
    let activity_color = match activity.tone() {
        ActivityTone::Working => primary,
        ActivityTone::Idle | ActivityTone::QuietWait => muted,
        ActivityTone::HumanDecision => attention,
    };
    div()
        .debug_selector(|| "ticket-flyover-activity".to_owned())
        .flex()
        .flex_col()
        .gap(px(4.0))
        .border_b_1()
        .border_color(border)
        .pb_3()
        .child(
            div()
                .text_size(px(12.0))
                .text_color(activity_color)
                .child(activity.label()),
        )
        .children(matches!(activity, SessionActivity::Idle).then(|| {
            div()
                .text_xs()
                .text_color(muted)
                .child(labels::IDLE_NOT_COMPLETE)
        }))
        .child(
            div()
                .text_xs()
                .text_color(muted)
                .child(labels::SUPERVISOR_ACTIVITY),
        )
        .child(div().text_sm().child(labels::agent_activity(
            ticket.supervisor.display_name,
            ticket.supervisor.role,
            agent_activity_label(ticket.supervisor.activity),
        )))
        .children((!ticket.subagents.is_empty()).then(|| {
            div()
                .text_xs()
                .text_color(muted)
                .child(labels::SUBAGENT_ACTIVITY)
        }))
        .children(ticket.subagents.iter().map(|agent| {
            div().text_sm().child(labels::agent_activity(
                agent.display_name,
                agent.role,
                agent_activity_label(agent.activity),
            ))
        }))
        .children(match ticket.activity {
            SessionActivity::Waiting { kind, reason } => Some(
                div()
                    .text_size(px(12.0))
                    .text_color(if ticket.activity.needs_human_action() {
                        attention
                    } else {
                        muted
                    })
                    .child(labels::waiting_reason(wait_kind_label(kind), reason)),
            ),
            SessionActivity::Working | SessionActivity::Idle => None,
        })
}

fn next_step_section(ticket: Ticket, cx: &mut Context<TicketFlyover>) -> impl IntoElement + use<> {
    let muted = cx.theme().muted_foreground;
    let next_step = ticket
        .summary
        .attention_reason
        .unwrap_or(ticket.summary.text);
    div()
        .debug_selector(|| "ticket-flyover-next-step".to_owned())
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            div()
                .text_xs()
                .text_color(muted)
                .child(labels::next_step(next_step)),
        )
        .child(
            div()
                .text_xs()
                .text_color(muted)
                .child(labels::EVIDENCE_BOUNDARY),
        )
        .child(
            div()
                .text_xs()
                .text_color(muted)
                .child(labels::ILLUSTRATIVE_SCENE),
        )
}

fn destinations_section(ticket: Ticket, cx: &mut Context<TicketFlyover>) -> impl IntoElement + use<> {
    div()
        .flex()
        .flex_col()
        .child(div().text_sm().child(labels::DESTINATIONS))
        .children(
            ticket
                .destinations
                .iter()
                .map(|destination| destination_row(ticket, *destination, ticket.deep_destinations_navigable, cx)),
        )
}

fn destination_row(
    ticket: Ticket,
    destination: Destination,
    navigable: bool,
    cx: &mut Context<TicketFlyover>,
) -> impl IntoElement + use<> {
    let border = cx.theme().border;
    let muted = cx.theme().muted_foreground;
    let navigable = navigable && destination.available;
    let title_color = if destination.available {
        cx.theme().primary
    } else {
        muted
    };
    let summary = destination_summary(ticket, destination);
    let display_state = destination_display_state(destination, summary);
    let mut details = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .text_sm()
                .text_color(title_color)
                .child(destination.label),
        )
        .children(summary.map(|summary| div().text_xs().text_color(muted).child(summary)))
        .children(display_state.map(|state| div().text_xs().text_color(muted).child(state)));
    if let BarPlacement::Destination(kind) = bar_placement(ticket)
        && kind == destination.kind
    {
        details = details.child(destination_progress(ticket, destination.kind, cx));
    }
    let row_id = destination_id(destination.kind);
    let mut row = div()
        .id(row_id)
        .debug_selector(move || row_id.to_owned())
        .flex()
        .items_start()
        .gap(px(12.0))
        .py(px(10.0))
        .border_b_1()
        .border_color(border)
        .child(components::Icon::new(destination_icon(destination.kind)).text_color(title_color))
        .child(details)
        .child(
            components::Icon::new(if destination.available {
                IconName::ArrowRight
            } else {
                IconName::Minus
            })
            .text_color(if destination.available {
                cx.theme().primary
            } else {
                muted
            }),
        );
    if destination.available && !navigable {
        row = row.tooltip(|window, cx| Tooltip::new(labels::DEEP_VIEW_UNAVAILABLE).build(window, cx));
    }
    match bar_placement(ticket) {
        BarPlacement::None
            if ticket.phase == Phase::Verify
                && destination.kind == DestinationKind::Review
                && ticket.summary.review_counts.is_none() =>
        {
            row = row.child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(labels::NO_REVIEW_DISPOSITIONS),
            );
        }
        BarPlacement::ExploreSummary | BarPlacement::Destination(_) | BarPlacement::None => {}
    }
    row
}

fn destination_icon(kind: DestinationKind) -> IconName {
    match kind {
        DestinationKind::Requirements | DestinationKind::Context => IconName::FileText,
        DestinationKind::PlanReview => IconName::FileText,
        DestinationKind::TaskDag => IconName::FileText,
        DestinationKind::CodeReview
        | DestinationKind::Review
        | DestinationKind::Findings
        | DestinationKind::CurrentCode => IconName::FileText,
        DestinationKind::ExecutionNotes
        | DestinationKind::Lessons
        | DestinationKind::DocumentReview
        | DestinationKind::Summary => IconName::FileText,
    }
}

fn destination_summary(ticket: Ticket, destination: Destination) -> Option<&'static str> {
    if ticket.phase == Phase::Verify
        && ticket.summary.review_counts.is_none()
        && destination.kind == DestinationKind::Findings
    {
        None
    } else {
        destination.summary
    }
}

fn destination_display_state(destination: Destination, summary: Option<&'static str>) -> Option<&'static str> {
    Some(destination.state).filter(|state| Some(*state) != summary)
}

fn destination_progress(
    ticket: Ticket,
    kind: DestinationKind,
    cx: &mut Context<TicketFlyover>,
) -> impl IntoElement + use<> {
    let muted = cx.theme().muted_foreground;
    let id = match (ticket.phase, kind) {
        (Phase::Architect, DestinationKind::PlanReview) => PLAN_REVIEW_BAR_ID,
        (Phase::Engineer, DestinationKind::TaskDag) => ENGINEER_BAR_ID,
        (Phase::Verify, DestinationKind::Review) => REVIEW_BAR_ID,
        _ => PLAN_REVIEW_BAR_ID,
    };
    let mut content = div().id(id).flex().flex_col().gap_1();
    match (ticket.phase, kind) {
        (Phase::Architect, DestinationKind::PlanReview) => {
            let total = PLAN_REVIEW_SCENE.unresolved + PLAN_REVIEW_SCENE.dismissed;
            content = content
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(labels::PLAN_FINDINGS_PROGRESS),
                )
                .child(segmented_bar(
                    DestinationKind::PlanReview,
                    [PLAN_REVIEW_SCENE.unresolved, PLAN_REVIEW_SCENE.dismissed, 0],
                    cx,
                ))
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(labels::plan_finding_counts(
                            PLAN_REVIEW_SCENE.unresolved,
                            PLAN_REVIEW_SCENE.dismissed,
                            total,
                        )),
                );
        }
        (Phase::Engineer, DestinationKind::TaskDag) => {
            if let Some(counts) = ticket.summary.task_counts {
                content = content
                    .child(segmented_bar(
                        DestinationKind::TaskDag,
                        [counts.delivered, counts.running, counts.waiting],
                        cx,
                    ))
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(labels::task_count_legend(
                                counts.delivered,
                                counts.running,
                                counts.waiting,
                            )),
                    );
            } else {
                content = content.child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(labels::NO_TASK_COUNTS),
                );
            }
        }
        (Phase::Verify, DestinationKind::Review) => {
            if let Some(counts) = ticket.summary.review_counts {
                content = content.child(review_progress(counts, cx));
            } else {
                content = content.child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(labels::NO_REVIEW_DISPOSITIONS),
                );
            }
        }
        _ => {}
    }
    content
}

fn review_progress(counts: ReviewCounts, cx: &mut Context<TicketFlyover>) -> impl IntoElement + use<> {
    let muted = cx.theme().muted_foreground;
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .text_xs()
                .text_color(muted)
                .child(labels::EFFECTIVE_REVIEW_PROGRESS),
        )
        .child(segmented_bar(
            DestinationKind::Review,
            [counts.approved, counts.declined, counts.refused],
            cx,
        ))
        .child(
            div()
                .text_xs()
                .text_color(muted)
                .child(labels::review_count_legend(
                    counts.approved,
                    counts.declined,
                    counts.refused,
                )),
        )
        .child(
            div()
                .text_xs()
                .text_color(muted)
                .child(labels::raw_finding_count(counts.raw)),
        )
        .child(
            div()
                .text_xs()
                .text_color(muted)
                .child(labels::DECLINED_NOT_PENDING),
        )
        .children(
            (counts.approved_fixes_implemented == 0).then_some(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(labels::APPROVED_FIXES_PENDING),
            ),
        )
}

fn segmented_bar(kind: DestinationKind, counts: [u8; 3], cx: &mut Context<TicketFlyover>) -> impl IntoElement + use<> {
    let progress_track = cx.theme().border;
    let colors = match kind {
        DestinationKind::PlanReview => [
            cx.theme().colors.warning,
            cx.theme().colors.info,
            cx.theme().colors.info,
        ],
        DestinationKind::TaskDag => [cx.theme().colors.success, cx.theme().primary, cx.theme().colors.info],
        DestinationKind::Review => [
            cx.theme().colors.success,
            cx.theme().colors.info,
            cx.theme().colors.warning,
        ],
        _ => [cx.theme().colors.info; 3],
    };
    let total = counts.into_iter().map(u16::from).sum::<u16>();
    let mut bar = div()
        .h(px(8.0))
        .w_full()
        .flex()
        .overflow_hidden()
        .rounded(px(2.0));
    if total == 0 {
        return bar.bg(progress_track);
    }
    for (count, color) in counts.into_iter().zip(colors) {
        if count > 0 {
            bar = bar.child(
                div()
                    .h_full()
                    .w(relative(f32::from(count) / f32::from(total)))
                    .bg(color),
            );
        }
    }
    bar
}

fn verify_evidence(ticket: Ticket, cx: &mut Context<TicketFlyover>) -> impl IntoElement + use<> {
    let muted = cx.theme().muted_foreground;
    let tasks = ticket.summary.task_counts.map(|counts| {
        labels::original_task_count(counts.delivered, counts.delivered + counts.running + counts.waiting)
    });
    let has_prior_build = ticket
        .summary
        .evidence_limits
        .contains(&EvidenceLimit::PriorBuildDoesNotVerifyFixes);
    div()
        .flex()
        .flex_col()
        .gap_1()
        .children(tasks.map(|value| div().text_xs().text_color(muted).child(value)))
        .children(
            has_prior_build.then_some(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(labels::PRIOR_BUILD_EVIDENCE),
            ),
        )
}

fn quick_steer_section(
    ticket: Ticket,
    input: &Entity<components::InputState>,
    cx: &mut Context<TicketFlyover>,
) -> impl IntoElement + use<> {
    let border = cx.theme().border;
    let muted = cx.theme().muted_foreground;
    div()
        .id("ticket-flyover-quick-steer")
        .debug_selector(|| "ticket-flyover-quick-steer".to_owned())
        .flex()
        .flex_col()
        .flex_shrink_0()
        .gap(px(8.0))
        .px(px(20.0))
        .py(px(14.0))
        .border_t_1()
        .border_color(border)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(div().text_sm().child(labels::QUICK_STEER))
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(labels::steer_recipient(ticket.supervisor.display_name)),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div().flex_1().min_w_0().child(
                        components::Input::new(input)
                            .aria_label(labels::QUICK_STEER)
                            .min_h(px(32.0))
                            .rounded(px(2.0)),
                    ),
                )
                .child(
                    components::Button::new("ticket-flyover-send-steer")
                        .label(labels::SEND_STEER)
                        .primary()
                        .disabled(true)
                        .compact()
                        .rounded(px(2.0)),
                ),
        )
        .child(
            div()
                .text_xs()
                .text_color(muted)
                .child(labels::STEER_LOCAL_ONLY),
        )
}

fn ticket(ticket_id: TicketId) -> Ticket {
    FIXTURES
        .iter()
        .find(|candidate| candidate.id == ticket_id)
        .copied()
        .expect(labels::FIXTURE_IDENTITY_MISSING)
}

fn agent_activity_label(activity: AgentActivity) -> &'static str {
    match activity {
        AgentActivity::Working => labels::WORKING,
        AgentActivity::Idle => labels::IDLE,
        AgentActivity::Waiting => labels::WAITING,
    }
}

fn wait_kind_label(kind: WaitKind) -> &'static str {
    match kind {
        WaitKind::HumanDecision => labels::WAITING_FOR_HUMAN,
        WaitKind::Dependency => labels::WAITING_ON_DEPENDENCY,
        WaitKind::Informational => labels::INFORMATIONAL_WAIT,
    }
}

fn destination_id(kind: DestinationKind) -> &'static str {
    match kind {
        DestinationKind::Requirements => "ticket-flyover-destination-requirements",
        DestinationKind::Context => "ticket-flyover-destination-context",
        DestinationKind::CodeReview => "ticket-flyover-destination-code-review",
        DestinationKind::PlanReview => "ticket-flyover-destination-plan-review",
        DestinationKind::TaskDag => "ticket-flyover-destination-task-dag",
        DestinationKind::CurrentCode => "ticket-flyover-destination-current-code",
        DestinationKind::ExecutionNotes => "ticket-flyover-destination-execution-notes",
        DestinationKind::Review => "ticket-flyover-destination-review",
        DestinationKind::Findings => "ticket-flyover-destination-findings",
        DestinationKind::Lessons => "ticket-flyover-destination-lessons",
        DestinationKind::DocumentReview => "ticket-flyover-destination-document-review",
        DestinationKind::Summary => "ticket-flyover-destination-summary",
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BarPlacement, TicketFlyover, bar_placement, destination_display_state, destination_summary,
        flyover_panel_width, ticket,
    };
    use crate::delivery_ui::fixtures::{Destination, DestinationKind, FIXTURES, Phase, ProgressComposition};
    use gpui::{Modifiers, Point, Size, TestAppContext};

    #[gpui::test]
    async fn retained_flyover_allocates_a_middle_viewport_between_pinned_sections() {
        let mut app = gpui::TestAppContext::single();
        app.update(|cx| gpui_kit::init(cx));
        let (_, visual) = app.add_window_view(|window, cx| super::TicketFlyover::new(FIXTURES[0].id, window, cx));
        visual.simulate_resize(gpui::Size::new(gpui::px(800.0), gpui::px(800.0)));
        visual.update(|window, app| window.draw(app).clear(app));

        let documents = visual
            .debug_bounds("ticket-flyover-documents")
            .expect("document section is mounted");
        let middle = visual
            .debug_bounds("ticket-flyover-summary")
            .expect("middle scroll container is mounted");
        let content = visual
            .debug_bounds("ticket-flyover-phase-content")
            .expect("phase content is mounted");
        let activity = visual
            .debug_bounds("ticket-flyover-activity")
            .expect("activity content is mounted");
        let steer = visual
            .debug_bounds("ticket-flyover-quick-steer")
            .expect("quick steer section is mounted");
        let destination = visual
            .debug_bounds(super::destination_id(FIXTURES[0].destinations[0].kind))
            .expect("first Explore destination is mounted");
        let original_activity = activity;
        let original_next_step = visual
            .debug_bounds("ticket-flyover-next-step")
            .expect("next-step content is mounted");

        assert!(documents.origin.y < middle.origin.y);
        assert!(middle.origin.y < content.origin.y);
        assert!(activity.origin.y >= content.origin.y);
        assert!(original_next_step.origin.y + original_next_step.size.height > middle.origin.y + middle.size.height);
        assert!(middle.origin.y + middle.size.height <= steer.origin.y);

        visual.simulate_event(gpui::ScrollEvent {
            position: gpui::Point::new(
                middle.origin.x + middle.size.width * 0.5_f32,
                middle.origin.y + middle.size.height * 0.5_f32,
            ),
            delta: gpui::ScrollDelta::Pixels(gpui::Point::new(gpui::px(0.0), gpui::px(-240.0))),
            modifiers: Default::default(),
            touch_phase: gpui::TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        });
        visual.update(|window, app| window.draw(app).clear(app));

        let scrolled_destination = visual
            .debug_bounds(super::destination_id(FIXTURES[0].destinations[0].kind))
            .expect("Explore destination remains mounted after scrolling");
        let scrolled_activity = visual
            .debug_bounds("ticket-flyover-activity")
            .expect("activity remains mounted after scrolling");
        let scrolled_next_step = visual
            .debug_bounds("ticket-flyover-next-step")
            .expect("next-step content remains mounted after scrolling");
        assert!(scrolled_destination.origin.y < destination.origin.y);
        assert!(scrolled_activity.origin.y < original_activity.origin.y);
        assert!(scrolled_next_step.origin.y < original_next_step.origin.y);
        assert_eq!(visual.debug_bounds("ticket-flyover-documents"), Some(documents));
        assert_eq!(visual.debug_bounds("ticket-flyover-quick-steer"), Some(steer));
        let scrolled_middle = visual
            .debug_bounds("ticket-flyover-summary")
            .expect("middle viewport remains mounted after scrolling");
        let scrolled_steer = visual
            .debug_bounds("ticket-flyover-quick-steer")
            .expect("quick steer remains pinned");
        assert!(scrolled_middle.origin.y + scrolled_middle.size.height <= scrolled_steer.origin.y);
    }

    #[gpui::test]
    fn reader_feedback_is_cleared_when_the_retained_flyover_changes_tickets() {
        let mut app = TestAppContext::single();
        app.update(|cx| gpui_kit::init(cx));
        let (flyover, visual) = app.add_window_view(|window, cx| TicketFlyover::new(FIXTURES[0].id, window, cx));
        visual.simulate_resize(Size::new(gpui::px(800.0), gpui::px(800.0)));
        visual.update(|window, app| window.draw(app).clear(app));

        let requirements = visual
            .debug_bounds("ticket-flyover-requirements-control")
            .expect("Requirements activation target is mounted");
        visual.simulate_click(
            Point::new(
                requirements.origin.x + requirements.size.width * 0.5,
                requirements.origin.y + requirements.size.height * 0.5,
            ),
            Modifiers::none(),
        );
        visual.update(|window, app| window.draw(app).clear(app));
        assert!(
            visual
                .debug_bounds("ticket-flyover-reader-unavailable")
                .is_some()
        );

        visual.update(|window, app| {
            flyover.update(app, |surface, cx| {
                surface.select_ticket(FIXTURES[0].id, window, cx);
            });
        });
        visual.update(|window, app| window.draw(app).clear(app));
        assert!(
            visual
                .debug_bounds("ticket-flyover-reader-unavailable")
                .is_some()
        );

        visual.update(|window, app| {
            flyover.update(app, |surface, cx| {
                surface.quick_steer.update(cx, |input, cx| {
                    input.set_value("draft", window, cx);
                });
                surface.select_ticket(FIXTURES[1].id, window, cx);
            });
        });
        visual.update(|window, app| window.draw(app).clear(app));

        visual.update(|_, app| {
            let surface = flyover.read(app);
            assert_eq!(surface.ticket_id, FIXTURES[1].id);
            assert!(surface.quick_steer.read(app).value().is_empty());
        });
        assert!(
            visual
                .debug_bounds("ticket-flyover-reader-unavailable")
                .is_none()
        );
    }

    #[test]
    fn flyover_width_uses_responsive_clamp_then_window_cap() {
        assert_eq!(flyover_panel_width(1920.0), 768.0);
        assert_eq!(flyover_panel_width(3000.0), 800.0);
        assert_eq!(flyover_panel_width(500.0), 460.0);
    }

    #[test]
    fn fixture_phases_keep_the_approved_bar_composition_and_placement() {
        for fixture in FIXTURES {
            let placement = bar_placement(fixture);
            match fixture.phase {
                Phase::Explore => assert_eq!(placement, BarPlacement::ExploreSummary),
                Phase::Plan | Phase::Document => assert_eq!(placement, BarPlacement::None),
                Phase::Architect => assert_eq!(placement, BarPlacement::Destination(DestinationKind::PlanReview)),
                Phase::Engineer => {
                    assert_eq!(placement, BarPlacement::Destination(DestinationKind::TaskDag));
                    assert!(fixture.summary.task_counts.is_some());
                }
                Phase::Verify if fixture.summary.review_counts.is_some() => {
                    assert_eq!(placement, BarPlacement::Destination(DestinationKind::Review))
                }
                Phase::Verify => assert_eq!(placement, BarPlacement::None),
            }
        }
        assert!(
            FIXTURES
                .iter()
                .filter(|fixture| fixture.phase == Phase::Plan || fixture.phase == Phase::Document)
                .all(|fixture| fixture.summary.progress == Some(ProgressComposition::None))
        );
        for fixture in FIXTURES
            .iter()
            .filter(|fixture| fixture.phase == Phase::Document)
        {
            assert!(
                fixture
                    .destinations
                    .iter()
                    .any(|destination| destination.kind == DestinationKind::Lessons)
            );
            assert!(
                fixture
                    .destinations
                    .iter()
                    .any(|destination| destination.kind == DestinationKind::DocumentReview)
            );
        }
    }

    #[test]
    fn selecting_each_ticket_resolves_its_own_context_without_cross_ticket_state() {
        for selected in FIXTURES {
            let resolved = ticket(selected.id);
            assert_eq!(resolved.id, selected.id);
            assert_eq!(resolved.phase, selected.phase);
            assert_eq!(resolved.project_id, selected.project_id);
            assert_eq!(resolved.project_name, selected.project_name);
            assert_eq!(resolved.supervisor, selected.supervisor);
            assert_eq!(resolved.subagents, selected.subagents);
            assert_eq!(resolved.activity, selected.activity);
            assert_eq!(resolved.summary, selected.summary);
            assert_eq!(resolved.documents, selected.documents);
            assert_eq!(resolved.destinations, selected.destinations);
            assert_eq!(resolved.quick_steer_recipient, selected.quick_steer_recipient);
            assert_eq!(resolved.quick_steer_recipient, selected.supervisor.id);
            assert!(resolved.chat_session_id.is_none());
        }
    }

    #[test]
    fn review_example_keeps_dispositions_implementation_and_evidence_distinct() {
        let review = FIXTURES
            .iter()
            .find(|fixture| fixture.phase == Phase::Verify && fixture.summary.review_counts.is_some())
            .expect("verify disposition fixture");
        let counts = review.summary.review_counts.expect("review counts");
        let tasks = review.summary.task_counts.expect("original task counts");
        assert_eq!(
            (counts.raw, counts.approved, counts.declined, counts.refused),
            (20, 8, 11, 1)
        );
        assert_eq!(counts.approved_fixes_implemented, 0);
        assert_eq!((tasks.delivered, tasks.running, tasks.waiting), (10, 0, 0));
        assert!(
            review
                .summary
                .evidence_limits
                .contains(&super::EvidenceLimit::PriorBuildDoesNotVerifyFixes)
        );
    }

    #[test]
    fn verify_fixture_without_dispositions_does_not_inherit_another_tickets_findings() {
        let active_review = FIXTURES
            .iter()
            .find(|fixture| fixture.phase == Phase::Verify && fixture.summary.review_counts.is_none())
            .expect("active reviewer fixture without dispositions");
        let findings = active_review
            .destinations
            .iter()
            .find(|destination| destination.kind == DestinationKind::Findings)
            .expect("findings destination");
        assert_eq!(destination_summary(*active_review, *findings), None);
    }

    #[test]
    fn available_destination_state_is_preserved_when_deep_navigation_is_unavailable() {
        let cases = [
            (
                Destination {
                    kind: DestinationKind::Requirements,
                    label: "Requirements",
                    available: true,
                    state: "Draft",
                    summary: None,
                },
                None,
                Some("Draft"),
            ),
            (
                Destination {
                    kind: DestinationKind::PlanReview,
                    label: "Plan review",
                    available: true,
                    state: "Ready",
                    summary: Some("Plan prepared"),
                },
                Some("Plan prepared"),
                Some("Ready"),
            ),
            (
                Destination {
                    kind: DestinationKind::PlanReview,
                    label: "Plan review",
                    available: true,
                    state: "Plan prepared",
                    summary: Some("Plan prepared"),
                },
                Some("Plan prepared"),
                None,
            ),
        ];
        for (destination, summary, expected) in cases {
            assert_eq!(destination_display_state(destination, summary), expected);
        }
    }
}
