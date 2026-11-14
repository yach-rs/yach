use std::{cell::RefCell, rc::Rc, sync::Arc};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext as _, Context, CursorStyle, ElementId, Entity, EventEmitter, FocusHandle, InteractiveElement as _,
    IntoElement, KeyDownEvent, ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Subscription,
    Task, Window, div, px,
};
use gpui_kit::component::{ActiveTheme as _, button::ButtonVariants as _, progress::ProgressCircle};

use crate::application_ui::{
    components::Button,
    labels::{dashboard as labels, tickets_ui as ticket_labels},
    page_heading,
    shell::services::DomainServices,
    ticket_heading,
};
use crate::project::{
    ListProjectTasksInput, ListProjectsInput, Project, ProjectMachineKind, ProjectTaskView,
    dispatch_list_project_tasks, dispatch_list_projects,
};
use crate::ticket::ProjectId;
use crate::ticket::{
    CurrentFactKind, EntryStatus, FinishedStage, GetTicketDetailInput, ListTicketViewsInput, SequenceDefinition,
    TicketId, TicketReadView, TicketState, dispatch_get_ticket_detail, dispatch_list_ticket_views,
};
use crate::ticket_ui::{ContinueIn, WorkLocation, row_strip};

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
    OpenProject(ProjectId),
    MoveHere(ProjectId),
    StartNewSessionRequested,
    OpenCommandPalette,
}

pub(crate) struct DeliveryDashboard {
    domains: Option<DomainServices>,
    tickets: Option<Vec<TicketRow>>,
    projects: Option<ProjectLoadResult>,
    machine_kind: ProjectMachineKind,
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

impl EventEmitter<DashboardEvent> for DeliveryDashboard {}

impl DeliveryDashboard {
    pub(crate) fn with_domains(domains: Option<DomainServices>, cx: &mut Context<Self>) -> Self {
        let selected = Rc::new(RefCell::new(None));
        let navigator = cx.new(|_| ProjectNavigator::new(Rc::clone(&selected)));
        let navigator_events = cx.subscribe(&navigator, |this, _, event, cx| match event {
            NavigatorEvent::OpenTicket(id) => this.open(id.clone(), cx),
            NavigatorEvent::OpenProject(id) => cx.emit(DashboardEvent::OpenProject(id.clone())),
            NavigatorEvent::MoveHere(id) => cx.emit(DashboardEvent::MoveHere(id.clone())),
            NavigatorEvent::Start => cx.emit(DashboardEvent::StartNewSessionRequested),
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
            machine_kind: ProjectMachineKind::UserRepository,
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
    pub(crate) fn set_machine_kind(&mut self, kind: ProjectMachineKind, cx: &mut Context<Self>) {
        if self.machine_kind != kind {
            self.machine_kind = kind;
            self.sync_navigator(cx);
            cx.notify();
        }
    }

    fn sync_navigator(&mut self, cx: &mut Context<Self>) {
        let projects = self.projects.clone().map(|result| {
            result.map(|projects| {
                projects
                    .into_iter()
                    .filter(|(project, _)| project.machine_kind == self.machine_kind)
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

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(domains) = &self.domains else {
            self.failed = true;
            return;
        };
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let requests = domains.requests.clone();
        self.projects = None;
        self.navigator
            .update(cx, |navigator, cx| navigator.begin_projects_load(cx));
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

    fn open(&mut self, id: TicketId, cx: &mut Context<Self>) {
        *self.selected.borrow_mut() = Some(id.clone());
        self.navigator.update(cx, |_, cx| cx.notify());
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

impl Render for DeliveryDashboard {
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
                projects.iter().any(|(project, _)| {
                    project.machine_kind == self.machine_kind && project.id == row.view.ticket.project_id.0
                })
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
                let weak = cx.weak_entity();
                let open_id = id.clone();
                let open = Rc::new(move |_: &mut Window, cx: &mut App| {
                    let _ = weak.update(cx, |dashboard, cx| dashboard.open(open_id.clone(), cx));
                });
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
                    .gap_3()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .py_3()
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
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(view.project_name.clone())
                            .child(ticket_heading(view.ticket.title.clone()))
                            .child(row_strip(view, open))
                            .child(view.current_fact.text.clone()),
                    );
                if matches!(view.current_fact.kind, CurrentFactKind::DecisionDue) {
                    let action_id = id.clone();
                    row = row.child(
                        Button::new(ElementId::NamedChild(Arc::new(id.0.clone().into()), "decision".into()))
                            .label(labels::INSPECT_WORK)
                            .ghost()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.open(action_id.clone(), cx);
                            })),
                    );
                }
                if ticket_row.detail_failed {
                    row = row.child(labels::LOCATION_UNAVAILABLE);
                }
                if ticket_row.location.is_some()
                    && !self.controls_dirty
                    && let Some((_, control)) = self.controls.iter().find(|(candidate, _)| candidate == &id)
                {
                    row = row.child(control.clone());
                }
                content = content.child(row);
            }
        } else {
            content = content.child(ticket_labels::LOADING);
        }
        div()
            .size_full()
            .relative()
            .child(content)
            .child(self.navigator.clone())
            .debug_selector(|| "delivery-dashboard-content".into())
    }
}

fn dashboard_header(
    compact: bool,
    progress: Option<(usize, usize)>,
    cx: &mut Context<DeliveryDashboard>,
) -> impl IntoElement {
    let mut header = div()
        .flex()
        .w_full()
        .pb(px(16.0))
        .border_b_1()
        .border_color(cx.theme().border)
        .gap_6()
        .debug_selector(|| "delivery-dashboard-header".into());
    if compact {
        header = header.flex_col().items_start();
    } else {
        header = header.items_center();
    }
    header = header.child(div().flex_1().min_w_0().child(page_heading(labels::TITLE)));
    if let Some((completed, total)) = progress {
        let percentage = if total == 0 {
            0.0
        } else {
            completed as f32 * 100.0 / total as f32
        };
        header = header
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        ProgressCircle::new("dashboard-orbit")
                            .value(percentage)
                            .color(cx.theme().primary)
                            .size(px(50.0))
                            .accessibility_label(labels::PROGRESS),
                    )
                    .child(labels::stage_progress(completed, total)),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .debug_selector(|| "delivery-dashboard-legend".into())
                    .child(labels::LEGEND_COMPLETE)
                    .child(labels::LEGEND_CURRENT)
                    .child(labels::LEGEND_UPCOMING)
                    .child(labels::LEGEND_HUMAN),
            );
    }
    header.child(
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                Button::new("dashboard-start")
                    .label(ticket_labels::JUST_DO_IT)
                    .primary()
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(DashboardEvent::StartNewSessionRequested))),
            )
            .child(
                Button::new("delivery-command-palette")
                    .debug_selector(|| "delivery-command-palette".into())
                    .label(labels::COMMANDS)
                    .ghost()
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(DashboardEvent::OpenCommandPalette))),
            ),
    )
}
