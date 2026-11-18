use std::{cell::RefCell, rc::Rc, sync::Arc};

use corv::DiscussSessionId;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AppContext as _, Context, CursorStyle, ElementId, Entity, EventEmitter, FocusHandle, InteractiveElement as _,
    IntoElement, KeyDownEvent, ParentElement as _, PathPromptOptions, Render, StatefulInteractiveElement as _,
    Styled as _, Subscription, Task, Window, div, px,
};
use gpui_kit::component::{ActiveTheme as _, button::ButtonVariants as _, progress::ProgressCircle};

use crate::application_ui::{
    components::Button,
    labels::{dashboard as labels, tickets_ui as ticket_labels},
    page_heading,
    shell::services::DomainServices,
    theme::mono_text,
    ticket_heading,
};
use crate::project::{
    CreateProjectInput, ListProjectTasksInput, ListProjectsInput, Project, ProjectMachineKind, ProjectTaskView,
    dispatch_create_project, dispatch_list_project_tasks, dispatch_list_projects,
};
use crate::ticket::ProjectId;
use crate::ticket::{
    CurrentFactKind, EntryStatus, FinishedStage, GetTicketDetailInput, ListTicketViewsInput, SequenceDefinition,
    Ticket, TicketId, TicketReadView, TicketState, dispatch_get_ticket_detail, dispatch_list_ticket_views,
};
use crate::ticket_ui::{ContinueIn, WorkLocation};

use super::navigator::{NavigatorEvent, ProjectNavigator};

pub(super) type ProjectWithTasks = (Project, Result<Vec<ProjectTaskView>, ()>);
pub(super) type ProjectLoadResult = Result<Vec<ProjectWithTasks>, ()>;

#[derive(Clone)]
struct TicketDrag {
    id: TicketId,
    title: String,
}

struct TicketRow {
    view: TicketReadView,
    location: Option<WorkLocation>,
    detail_failed: bool,
}

impl Render for TicketDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().p_2().child(self.title.clone())
    }
}

fn move_ticket_before(order: &mut Vec<TicketId>, dragged: &TicketId, target: &TicketId) -> bool {
    if dragged == target {
        return false;
    }
    let Some(source) = order.iter().position(|id| id == dragged) else {
        return false;
    };
    let Some(mut destination) = order.iter().position(|id| id == target) else {
        return false;
    };
    if source < destination {
        destination -= 1;
    }
    let ticket = order.remove(source);
    order.insert(destination, ticket);
    true
}

