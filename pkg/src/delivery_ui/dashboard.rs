use std::{cell::Cell, rc::Rc};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext as _, Context, CursorStyle, ElementId, Entity, EventEmitter, FocusHandle, FontWeight,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Render, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div, px, rems,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::progress::ProgressCircle;

use crate::application_runtime::Workspace as BindingWorkspace;
use crate::application_ui::{
    EffectiveBindingProvider, OPEN_COMMAND_PALETTE_ID, components, labels::dashboard as labels, page_heading,
    ticket_heading,
};

use super::fixtures::{ActivityTone, AgentActivity, FIXTURES, Phase, SessionActivity, Ticket, TicketId, WaitKind};
use super::navigator::{NavigatorEvent, ProjectNavigator};

const PHASES: [Phase; 6] = [
    Phase::Explore,
    Phase::Plan,
    Phase::Architect,
    Phase::Engineer,
    Phase::Verify,
    Phase::Document,
];
const WEIGHTED_WORK_PROGRESS: f32 = 58.0;
const PAGE_INSET: f32 = 48.0;
const REORDER_GRIP_SELECTORS: [&str; 9] = [
    "delivery-reorder-grip-tool-scope",
    "delivery-reorder-grip-account-boundaries",
    "delivery-reorder-grip-notification-plan",
    "delivery-reorder-grip-script-imports",
    "delivery-reorder-grip-completion-tools",
    "delivery-reorder-grip-settings-corrections",
    "delivery-reorder-grip-typed-bus-errors",
    "delivery-reorder-grip-account-review",
    "delivery-reorder-grip-workflow-lessons",
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum StagePosition {
    Complete,
    Current,
    Upcoming,
}

#[derive(Clone, Copy)]
enum LegendEntry {
    Complete,
    Current,
    Upcoming,
    HumanDecision,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct RowPresentation {
    activity: SessionActivity,
    stage_positions: [StagePosition; 6],
    human_action: bool,
}

#[derive(Clone, Copy)]
struct TicketDrag {
    ticket_id: TicketId,
    title: &'static str,
}

impl Render for TicketDrag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let background = theme.background;
        let foreground = theme.foreground;
        let border = theme.border;
        div()
            .p_2()
            .border_1()
            .border_color(border)
            .bg(background)
            .text_color(foreground)
            .child(self.title)
    }
}

fn row_presentation(ticket: &Ticket) -> RowPresentation {
    let current = PHASES
        .iter()
        .position(|phase| *phase == ticket.phase)
        .expect(labels::PHASE_TRACK_MISSING);
    RowPresentation {
        activity: ticket.displayed_activity(),
        stage_positions: std::array::from_fn(|index| match index.cmp(&current) {
            std::cmp::Ordering::Less => StagePosition::Complete,
            std::cmp::Ordering::Equal => StagePosition::Current,
            std::cmp::Ordering::Greater => StagePosition::Upcoming,
        }),
        human_action: ticket.activity.needs_human_action(),
    }
}

fn fixture_ticket(ticket_id: TicketId) -> &'static Ticket {
    FIXTURES
        .iter()
        .find(|ticket| ticket.id == ticket_id)
        .expect(labels::INVENTORY_ID_MISSING)
}

fn reorder_grip_selector(ticket_id: TicketId) -> &'static str {
    let index = FIXTURES
        .iter()
        .position(|ticket| ticket.id == ticket_id)
        .expect(labels::INVENTORY_ID_MISSING);
    REORDER_GRIP_SELECTORS[index]
}

fn select_ticket_state(selected_ticket: &Cell<Option<TicketId>>, ticket_id: TicketId) -> DashboardEvent {
    selected_ticket.set(Some(ticket_id));
    DashboardEvent::OpenTicket(ticket_id)
}

fn move_ticket_before(order: &mut Vec<TicketId>, dragged_ticket: TicketId, target_ticket: TicketId) -> bool {
    if dragged_ticket == target_ticket {
        return false;
    }
    let Some(source) = order
        .iter()
        .position(|ticket_id| *ticket_id == dragged_ticket)
    else {
        return false;
    };
    let Some(mut target) = order
        .iter()
        .position(|ticket_id| *ticket_id == target_ticket)
    else {
        return false;
    };
    if source < target {
        target -= 1;
    }
    let ticket = order.remove(source);
    order.insert(target, ticket);
    true
}

