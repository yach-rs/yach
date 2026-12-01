//! The one ticket row the dashboard and a project's Work list both draw: dot, title, the right-justified flow
//! track, the two highest-ranked actions in fixed slots, then ⋯ holding every other action.

use std::rc::Rc;
use std::sync::Arc;

use corv::DiscussSessionId;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, AnyElement, App, Div, ElementId, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Stateful, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_kit::component::{ActiveTheme as _, IconName, button::ButtonVariants as _, popover::Popover};

use crate::components::Button;
use crate::components::marks::{compact_track, ticket_dot};
use crate::ticket::ContinueIn;
use hades::gate::GateEvaluation;
use hades::ticket::{CloseReason, CurrentFactKind, EntryStatus, TicketReadView, TicketState};
use {
    crate::labels::dashboard as labels, crate::labels::project_view as project_labels,
    crate::labels::ticket as ticket_labels,
};

/// Each action slot's width, so every row's buttons line up in two columns.
const SLOT_WIDTH: f32 = 112.0;
/// The space between the two action buttons, and between the second and ⋯.
const ACTION_GAP: f32 = 8.0;

/// An action a ticket row offers, highest rank first in declaration order.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum RowAction {
    /// Records a manual return for the displayed phase's failed attempt.
    ConfirmManualMergeBack {
        stage: u32,
        attempt: uuid::Uuid,
    },
    /// Re-runs the displayed phase's failed merge-back; offered on the full ticket page.
    RerunMergeBack {
        stage: u32,
        destination_replaceable: bool,
    },
    ApproveSetup,
    Approve,
    GiveDirection,
    Start,
    OpenTicket,
    OpenChat(DiscussSessionId),
    Reopen,
    /// Relaunches a phase whose workspace setup failed; the ticket page offers it.
    RetrySetup,
    /// Moves the current phase to another machine before it starts; menu only, on the ticket page.
    MoveTo,
    /// A gate decision short of approval; menu only, on the ticket page while a gate is selected.
    VoteNo,
    /// Opens the selected gate whatever its review says; menu only, on the ticket page.
    Override,
    /// Asks for approval through a connected messaging account; menu only, on the ticket page.
    RequestByMessage,
    /// Opens the flyover, which a row click also does: the lowest rank, a button only when nothing else applies.
    Inspect,
    /// Menu only.
    Archive,
    /// Menu only.
    Cancel,
}

impl RowAction {
    fn label(&self) -> &'static str {
        match self {
            Self::RerunMergeBack { .. } => ticket_labels::MB_RERUN,
            Self::ConfirmManualMergeBack { .. } => ticket_labels::MB_CONFIRM_MANUAL,
            Self::ApproveSetup => project_labels::SETUP_APPROVE_SETUP,
            Self::Approve => labels::APPROVE,
            Self::GiveDirection => labels::GIVE_DIRECTION,
            Self::Inspect => labels::INSPECT,
            Self::Start => labels::START,
            Self::OpenTicket => labels::OPEN_TICKET,
            Self::OpenChat(_) => labels::OPEN_CHAT,
            Self::Reopen => ticket_labels::REOPEN,
            Self::RetrySetup => crate::labels::tickets_ui::RETRY_SETUP,
            Self::MoveTo => crate::labels::tickets_commands::MOVE_TO,
            Self::VoteNo => crate::labels::tickets_ui::VOTE_NO,
            Self::Override => crate::labels::tickets_commands::OVERRIDE,
            Self::RequestByMessage => crate::labels::tickets_ui::MESSAGE_REQUEST,
            Self::Archive => ticket_labels::ARCHIVE,
            Self::Cancel => ticket_labels::CANCEL_TICKET,
        }
    }

    fn primary(&self) -> bool {
        matches!(self, Self::ApproveSetup | Self::Approve)
    }

    /// Actions that only ever appear in ⋯, whatever their rank.
    fn menu_only(&self) -> bool {
        matches!(
            self,
            Self::MoveTo | Self::VoteNo | Self::Override | Self::RequestByMessage | Self::Archive | Self::Cancel
        )
    }
}

