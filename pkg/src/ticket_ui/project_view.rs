use std::{collections::HashMap, rc::Rc, sync::Arc};

use gpui::{
    AnyElement, AsyncWindowContext, Context, ElementId, Entity, EventEmitter, FocusHandle, InteractiveElement as _,
    IntoElement, KeyDownEvent, ParentElement as _, Render, Styled as _, Subscription, Task, Window, div, prelude::*,
    px,
};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, button::ButtonVariants as _};

use crate::application_ui::{
    commands::{self, CommandContext},
    components::{Button, Icon, Input, InputEvent, InputState, WindowExt as _},
    labels::project_view as labels,
    shell::services::{DomainServices, EmbeddedChatInputs},
    theme,
};
use crate::chat_ui::ChatPage;
use crate::project::{
    AddProjectCacheInput, GetProjectInput, ListProjectCachesInput, ListProjectTasksInput, Project, ProjectTaskView,
    RemoveProjectCacheInput, dispatch_get_project, dispatch_list_project_caches, dispatch_list_project_tasks,
    ensure_project_sonya_session,
};
use crate::ticket::{
    GetTicketDetailInput, ListTicketViewsInput, ProjectId, TicketId, TicketReadView, dispatch_get_ticket_detail,
    dispatch_list_ticket_views,
};
use crate::user::{GetUserStateInput, MarkViewVisitedInput, UserState, ViewKey, dispatch_get_user_state};
use corv::SessionLaunchConfig;

use super::flows_tab::{FlowsFilter, task_row};
use super::project_canvas::{ProjectCanvas, ProjectCanvasEvent};
use super::sonya_bar::SonyaBar;
use super::strip::OpenTicket;
use super::{ContinueIn, WorkLocation, row_strip};
use crate::project::caches::{CacheMapping, CacheMode};
use crate::project::{CanvasTab, ScriptSurface};

const LOCK_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="5" y="11" width="14" height="10" rx="2"/><path d="M8 11V7a4 4 0 0 1 8 0v4"/></svg>"#;

pub(crate) enum ProjectViewEvent {
    Dashboard,
    Commands,
    OpenTicket(TicketId),
    ExecuteCommand(&'static str, CommandContext),
    ShowEverything(ProjectId),
}

/// The retained frame's selected body, ready for the native and canvas hosts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ProjectTab {
    Now,
    Flows,
    River,
    Context,
    Terrain,
    Manage,
}

impl ProjectTab {
    fn view(self) -> Option<ViewKey> {
        match self {
            Self::Now => Some(ViewKey::Now),
            Self::Flows => Some(ViewKey::Flows),
            Self::River => Some(ViewKey::River),
            Self::Context => Some(ViewKey::Context),
            Self::Terrain => Some(ViewKey::Terrain),
            Self::Manage => None,
        }
    }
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
    tasks: Option<Vec<ProjectTaskView>>,
    tasks_failed: bool,
    filter: FlowsFilter,
    order: Vec<TicketId>,
    controls: HashMap<TicketId, Entity<ContinueIn>>,
    focus: HashMap<TicketId, FocusHandle>,
    generation: u64,
    failed: bool,
    user: Option<UserState>,
    user_failed: bool,
    user_generation: u64,
    tab: ProjectTab,
    pending_tab: Option<ProjectTab>,
    chat_inputs: Option<EmbeddedChatInputs>,
    manage_chat: Option<Entity<ChatPage>>,
    manage_loading: bool,
    manage_failed: bool,
    manage_generation: u64,
    manage_provider: Option<String>,
    sonya_bar: Option<Entity<SonyaBar>>,
    canvases: [Entity<ProjectCanvas>; 4],
    _canvas_events: Vec<Subscription>,
    cache_editor: Option<Entity<CacheEditor>>,
    cache_events: Option<Subscription>,
    _watch: Task<()>,
}

impl EventEmitter<ProjectViewEvent> for ProjectView {}