fn move_ticket_by(order: &mut [TicketId], ticket_id: TicketId, offset: isize) -> bool {
    let Some(position) = order.iter().position(|candidate| *candidate == ticket_id) else {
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

/// Actions requested by the dashboard and handled by its application shell.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DashboardEvent {
    /// Open this fixture's retained ticket flyover.
    OpenTicket(TicketId),
    /// Start a real chat through the shared registered command.
    StartNewSessionRequested,
    /// Open the existing command palette.
    OpenCommandPalette,
}

pub(crate) struct DeliveryDashboard {
    order: Vec<TicketId>,
    reorder_focus: Vec<(TicketId, FocusHandle)>,
    selected_ticket: Rc<Cell<Option<TicketId>>>,
    navigator: Entity<ProjectNavigator>,
    _navigator_events: Subscription,
}

impl EventEmitter<DashboardEvent> for DeliveryDashboard {}

impl DeliveryDashboard {
    /// Creates the retained dashboard and subscribes to its navigator's requests.
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        let selected_ticket = Rc::new(Cell::new(None));
        let reorder_focus = FIXTURES
            .iter()
            .map(|ticket| (ticket.id, cx.focus_handle().tab_stop(true)))
            .collect();
        let navigator_selection = Rc::clone(&selected_ticket);
        let navigator = cx.new(move |_| ProjectNavigator::new(navigator_selection));
        let navigator_events = cx.subscribe(&navigator, |this, _, event, cx| match *event {
            NavigatorEvent::TicketSelected(ticket_id) => this.select_ticket_from_navigator(ticket_id, cx),
            NavigatorEvent::StartNewSessionRequested => cx.emit(DashboardEvent::StartNewSessionRequested),
        });

        Self {
            order: FIXTURES.iter().map(|ticket| ticket.id).collect(),
            reorder_focus,
            selected_ticket,
            navigator,
            _navigator_events: navigator_events,
        }
    }

    fn select_ticket(&mut self, ticket_id: TicketId, cx: &mut Context<Self>) {
        cx.emit(select_ticket_state(&self.selected_ticket, ticket_id));
        self.navigator.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    fn select_ticket_from_navigator(&mut self, ticket_id: TicketId, cx: &mut Context<Self>) {
        cx.emit(select_ticket_state(&self.selected_ticket, ticket_id));
        cx.notify();
    }

    fn move_ticket_before(&mut self, dragged_ticket: TicketId, target_ticket: TicketId, cx: &mut Context<Self>) {
        if move_ticket_before(&mut self.order, dragged_ticket, target_ticket) {
            cx.notify();
        }
    }

    fn move_ticket_by(&mut self, ticket_id: TicketId, offset: isize, cx: &mut Context<Self>) {
        if move_ticket_by(&mut self.order, ticket_id, offset) {
            cx.notify();
        }
    }
}

impl Render for DeliveryDashboard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let background = cx.theme().background;
        let foreground = cx.theme().foreground;
        let compact_header = window.bounds().size.width < px(960.0);
        let content = div()
            .id("delivery-dashboard-content")
            .size_full()
            .overflow_y_scroll()
            .bg(background)
            .text_color(foreground)
            .flex()
            .flex_col()
            .gap(px(28.0))
            .p(px(PAGE_INSET))
            .child(dashboard_header(compact_header, cx))
            .children(self.order.iter().map(|ticket_id| {
                let ticket = fixture_ticket(*ticket_id);
                let focus = self
                    .reorder_focus
                    .iter()
                    .find(|(id, _)| id == ticket_id)
                    .map(|(_, focus)| focus);
                delivery_row(
                    ticket,
                    self.selected_ticket.get() == Some(*ticket_id),
                    focus,
                    compact_header,
                    cx,
                )
            }))
            .child(dashboard_footer(cx));
        div()
            .size_full()
            .relative()
            .bg(background)
            .text_color(foreground)
            .child(content)
            .child(self.navigator.clone())
            .debug_selector(|| "delivery-dashboard-content".to_owned())
    }
}

