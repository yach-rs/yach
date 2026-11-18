use std::{cell::RefCell, rc::Rc, sync::Arc};

use gpui::{
    Context, ElementId, EventEmitter, InteractiveElement as _, IntoElement, ParentElement as _, Render, ScrollHandle,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, IconName, Selectable as _, button::ButtonVariants as _};

use crate::application_ui::{
    components::Button,
    labels::{dashboard as labels, project_view as project_labels},
    page_heading,
};
use crate::project::ProjectTaskOutcome;
use crate::ticket::{ProjectId, TicketId, TicketReadView};

use super::dashboard::ProjectLoadResult;

pub(super) enum NavigatorEvent {
    OpenTicket(TicketId),
    OpenProject(ProjectId),
    MoveHere(ProjectId),
    AddProject,
}

pub(super) struct ProjectNavigator {
    selected: Rc<RefCell<Option<TicketId>>>,
    tickets: Vec<TicketReadView>,
    projects: Option<ProjectLoadResult>,
    open: bool,
    /// A project folder is being added; the button waits until it settles.
    adding: bool,
    add_failed: Option<String>,
    scroll: ScrollHandle,
}

impl EventEmitter<NavigatorEvent> for ProjectNavigator {}

impl ProjectNavigator {
    pub(super) fn new(selected: Rc<RefCell<Option<TicketId>>>) -> Self {
        Self {
            selected,
            tickets: Vec::new(),
            projects: None,
            open: false,
            adding: false,
            add_failed: None,
            scroll: ScrollHandle::new(),
        }
    }
    pub(super) fn toggle(&mut self, cx: &mut Context<Self>) {
        self.open = !self.open;
        cx.notify();
    }

    /// Closes the panel once the user has moved on to a ticket.
    pub(super) fn close(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        cx.notify();
    }

    pub(super) fn set_tickets(&mut self, tickets: Vec<TicketReadView>, cx: &mut Context<Self>) {
        self.tickets = tickets;
        cx.notify();
    }

    pub(super) fn begin_projects_load(&mut self, cx: &mut Context<Self>) {
        self.projects = None;
        cx.notify();
    }

    pub(super) fn set_adding(&mut self, adding: bool, failure: Option<String>, cx: &mut Context<Self>) {
        self.adding = adding;
        self.add_failed = failure;
        cx.notify();
    }

    pub(super) fn set_projects(&mut self, projects: ProjectLoadResult, cx: &mut Context<Self>) {
        self.projects = Some(projects);
        cx.notify();
    }
}