impl ProjectView {
    pub(crate) fn new(
        project_id: ProjectId,
        domains: DomainServices,
        chat_inputs: Option<EmbeddedChatInputs>,
        provider: Option<String>,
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
        let canvases = [CanvasTab::Now, CanvasTab::River, CanvasTab::Context, CanvasTab::Terrain].map(|tab| {
            cx.new(|_| ProjectCanvas::new(project_id.clone(), domains.clone(), tab, ScriptSurface::ProjectPage))
        });
        let canvas_events = canvases
            .iter()
            .map(|canvas| {
                cx.subscribe(canvas, |view: &mut Self, _, event, cx| match event {
                    ProjectCanvasEvent::ExecuteCommand(id, context) => {
                        cx.emit(ProjectViewEvent::ExecuteCommand(id, context.clone()))
                    }
                    ProjectCanvasEvent::AskSonya(text) => {
                        if let Some(bar) = &view.sonya_bar {
                            bar.update(cx, |bar, cx| bar.ask(text.clone(), cx));
                        }
                    }
                })
            })
            .collect();
        let sonya_bar = chat_inputs
            .as_ref()
            .map(|inputs| cx.new(|cx| SonyaBar::new(inputs.bridge.clone(), domains.runtime.clone(), window, cx)));
        let mut view = Self {
            project_id,
            domains,
            window: window.to_async(cx),
            project: None,
            rows: None,
            tasks: None,
            tasks_failed: false,
            filter: FlowsFilter::All,
            order: Vec::new(),
            controls: HashMap::new(),
            focus: HashMap::new(),
            generation: 0,
            failed: false,
            user: None,
            user_failed: false,
            user_generation: 0,
            tab: ProjectTab::Manage,
            pending_tab: None,
            chat_inputs,
            manage_chat: None,
            manage_loading: false,
            manage_failed: false,
            manage_generation: 0,
            manage_provider: None,
            sonya_bar,
            canvases,
            _canvas_events: canvas_events,
            cache_editor: None,
            cache_events: None,
            _watch: watch,
        };
        view.refresh(cx);
        if let Some(provider) = provider {
            view.bind_manage_provider(provider, cx);
        }
        view
    }