fn dashboard_header(compact: bool, cx: &mut Context<DeliveryDashboard>) -> impl IntoElement {
    let border = cx.theme().border;
    let muted = cx.theme().muted_foreground;
    let mut header = div()
        .flex()
        .w_full()
        .pb(px(16.0))
        .border_b_1()
        .border_color(border)
        .gap_6()
        .debug_selector(|| "delivery-dashboard-header".to_owned());
    if compact {
        header = header.flex_col().items_start();
    } else {
        header = header.items_center();
    }
    header
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_2()
                .child(page_heading(labels::TITLE))
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(muted)
                        .child(labels::SUBTITLE),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(muted)
                        .child(labels::FIXED_DATA_NOTE),
                ),
        )
        .child(weighted_work_orbit(cx))
        .child(stage_legend(compact, cx))
        .child(command_palette_button(cx))
}

fn weighted_work_orbit(cx: &Context<DeliveryDashboard>) -> impl IntoElement {
    let primary = cx.theme().primary;
    let muted = cx.theme().muted_foreground;
    div()
        .debug_selector(|| "delivery-weighted-work-orbit".to_owned())
        .flex()
        .items_center()
        .gap_4()
        .child(
            div()
                .relative()
                .size(rems(5.0))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .size(rems(5.0))
                        .debug_selector(|| "delivery-weighted-work-progress".to_owned())
                        .child(
                            ProgressCircle::new("delivery-weighted-work-progress-indicator")
                                .value(WEIGHTED_WORK_PROGRESS)
                                .color(primary)
                                .size(rems(5.0))
                                .accessibility_label(labels::WEIGHTED_WORK_ACCESSIBILITY),
                        ),
                )
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .debug_selector(|| "delivery-weighted-work-value".to_owned())
                        .child(div().text_2xl().child(labels::WEIGHTED_WORK_VALUE)),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().text_size(px(13.0)).child(labels::PROGRESS))
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(muted)
                        .child(labels::WEIGHTED_WORK_NOTE),
                ),
        )
}

fn stage_legend(compact: bool, cx: &Context<DeliveryDashboard>) -> impl IntoElement {
    let mut legend = div()
        .flex()
        .gap_2()
        .debug_selector(|| "delivery-dashboard-legend".to_owned());
    if compact {
        legend = legend.flex_col();
    }
    legend
        .child(legend_item(LegendEntry::Complete, cx))
        .child(legend_item(LegendEntry::Current, cx))
        .child(legend_item(LegendEntry::Upcoming, cx))
        .child(legend_item(LegendEntry::HumanDecision, cx))
}

fn legend_item(entry: LegendEntry, cx: &Context<DeliveryDashboard>) -> AnyElement {
    let theme = cx.theme();
    let (selector, label, color) = match entry {
        LegendEntry::Complete => ("delivery-legend-complete", labels::LEGEND_COMPLETE, theme.primary),
        LegendEntry::Current => ("delivery-legend-current", labels::LEGEND_CURRENT, theme.primary),
        LegendEntry::Upcoming => (
            "delivery-legend-upcoming",
            labels::LEGEND_UPCOMING,
            theme.muted_foreground,
        ),
        LegendEntry::HumanDecision => ("delivery-legend-human", labels::LEGEND_HUMAN, theme.colors.warning),
    };
    let marker = match entry {
        LegendEntry::Complete => div()
            .size(px(10.0))
            .rounded_full()
            .border_1()
            .border_color(color)
            .bg(color),
        LegendEntry::Current => div()
            .size(px(12.0))
            .rounded_full()
            .border_1()
            .border_color(color)
            .flex()
            .items_center()
            .justify_center()
            .child(div().size(px(4.0)).rounded_full().bg(color)),
        LegendEntry::Upcoming => div()
            .size(px(10.0))
            .rounded_full()
            .border_1()
            .border_color(color),
        LegendEntry::HumanDecision => div().size(px(8.0)).rounded_full().bg(color),
    };
    div()
        .debug_selector(move || selector.to_owned())
        .flex()
        .items_center()
        .gap_2()
        .child(marker)
        .child(div().text_size(px(12.0)).child(label))
        .into_any_element()
}

