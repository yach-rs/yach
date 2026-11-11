use std::{collections::HashMap, rc::Rc, sync::Arc};

use gpui::{
    AsyncWindowContext, Context, ElementId, Entity, EventEmitter, FocusHandle, InteractiveElement as _, IntoElement,
    KeyDownEvent, ParentElement as _, Render, Styled as _, Task, Window, div, prelude::*, px,
};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, button::ButtonVariants as _};

use crate::application_ui::{
    commands::{self, CommandContext},
    components::Button,
    labels::project_view as labels,
    shell::services::DomainServices,
    theme,
};
use crate::project::{GetProjectInput, Project, dispatch_get_project};
use crate::ticket::{
    GetTicketDetailInput, ListTicketViewsInput, ProjectId, TicketId, TicketReadView, dispatch_get_ticket_detail,
    dispatch_list_ticket_views,
};

use super::strip::OpenTicket;
use super::{ContinueIn, WorkLocation, row_strip};

pub(crate) enum ProjectViewEvent {
    Dashboard,
    Commands,
    OpenTicket(TicketId),
    ExecuteCommand(&'static str, CommandContext),
}

struct ProjectRow {
    view: TicketReadView,
    location: Option<WorkLocation>,
}

struct TicketDrag {
    id: TicketId,
    title: String,
}

impl Render for TicketDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().child(self.title.clone())
    }
}

pub(crate) struct ProjectView {
    project_id: ProjectId,
    domains: DomainServices,
    window: AsyncWindowContext,
    project: Option<Project>,
    rows: Option<Vec<ProjectRow>>,
    order: Vec<TicketId>,
    controls: HashMap<TicketId, Entity<ContinueIn>>,
    focus: HashMap<TicketId, FocusHandle>,
    generation: u64,
    failed: bool,
    _watch: Task<()>,
}

impl EventEmitter<ProjectViewEvent> for ProjectView {}