fn move_ticket_by(order: &mut [TicketId], id: &TicketId, offset: isize) -> bool {
    let Some(position) = order.iter().position(|candidate| candidate == id) else {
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

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum DashboardEvent {
    OpenTicket(TicketId),
    /// Open the current stage's session in Chat.
    OpenSession(DiscussSessionId),
    OpenProject(ProjectId),
    MoveHere(ProjectId),
    StartNewSessionRequested,
    OpenCommandPalette,
}

pub(crate) struct Dashboard {
    domains: Option<DomainServices>,
    tickets: Option<Vec<TicketRow>>,
    projects: Option<ProjectLoadResult>,
    /// The project collection shown; `None` shows every project.
    machine_kind: Option<ProjectMachineKind>,
    controls: Vec<(TicketId, Entity<ContinueIn>)>,
    controls_dirty: bool,
    controls_scheduled: bool,
    failed: bool,
    generation: u64,
    order: Vec<TicketId>,
    focus: Vec<(TicketId, FocusHandle)>,
    selected: Rc<RefCell<Option<TicketId>>>,
    navigator: Entity<ProjectNavigator>,
    _navigator_events: Subscription,
    _watch: Option<Task<()>>,
}

impl EventEmitter<DashboardEvent> for Dashboard {}

impl Dashboard {
    pub(crate) fn with_domains(domains: Option<DomainServices>, cx: &mut Context<Self>) -> Self {
        let selected = Rc::new(RefCell::new(None));
        let navigator = cx.new(|_| ProjectNavigator::new(Rc::clone(&selected)));
        let navigator_events = cx.subscribe(&navigator, |this, _, event, cx| match event {
            NavigatorEvent::OpenTicket(id) => this.open(id.clone(), cx),
            NavigatorEvent::OpenProject(id) => cx.emit(DashboardEvent::OpenProject(id.clone())),
            NavigatorEvent::MoveHere(id) => cx.emit(DashboardEvent::MoveHere(id.clone())),
            NavigatorEvent::AddProject => this.add_project(cx),
        });
        let watch = domains.as_ref().map(|domains| {
            let mut updates = domains.generation();
            cx.spawn(async move |weak, cx| {
                while updates.changed().await.is_ok() {
                    if weak
                        .update(cx, |view: &mut Self, cx| view.refresh(cx))
                        .is_err()
                    {
                        break;
                    }
                }
            })
        });
        let mut dashboard = Self {
            domains,
            tickets: None,
            projects: None,
            machine_kind: Some(ProjectMachineKind::UserRepository),
            controls: Vec::new(),
            controls_dirty: false,
            controls_scheduled: false,
            failed: false,
            generation: 0,
            order: Vec::new(),
            focus: Vec::new(),
            selected,
            navigator,
            _navigator_events: navigator_events,
            _watch: watch,
        };
        dashboard.refresh(cx);
        dashboard
    }

    /// Selects the local project collection shown by both dashboard surfaces.
    pub(crate) fn set_machine_kind(&mut self, kind: Option<ProjectMachineKind>, cx: &mut Context<Self>) {
        if self.machine_kind != kind {
            self.machine_kind = kind;
            self.sync_navigator(cx);
            cx.notify();
        }
    }

    fn shows(&self, kind: ProjectMachineKind) -> bool {
        self.machine_kind.is_none_or(|shown| shown == kind)
    }

    fn sync_navigator(&mut self, cx: &mut Context<Self>) {
        let projects = self.projects.clone().map(|result| {
            result.map(|projects| {
                projects
                    .into_iter()
                    .filter(|(project, _)| self.shows(project.machine_kind))
                    .collect::<Vec<_>>()
            })
        });
        let tickets = self
            .tickets
            .as_ref()
            .map(|rows| {
                rows.iter()
                    .filter(|row| {
                        projects
                            .as_ref()
                            .and_then(|result| result.as_ref().ok())
                            .is_some_and(|projects| {
                                projects
                                    .iter()
                                    .any(|(project, _)| project.id == row.view.ticket.project_id.0)
                            })
                    })
                    .map(|row| row.view.clone())
                    .collect()
            })
            .unwrap_or_default();
        self.navigator.update(cx, |navigator, cx| {
            match projects {
                Some(projects) => navigator.set_projects(projects, cx),
                None => navigator.begin_projects_load(cx),
            }
            navigator.set_tickets(tickets, cx);
        });
    }

    /// Asks for a project folder, adds it as a project, then reloads the navigator's list.
    fn add_project(&mut self, cx: &mut Context<Self>) {
        let Some(domains) = self.domains.clone() else {
            return;
        };
        self.navigator
            .update(cx, |navigator, cx| navigator.set_adding(true, None, cx));
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(labels::ADD_PROJECT_PROMPT.into()),
        });
        cx.spawn(async move |weak, cx| {
            let path = match receiver.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                _ => None,
            };
            let failure = match path.and_then(|path| path.to_str().map(str::to_owned)) {
                None => None,
                Some(root_path) => {
                    let requests = domains.requests.clone();
                    let created = domains
                        .runtime
                        .spawn(
                            async move { dispatch_create_project(&requests, CreateProjectInput { root_path }).await },
                        )
                        .await;
                    match created {
                        Ok(Ok(_)) => None,
                        Ok(Err(error)) => Some(error.to_string()),
                        Err(_) => Some(labels::ADD_PROJECT_FAILED.to_owned()),
                    }
                }
            };
            let _ = weak.update(cx, |this, cx| {
                this.navigator
                    .update(cx, |navigator, cx| navigator.set_adding(false, failure, cx));
                this.refresh(cx);
            });
        })
        .detach();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(domains) = &self.domains else {
            self.failed = true;
            return;
        };
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let requests = domains.requests.clone();
        // Keep showing the last loaded rows while this refresh runs; only the first load shows Loading.
        let project_requests = requests.clone();
        let project_task = domains.runtime.spawn(async move {
            let projects = dispatch_list_projects(&project_requests, ListProjectsInput {})
                .await
                .map_err(|_| ())?
                .projects;
            let mut result = Vec::with_capacity(projects.len());
            for project in projects {
                let tasks = dispatch_list_project_tasks(
                    &project_requests,
                    ListProjectTasksInput {
                        project_id: project.id.clone(),
                    },
                )
                .await
                .map(|output| output.tasks)
                .map_err(|_| ());
                result.push((project, tasks));
            }
            Ok::<_, ()>(result)
        });
        cx.spawn(async move |weak, cx| {
            let result = project_task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.generation == generation {
                    view.projects = Some(result.unwrap_or(Err(())));
                    view.sync_navigator(cx);
                    cx.notify();
                }
            });
        })
        .detach();
        let task = domains.runtime.spawn(async move {
            let tickets = dispatch_list_ticket_views(&requests, ListTicketViewsInput { project_id: None })
                .await
                .map_err(|_| ())?
                .tickets;
            let mut rows = Vec::with_capacity(tickets.len());
            for view in tickets {
                let detail = dispatch_get_ticket_detail(
                    &requests,
                    GetTicketDetailInput {
                        ticket_id: view.ticket.id.clone(),
                    },
                )
                .await;
                let location = detail
                    .as_ref()
                    .ok()
                    .and_then(|output| WorkLocation::from_detail(view.ticket.project_id.0.clone(), &output.detail));
                let detail_failed = detail.is_err()
                    || detail.as_ref().ok().is_some_and(|output| {
                        output
                            .detail
                            .view
                            .ticket
                            .entries
                            .iter()
                            .find(|entry| entry.stage_number == output.detail.view.ticket.current_stage)
                            .is_some_and(|entry| {
                                entry.session_id.is_some()
                                    && entry.child_flow_id.is_some()
                                    && entry.execution_id.is_some()
                            })
                            && location.is_none()
                    });
                rows.push(TicketRow {
                    view,
                    location,
                    detail_failed,
                });
            }
            Ok::<_, ()>(rows)
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.generation != generation {
                    return;
                }
                match result {
                    Ok(Ok(tickets)) => {
                        view.order
                            .retain(|id| tickets.iter().any(|ticket| &ticket.view.ticket.id == id));
                        view.focus
                            .retain(|(id, _)| tickets.iter().any(|ticket| &ticket.view.ticket.id == id));
                        for ticket in &tickets {
                            if !view.order.contains(&ticket.view.ticket.id) {
                                view.order.push(ticket.view.ticket.id.clone());
                                view.focus
                                    .push((ticket.view.ticket.id.clone(), cx.focus_handle().tab_stop(true)));
                            }
                        }
                        let missing = view
                            .selected
                            .borrow()
                            .as_ref()
                            .is_some_and(|id| !view.order.contains(id));
                        if missing {
                            *view.selected.borrow_mut() = None;
                        }
                        view.tickets = Some(tickets);
                        view.sync_navigator(cx);
                        view.controls_dirty = true;
                        view.failed = false;
                    }
                    _ => view.failed = true,
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Opens or closes the project navigator; reached from the menu and command palette.
    pub(crate) fn toggle_navigator(&mut self, cx: &mut Context<Self>) {
        self.navigator
            .update(cx, |navigator, cx| navigator.toggle(cx));
    }

    fn open(&mut self, id: TicketId, cx: &mut Context<Self>) {
        *self.selected.borrow_mut() = Some(id.clone());
        self.navigator
            .update(cx, |navigator, cx| navigator.close(cx));
        cx.emit(DashboardEvent::OpenTicket(id));
        cx.notify();
    }

    fn sync_controls(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.controls_scheduled = false;
        if !self.controls_dirty {
            return;
        }
        self.controls_dirty = false;
        let (Some(domains), Some(rows)) = (&self.domains, &self.tickets) else {
            return;
        };
        self.controls.retain(|(id, _)| {
            rows.iter()
                .any(|row| row.view.ticket.id == *id && row.location.is_some())
        });
        for row in rows {
            let Some(location) = row.location.clone() else { continue };
            let id = &row.view.ticket.id;
            let control = if let Some((_, control)) = self.controls.iter().find(|(candidate, _)| candidate == id) {
                control.clone()
            } else {
                let control = cx.new(|cx| ContinueIn::new(domains.clone(), window, cx));
                self.controls.push((id.clone(), control.clone()));
                control
            };
            control.update(cx, |control, _| control.set_location(Some(location)));
        }
        cx.notify();
    }
}

impl Render for Dashboard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.controls_dirty && !self.controls_scheduled {
            self.controls_scheduled = true;
            cx.on_next_frame(window, |dashboard, window, cx| dashboard.sync_controls(window, cx));
        }
        let projects = self
            .projects
            .as_ref()
            .and_then(|result| result.as_ref().ok());
        let allowed = |row: &TicketRow| {
            projects.is_some_and(|projects| {
                projects
                    .iter()
                    .any(|(project, _)| self.shows(project.machine_kind) && project.id == row.view.ticket.project_id.0)
            })
        };
        let project_failed = self.projects.as_ref().is_some_and(Result::is_err);
        let progress = if self.failed || project_failed || projects.is_none() {
            None
        } else {
            self.tickets.as_ref().map(|tickets| {
                tickets
                    .iter()
                    .filter(|row| allowed(row))
                    .map(|row| &row.view)
                    .filter(|view| matches!(view.ticket.state, TicketState::Active | TicketState::Cancelling { .. }))
                    .flat_map(|view| &view.ticket.entries)
                    .filter(|entry| matches!(entry.definition, SequenceDefinition::Stage { .. }))
                    .fold((0usize, 0usize), |(completed, total), entry| {
                        (
                            completed
                                + usize::from(matches!(
                                    entry.status,
                                    EntryStatus::Finished {
                                        outcome: FinishedStage::Completed | FinishedStage::OverrideSettled
                                    }
                                )),
                            total + 1,
                        )
                    })
            })
        };
        let mut content = div()
            .id("delivery-dashboard-content")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(28.0))
            .p(px(48.0))
            .pb(px(96.0))
            .child(dashboard_header(window.bounds().size.width < px(960.0), progress, cx));
        if self.failed || project_failed {
            content = content.child(ticket_labels::LOAD_FAILED);
        } else if projects.is_none() {
            content = content.child(ticket_labels::LOADING);
        } else if let Some(tickets) = &self.tickets {
            if !tickets.iter().any(&allowed) {
                content = content.child(labels::EMPTY);
            }
            for id in &self.order {
                let Some(ticket_row) = tickets
                    .iter()
                    .find(|ticket| &ticket.view.ticket.id == id && allowed(ticket))
                else {
                    continue;
                };
                let view = &ticket_row.view;
                let id = id.clone();
                let focus = self
                    .focus
                    .iter()
                    .find(|(candidate, _)| candidate == &id)
                    .map(|(_, focus)| focus.clone());
                let key_id = id.clone();
                let click_focus = focus.clone();
                let grip = Button::new(ElementId::NamedChild(
                    Arc::new(id.0.clone().into()),
                    "reorder-grip".into(),
                ))
                .label("⋮⋮")
                .ghost()
                .accessibility_label(labels::REORDER_DELIVERY)
                .when_some(focus, |button, focus| button.track_focus(&focus))
                .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                    let offset = match event.keystroke.key.as_str() {
                        "up" => -1,
                        "down" => 1,
                        _ => return,
                    };
                    if move_ticket_by(&mut this.order, &key_id, offset) {
                        cx.notify();
                    }
                }))
                .on_click(cx.listener(move |_, _, window, cx| {
                    cx.stop_propagation();
                    if let Some(focus) = &click_focus {
                        window.focus(focus, cx);
                    }
                }));
                let drag = TicketDrag {
                    id: id.clone(),
                    title: view.ticket.title.clone(),
                };
                let target = id.clone();
                let row_id = id.clone();
                let row_selector = id.0.clone();
                let mut row = div()
                    .id(ElementId::NamedChild(
                        Arc::new(id.0.clone().into()),
                        "delivery-row".into(),
                    ))
                    .debug_selector(move || row_selector.clone())
                    .flex()
                    .items_center()
                    .gap_4()
                    .border_1()
                    .rounded(px(4.0))
                    .border_color(cx.theme().border)
                    .p_3()
                    .on_click(cx.listener(move |this, _, _, cx| this.open(row_id.clone(), cx)))
                    .drag_over::<TicketDrag>(|style, _, _, cx| style.border_color(cx.theme().primary))
                    .on_drop(cx.listener(move |this, drag: &TicketDrag, _, cx| {
                        if move_ticket_before(&mut this.order, &drag.id, &target) {
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .id(ElementId::NamedChild(
                                Arc::new(id.0.clone().into()),
                                "drag-handle".into(),
                            ))
                            .cursor(CursorStyle::OpenHand)
                            .on_drag(drag, |item, _, _, cx| cx.new(|_| item.clone()))
                            .child(grip),
                    )
                    .child(
                        div()
                            .w(px(220.0))
                            .flex_shrink_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(cx.theme().muted_foreground)
                                    .child(view.project_name.clone()),
                            )
                            .child(ticket_heading(view.ticket.title.clone())),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .child(dashboard_track(view, cx)),
                    );
                let action_id = id.clone();
                let decision_due = matches!(view.current_fact.kind, CurrentFactKind::DecisionDue);
                let action = Button::new(ElementId::NamedChild(
                    Arc::new(id.0.clone().into()),
                    "delivery-action".into(),
                ))
                .label(if decision_due {
                    labels::INSPECT_WORK
                } else {
                    labels::INSPECT_WORK_LINK
                })
                .when(decision_due, |button| button.primary())
                .when(!decision_due, |button| button.link())
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.open(action_id.clone(), cx);
                }));
                let status = div()
                    .w(px(280.0))
                    .flex_shrink_0()
                    .flex()
                    .items_start()
                    .gap_2()
                    .child(status_mark(view.current_fact.kind, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .items_start()
                            .gap_1()
                            .child(
                                div()
                                    .w_full()
                                    .whitespace_nowrap()
                                    .truncate()
                                    .child(view.current_fact.text.clone()),
                            )
                            .child(action),
                    );
                // Open chat and Continue in sit in their own column so they never squeeze the status text.
                let mut continuation = div()
                    .w(px(260.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2();
                if let Some(session) = current_session(&view.ticket) {
                    continuation = continuation.child(
                        Button::new(ElementId::NamedChild(
                            Arc::new(id.0.clone().into()),
                            "delivery-open-chat".into(),
                        ))
                        .label(ticket_labels::OPEN_CHAT)
                        .outline()
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.stop_propagation();
                            cx.emit(DashboardEvent::OpenSession(session));
                        })),
                    );
                }
                if ticket_row.detail_failed {
                    continuation = continuation.child(
                        div()
                            .text_size(px(12.0))
                            .text_color(cx.theme().muted_foreground)
                            .child(labels::LOCATION_UNAVAILABLE),
                    );
                }
                if ticket_row.location.is_some()
                    && let Some((_, control)) = self.controls.iter().find(|(candidate, _)| candidate == &id)
                {
                    continuation = continuation.child(control.clone());
                }
                row = row.child(status).child(continuation);
                content = content.child(row);
            }
        } else {
            content = content.child(ticket_labels::LOADING);
        }
        div()
            .size_full()
            .relative()
            .child(content)
            .child(dashboard_footer(
                self.tickets
                    .as_ref()
                    .map(|tickets| tickets.iter().filter(|ticket| allowed(ticket)).count())
                    .unwrap_or(0),
                projects.map_or(0, |projects| {
                    projects
                        .iter()
                        .filter(|(project, _)| self.shows(project.machine_kind))
                        .count()
                }),
                cx,
            ))
            .child(self.navigator.clone())
            .debug_selector(|| "delivery-dashboard-content".into())
    }
}