fn command_palette_button(cx: &mut Context<DeliveryDashboard>) -> impl IntoElement {
    let muted = cx.theme().muted_foreground;
    let shortcut = cx
        .try_global::<EffectiveBindingProvider>()
        .and_then(|bindings| bindings.for_command(OPEN_COMMAND_PALETTE_ID, BindingWorkspace::Delivery))
        .and_then(|binding| binding.keystrokes.as_deref())
        .and_then(crate::application_ui::labels::menubar::format_keystrokes);
    components::Button::new("delivery-command-palette")
        .ghost()
        .rounded(px(2.0))
        .shadow_none()
        .debug_selector(|| "delivery-command-palette".to_owned())
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(labels::COMMANDS)
                .children(shortcut.map(|shortcut| {
                    div()
                        .flex_shrink_0()
                        .text_sm()
                        .text_color(muted)
                        .child(shortcut)
                })),
        )
        .on_click(cx.listener(|_, _, _, cx| cx.emit(DashboardEvent::OpenCommandPalette)))
}

fn dashboard_footer(cx: &Context<DeliveryDashboard>) -> impl IntoElement {
    let projects = FIXTURES
        .iter()
        .enumerate()
        .filter(|(index, ticket)| {
            !FIXTURES[..*index]
                .iter()
                .any(|prior| prior.project_id == ticket.project_id)
        })
        .count();
    div()
        .debug_selector(|| "delivery-dashboard-footer".to_owned())
        .flex()
        .items_center()
        .justify_between()
        .text_size(px(12.0))
        .text_color(cx.theme().muted_foreground)
        .child(labels::delivery_summary(FIXTURES.len(), projects))
        .child(labels::TIME_SCOPE_NOTE)
}

fn delivery_row(
    ticket: &Ticket,
    selected: bool,
    reorder_focus: Option<&FocusHandle>,
    compact: bool,
    cx: &mut Context<DeliveryDashboard>,
) -> AnyElement {
    let presentation = row_presentation(ticket);
    let target_ticket = ticket.id;
    let border = cx.theme().border;
    let selected_background = cx.theme().muted;
    let reorder = ticket_reorder_controls(ticket, reorder_focus, cx);
    let identity = ticket_identity(ticket, cx);
    let track = phase_track(&presentation.stage_positions, presentation.human_action, cx);
    let status = status_column(ticket, presentation, cx);
    let mut row = div()
        .id((ElementId::from("delivery-row"), ticket.id.stable_key()))
        .debug_selector(|| ticket.id.stable_key().to_owned())
        .flex()
        .items_center()
        .gap(px(20.0))
        .py(px(16.0))
        .px(px(12.0))
        .border_b_1()
        .border_color(border)
        .cursor_pointer()
        .hover(|style| style.bg(selected_background.opacity(0.45)))
        .when(selected, |row| row.bg(selected_background))
        .on_click(cx.listener(move |this, _, _, cx| this.select_ticket(target_ticket, cx)))
        .drag_over::<TicketDrag>(|style, _, _, cx| style.border_color(cx.theme().primary))
        .on_drop(cx.listener(move |this, drag: &TicketDrag, _, cx| {
            this.move_ticket_before(drag.ticket_id, target_ticket, cx)
        }));
    if compact {
        row = row
            .flex_col()
            .items_stretch()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(20.0))
                    .child(reorder)
                    .child(identity),
            )
            .child(track)
            .child(status);
    } else {
        row = row
            .child(reorder)
            .child(identity)
            .child(track)
            .child(status);
    }
    row.into_any_element()
}