/// Every action that applies to `view`, ranked: the first two are the row's buttons, the rest go in ⋯.
pub(crate) fn ranked_actions(view: &TicketReadView) -> Vec<RowAction> {
    let ticket = &view.ticket;
    let current = ticket
        .entries
        .iter()
        .position(|entry| entry.stage_number == ticket.current_stage);
    let entry = current.and_then(|index| ticket.entries.get(index));
    let gate = current
        .and_then(|index| view.gates.get(index))
        .and_then(Option::as_ref);
    let decision = matches!(view.current_fact.kind, CurrentFactKind::DecisionDue);
    let gate_state = gate.and_then(|gate| gate.state);
    let active = matches!(ticket.state, TicketState::Active);
    let closed = matches!(ticket.state, TicketState::Closed { .. });
    let session = entry.and_then(|entry| entry.session_id);
    let mut actions = Vec::new();
    if ticket.setup_approval_due() {
        actions.push(RowAction::ApproveSetup);
    }
    if decision && gate_state == Some(GateEvaluation::WaitingForApproval) {
        actions.push(RowAction::Approve);
    }
    if decision && gate_state == Some(GateEvaluation::Blocked) {
        actions.push(RowAction::GiveDirection);
    }
    if active && entry.is_some_and(|entry| entry.status == EntryStatus::Upcoming && entry.execution_id.is_none()) {
        actions.push(RowAction::Start);
    }
    actions.push(RowAction::OpenTicket);
    if let Some(session) = session {
        actions.push(RowAction::OpenChat(session));
    }
    if closed {
        actions.push(RowAction::Reopen);
    }
    actions.push(RowAction::Inspect);
    let archivable = match &ticket.state {
        TicketState::Closed { reason } => matches!(
            reason,
            CloseReason::Completed | CloseReason::Published | CloseReason::Cancelled
        ),
        TicketState::Active => ticket.landing_lost(),
        _ => false,
    };
    if archivable {
        actions.push(RowAction::Archive);
    }
    if active && !ticket.landing_lost() {
        actions.push(RowAction::Cancel);
    }
    actions
}

/// What a page hands the shared row beyond the ticket itself.
pub(crate) struct RowParts {
    /// The project page's drag handle; the dashboard has none.
    pub(crate) grip: Option<AnyElement>,
    pub(crate) selected: bool,
    pub(crate) error: Option<&'static str>,
    /// The row's Continue in control, when the current phase has a work location.
    pub(crate) continue_in: Option<Entity<ContinueIn>>,
}

/// Receives the action a row's buttons, ⋯ menu or body (Inspect) ask for.
pub(crate) type RowHandler = Rc<dyn Fn(&RowAction, &mut Window, &mut App)>;

/// The shared ticket row. A click on the row itself inspects the ticket.
pub(crate) fn ticket_row(view: &TicketReadView, parts: RowParts, on_action: RowHandler, cx: &App) -> Stateful<Div> {
    let id = view.ticket.id.0.clone();
    let child_id = |name: &'static str| ElementId::NamedChild(Arc::new(ElementId::from(id.clone())), name.into());
    let actions = ranked_actions(view);
    let row_handler = on_action.clone();
    let selector = id.clone();
    div()
        .id(child_id("ticket-row"))
        .debug_selector(move || selector)
        .flex()
        .items_center()
        .gap(px(14.0))
        .h(px(50.0))
        .border_b_1()
        .border_color(cx.theme().border)
        .cursor_pointer()
        .when(parts.selected, |row| row.bg(cx.theme().secondary))
        .on_click(move |_, window, cx| row_handler(&RowAction::Inspect, window, cx))
        .children(parts.grip)
        .child(ticket_dot(view, cx))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(view.ticket.title.clone()),
        )
        .children(parts.error.map(|error| {
            div()
                .flex_shrink_0()
                .max_w(px(240.0))
                .truncate()
                .text_size(px(12.0))
                .text_color(cx.theme().danger)
                .child(error)
        }))
        // The track ends flush against the action slots, so every row's final mark lines up in one column.
        .child(div().flex_none().child(compact_track(view, cx)))
        .child(action_buttons(
            ElementId::from(id.clone()),
            actions,
            parts.continue_in,
            on_action,
        ))
}