impl ProjectView {
    pub(crate) fn new(
        project_id: ProjectId,
        domains: DomainServices,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut updates = domains.generation();
        let watch = cx.spawn(async move |weak, cx| {
            while updates.changed().await.is_ok() {
                if weak
                    .update(cx, |view: &mut Self, cx| view.refresh(cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        let mut view = Self {
            project_id,
            domains,
            window: window.to_async(cx),
            project: None,
            rows: None,
            order: Vec::new(),
            controls: HashMap::new(),
            focus: HashMap::new(),
            generation: 0,
            failed: false,
            _watch: watch,
        };
        view.refresh(cx);
        view
    }

    pub(crate) fn project_id(&self) -> &ProjectId {
        &self.project_id
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let requests = self.domains.requests.clone();
        let project_id = self.project_id.0.clone();
        let task = self.domains.runtime.spawn(async move {
            let project = dispatch_get_project(
                &requests,
                GetProjectInput {
                    project_id: project_id.clone(),
                },
            )
            .await
            .map_err(|_| ())?
            .project;
            let tickets = dispatch_list_ticket_views(
                &requests,
                ListTicketViewsInput {
                    project_id: Some(project_id.clone()),
                },
            )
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
                .await
                .ok()
                .map(|result| result.detail);
                let location = detail
                    .as_ref()
                    .and_then(|detail| WorkLocation::from_detail(project_id.clone(), detail));
                rows.push(ProjectRow { view, location });
            }
            Ok::<_, ()>((project, rows))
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
                    Ok(Ok((project, rows))) => {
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
                    _ => view.failed = true,
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn move_by(&mut self, id: &TicketId, offset: isize, cx: &mut Context<Self>) {
        let Some(index) = self.order.iter().position(|item| item == id) else {
            return;
        };
        let Some(target) = index
            .checked_add_signed(offset)
            .filter(|target| *target < self.order.len())
        else {
            return;
        };
        self.order.swap(index, target);
        cx.notify();
    }

    fn move_before(&mut self, source: &TicketId, target: &TicketId, cx: &mut Context<Self>) {
        if source == target {
            return;
        }
        let Some(from) = self.order.iter().position(|id| id == source) else {
            return;
        };
        let Some(mut to) = self.order.iter().position(|id| id == target) else {
            return;
        };
        let id = self.order.remove(from);
        if from < to {
            to -= 1;
        }
        self.order.insert(to, id);
        cx.notify();
    }
}

impl Render for ProjectView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let context = CommandContext::Project(self.project_id.clone());
        let toolbar = div()
            .flex()
            .items_center()
            .gap_3()
            .child(
                Button::new("project-dashboard")
                    .label(labels::DASHBOARD)
                    .ghost()
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ProjectViewEvent::Dashboard))),
            )
            .child(labels::PROJECTS)
            .children(self.project.as_ref().map(|project| project.name.clone()))
            .child(div().flex_1())
            .child(
                Button::new("project-workshop")
                    .label(labels::WORKSHOP)
                    .disabled(true),
            )
            .child(
                Button::new("project-just-do-it")
                    .label(labels::JUST_DO_IT)
                    .primary()
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(ProjectViewEvent::ExecuteCommand(
                            commands::just_do_it::ID,
                            context.clone(),
                        ))
                    })),
            )
            .child(
                Button::new("project-commands")
                    .label(labels::COMMANDS)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ProjectViewEvent::Commands))),
            );
        let mut tabs = div()
            .flex()
            .gap_3()
            .border_b_1()
            .border_color(cx.theme().border);
        for (id, label, active) in [
            ("now", labels::NOW, false),
            ("flows", labels::FLOWS, true),
            ("river", labels::RIVER, false),
            ("context", labels::CONTEXT, false),
            ("terrain", labels::TERRAIN, false),
            ("manage", labels::MANAGE, false),
        ] {
            tabs = tabs.child(Button::new(id).label(label).ghost().disabled(!active));
        }
        let mut body = div()
            .id("project-tickets-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_3()
            .child(theme::ticket_heading(labels::TICKETS));
        if self.failed {
            body = body.child(labels::FAILED);
        } else if let Some(rows) = &self.rows {
            if rows.is_empty() {
                body = body.child(labels::EMPTY);
            }
            for id in &self.order {
                let Some(row) = rows.iter().find(|row| row.view.ticket.id == *id) else {
                    continue;
                };
                let open_id = id.clone();
                let weak = cx.weak_entity();
                let open: OpenTicket = Rc::new(move |_, cx| {
                    let _ = weak.update(cx, |_, cx| cx.emit(ProjectViewEvent::OpenTicket(open_id.clone())));
                });
                let grip_id = id.clone();
                let focus = self.focus.get(id).cloned();
                let focus_click = focus.clone();
                let mut grip = Button::new(ElementId::NamedChild(
                    Arc::new(id.0.clone().into()),
                    "project-grip".into(),
                ))
                .label("⋮⋮")
                .ghost()
                .accessibility_label(labels::REORDER)
                .on_key_down(cx.listener(
                    move |view, event: &KeyDownEvent, _, cx| match event.keystroke.key.as_str() {
                        "up" => view.move_by(&grip_id, -1, cx),
                        "down" => view.move_by(&grip_id, 1, cx),
                        _ => {}
                    },
                ))
                .on_click(cx.listener(move |_, _, window, cx| {
                    cx.stop_propagation();
                    if let Some(focus) = &focus_click {
                        window.focus(focus, cx);
                    }
                }));
                if let Some(focus) = focus {
                    grip = grip.track_focus(&focus);
                }
                let drag = TicketDrag {
                    id: id.clone(),
                    title: row.view.ticket.title.clone(),
                };
                let target = id.clone();
                let grip = div()
                    .id(ElementId::NamedChild(
                        Arc::new(id.0.clone().into()),
                        "project-drag".into(),
                    ))
                    .on_drag(drag, |drag, _, _, cx| {
                        cx.new(|_| TicketDrag {
                            id: drag.id.clone(),
                            title: drag.title.clone(),
                        })
                    })
                    .child(grip);
                let mut line = div()
                    .id(ElementId::NamedChild(
                        Arc::new(id.0.clone().into()),
                        "project-row".into(),
                    ))
                    .flex()
                    .items_center()
                    .gap_3()
                    .on_drop(cx.listener(move |view, drag: &TicketDrag, _, cx| view.move_before(&drag.id, &target, cx)))
                    .child(grip)
                    .child(
                        Button::new(ElementId::NamedChild(
                            Arc::new(id.0.clone().into()),
                            "project-ticket".into(),
                        ))
                        .label(row.view.ticket.title.clone())
                        .ghost()
                        .on_click({
                            let open = open.clone();
                            move |_, window, cx| open(window, cx)
                        }),
                    )
                    .child(row_strip(&row.view, open))
                    .child(row.view.current_fact.text.clone());
                if row.location.is_some()
                    && let Some(control) = self.controls.get(id)
                {
                    line = line.child(control.clone());
                }
                body = body.child(line);
            }
        } else {
            body = body.child(labels::LOADING);
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_4()
            .p(px(48.0))
            .child(toolbar)
            .children(
                self.project
                    .as_ref()
                    .map(|project| theme::page_heading(project.name.clone())),
            )
            .child(tabs)
            .child(body)
            .child(
                div().flex().gap_3().child(labels::SONYA).child(
                    Button::new("project-sonya")
                        .label(labels::STEER)
                        .disabled(true),
                ),
            )
    }
}