fn ticket_reorder_controls(
    ticket: &Ticket,
    focus: Option<&FocusHandle>,
    cx: &mut Context<DeliveryDashboard>,
) -> impl IntoElement + use<> {
    let ticket_id = ticket.id;
    let title = ticket.title;
    let selector = reorder_grip_selector(ticket_id);
    let focus = focus.cloned();
    div()
        .id("reorder-drag-handle")
        .cursor(CursorStyle::OpenHand)
        .on_drag(TicketDrag { ticket_id, title }, |item, _, _, cx| cx.new(|_| *item))
        .child(
            components::Button::new("reorder-grip")
                .debug_selector(move || selector.to_owned())
                .ghost()
                .compact()
                .rounded(px(2.0))
                .shadow_none()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .children((0..3).map(|_| {
                            div().flex().gap(px(2.0)).children((0..2).map(|_| {
                                div()
                                    .size(px(3.0))
                                    .rounded_full()
                                    .bg(cx.theme().muted_foreground)
                            }))
                        })),
                )
                .accessibility_label(labels::REORDER_DELIVERY)
                .when_some(focus.clone(), |button, focus| button.track_focus(&focus))
                .on_key_down(cx.listener(
                    move |this, event: &KeyDownEvent, _, cx| match event.keystroke.key.as_str() {
                        "up" => this.move_ticket_by(ticket_id, -1, cx),
                        "down" => this.move_ticket_by(ticket_id, 1, cx),
                        _ => {}
                    },
                ))
                .on_click(cx.listener(move |_, _, window, cx| {
                    cx.stop_propagation();
                    if let Some(focus) = &focus {
                        window.focus(focus, cx);
                    }
                })),
        )
}

fn ticket_identity(ticket: &Ticket, cx: &Context<DeliveryDashboard>) -> impl IntoElement + use<> {
    let muted = cx.theme().muted_foreground;
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .text_size(px(12.0))
                .text_color(muted)
                .child(labels::project_name(ticket.project_name)),
        )
        .child(ticket_heading(ticket.title))
        .child(
            div()
                .text_size(px(13.0))
                .text_color(muted)
                .child(ticket.summary.text),
        )
}

fn status_column(
    ticket: &Ticket,
    presentation: RowPresentation,
    cx: &mut Context<DeliveryDashboard>,
) -> impl IntoElement + use<> {
    let ticket_id = ticket.id;
    let primary = cx.theme().primary;
    let muted = cx.theme().muted_foreground;
    let attention = cx.theme().colors.warning;
    let activity_color = match presentation.activity.tone() {
        ActivityTone::Working => primary,
        ActivityTone::Idle | ActivityTone::QuietWait => muted,
        ActivityTone::HumanDecision => attention,
    };
    let (fact, reason) = status_fact_reason(ticket, presentation);
    let details = div()
        .w_full()
        .flex()
        .items_start()
        .gap(px(6.0))
        .min_w_0()
        .child(if presentation.activity.tone() == ActivityTone::HumanDecision {
            div()
                .size(px(7.0))
                .mt(px(4.0))
                .rounded_full()
                .bg(attention)
                .into_any_element()
        } else {
            div()
                .size(px(7.0))
                .mt(px(4.0))
                .rounded_full()
                .bg(activity_color)
                .into_any_element()
        })
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .text_size(px(12.0))
                .child(
                    div()
                        .font_weight(FontWeight::BOLD)
                        .text_color(activity_color)
                        .child(fact),
                )
                .child(div().text_color(muted).child(reason)),
        );
    let inspect = components::Button::new("inspect")
        .accessibility_label(labels::INSPECT_WORK)
        .ghost()
        .compact()
        .min_h(px(32.0))
        .rounded(px(2.0))
        .shadow_none()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(labels::INSPECT_WORK)
                .child(components::Icon::new(gpui_kit::component::IconName::ArrowRight)),
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            this.select_ticket(ticket_id, cx)
        }));
    let action = if presentation.human_action {
        components::Button::new("human-action")
            .primary()
            .compact()
            .min_h(px(32.0))
            .rounded(px(2.0))
            .shadow_none()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(ticket.phase.human_action().unwrap_or(labels::INSPECT_WORK))
                    .child(components::Icon::new(IconName::ArrowRight)),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.select_ticket(ticket_id, cx)
            }))
            .into_any_element()
    } else {
        inspect.into_any_element()
    };
    div()
        .debug_selector(|| "delivery-unboxed-status".to_owned())
        .w(px(230.0))
        .flex_shrink_0()
        .flex()
        .flex_col()
        .items_start()
        .gap(px(2.0))
        .child(details)
        .child(action)
}