    /// Bind Manage only after the host has obtained the user's persisted provider choice.
    pub(crate) fn bind_manage_provider(&mut self, provider: String, cx: &mut Context<Self>) {
        self.manage_provider = Some(provider.clone());
        if let Some(bar) = &self.sonya_bar {
            bar.update(cx, |bar, cx| bar.bind(None, cx));
        }
        let Some(inputs) = self.chat_inputs.clone() else {
            self.manage_failed = true;
            cx.notify();
            return;
        };
        self.manage_generation = self.manage_generation.wrapping_add(1);
        let generation = self.manage_generation;
        self.manage_chat = None;
        self.manage_loading = true;
        self.manage_failed = false;
        let domains = self.domains.clone();
        let requests = domains.requests.clone();
        let project_id = self.project_id.0.clone();
        let config_dir = inputs.config_dir.clone();
        let task = domains.runtime.spawn(async move {
            ensure_project_sonya_session(
                &config_dir,
                &requests,
                &project_id,
                &provider,
                &SessionLaunchConfig::default(),
            )
            .await
        });
        let mut window = self.window.clone();
        cx.spawn(async move |weak, _| {
            let result = task.await;
            let Some(entity) = weak.upgrade() else { return };
            let _ = window.update_window_entity(&entity, |view, window, cx| {
                if view.manage_generation != generation {
                    return;
                }
                view.manage_loading = false;
                match result {
                    Ok(Ok(id)) => {
                        if let Some(bar) = &view.sonya_bar {
                            bar.update(cx, |bar, cx| bar.bind(Some(id), cx));
                        }
                        view.manage_chat = Some(inputs.bind(id, &domains, window, cx));
                    }
                    _ => view.manage_failed = true,
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn project_id(&self) -> &ProjectId {
        &self.project_id
    }

    /// Open the user-controlled cache mapping dialog for this project.
    pub(crate) fn edit_caches(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_active_dialog(cx) {
            return;
        }
        let editor = cx.new(|cx| CacheEditor::new(window, cx));
        let events = cx.subscribe(&editor, |view, editor, event: &CacheEditorEvent, cx| {
            view.handle_cache_event(editor.clone(), event.clone(), cx);
        });
        let weak = editor.downgrade();
        let body = editor.clone();
        window.open_dialog(cx, move |dialog, _, _| {
            let weak = weak.clone();
            dialog
                .title(labels::CACHE_COMMAND)
                .centered()
                .close_button(false)
                .overlay_closable(false)
                .on_cancel(move |_, _, cx| weak.read_with(cx, |editor, _| !editor.busy).unwrap_or(true))
                .child(body.clone())
        });
        self.cache_editor = Some(editor.clone());
        self.cache_events = Some(events);
        self.handle_cache_event(editor, CacheEditorEvent::Refresh, cx);
    }

    fn handle_cache_event(&self, editor: Entity<CacheEditor>, event: CacheEditorEvent, cx: &mut Context<Self>) {
        let domains = self.domains.clone();
        let project_id = self.project_id.0.clone();
        let runtime = domains.runtime.clone();
        let task = runtime.spawn(async move {
            let changed = !matches!(&event, CacheEditorEvent::Refresh);
            let write = match event {
                CacheEditorEvent::Save {
                    label,
                    source,
                    destination,
                    mode,
                } => domains
                    .project
                    .add_project_cache(AddProjectCacheInput {
                        project_id: project_id.clone(),
                        label,
                        source,
                        destination,
                        mode,
                    })
                    .await
                    .map(|_| ()),
                CacheEditorEvent::Remove { id } => domains
                    .project
                    .remove_project_cache(RemoveProjectCacheInput {
                        project_id: project_id.clone(),
                        id,
                    })
                    .await
                    .map(|_| ()),
                CacheEditorEvent::Refresh => Ok(()),
            };
            if let Err(error) = write {
                return Err((error.to_string(), false));
            }
            dispatch_list_project_caches(&domains.requests, ListProjectCachesInput { project_id })
                .await
                .map(|output| (output.mappings, changed))
                .map_err(|_| {
                    (
                        if changed {
                            labels::CACHE_REFRESH_FAILED
                        } else {
                            labels::CACHE_LOAD_FAILED
                        }
                        .to_owned(),
                        true,
                    )
                })
        });
        let weak = editor.downgrade();
        cx.spawn(async move |_, cx| {
            let result = task.await;
            let _ = weak.update(cx, |editor, cx| match result {
                Ok(Ok((mappings, changed))) => editor.set_mappings(mappings, changed, cx),
                Ok(Err((error, list_failed))) => editor.set_error(error, list_failed, cx),
                Err(_) => editor.set_error(labels::CACHE_WRITE_FAILED.to_owned(), true, cx),
            });
        })
        .detach();
    }

    pub(crate) fn ask_sonya(&mut self, text: String, cx: &mut Context<Self>) {
        if let Some(bar) = &self.sonya_bar {
            bar.update(cx, |bar, cx| bar.ask(text, cx));
        }
    }

    pub(crate) fn current_tab(&self) -> ProjectTab {
        self.tab
    }

    pub(crate) fn open_tab(&mut self, tab: ProjectTab, cx: &mut Context<Self>) {
        if self.user.is_none() && tab.view().is_some() {
            self.pending_tab = Some(tab);
            self.refresh_user(cx);
        } else {
            self.select_tab(tab, cx);
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        for canvas in &self.canvases {
            canvas.update(cx, |canvas, cx| canvas.refresh(cx));
        }
        self.refresh_user(cx);
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let requests = self.domains.requests.clone();
        let project_id = self.project_id.0.clone();
        let task = self.domains.runtime.spawn(async move {
            let tasks = dispatch_list_project_tasks(
                &requests,
                ListProjectTasksInput {
                    project_id: project_id.clone(),
                },
            )
            .await
            .map(|output| output.tasks);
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
            Ok::<_, ()>((project, rows, tasks))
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
                    Ok(Ok((project, rows, tasks))) => {
                        match tasks {
                            Ok(tasks) => {
                                view.tasks = Some(tasks);
                                view.tasks_failed = false;
                            }
                            Err(_) => view.tasks_failed = true,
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
                    _ => view.failed = true,
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_user(&mut self, cx: &mut Context<Self>) {
        self.user_generation = self.user_generation.wrapping_add(1);
        let generation = self.user_generation;
        let requests = self.domains.requests.clone();
        let task = self
            .domains
            .runtime
            .spawn(async move { dispatch_get_user_state(&requests, GetUserStateInput {}).await });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.user_generation != generation {
                    return;
                }
                match result {
                    Ok(Ok(output)) => {
                        let provider = output.state.first_touch.selected_provider.clone();
                        view.user = Some(output.state);
                        view.user_failed = false;
                        if provider != view.manage_provider {
                            if let Some(provider) = provider {
                                view.bind_manage_provider(provider, cx);
                            } else {
                                view.manage_generation = view.manage_generation.wrapping_add(1);
                                view.manage_provider = None;
                                if let Some(bar) = &view.sonya_bar {
                                    bar.update(cx, |bar, cx| bar.bind(None, cx));
                                }
                                view.manage_chat = None;
                                view.manage_loading = false;
                                view.manage_failed = false;
                            }
                        }
                        if let Some(tab) = view.pending_tab.take() {
                            view.select_tab(tab, cx);
                        }
                    }
                    _ => view.user_failed = true,
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn select_tab(&mut self, tab: ProjectTab, cx: &mut Context<Self>) {
        if let Some(key) = tab.view() {
            let Some(user) = &self.user else { return };
            if !user.unlocked_views.contains(&key) {
                return;
            }
            if !user.visited_views.contains(&key) {
                let service = self.domains.user.clone();
                let task = self.domains.runtime.spawn(async move {
                    service
                        .mark_view_visited(MarkViewVisitedInput { view: key })
                        .await
                });
                cx.spawn(async move |weak, cx| {
                    if matches!(task.await, Ok(Ok(_))) {
                        let _ = weak.update(cx, |view, cx| view.refresh_user(cx));
                    }
                })
                .detach();
            }
        }
        self.tab = tab;
        cx.notify();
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
    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let context = CommandContext::Project(self.project_id.clone());
        div()
            .flex()
            .items_center()
            .gap_3()
            .child(
                Button::new("project-dashboard")
                    .label(labels::DASHBOARD)
                    .ghost()
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ProjectViewEvent::Dashboard))),
            )
            .child(labels::YACH)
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
            )
    }

    fn tabs(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut tabs = div()
            .flex()
            .gap_3()
            .border_b_1()
            .border_color(cx.theme().border);
        for (id, label, tab) in [
            ("now", labels::NOW, ProjectTab::Now),
            ("flows", labels::FLOWS, ProjectTab::Flows),
            ("river", labels::RIVER, ProjectTab::River),
            ("context", labels::CONTEXT, ProjectTab::Context),
            ("terrain", labels::TERRAIN, ProjectTab::Terrain),
            ("manage", labels::MANAGE, ProjectTab::Manage),
        ] {
            let key = tab.view();
            let enabled = key.is_none_or(|key| {
                self.user
                    .as_ref()
                    .is_some_and(|user| user.unlocked_views.contains(&key))
            });
            let is_new = key.is_some_and(|key| {
                self.user
                    .as_ref()
                    .is_some_and(|user| user.unlocked_views.contains(&key) && !user.visited_views.contains(&key))
            });
            let mut item = div().flex().items_center().gap_1().child(
                Button::new(id)
                    .label(label)
                    .ghost()
                    .disabled(!enabled)
                    .on_click(cx.listener(move |view, _, _, cx| view.select_tab(tab, cx))),
            );
            if !enabled {
                item = item.child(Icon::default().data(LOCK_ICON));
            }
            if is_new {
                item = item.child(div().size(px(6.0)).rounded_full().bg(cx.theme().primary));
            }
            if self.tab == tab {
                item = item.border_b_1().border_color(cx.theme().primary);
            }
            tabs = tabs.child(item);
        }
        let project_id = self.project_id.clone();
        tabs = tabs.child(div().flex_1()).child(
            Button::new("project-show-everything")
                .label(labels::SHOW_EVERYTHING)
                .ghost()
                .on_click(
                    cx.listener(move |_, _, _, cx| cx.emit(ProjectViewEvent::ShowEverything(project_id.clone()))),
                ),
        );
        tabs
    }

    fn flows_body(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut filters = div().flex().gap_3();
        for (id, label, filter) in [
            ("all", labels::FILTER_ALL, FlowsFilter::All),
            ("needs-me", labels::FILTER_NEEDS_ME, FlowsFilter::NeedsMe),
            ("running", labels::FILTER_RUNNING, FlowsFilter::Running),
            ("landed", labels::FILTER_LANDED, FlowsFilter::Landed),
            ("tasks", labels::FILTER_TASKS, FlowsFilter::Tasks),
        ] {
            let mut button = Button::new(id)
                .label(label)
                .ghost()
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.filter = filter;
                    cx.notify();
                }));
            if self.filter == filter {
                button = button.primary();
            }
            filters = filters.child(button);
        }
        let mut body = div()
            .id("project-tickets-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_3()
            .child(filters)
            .child(theme::ticket_heading(labels::TICKETS));
        if self.failed {
            body = body.child(labels::FAILED);
        } else if let Some(rows) = &self.rows {
            if !rows.iter().any(|row| self.filter.matches_ticket(&row.view)) {
                body = body.child(if rows.is_empty() {
                    labels::EMPTY
                } else {
                    labels::NO_MATCHES
                });
            }
            for id in &self.order {
                let Some(row) = rows.iter().find(|row| row.view.ticket.id == *id) else {
                    continue;
                };
                if !self.filter.matches_ticket(&row.view) {
                    continue;
                }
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
        body = body.child(theme::ticket_heading(labels::TASKS));
        if self.tasks_failed {
            body = body.child(labels::TASKS_FAILED);
        } else if let Some(tasks) = &self.tasks {
            if !tasks.iter().any(|task| self.filter.matches_task(task)) {
                body = body.child(labels::NO_TASKS);
            }
            for task in tasks.iter().filter(|task| self.filter.matches_task(task)) {
                body = body.child(task_row(task));
            }
        } else {
            body = body.child(labels::LOADING);
        }
        body
    }

    fn selected_body(&self, body: AnyElement, cx: &mut Context<Self>) -> AnyElement {
        match self.tab {
            ProjectTab::Flows => body,
            ProjectTab::Now | ProjectTab::River | ProjectTab::Context | ProjectTab::Terrain => {
                let index = match self.tab {
                    ProjectTab::Now => 0,
                    ProjectTab::River => 1,
                    ProjectTab::Context => 2,
                    _ => 3,
                };
                let mut panel = div()
                    .id("project-canvas-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(self.canvases[index].clone());
                if let Some(rows) = &self.rows
                    && rows.len() == 1
                    && rows[0].location.is_some()
                    && let Some(control) = self.controls.get(&rows[0].view.ticket.id)
                {
                    panel = panel.child(control.clone());
                }
                panel.into_any_element()
            }
            ProjectTab::Manage => {
                let panel = div().flex_1().min_h_0();
                let panel = if let Some(chat) = &self.manage_chat {
                    panel.child(chat.clone())
                } else if self.manage_loading {
                    panel.child(labels::MANAGE_LOADING)
                } else if self.user_failed {
                    panel.child(labels::USER_LOAD_FAILED)
                } else if self.user.is_none() {
                    panel.child(labels::MANAGE_LOADING)
                } else if self.manage_failed {
                    panel.child(labels::MANAGE_FAILED).child(
                        Button::new("retry-project-sonya")
                            .label(labels::MANAGE_RETRY)
                            .on_click(cx.listener(|view, _, _, cx| {
                                if let Some(provider) = view.manage_provider.clone() {
                                    view.bind_manage_provider(provider, cx);
                                }
                            })),
                    )
                } else {
                    panel.child(labels::MANAGE_PROVIDER_REQUIRED)
                };
                panel.into_any_element()
            }
        }
    }
}

impl Render for ProjectView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let toolbar = self.toolbar(cx);
        let tabs = self.tabs(cx);
        let body = self.flows_body(cx).into_any_element();
        let selected = self.selected_body(body, cx);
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
            .child(selected)
            .children(self.sonya_bar.clone())
    }
}

/// User-confirmed cache editor actions; the host owns persistence.
#[derive(Clone)]
pub(super) enum CacheEditorEvent {
    Save {
        label: String,
        source: String,
        destination: String,
        mode: CacheMode,
    },
    Remove {
        id: String,
    },
    Refresh,
}

/// Retained dialog body for explicitly declared project cache mappings.
pub(super) struct CacheEditor {
    label: Entity<InputState>,
    source: Entity<InputState>,
    destination: Entity<InputState>,
    mode: Option<CacheMode>,
    mappings: Vec<CacheMapping>,
    loading: bool,
    busy: bool,
    error: Option<String>,
    loaded: bool,
    saved: bool,
    _inputs: Vec<Subscription>,
}

impl EventEmitter<CacheEditorEvent> for CacheEditor {}

impl CacheEditor {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let label = cx.new(|cx| InputState::new(window, cx));
        let source = cx.new(|cx| InputState::new(window, cx));
        let destination = cx.new(|cx| InputState::new(window, cx));
        let inputs = [&label, &source, &destination]
            .into_iter()
            .map(|input| {
                cx.subscribe(input, |editor: &mut Self, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        editor.error = None;
                        cx.notify();
                    }
                })
            })
            .collect();
        Self {
            label,
            source,
            destination,
            mode: None,
            mappings: Vec::new(),
            loading: true,
            busy: false,
            error: None,
            loaded: false,
            saved: false,
            _inputs: inputs,
        }
    }

    /// Replace the displayed authoritative list without changing the draft.
    pub(super) fn set_mappings(&mut self, mappings: Vec<CacheMapping>, changed: bool, cx: &mut Context<Self>) {
        self.mappings = mappings;
        self.loading = false;
        self.busy = false;
        self.error = None;
        self.loaded = true;
        self.saved = changed;
        cx.notify();
    }

    /// Show a host-provided failure while retaining all entered values.
    pub(super) fn set_error(&mut self, error: String, list_failed: bool, cx: &mut Context<Self>) {
        self.loading = false;
        self.busy = false;
        self.error = Some(error);
        if list_failed {
            self.loaded = false;
        }
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.loading || !self.loaded {
            return;
        }
        let label = self.label.read(cx).value().to_string();
        let source = self.source.read(cx).value().to_string();
        let destination = self.destination.read(cx).value().to_string();
        let Some(mode) = self.mode else {
            self.error = Some(labels::CACHE_MODE_REQUIRED.to_owned());
            cx.notify();
            return;
        };
        if label.trim().is_empty() || source.trim().is_empty() || destination.trim().is_empty() {
            self.error = Some(labels::CACHE_FIELDS_REQUIRED.to_owned());
            cx.notify();
            return;
        }
        self.busy = true;
        self.error = None;
        self.saved = false;
        cx.emit(CacheEditorEvent::Save {
            label,
            source,
            destination,
            mode,
        });
        cx.notify();
    }
}

impl Render for CacheEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let disabled = self.loading || self.busy || !self.loaded;
        let mut body = div().flex().flex_col().gap_3();
        if self.loading {
            body = body.child(labels::CACHE_LOADING);
        } else if self.busy {
            body = body.child(labels::CACHE_PENDING);
        } else if self.loaded && self.mappings.is_empty() && self.error.is_none() {
            body = body.child(labels::CACHE_EMPTY);
        }
        for (index, mapping) in self.mappings.iter().enumerate() {
            let id = mapping.id.clone();
            let mode = match mapping.mode {
                CacheMode::Link => labels::CACHE_LINK,
                CacheMode::Copy => labels::CACHE_COPY,
            };
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(mapping.label.clone())
                    .child(mapping.source.clone())
                    .child(mapping.destination.clone())
                    .child(mode)
                    .child(
                        Button::new(("cache-remove", index))
                            .label(labels::CACHE_REMOVE)
                            .disabled(disabled)
                            .on_click(cx.listener(move |editor, _, _, cx| {
                                if !editor.busy && !editor.loading {
                                    editor.busy = true;
                                    editor.error = None;
                                    editor.saved = false;
                                    cx.emit(CacheEditorEvent::Remove { id: id.clone() });
                                    cx.notify();
                                }
                            })),
                    ),
            );
        }
        body = body
            .child(labels::CACHE_LABEL)
            .child(Input::new(&self.label).disabled(disabled))
            .child(labels::CACHE_SOURCE)
            .child(Input::new(&self.source).disabled(disabled))
            .child(labels::CACHE_DESTINATION)
            .child(Input::new(&self.destination).disabled(disabled))
            .child(labels::CACHE_CHOOSE_MODE);
        for (id, label, mode) in [
            ("cache-link", labels::CACHE_LINK, CacheMode::Link),
            ("cache-copy", labels::CACHE_COPY, CacheMode::Copy),
        ] {
            let mut button = Button::new(id)
                .label(label)
                .disabled(disabled)
                .on_click(cx.listener(move |editor, _, _, cx| {
                    editor.mode = Some(mode);
                    editor.error = None;
                    cx.notify();
                }));
            if self.mode == Some(mode) {
                button = button.primary();
            }
            body = body.child(button);
        }
        if let Some(error) = &self.error {
            body = body.child(error.clone());
            body = body.child(
                Button::new("cache-retry")
                    .label(labels::CACHE_RETRY)
                    .disabled(self.busy)
                    .on_click(cx.listener(|editor, _, _, cx| {
                        editor.loading = true;
                        editor.error = None;
                        cx.emit(CacheEditorEvent::Refresh);
                        cx.notify();
                    })),
            );
        } else if self.saved {
            body = body.child(labels::CACHE_SAVED);
        }
        body.child(
            Button::new("cache-save")
                .label(labels::CACHE_SAVE)
                .disabled(disabled)
                .on_click(cx.listener(|editor, _, _, cx| editor.save(cx))),
        )
        .child(
            Button::new("cache-close")
                .label(labels::CACHE_CLOSE)
                .disabled(self.busy)
                .on_click(|_, window, cx| window.close_dialog(cx)),
        )
    }
}