/// The two highest-ranked actions in fixed slots, then ⋯ holding the rest and Continue in; the ticket row and
/// the ticket page's stage heading both end with it.
pub(crate) fn action_buttons(
    id: ElementId,
    mut actions: Vec<RowAction>,
    continue_in: Option<Entity<ContinueIn>>,
    on_action: RowHandler,
) -> Div {
    let child_id = |name: &'static str| ElementId::NamedChild(Arc::new(id.clone()), name.into());
    // Menu-only actions (the quieter gate decisions, Move to and the destructive ones) never take a slot.
    let (mut actions, menu_only): (Vec<_>, Vec<_>) = actions.drain(..).partition(|action| !action.menu_only());
    let mut menu = actions.split_off(actions.len().min(2));
    menu.extend(menu_only);
    let has_menu = !menu.is_empty() || continue_in.is_some();
    let slot = |index: usize| {
        let mut slot = div().w(px(SLOT_WIDTH)).flex_shrink_0().flex();
        if let Some(action) = actions.get(index).cloned() {
            let handler = on_action.clone();
            let label = action.label();
            // Both buttons fill their slot, so every row's buttons are one width.
            let button = Button::new(child_id(if index == 0 { "row-action-0" } else { "row-action-1" }))
                .w_full()
                .label(label)
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    handler(&action, window, cx);
                });
            let primary = actions[index].primary();
            slot = slot.child(if primary { button.primary() } else { button.outline() });
        }
        slot
    };
    // The two buttons and ⋯ sit one even gap apart.
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(ACTION_GAP))
        // The highest-ranked action sits on the right, next to ⋯; the second one before it.
        .child(slot(1))
        .child(slot(0))
        // An empty ⋯ is never offered; its place stays held so rows keep their columns.
        .child(
            div()
                .flex_none()
                .when(!has_menu, |slot| slot.invisible())
                .child(more_menu(child_id("row-more"), menu, continue_in, on_action)),
        )
}

/// The ⋯ menu: Continue in as an accordion row, then every action that did not make the two slots.
fn more_menu(
    id: ElementId,
    menu: Vec<RowAction>,
    continue_in: Option<Entity<ContinueIn>>,
    on_action: RowHandler,
) -> impl IntoElement {
    let trigger_id = ElementId::NamedChild(Arc::new(id.clone()), "trigger".into());
    Popover::new(id)
        .anchor(Anchor::TopRight)
        .trigger(
            Button::new(trigger_id)
                .outline()
                .icon(IconName::Ellipsis)
                .accessibility_label(labels::ROW_MORE),
        )
        .overlay_closable(true)
        .content(move |_, _, cx| {
            let mut list = div().flex().flex_col().gap(px(2.0)).min_w(px(220.0));
            if let Some(control) = &continue_in {
                list = list.child(ContinueIn::menu_section(control, cx));
                if !menu.is_empty() {
                    list = list.child(div().my(px(4.0)).h(px(1.0)).bg(cx.theme().border));
                }
            }
            let popover = cx.entity().downgrade();
            for (index, action) in menu.iter().cloned().enumerate() {
                let handler = on_action.clone();
                let popover = popover.clone();
                let danger = matches!(action, RowAction::Cancel | RowAction::Archive);
                let mut item = crate::components::layout::menu_item(("row-more-item", index), action.label());
                if danger {
                    item = item.text_color(cx.theme().danger);
                }
                list = list.child(item.on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    let _ = popover.update(cx, |state, cx| state.dismiss(window, cx));
                    handler(&action, window, cx);
                }));
            }
            list
        })
}