fn status_fact_reason(ticket: &Ticket, presentation: RowPresentation) -> (&'static str, String) {
    let reason = match presentation.activity {
        SessionActivity::Working
            if ticket.supervisor.activity == AgentActivity::Idle
                && ticket
                    .subagents
                    .iter()
                    .any(|agent| agent.activity == AgentActivity::Working) =>
        {
            labels::PRIMARY_IDLE_WORKER_ACTIVE.to_owned()
        }
        SessionActivity::Working => labels::SESSION_PROGRESSING.to_owned(),
        SessionActivity::Idle => labels::NO_ACTIVE_WORK.to_owned(),
        SessionActivity::Waiting { kind, reason } => {
            let kind = match kind {
                WaitKind::HumanDecision => labels::HUMAN_WAIT_KIND,
                WaitKind::Dependency => labels::DEPENDENCY_WAIT_KIND,
                WaitKind::Informational => labels::INFORMATIONAL_WAIT_KIND,
            };
            labels::wait_reason(kind, reason)
        }
    };
    (presentation.activity.label(), reason)
}

fn phase_track(
    positions: &[StagePosition; 6],
    human_action: bool,
    cx: &Context<DeliveryDashboard>,
) -> impl IntoElement + use<> {
    div().flex_1().min_w_0().flex().flex_col().child(
        div()
            .debug_selector(|| "delivery-phase-track".to_owned())
            .flex()
            .items_center()
            .children(
                PHASES
                    .iter()
                    .zip(positions)
                    .enumerate()
                    .map(|(index, (phase, position))| phase_column(index, *phase, *position, human_action, cx)),
            ),
    )
}

