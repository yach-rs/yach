pub(super) mod sharing;

use gpui::{AnyElement, Context, IntoElement, ParentElement as _, Styled as _, div, prelude::*};
use gpui_kit::component::button::ButtonVariants as _;

use crate::application_ui::{commands::CommandContext, components::Button, labels::project_view as labels, theme};
use crate::project::{
    GetProjectCanvasContextInput, GetProjectInput, ListProjectTasksInput, ProjectError, dispatch_get_project,
    dispatch_get_project_canvas_context, dispatch_list_project_tasks,
};
use crate::ticket::{
    GetTicketDetailInput, ListTicketViewsInput, dispatch_get_ticket_detail, dispatch_list_ticket_views,
};

use super::flows_tab::task_row;
use super::machine_row::{self, RepoFacts};
use super::project_view::{ProjectRow, ProjectView, ProjectViewEvent};
use super::{ContinueIn, WorkLocation};

impl ProjectView {
    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.refresh_sharing(cx);
        for canvas in &self.canvases {
            canvas.update(cx, |canvas, cx| canvas.refresh(cx));
        }
        self.refresh_user(cx);
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let requests = self.domains.requests.clone();
        let project_id = self.project_id.0.clone();
        let domains = self.domains.clone();
        let task = self.domains.runtime.spawn(async move {
            let tasks = dispatch_list_project_tasks(
                &requests,
                ListProjectTasksInput {
                    project_id: project_id.clone(),
                },
            )
            .await
            .map(|output| output.tasks);
            let context = dispatch_get_project_canvas_context(
                &requests,
                GetProjectCanvasContextInput {
                    project_id: project_id.clone(),
                },
            )
            .await
            .ok()
            .map(|output| output.context);
            let (machine, root) = machine_row::read_machine_facts(&domains).await;
            let certification = machine_row::read_certification(&domains).await;
            let repo = match context {
                Some(context) => Some(RepoFacts {
                    dirty: context.dirty_count,
                    user_copy: context.user_copy,
                    pushers: context.readiness.pusher,
                    project_root: context.readiness.project_root,
                    base: context.history.branch_ref,
                }),
                None => None,
            };
            let project = dispatch_get_project(
                &requests,
                GetProjectInput {
                    project_id: project_id.clone(),
                },
            )
            .await
            .map_err(|error| matches!(error, ProjectError::NotFound))?
            .project;
            let tickets = dispatch_list_ticket_views(
                &requests,
                ListTicketViewsInput {
                    project_id: Some(project_id.clone()),
                },
            )
            .await
            .map_err(|_| false)?
            .tickets;
            let mut rows = Vec::with_capacity(tickets.len());
            for view in tickets {
                let detail = dispatch_get_ticket_detail(
                    &requests,
                    GetTicketDetailInput {
                        ticket_id: view.ticket.id.clone(),
                    },
                )
                .await
                .ok()
                .map(|result| result.detail);
                let location = detail
                    .as_ref()
                    .and_then(|detail| WorkLocation::from_detail(project_id.clone(), detail));
                rows.push(ProjectRow { view, location, detail });
            }
            // The error flag is true when the project itself no longer exists.
            Ok::<_, bool>((project, rows, tasks, machine, root, repo, certification))
        });
        let mut window = self.window.clone();
        cx.spawn(async move |weak, _| {
            let result = task.await;
            let Some(entity) = weak.upgrade() else { return };
            let _ = window.update_window_entity(&entity, |view, window, cx| {
                if view.generation != generation {
                    return;
                }
                match result {
                    Ok(Ok((project, rows, tasks, machine, root, repo, certification))) => {
                        view.repo = repo;
                        view.machine = machine;
                        view.root = root;
                        view.certification = certification;
                        match tasks {
                            Ok(tasks) => {
                                view.tasks = Some(tasks);
                                view.tasks_failed = false;
                            }
                            Err(_) => {
                                view.tasks = None;
                                view.tasks_failed = true;
                            }
                        }
                        view.order
                            .retain(|id| rows.iter().any(|row| row.view.ticket.id == *id));
                        for row in &rows {
                            let id = row.view.ticket.id.clone();
                            if !view.order.contains(&id) {
                                view.order.push(id.clone());
                            }
                            view.focus
                                .entry(id.clone())
                                .or_insert_with(|| cx.focus_handle());
                            if let Some(location) = &row.location {
                                let domains = view.domains.clone();
                                let control = view
                                    .controls
                                    .entry(id)
                                    .or_insert_with(|| cx.new(|cx| ContinueIn::new(domains, window, cx)));
                                control.update(cx, |control, _| control.set_location(Some(location.clone())));
                            } else if let Some(control) = view.controls.get(&id) {
                                control.update(cx, |control, _| control.set_location(None));
                            }
                        }
                        view.controls.retain(|id, _| view.order.contains(id));
                        view.focus.retain(|id, _| view.order.contains(id));
                        view.project = Some(project);
                        view.rows = Some(rows);
                        view.failed = false;
                    }
                    Ok(Err(true)) => cx.emit(ProjectViewEvent::Dashboard),
                    _ => {
                        view.machine = None;
                        view.root = None;
                        view.certification = machine_row::CertificationFacts::default();
                        view.repo = None;
                        view.rows = None;
                        view.tasks = None;
                        view.tasks_failed = true;
                        view.failed = true;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn terrain_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let details = self.rows.as_ref().map(|rows| {
            rows.iter()
                .map(|row| row.detail.as_ref())
                .collect::<Vec<_>>()
        });
        let mut tasks = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(theme::ticket_heading(labels::TASKS));
        if self.terrain_details {
            tasks = tasks.child(labels::TASK_HOST_UNAVAILABLE);
        }
        if self.tasks_failed {
            tasks = tasks.child(labels::TASKS_FAILED);
        } else if let Some(items) = &self.tasks {
            if items.is_empty() {
                tasks = tasks.child(labels::NO_TASKS);
            } else {
                tasks = tasks.children(items.iter().map(task_row));
            }
        } else {
            tasks = tasks.child(labels::LOADING);
        }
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
            machines.child(labels::STAGES_UNAVAILABLE)
        } else {
            machines
        };
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(theme::ticket_heading(labels::TERRAIN))
            .child(
                div().flex().items_start().child(
                    Button::new("terrain-details")
                        .label(if self.terrain_details {
                            labels::TERRAIN_HIDE_DETAILS
                        } else {
                            labels::TERRAIN_SHOW_DETAILS
                        })
                        .ghost()
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.terrain_details = !view.terrain_details;
                            cx.notify();
                        })),
                ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_4()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_4()
                            .child(machines)
                            .child(tasks),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_4()
                            .child(machine_row::repo_summary(self.repo.as_ref(), cx))
                            .children(
                                self.terrain_details
                                    .then(|| machine_row::repo_rows(self.repo.as_ref())),
                            ),
                    ),
            )
            .children(
                self.terrain_details
                    .then(|| machine_row::known_key_rows(self.root.as_ref(), &self.certification)),
            )
            .child(
                Button::new("terrain-pair-machine")
                    .label(labels::PAIR_ANOTHER_MACHINE)
                    .ghost()
                    .on_click(cx.listener(|_, _, _, cx| {
                        cx.emit(ProjectViewEvent::ExecuteCommand(
                            "yach.open-machines-settings",
                            CommandContext::None,
                        ));
                    })),
            )
            .into_any_element()
    }
}
