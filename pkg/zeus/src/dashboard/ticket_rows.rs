use std::rc::Rc;

use gpui::{AppContext as _, Context, Div, IntoElement, ParentElement as _, Styled as _, Window, div, px};
use gpui_kit::component::ActiveTheme as _;

use super::page::{Dashboard, DashboardEvent};
use crate::components::frame::cycled;
use crate::components::ticket_row::{RowAction, RowParts, ticket_row};
use crate::project::workspace_setup;
use crate::ticket::commands::{approve_current_stage, start_current_stage};
use crate::ticket::{ContinueIn, WorkLocation};
use hades::ticket::{CurrentFactKind, ProjectId, TicketError, TicketId, TicketReadView, TicketState};
use hermes::merge_ticket_order;
use {crate::components::layout::section_header, crate::labels::dashboard as labels};

pub(crate) struct TicketRow {
    pub(crate) view: TicketReadView,
    /// Where the current phase's work lives, for the row's Continue in.
    pub(crate) location: Option<WorkLocation>,
}

impl Dashboard {
    /// Takes the selected project's saved order from the store; Needs you and In flight segment it.
    pub(crate) fn refresh_order(&mut self, _: &mut Context<Self>) {
        let (Some(domains), Some(project), Some(tickets)) =
            (&self.domains, self.selected_project.clone(), &self.tickets)
        else {
            self.order.clear();
            self.order_read_failed = false;
            return;
        };
        match domains.store.ticket_order(&project.0) {
            Some(Ok(saved)) => {
                let listed = tickets
                    .iter()
                    .filter(|row| row.view.ticket.project_id == project)
                    .map(|row| row.view.ticket.id.clone())
                    .collect::<Vec<_>>();
                self.order = merge_ticket_order(&saved, &listed);
                self.order_read_failed = false;
            }
            Some(Err(())) => self.order_read_failed = true,
            None => {}
        }
    }

    pub(super) fn ticket_groups_slot(&self, cx: &mut Context<Self>) -> Div {
        let mut groups = div().flex().flex_col();
        if self.tickets.is_none() || self.selected_project.is_none() || !matches!(self.projects, Some(Ok(_))) {
            return groups;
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
                    groups = groups.child(self.ticket_line(&row.view, cx));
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

    /// Needs you then In flight, in the order the two groups show them.
    fn shown_ticket_ids(&self) -> Vec<TicketId> {
        let mut ids = self.group_order(true);
        ids.extend(self.group_order(false));
        ids
    }

    /// Moves the keyboard selection `step` rows along the shown tickets.
    pub(crate) fn move_ticket_selection(&mut self, step: isize, cx: &mut Context<Self>) {
        self.selected_ticket = cycled(&self.shown_ticket_ids(), self.selected_ticket.as_ref(), step);
        cx.notify();
    }

    /// Opens the selected ticket's page, or its flyover when `flyover` is set; with no ticket selected, Enter
    /// opens the selected project.
    pub(crate) fn open_selected_ticket(&mut self, flyover: bool, cx: &mut Context<Self>) {
        match self
            .selected_ticket
            .clone()
            .filter(|id| self.shown_ticket_ids().contains(id))
        {
            Some(id) if flyover => cx.emit(DashboardEvent::OpenTicket(id)),
            Some(id) => cx.emit(DashboardEvent::OpenTicketPage(id)),
            None if !flyover => self.open_selected_project(cx),
            None => {}
        }
    }

    /// Opens the project of the selected project tab.
    pub(crate) fn open_selected_project(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.selected_project.clone() {
            cx.emit(DashboardEvent::OpenProject(id));
        }
    }

    /// Launches the row's current phase; one waiting on unapproved workspace setup asks for approval instead.
    fn start_row(&mut self, id: TicketId, project: ProjectId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(domains) = self.domains.clone() else {
            self.row_errors.insert(id, labels::START_FAILED);
            cx.notify();
            return;
        };
        self.row_errors.remove(&id);
        let task = start_current_stage(domains.clone(), id.clone());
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

    fn approve_row(&mut self, view: &TicketReadView, cx: &mut Context<Self>) {
        let id = view.ticket.id.clone();
        let Some(domains) = self.domains.clone() else {
            self.row_errors.insert(id, labels::APPROVE_FAILED);
            cx.notify();
            return;
        };
        self.row_errors.remove(&id);
        let task = approve_current_stage(domains, view, None, None);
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

    /// Gives every row with a work location its Continue in control, and clears the others.
    pub(super) fn sync_controls(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(domains) = self.domains.clone() else { return };
        for row in self.tickets.iter().flatten() {
            let id = &row.view.ticket.id;
            if let Some(location) = &row.location {
                if !self.controls.contains_key(id) {
                    let domains = domains.clone();
                    self.controls
                        .insert(id.clone(), cx.new(|cx| ContinueIn::new(domains, window, cx)));
                }
                if let Some(control) = self.controls.get(id) {
                    control.update(cx, |control, _| control.set_location(Some(location.clone())));
                }
            } else if let Some(control) = self.controls.get(id) {
                control.update(cx, |control, _| control.set_location(None));
            }
        }
    }

    /// Carries out a shared row's action for the ticket `view` shows.
    fn row_action(&mut self, view: &TicketReadView, action: &RowAction, window: &mut Window, cx: &mut Context<Self>) {
        let id = view.ticket.id.clone();
        let project = view.ticket.project_id.clone();
        match action {
            RowAction::ApproveSetup => {
                if let Some(domains) = self.domains.clone() {
                    workspace_setup::open(window, cx, domains, project, Some(id));
                }
            }
            RowAction::Approve => self.approve_row(view, cx),
            // Retry setup and Move to belong to the ticket page; a row never offers them.
            RowAction::GiveDirection
            | RowAction::Inspect
            | RowAction::RetrySetup
            | RowAction::RerunMergeBack { .. }
            | RowAction::ConfirmManualMergeBack { .. }
            | RowAction::MoveTo
            | RowAction::Share
            | RowAction::VoteNo
            | RowAction::Override
            | RowAction::RequestByMessage => cx.emit(DashboardEvent::OpenTicket(id)),
            RowAction::Start => self.start_row(id, project, window, cx),
            RowAction::OpenTicket => cx.emit(DashboardEvent::OpenTicketPage(id)),
            RowAction::OpenChat(session) => cx.emit(DashboardEvent::OpenSession(*session)),
            RowAction::Reopen => cx.emit(DashboardEvent::ReopenTicket(id)),
            RowAction::Refresh => {
                if let Some(domains) = &self.domains {
                    crate::ticket::commands::refresh_ticket(domains, id);
                }
            }
            RowAction::Archive => cx.emit(DashboardEvent::ArchiveTicket(id)),
            RowAction::Cancel => cx.emit(DashboardEvent::CancelTicket(id)),
        }
    }

    fn ticket_line(&self, view: &TicketReadView, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let id = view.ticket.id.clone();
        let shown = view.clone();
        let handler = cx.listener(move |this, action: &RowAction, window, cx| {
            this.row_action(&shown, action, window, cx);
        });
        ticket_row(
            view,
            RowParts {
                grip: None,
                selected: self.selected_ticket.as_ref() == Some(&id),
                error: self.row_errors.get(&id).copied(),
                continue_in: self.controls.get(&id).cloned(),
            },
            Rc::new(handler),
            cx,
        )
    }
}
