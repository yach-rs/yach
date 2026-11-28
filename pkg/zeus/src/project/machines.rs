use crate::components::layout;
pub(crate) mod builds;
pub(crate) mod sharing;

use std::mem;
use std::sync::Arc;

use gpui::{AnyElement, Context, IntoElement, ParentElement as _, Styled as _, Task, Window, div, prelude::*, px};
use gpui_kit::component::button::ButtonVariants as _;
use hades::ticket::TicketId;
use hermes::merge_ticket_order;

use {crate::commands::CommandContext, crate::components::Button, crate::labels::project_view as labels};

use {
    crate::components::machine_row::RepoFacts,
    crate::components::machine_row::{self},
};
use {crate::project::page::ProjectRow, crate::project::page::ProjectView, crate::project::page::ProjectViewEvent};
use {crate::ticket::ContinueIn, crate::ticket::WorkLocation};

impl ProjectView {
    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.refresh_reads(cx).detach();
    }

    /// Marks the page shown or kept for later. A kept page reads nothing; it catches up once when shown again.
    pub(crate) fn set_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        if self.shown == shown {
            return;
        }
        self.shown = shown;
        for canvas in &self.canvases {
            canvas.update(cx, |canvas, _| canvas.set_active(shown));
        }
        if shown && self.stale {
            self.refresh(cx);
        }
    }

    /// Shows what the store holds for the project and asks its sub-views to do the same. The returned task ends
    /// when the machine facts, the one thing read here, have been shown.
    pub(crate) fn refresh_reads(&mut self, cx: &mut Context<Self>) -> Task<()> {
        if !self.shown {
            self.stale = true;
            return Task::ready(());
        }
        self.stale = false;
        self.refresh_sharing(cx);
        self.builds.update(cx, |view, cx| view.refresh(cx));
        self.refresh_shared_stories_if_visible(cx);
        for canvas in &self.canvases {
            canvas.update(cx, |canvas, cx| canvas.refresh(cx));
        }
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.sync_store(cx);
        self.refresh_machine_facts(generation, cx)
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
                Some(project) => self.project = Some(project),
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
                            detail,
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
                    self.repo = Some(RepoFacts {
                        dirty: context.dirty_count.clone(),
                        user_copy: context.user_copy.clone(),
                        pushers: context.readiness.pusher.clone(),
                        project_root: context.readiness.project_root.clone(),
                        base: context.history.branch_ref.clone(),
                    });
                    self.store_context = Some(context);
                }
            }
            Some(Err(())) if self.store_context.is_none() => {
                self.tasks = None;
                self.tasks_failed = true;
                self.repo = None;
            }
            _ => {}
        }
    }

    /// The project's unit of the store changed: a shown page takes the new state; a kept page catches up when
    /// it is shown again.
    pub(crate) fn store_changed(&mut self, cx: &mut Context<Self>) {
        self.refresh_reads(cx).detach();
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

    fn refresh_machine_facts(&mut self, generation: u64, cx: &mut Context<Self>) -> Task<()> {
        let domains = self.domains.clone();
        let task = self.domains.runtime.spawn(async move {
            tokio::join!(
                machine_row::read_machine_facts(&domains),
                machine_row::read_certification(&domains),
            )
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.generation != generation {
                    return;
                }
                let ((machine, root), certification) = result.unwrap_or_default();
                view.machine = machine;
                view.root = root;
                view.certification = certification;
                cx.notify();
            });
        })
    }

    pub(crate) fn terrain_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let details = self.rows.as_ref().map(|rows| {
            rows.iter()
                .map(|row| row.detail.as_ref())
                .collect::<Vec<_>>()
        });
        let move_here = if self.project.as_ref().is_some_and(|project| {
            project
                .local_binding
                .as_ref()
                .and_then(|binding| binding.root.as_ref())
                .is_none()
        }) {
            let project_id = self.project_id.clone();
            Some(
                Button::new("terrain-move-here")
                    .label(labels::MOVE_HERE)
                    .ghost()
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(ProjectViewEvent::ExecuteCommand(
                            "yach.project.move-here",
                            CommandContext::Project(project_id.clone()),
                        ));
                    }))
                    .into_any_element(),
            )
        } else {
            None
        };
        let machines = machine_row::machine_rows_with_sharing(
            self.machine.as_ref(),
            self.root.as_ref(),
            &self.certification,
            details.as_deref(),
            move_here,
            (&self.member_machine_badges(cx), self.terrain_details),
            cx,
        );
        let machines = if self.rows.is_none() {
            machines.child(crate::components::rail::rail_empty(labels::STAGES_UNAVAILABLE, cx))
        } else {
            machines
        };
        let details = Button::new("terrain-details")
            .label(if self.terrain_details {
                labels::TERRAIN_HIDE_DETAILS
            } else {
                labels::TERRAIN_SHOW_DETAILS
            })
            .ghost()
            .on_click(cx.listener(|view, _, _, cx| {
                view.terrain_details = !view.terrain_details;
                cx.notify();
            }));
        let pair = Button::new("terrain-pair-machine")
            .label(labels::PAIR_ANOTHER_MACHINE)
            .outline()
            .on_click(cx.listener(|_, _, _, cx| {
                cx.emit(ProjectViewEvent::ExecuteCommand(
                    "yach.open-machines-settings",
                    CommandContext::None,
                ));
            }));
        let peers = div()
            .flex()
            .flex_col()
            .child(layout::section_header_with(
                labels::THIS_MACHINE_AND_PEERS,
                Some(details),
                cx,
            ))
            .child(machines)
            .children(
                self.terrain_details
                    .then(|| machine_row::known_key_rows(self.root.as_ref(), &self.certification)),
            )
            .child(div().flex().pt_3().child(pair));
        let repository = div()
            .flex()
            .flex_col()
            .child(layout::section_header(labels::REPOSITORY_AND_DELIVERY, cx))
            .child(machine_row::repo_summary(self.repo.as_ref(), cx))
            .children(
                self.terrain_details
                    .then(|| machine_row::repo_rows(self.repo.as_ref())),
            );
        div()
            .flex()
            .flex_col()
            .gap(px(28.0))
            // What the user manages here leads: build access and logs, then delivery, then the machines.
            .child(self.builds.clone())
            .child(repository)
            .child(peers)
            .into_any_element()
    }
}