fn phase_column(
    index: usize,
    phase: Phase,
    position: StagePosition,
    human_action: bool,
    cx: &Context<DeliveryDashboard>,
) -> AnyElement {
    let primary = cx.theme().primary;
    let border = cx.theme().border;
    let primary_foreground = cx.theme().primary_foreground;
    let marker_color = if position == StagePosition::Upcoming {
        border
    } else if position == StagePosition::Current && human_action {
        cx.theme().colors.warning
    } else {
        primary
    };
    let marker = div()
        .size(px(12.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .border_1()
        .border_color(marker_color);
    let marker = if position == StagePosition::Complete {
        marker.bg(primary)
    } else {
        marker
    };
    let marker = if position == StagePosition::Current {
        div()
            .px(px(8.0))
            .py(px(3.0))
            .rounded(px(2.0))
            .bg(marker_color)
            .text_size(px(11.0))
            .text_color(if position == StagePosition::Current && human_action {
                cx.theme().colors.warning_foreground
            } else {
                primary_foreground
            })
            .child(phase.label())
    } else {
        marker
    };
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .items_center()
        .gap_1()
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .child(marker)
                .when(index < PHASES.len() - 1, |line| {
                    line.child(
                        div()
                            .h(px(1.0))
                            .flex_1()
                            .bg(if position == StagePosition::Complete {
                                primary
                            } else {
                                border
                            }),
                    )
                }),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
    };

    use super::{
        DashboardEvent, DeliveryDashboard, NavigatorEvent, PHASES, StagePosition, fixture_ticket, move_ticket_before,
        move_ticket_by, reorder_grip_selector, row_presentation, select_ticket_state, status_fact_reason,
    };
    use gpui::{Modifiers, Point, TestAppContext};

    use crate::{
        application_ui::labels::dashboard as labels,
        delivery_ui::fixtures::{FIXTURES, Phase, SessionActivity, WaitKind},
    };

    #[test]
    fn each_fixture_maps_to_one_current_stage_on_the_straight_six_phase_track() {
        assert_eq!(PHASES.len(), 6);
        for ticket in &FIXTURES {
            let presentation = row_presentation(ticket);
            assert_eq!(presentation.activity, ticket.displayed_activity());
            assert_eq!(presentation.stage_positions.len(), 6);
            assert_eq!(
                presentation
                    .stage_positions
                    .iter()
                    .filter(|position| **position == StagePosition::Current)
                    .count(),
                1
            );
            let current = PHASES
                .iter()
                .position(|phase| *phase == ticket.phase)
                .expect("fixture phase is in the track");
            assert!(
                presentation.stage_positions[..current]
                    .iter()
                    .all(|position| *position == StagePosition::Complete)
            );
            assert!(
                presentation.stage_positions[current + 1..]
                    .iter()
                    .all(|position| *position == StagePosition::Upcoming)
            );
        }
    }

    #[test]
    fn row_projection_preserves_activity_and_only_requests_human_action_for_human_waits() {
        for ticket in &FIXTURES {
            let presentation = row_presentation(ticket);
            assert_eq!(presentation.human_action, ticket.activity.needs_human_action());
            if let SessionActivity::Waiting { .. } = ticket.activity {
                let (_, reason) = status_fact_reason(ticket, presentation);
                assert!(reason.contains(" · "));
            }
        }
        let human_wait = FIXTURES
            .iter()
            .find(|ticket| ticket.phase == Phase::Explore && ticket.activity.needs_human_action())
            .expect("human-direction example");
        let dependency_wait = FIXTURES
            .iter()
            .find(|ticket| {
                matches!(
                    ticket.activity,
                    SessionActivity::Waiting {
                        kind: WaitKind::Dependency,
                        ..
                    }
                )
            })
            .expect("dependency-wait example");
        let informational_wait = FIXTURES
            .iter()
            .find(|ticket| {
                matches!(
                    ticket.activity,
                    SessionActivity::Waiting {
                        kind: WaitKind::Informational,
                        ..
                    }
                )
            })
            .expect("informational-wait example");

        assert!(row_presentation(human_wait).human_action);
        assert!(!row_presentation(dependency_wait).human_action);
        assert!(!row_presentation(informational_wait).human_action);
        let human_description = status_fact_reason(human_wait, row_presentation(human_wait)).1;
        let dependency_description = status_fact_reason(dependency_wait, row_presentation(dependency_wait)).1;
        let informational_description = status_fact_reason(informational_wait, row_presentation(informational_wait)).1;
        assert!(human_description.starts_with(labels::HUMAN_WAIT_KIND));
        assert!(dependency_description.starts_with(labels::DEPENDENCY_WAIT_KIND));
        assert!(informational_description.starts_with(labels::INFORMATIONAL_WAIT_KIND));
        assert_ne!(human_description, dependency_description);
        assert_ne!(dependency_description, informational_description);
    }

    #[test]
    fn pointer_and_keyboard_reordering_preserve_fixture_identity_and_selected_summary() {
        let mut order = FIXTURES.iter().map(|ticket| ticket.id).collect::<Vec<_>>();
        let selected = FIXTURES[5].id;
        let selected_fixture = FIXTURES[5];

        assert!(move_ticket_before(&mut order, selected, FIXTURES[1].id));
        assert_eq!(order[1], selected);
        assert_eq!(
            order
                .iter()
                .filter(|ticket_id| **ticket_id == selected)
                .count(),
            1
        );
        assert_eq!(fixture_ticket(selected), &selected_fixture);

        assert!(move_ticket_by(&mut order, selected, 1));
        assert_eq!(order[2], selected);
        let first = order[0];
        assert!(!move_ticket_by(&mut order, first, -1));
        assert_eq!(fixture_ticket(selected), &selected_fixture);
        assert_eq!(order.len(), FIXTURES.len());
        for ticket in &FIXTURES {
            assert_eq!(order.iter().filter(|id| **id == ticket.id).count(), 1);
        }
    }

    #[test]
    fn dashboard_selection_emits_the_existing_ticket_flyover_request() {
        let ticket_id = FIXTURES[4].id;
        let selected_ticket = Cell::new(None);

        assert_eq!(
            select_ticket_state(&selected_ticket, ticket_id),
            DashboardEvent::OpenTicket(ticket_id)
        );
        assert_eq!(selected_ticket.get(), Some(ticket_id));
    }

    #[gpui::test]
    async fn retained_dashboard_emits_ticket_selection_to_the_shell() {
        let mut app = TestAppContext::single();
        app.update(|cx| gpui_kit::init(cx));
        let (dashboard, window_context) = app.add_window_view(|_, cx| DeliveryDashboard::new(cx));
        let received = Rc::new(RefCell::new(Vec::new()));
        let events = Rc::clone(&received);
        let _subscription = window_context
            .cx
            .update(|cx| cx.subscribe(&dashboard, move |_, event, _| events.borrow_mut().push(*event)));
        let ticket_id = FIXTURES[4].id;

        let navigator = window_context
            .cx
            .update(|cx| dashboard.read(cx).navigator.clone());
        window_context.cx.update(|cx| {
            navigator.update(cx, |_, cx| cx.emit(NavigatorEvent::TicketSelected(ticket_id)));
            navigator.update(cx, |_, cx| cx.emit(NavigatorEvent::StartNewSessionRequested));
        });
        window_context.update(|window, app| window.draw(app).clear(app));

        assert_eq!(
            *received.borrow(),
            vec![
                DashboardEvent::OpenTicket(ticket_id),
                DashboardEvent::StartNewSessionRequested,
            ]
        );
    }

    #[gpui::test]
    async fn dashboard_mounts_all_rows_and_legend_in_a_scrollable_view() {
        let mut app = TestAppContext::single();
        app.update(|cx| gpui_kit::init(cx));
        let (_, cx) = app.add_window_view(|_, cx| DeliveryDashboard::new(cx));
        cx.update(|window, app| window.draw(app).clear(app));

        assert!(cx.debug_bounds("delivery-dashboard-header").is_some());
        assert!(cx.debug_bounds("delivery-command-palette").is_some());
        assert!(cx.debug_bounds("delivery-dashboard-footer").is_some());
        assert!(cx.debug_bounds("delivery-dashboard-legend").is_some());
        assert!(cx.debug_bounds("delivery-weighted-work-orbit").is_some());
        assert!(cx.debug_bounds("delivery-weighted-work-progress").is_some());
        assert!(cx.debug_bounds("delivery-weighted-work-value").is_some());
        assert!(cx.debug_bounds("delivery-legend-complete").is_some());
        assert!(cx.debug_bounds("delivery-legend-current").is_some());
        assert!(cx.debug_bounds("delivery-legend-upcoming").is_some());
        assert!(cx.debug_bounds("delivery-legend-human").is_some());
        assert!(cx.debug_bounds("delivery-phase-track").is_some());
        assert!(cx.debug_bounds("delivery-unboxed-status").is_some());
        assert!(
            cx.debug_bounds("delivery-project-navigator-trigger")
                .is_some()
        );
        assert!(
            cx.debug_bounds("delivery-project-navigator-panel")
                .is_none()
        );
        assert_eq!(FIXTURES.len(), 9);
        let first_row = cx
            .debug_bounds(FIXTURES[0].id.stable_key())
            .expect("first fixture row is mounted");
        let last_row = cx
            .debug_bounds(FIXTURES[FIXTURES.len() - 1].id.stable_key())
            .expect("last fixture row is mounted");
        assert!(last_row.origin.y > first_row.origin.y);
        for ticket in &FIXTURES {
            let bounds = cx
                .debug_bounds(ticket.id.stable_key())
                .expect("each fixed ticket row is mounted");
            assert!(bounds.size.height > gpui::px(0.0));
        }
    }

    #[gpui::test]
    fn clicking_grip_then_down_reorders_without_selecting_ticket(cx: &mut TestAppContext) {
        cx.update(|cx| gpui_kit::init(cx));
        let (dashboard, visual) = cx.add_window_view(|_, cx| DeliveryDashboard::new(cx));
        visual.update(|window, app| window.draw(app).clear(app));

        let grip = visual
            .debug_bounds(reorder_grip_selector(FIXTURES[0].id))
            .expect("first reorder grip is mounted");
        visual.simulate_click(
            Point::new(
                grip.origin.x + grip.size.width * 0.5,
                grip.origin.y + grip.size.height * 0.5,
            ),
            Modifiers::none(),
        );
        let focus = visual.update(|_, app| {
            dashboard
                .read(app)
                .reorder_focus
                .iter()
                .find(|(ticket_id, _)| *ticket_id == FIXTURES[0].id)
                .map(|(_, focus)| focus.clone())
                .expect("first fixture has a retained grip focus handle")
        });
        visual.update(|window, _| assert!(focus.is_focused(window)));
        let window = visual.windows()[0];
        visual.dispatch_keystroke(window, gpui::Keystroke::parse("down").expect("valid Down key"));
        visual.run_until_parked();

        visual.update(|_, app| {
            let dashboard = dashboard.read(app);
            assert_eq!(dashboard.order[1], FIXTURES[0].id);
            assert_eq!(dashboard.selected_ticket.get(), None);
        });
    }
}