fn dashboard_track(view: &TicketReadView, cx: &Context<Dashboard>) -> impl IntoElement {
    let theme = cx.theme();
    let mut track = div().flex().items_center().flex_shrink_0();
    for (index, entry) in view.ticket.entries.iter().enumerate() {
        let current = entry.stage_number == view.ticket.current_stage
            && matches!(entry.definition, SequenceDefinition::Stage { .. });
        let completed = matches!(
            entry.status,
            EntryStatus::Finished {
                outcome: FinishedStage::Completed | FinishedStage::OverrideSettled
            }
        );
        if index > 0 {
            let previous_completed = matches!(
                view.ticket.entries[index - 1].status,
                EntryStatus::Finished {
                    outcome: FinishedStage::Completed | FinishedStage::OverrideSettled
                }
            );
            track = track.child(div().w(px(28.0)).h(px(1.0)).bg(if previous_completed {
                theme.colors.success
            } else {
                theme.border
            }));
        }
        let publication = matches!(entry.definition, SequenceDefinition::Publication { .. });
        let flow = if publication {
            div().text_color(theme.primary).child("→")
        } else if current {
            div()
                .rounded(px(3.0))
                .bg(theme.primary)
                .text_color(theme.primary_foreground)
                .px(px(12.0))
                .py(px(4.0))
                .child(mono_text(entry.definition.step_name(entry.stage_number)))
        } else if completed {
            div()
                .size(px(16.0))
                .rounded_full()
                .bg(theme.colors.success)
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(10.0))
                .text_color(theme.foreground)
                .child("✓")
        } else {
            div()
                .size(px(12.0))
                .rounded_full()
                .border_1()
                .border_color(theme.muted_foreground)
        };
        track = track.child(flow);
        if matches!(entry.definition, SequenceDefinition::Stage { .. }) {
            let decision_due = current && matches!(view.current_fact.kind, CurrentFactKind::DecisionDue);
            let color = if decision_due {
                theme.yellow
            } else {
                theme.muted_foreground
            };
            track = track
                .child(div().w(px(16.0)).h(px(1.0)).bg(theme.border))
                .child(div().text_color(color).child("◇"));
        } else {
            track = track.child(div().text_color(theme.primary).child(labels::PUBLICATION));
        }
    }
    track
}