impl Render for ProjectNavigator {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The panel is absolutely positioned, so its parent must cover the dashboard viewport.
        // Otherwise the parent has no in-flow children and collapses to zero size.
        let mut root = div().absolute().top_0().left_0().size_full();
        if self.open {
            let mut panel = div()
                .id("delivery-project-navigator-panel")
                .debug_selector(|| "delivery-project-navigator-panel".into())
                .absolute()
                .top_0()
                .left_0()
                .h(window.bounds().size.height)
                .w(px(280.0))
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .bg(cx.theme().sidebar)
                .border_r_1()
                .border_color(cx.theme().border)
                .p_4()
                // Clears the application menu mark pinned at the window's top-left.
                .pt(px(56.0))
                .flex()
                .flex_col()
                .items_start()
                .gap_1()
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .pb_3()
                        .child(page_heading(labels::NAVIGATOR_TITLE))
                        .child(
                            Button::new("navigator-close")
                                .icon(IconName::Close)
                                .ghost()
                                .accessibility_label(labels::CLOSE_NAVIGATOR)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.open = false;
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    Button::new("navigator-add-project")
                        .debug_selector(|| "delivery-project-navigator-add-project".into())
                        .label(labels::ADD_PROJECT)
                        .icon(IconName::Plus)
                        .primary()
                        .w_full()
                        .mb_3()
                        .disabled(self.adding)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(NavigatorEvent::AddProject))),
                );
            if let Some(failure) = &self.add_failed {
                panel = panel.child(
                    div()
                        .pb_2()
                        .text_color(cx.theme().danger)
                        .child(failure.clone()),
                );
            }
            if let Some(Ok(projects)) = &self.projects {
                if projects.is_empty() {
                    panel = panel.child(labels::PROJECTS_EMPTY);
                }
                for (project, tasks) in projects {
                    let project_id = ProjectId(project.id.clone());
                    panel = panel.child(
                        Button::new(ElementId::NamedChild(
                            Arc::new(project.id.clone().into()),
                            "navigator-project".into(),
                        ))
                        .icon(IconName::Folder)
                        .label(project.name.clone())
                        .ghost()
                        .mt_2()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open = false;
                            cx.emit(NavigatorEvent::OpenProject(project_id.clone()));
                            cx.notify();
                        })),
                    );
                    let has_root = project
                        .local_binding
                        .as_ref()
                        .is_some_and(|binding| binding.root.is_some());
                    if !has_root {
                        let id = ProjectId(project.id.clone());
                        let button_id =
                            ElementId::NamedChild(Arc::new(project.id.clone().into()), "navigator-move-here".into());
                        let button = Button::new(button_id)
                            .label(project_labels::MOVE_HERE)
                            .ghost()
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(NavigatorEvent::MoveHere(id.clone()));
                            }));
                        panel = panel.child(button);
                    }
                    for ticket in self
                        .tickets
                        .iter()
                        .filter(|ticket| ticket.ticket.project_id.0 == project.id)
                    {
                        let id = ticket.ticket.id.clone();
                        let label = ticket.ticket.title.clone();
                        let selected = self.selected.borrow().as_ref() == Some(&id);
                        panel = panel.child(
                            Button::new(ElementId::NamedChild(
                                Arc::new(id.0.clone().into()),
                                "navigator-ticket".into(),
                            ))
                            .icon(IconName::File)
                            .label(label)
                            .ghost()
                            .pl_6()
                            .selected(selected)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open = false;
                                cx.emit(NavigatorEvent::OpenTicket(id.clone()));
                                cx.notify();
                            })),
                        );
                    }
                    match tasks {
                        Err(()) => panel = panel.child(muted(labels::TASKS_FAILED, cx)),
                        Ok(tasks) if tasks.is_empty() => panel = panel.child(muted(labels::TASKS_EMPTY, cx)),
                        Ok(tasks) => {
                            for task in tasks {
                                let next = task
                                    .next_fire_at
                                    .as_ref()
                                    .and_then(|time| serde_json::to_value(time).ok())
                                    .and_then(|value| value.as_str().map(str::to_owned));
                                let next = next.as_deref().unwrap_or(if task.next_fire_at.is_some() {
                                    labels::TASK_NEXT_RUN_UNAVAILABLE
                                } else {
                                    labels::TASK_NO_NEXT_RUN
                                });
                                let outcome = match task.last_result.as_ref().map(|result| result.outcome) {
                                    Some(ProjectTaskOutcome::Succeeded) => labels::TASK_SUCCEEDED,
                                    Some(ProjectTaskOutcome::Failed) => labels::TASK_FAILED,
                                    Some(ProjectTaskOutcome::Aborted) => labels::TASK_ABORTED,
                                    None => labels::TASK_NO_RESULT,
                                };
                                panel = panel.child(
                                    div()
                                        .pl_6()
                                        .flex()
                                        .flex_col()
                                        .text_size(px(12.0))
                                        .text_color(cx.theme().muted_foreground)
                                        .child(task.name.clone())
                                        .child(labels::task_schedule(&task.schedule))
                                        .child(labels::task_last_result(outcome))
                                        .child(labels::task_next_run(next)),
                                );
                            }
                        }
                    }
                }
            } else if self.projects.is_some() {
                panel = panel.child(labels::PROJECTS_FAILED);
            } else {
                panel = panel.child(labels::TASKS_LOADING);
            }
            root = root.child(panel);
        }
        root
    }
}

/// Secondary navigator text, set in the metadata size and muted role.
fn muted(text: &'static str, cx: &Context<ProjectNavigator>) -> impl IntoElement + use<> {
    div()
        .pl_6()
        .text_size(px(12.0))
        .text_color(cx.theme().muted_foreground)
        .child(text)
}
