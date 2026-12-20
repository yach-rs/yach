pub(crate) mod build_targets;
pub(crate) mod builds;
pub(crate) mod sharing;
pub(crate) mod sharing_notices;

use std::mem;
use std::sync::Arc;

use gpui::{Context, Window, prelude::*};
use hades::ticket::TicketId;
use hermes::merge_ticket_order;

use {
    crate::project::page::ProjectRow, crate::project::page::ProjectTab, crate::project::page::ProjectView,
    crate::project::page::ProjectViewEvent,
};
use {crate::ticket::ContinueIn, crate::ticket::WorkLocation};

impl ProjectView {
    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        if !self.shown {
            self.stale = true;
            return;
        }
        self.stale = false;
        self.refresh_shared_stories_if_visible(cx);
        for canvas in &self.canvases {
            canvas.update(cx, |canvas, cx| canvas.refresh(cx));
        }
        self.sync_store(cx);
    }

    /// A retained page catches up once when shown again.
    pub(crate) fn set_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        if self.shown == shown {
            return;
        }
        self.shown = shown;
        self.reconcile_archived_files_visibility(cx);
        self.reconcile_chat_visibility(cx);
        for canvas in &self.canvases {
            canvas.update(cx, |canvas, _| canvas.set_active(shown));
        }
        if shown && self.stale {
            self.refresh(cx);
        }
        if shown && self.current_tab() == ProjectTab::Files {
            self.refresh_files(cx);
        }
    }

    /// Takes the project, its tickets with their details, its routines and its repository facts from the
    /// store, which already holds them. Nothing is read here.
    pub(crate) fn sync_store(&mut self, cx: &mut Context<Self>) {
        let store = self.domains.store.clone();
        if let Some(Ok(projects)) = store.projects() {
            match projects
                .into_iter()
                .find(|project| project.id == self.project_id.0)
            {
                Some(project) => {
                    self.identity
                        .update(cx, |identity, cx| identity.sync(project.clone(), cx));
                    self.project = Some(project);
                }
                // A project that was listed and no longer is has been removed.
                None if self.project.is_some() => cx.emit(ProjectViewEvent::Dashboard),
                None => {}
            }
        }
        match store.project_tickets(&self.project_id.0) {
            Some(Ok(tickets)) => {
                let rows = tickets
                    .into_iter()
                    .map(|ticket| {
                        let detail = ticket.detail.map(|detail| (*detail).clone());
                        let location = detail
                            .as_ref()
                            .and_then(|detail| WorkLocation::from_detail(self.project_id.0.clone(), detail));
                        ProjectRow {
                            view: ticket.view,
                            location,
                        }
                    })
                    .collect();
                let saved = store.ticket_order(&self.project_id.0).and_then(Result::ok);
                self.set_rows(rows, saved.as_deref().map(Vec::as_slice), cx);
                let mut window = self.window.clone();
                cx.spawn(async move |weak, _| {
                    let Some(entity) = weak.upgrade() else { return };
                    let _ = window.update_window_entity(&entity, |view, window, cx| {
                        view.sync_controls(window, cx);
                        cx.notify();
                    });
                })
                .detach();
            }
            Some(Err(())) => {
                self.rows = None;
                self.failed = true;
            }
            None => {}
        }
        match store.canvas_context(&self.project_id.0) {
            Some(Ok(context)) => {
                if !self
                    .store_context
                    .as_ref()
                    .is_some_and(|shown| Arc::ptr_eq(shown, &context))
                {
                    self.tasks = Some(context.tasks.clone());
                    self.tasks_failed = false;
                    self.store_context = Some(context);
                }
            }
            Some(Err(())) if self.store_context.is_none() => {
                self.tasks = None;
                self.tasks_failed = true;
            }
            _ => {}
        }
    }

    /// The project's unit of the store changed: a shown page takes the new state; a kept page catches up when
    /// it is shown again.
    pub(crate) fn store_changed(&mut self, cx: &mut Context<Self>) {
        self.refresh(cx);
    }

    /// Shows `rows` in the project's saved order, or keeps the shown order until that order has loaded.
    fn set_rows(&mut self, rows: Vec<ProjectRow>, saved: Option<&[TicketId]>, cx: &mut Context<Self>) {
        let ids = rows
            .iter()
            .map(|row| row.view.ticket.id.clone())
            .collect::<Vec<_>>();
        let shown = mem::take(&mut self.order);
        self.order = merge_ticket_order(saved.unwrap_or(&shown), &ids);
        for id in &ids {
            self.focus
                .entry(id.clone())
                .or_insert_with(|| cx.focus_handle());
        }
        self.controls.retain(|id, _| ids.contains(id));
        self.focus.retain(|id, _| ids.contains(id));
        self.rows = Some(rows);
        self.failed = false;
    }

    /// Gives every row with a work location its Continue in control, and clears the others.
    fn sync_controls(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for row in self.rows.iter().flatten() {
            let id = &row.view.ticket.id;
            if let Some(location) = &row.location {
                let domains = self.domains.clone();
                let control = self
                    .controls
                    .entry(id.clone())
                    .or_insert_with(|| cx.new(|cx| ContinueIn::new(domains, window, cx)));
                control.update(cx, |control, _| control.set_location(Some(location.clone())));
            } else if let Some(control) = self.controls.get(id) {
                control.update(cx, |control, _| control.set_location(None));
            }
        }
    }
}