fn dashboard_header(compact: bool, progress: Option<(usize, usize)>, cx: &mut Context<Dashboard>) -> impl IntoElement {
    let title = div().flex().items_start().gap_3().child(
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(page_heading(labels::TITLE))
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(labels::SUBTITLE),
            ),
    );
    let mut header = div()
        .flex()
        .flex_wrap()
        .w_full()
        .pb(px(16.0))
        .border_b_1()
        .border_color(cx.theme().border)
        .gap_6()
        .debug_selector(|| "delivery-dashboard-header".into());
    header = if compact {
        header.flex_col().items_start()
    } else {
        header.items_center()
    };
    header = header.child(div().flex_1().min_w_0().child(title));
    if let Some((completed, total)) = progress {
        header = header.child(dashboard_progress(completed, total, cx));
    }
    header.child(
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                Button::new("dashboard-start")
                    .debug_selector(|| "delivery-dashboard-start".into())
                    .label(ticket_labels::JUST_DO_IT)
                    .primary()
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(DashboardEvent::StartNewSessionRequested))),
            )
            .child(
                Button::new("delivery-command-palette")
                    .debug_selector(|| "delivery-command-palette".into())
                    .label(labels::COMMANDS_SHORTCUT)
                    .outline()
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(DashboardEvent::OpenCommandPalette))),
            ),
    )
}

fn dashboard_progress(completed: usize, total: usize, cx: &Context<Dashboard>) -> impl IntoElement {
    let percentage = if total == 0 {
        0.0
    } else {
        completed as f32 * 100.0 / total as f32
    };
    div()
        .flex()
        .items_center()
        .gap_3()
        .child(
            div()
                .relative()
                .size(px(64.0))
                .child(
                    ProgressCircle::new("dashboard-orbit")
                        .value(percentage)
                        .color(cx.theme().primary)
                        .size(px(64.0))
                        .accessibility_label(labels::PROGRESS),
                )
                .child(
                    div()
                        .absolute()
                        .top(px(23.0))
                        .left(px(17.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(labels::progress_percentage(completed, total)),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(labels::OVERALL_WORK)
                .child(labels::stage_progress(completed, total)),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_3()
                .debug_selector(|| "delivery-dashboard-legend".into())
                .child(legend_item(LegendMark::Complete, labels::LEGEND_COMPLETE, cx))
                .child(legend_item(LegendMark::Current, labels::LEGEND_CURRENT, cx))
                .child(legend_item(LegendMark::Upcoming, labels::LEGEND_UPCOMING, cx))
                .child(legend_item(LegendMark::Decision, labels::LEGEND_HUMAN, cx)),
        )
}

enum LegendMark {
    Complete,
    Current,
    Upcoming,
    Decision,
}

fn legend_item(mark: LegendMark, label: &'static str, cx: &Context<Dashboard>) -> impl IntoElement {
    let theme = cx.theme();
    let marker = match mark {
        LegendMark::Complete => div()
            .size(px(12.0))
            .rounded_full()
            .border_1()
            .border_color(theme.colors.success)
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(9.0))
            .text_color(theme.colors.success)
            .child("✓"),
        LegendMark::Current => div()
            .size(px(12.0))
            .rounded_full()
            .border_1()
            .border_color(theme.primary)
            .flex()
            .items_center()
            .justify_center()
            .child(div().size(px(4.0)).rounded_full().bg(theme.primary)),
        LegendMark::Upcoming => div()
            .size(px(10.0))
            .rounded_full()
            .border_1()
            .border_color(theme.muted_foreground),
        LegendMark::Decision => div().size(px(8.0)).rounded_full().bg(theme.yellow),
    };
    div()
        .flex()
        .items_center()
        .gap_1()
        .text_size(px(12.0))
        .child(marker)
        .child(label)
}

/// The session of the ticket's current stage, once that stage has started one.
fn current_session(ticket: &Ticket) -> Option<DiscussSessionId> {
    ticket
        .entries
        .iter()
        .find(|entry| entry.stage_number == ticket.current_stage)
        .and_then(|entry| entry.session_id)
}

fn status_mark(kind: CurrentFactKind, cx: &Context<Dashboard>) -> impl IntoElement {
    let theme = cx.theme();
    let color = match kind {
        CurrentFactKind::ActiveWork => theme.colors.info,
        CurrentFactKind::Waiting => theme.muted_foreground,
        CurrentFactKind::DecisionDue => theme.yellow,
        CurrentFactKind::Failure => theme.danger,
        CurrentFactKind::Closed => theme.colors.success,
    };
    let glyph = match kind {
        CurrentFactKind::Failure => "×",
        CurrentFactKind::Closed => "✓",
        CurrentFactKind::ActiveWork | CurrentFactKind::Waiting | CurrentFactKind::DecisionDue => "",
    };
    // Sits on the first text line of the status column.
    let marker = div()
        .mt(px(5.0))
        .flex_shrink_0()
        .size(px(12.0))
        .rounded_full()
        .border_1()
        .border_color(color);
    if glyph.is_empty() {
        marker
    } else {
        marker
            .flex()
            .items_center()
            .justify_center()
            .text_color(color)
            .child(glyph)
    }
}

fn dashboard_footer(deliveries: usize, projects: usize, cx: &Context<Dashboard>) -> impl IntoElement {
    div()
        .absolute()
        .bottom_0()
        .left_0()
        .w_full()
        .flex()
        .justify_between()
        .border_t_1()
        .border_color(cx.theme().border)
        .text_color(cx.theme().muted_foreground)
        .p_3()
        .child(labels::delivery_counts(deliveries, projects))
        .child(labels::FOOTER_NOTE)
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext as _, TestAppContext};

    use super::*;

    #[gpui::test]
    fn project_navigator_toggle_renders_a_visible_panel(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let mut dashboard_entity = None;
        let (_, cx) = cx.add_window_view(|window, app| {
            let dashboard = app.new(|cx| Dashboard::with_domains(None, cx));
            dashboard_entity = Some(dashboard.clone());
            gpui_kit::base::Root::new(dashboard, window, app)
        });
        let dashboard = dashboard_entity.expect("the dashboard should be retained");
        cx.update(|window, app| window.draw(app).clear(app));
        assert!(
            cx.debug_bounds("delivery-project-navigator-panel")
                .is_none()
        );

        dashboard.update(cx, |dashboard, cx| dashboard.toggle_navigator(cx));
        cx.update(|window, app| window.draw(app).clear(app));

        let bounds = cx
            .debug_bounds("delivery-project-navigator-panel")
            .expect("the toggled project navigator should be rendered");
        assert!(bounds.size.width > px(0.0));
        assert!(bounds.size.height > px(0.0));
    }

    /// A row offers Open chat only for the current stage's session, once that stage has started one.
    #[test]
    fn open_chat_targets_the_current_stage_session() {
        let earlier = DiscussSessionId::new();
        let current = DiscussSessionId::new();
        let entry = |stage_number: u32, session: Option<DiscussSessionId>| {
            serde_json::json!({
                "stageNumber": stage_number,
                "definition": {"stage": {"stage": {
                    "child": {"referenced": {"flow_id": "00000000-0000-0000-0000-000000000000"}},
                    "gate": "userOpen",
                    "permissionSetIds": []
                }}},
                "status": "upcoming",
                "childFlowId": null,
                "executionId": null,
                "sessionId": session,
            })
        };
        let mut ticket: Ticket = serde_json::from_value(serde_json::json!({
            "id": "ticket-1",
            "projectId": "project-1",
            "title": "Tidy the README",
            "state": "active",
            "currentStage": 2,
            "entries": [entry(1, Some(earlier)), entry(2, Some(current)), entry(3, None)],
        }))
        .expect("ticket fixture");

        assert_eq!(current_session(&ticket), Some(current));
        ticket.current_stage = 3;
        assert_eq!(current_session(&ticket), None);
    }
}
