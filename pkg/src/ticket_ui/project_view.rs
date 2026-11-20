use std::{collections::HashMap, rc::Rc, sync::Arc};

use aves::machine::MachineStatus;
use corv::SessionLaunchConfig;
use gpui::{
    AnyElement, AsyncWindowContext, Context, ElementId, Entity, EventEmitter, FocusHandle, InteractiveElement as _,
    IntoElement, KeyDownEvent, ParentElement as _, Render, Styled as _, Subscription, Task, Window, div, prelude::*,
    px,
};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Selectable as _, button::ButtonVariants as _};

use super::flows_tab::{FlowsFilter, task_row};
use super::machine_row::{self, RepoFacts};
use super::page::Tab as TicketTab;
use super::project_canvas::{ProjectCanvas, ProjectCanvasEvent};
use super::sonya_bar::SonyaBar;
use super::strip::OpenTicket;
use super::{ContinueIn, WorkLocation, frame, row_strip};
use crate::application_runtime::Workspace;
use crate::application_ui::{
    commands::{self, CommandContext},
    components::{Button, Icon, Input, InputEvent, InputState, WindowExt as _},
    labels::project_view as labels,
    shell::services::{DomainServices, EmbeddedChatInputs},
    theme,
};
use crate::canvas_ui::{CanvasHost, CanvasView};
use crate::chat_ui::ChatPage;
use crate::enclave::RootStatus;
use crate::project::caches::{CacheMapping, CacheMode};
use crate::project::canvas::{CanvasSelection, CanvasSelectionKind, CanvasSession, CanvasSurface};
use crate::project::{
    AddProjectCacheInput, CanvasTab, EnsureMode, EnsureSonyaScopeSessionInput, ExecutionDisposition,
    ListExecutionRecordsInput, ListProjectCachesInput, OpenExecutionRecordInput, Project, ProjectExecutionRecord,
    ProjectTaskView, RecordColumns, RemoveProjectCacheInput, ScriptSurface, SonyaScope,
    dispatch_ensure_sonya_scope_session, dispatch_list_execution_records, dispatch_open_execution_record,
};
use crate::ticket::{ProjectId, TicketDetail, TicketId, TicketReadView};
use crate::user::{GetUserStateInput, MarkViewVisitedInput, UserState, ViewKey, dispatch_get_user_state};
use crate::workshop_ui::{ProjectEntry, ProjectEntryEvent, RefinedContext};

#[path = "project_body.rs"]
mod project_body;
#[path = "project_view/shared_stories.rs"]
mod shared_stories;

struct ArchivedCanvasHost;

impl CanvasHost for ArchivedCanvasHost {
    fn live_session(&self, _: &CanvasSession, _: &mut Window, _: &mut gpui::App) -> Option<AnyElement> {
        None
    }
}

enum RecordsView {
    Loading,
    Failed,
    List(Vec<ProjectExecutionRecord>),
    Opening(Vec<ProjectExecutionRecord>),
    Open(Vec<ProjectExecutionRecord>, RecordColumns, Option<Box<ArchivedRecord>>),
    OpenFailed(Vec<ProjectExecutionRecord>, String),
}

struct ArchivedRecord {
    detail: TicketDetail,
    selected: CanvasSelection,
    tab: TicketTab,
    canvas: Entity<CanvasView>,
    capture_unavailable: bool,
}

const LOCK_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="5" y="11" width="14" height="10" rx="2"/><path d="M8 11V7a4 4 0 0 1 8 0v4"/></svg>"#;

pub(crate) enum ProjectViewEvent {
    Dashboard,
    Commands,
    OpenTicket(TicketId),
    ExecuteCommand(&'static str, CommandContext),
    ShowEverything(ProjectId),
    OpenWorkshop { room: Option<crate::user::WorkshopRoom> },
    CallWorkshopResearcher { room: crate::user::WorkshopRoom },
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

pub(super) struct ProjectRow {
    pub(super) view: TicketReadView,
    pub(super) location: Option<WorkLocation>,
    pub(super) detail: Option<TicketDetail>,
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
    pub(super) project_id: ProjectId,
    pub(super) domains: DomainServices,
    pub(super) window: AsyncWindowContext,
    pub(super) project: Option<Project>,
    pub(super) rows: Option<Vec<ProjectRow>>,
    pub(super) tasks: Option<Vec<ProjectTaskView>>,
    pub(super) tasks_failed: bool,
    records: Option<RecordsView>,
    records_generation: u64,
    records_unavailable_peers: Vec<aves::auth::MachineIssuerId>,
    records_truncated: bool,
    shared_stories: shared_stories::State,
    pub(super) sharing: Entity<super::project_terrain::sharing::View>,
    pub(super) machine: Option<MachineStatus>,
    pub(super) root: Option<RootStatus>,
    pub(super) certification: machine_row::CertificationFacts,
    pub(super) repo: Option<RepoFacts>,
    pub(super) terrain_details: bool,
    manage_details: bool,
    filter: FlowsFilter,
    pub(super) order: Vec<TicketId>,
    pub(super) controls: HashMap<TicketId, Entity<ContinueIn>>,
    pub(super) focus: HashMap<TicketId, FocusHandle>,
    pub(super) generation: u64,
    pub(super) failed: bool,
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
    pub(super) canvases: [Entity<ProjectCanvas>; 3],
    _canvas_events: Vec<Subscription>,
    cache_editor: Option<Entity<CacheEditor>>,
    cache_events: Option<Subscription>,
    workshop_entry: Entity<ProjectEntry>,
    refined_context: Entity<RefinedContext>,
    _workshop_entry_events: Subscription,
    _watch: Task<()>,
    _sharing_watch: Task<()>,
}

impl EventEmitter<ProjectViewEvent> for ProjectView {}

impl ProjectView {
    pub(super) fn refresh_sharing(&mut self, cx: &mut Context<Self>) {
        self.sharing.update(cx, |sharing, cx| sharing.refresh(cx));
    }

    pub(super) fn member_machine_badges(&self, cx: &mut Context<Self>) -> Vec<(String, bool)> {
        self.sharing.read(cx).member_machine_badges()
    }

    pub(crate) fn new(
        project_id: ProjectId,
        domains: DomainServices,
        chat_inputs: Option<EmbeddedChatInputs>,
        provider: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut updates = domains.generation();
        let mut sharing_events = domains.subscribe();
        let watched_project = project_id.0.clone();
        let sharing_watch = cx.spawn(async move |weak, cx| {
            loop {
                let refresh = match sharing_events.recv().await {
                    Ok(crate::utils::events::YachBroadcast::Project(
                        crate::project::ProjectBroadcast::ProjectChanged { project_id },
                    )) => project_id == watched_project,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => true,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    Ok(_) => false,
                };
                if refresh
                    && weak
                        .update(cx, |view: &mut Self, cx| view.refresh_shared_stories_if_visible(cx))
                        .is_err()
                {
                    break;
                }
            }
        });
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
        let canvases = [CanvasTab::Now, CanvasTab::River, CanvasTab::Context].map(|tab| {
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
        let workshop_entry = cx.new(|cx| ProjectEntry::new(project_id.0.clone(), domains.clone(), cx));
        let refined_context = cx.new(|cx| RefinedContext::new(project_id.0.clone(), domains.clone(), cx));
        let sharing =
            cx.new(|cx| super::project_terrain::sharing::View::new(project_id.clone(), domains.clone(), window, cx));
        let workshop_entry_events = cx.subscribe(&workshop_entry, |_, _, event, cx| match event {
            ProjectEntryEvent::CallResearcher { room } => {
                cx.emit(ProjectViewEvent::CallWorkshopResearcher { room: *room })
            }
        });
        let mut view = Self {
            project_id,
            domains,
            window: window.to_async(cx),
            project: None,
            rows: None,
            tasks: None,
            tasks_failed: false,
            records: None,
            records_generation: 0,
            records_unavailable_peers: Vec::new(),
            records_truncated: false,
            shared_stories: shared_stories::State::default(),
            sharing,
            machine: None,
            root: None,
            certification: machine_row::CertificationFacts::default(),
            repo: None,
            terrain_details: false,
            manage_details: false,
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
            workshop_entry,
            refined_context,
            _workshop_entry_events: workshop_entry_events,
            _watch: watch,
            _sharing_watch: sharing_watch,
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
        let project_id = self.project_id.clone();
        let task = domains.runtime.spawn(async move {
            dispatch_ensure_sonya_scope_session(
                &requests,
                EnsureSonyaScopeSessionInput {
                    scope: SonyaScope::Project { project_id },
                    mode: EnsureMode::Launch,
                    provider,
                    tooling: SessionLaunchConfig::default(),
                },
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
                    Ok(Ok(output)) => {
                        let id = output.session_id;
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
            domains
                .project
                .list_project_caches(ListProjectCachesInput { project_id })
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
        self.records = None;
        self.records_generation = self.records_generation.wrapping_add(1);
        if self.user.is_none() && tab.view().is_some() {
            self.pending_tab = Some(tab);
            self.refresh_user(cx);
        } else {
            self.select_tab(tab, cx);
        }
    }

    /// Open execution records without changing or starting a ticket.
    pub(crate) fn open_records(&mut self, cx: &mut Context<Self>) {
        self.load_shared_stories(cx);
        self.records_generation = self.records_generation.wrapping_add(1);
        let generation = self.records_generation;
        self.records = Some(RecordsView::Loading);
        let requests = self.domains.requests.clone();
        let project_id = self.project_id.0.clone();
        let task = self.domains.runtime.spawn(async move {
            dispatch_list_execution_records(&requests, ListExecutionRecordsInput { project_id }).await
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.records_generation != generation {
                    return;
                }
                view.records = Some(match result {
                    Ok(Ok(output)) => {
                        view.records_unavailable_peers = output.unavailable_peers;
                        view.records_truncated = output.truncated;
                        RecordsView::List(output.records)
                    }
                    _ => RecordsView::Failed,
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn open_record(&mut self, record: ProjectExecutionRecord, cx: &mut Context<Self>) {
        let Some(RecordsView::List(records)) = self.records.take() else {
            return;
        };
        self.records_generation = self.records_generation.wrapping_add(1);
        let generation = self.records_generation;
        self.records = Some(RecordsView::Opening(records.clone()));
        let requests = self.domains.requests.clone();
        let project_id = self.project_id.0.clone();
        let task = self.domains.runtime.spawn(async move {
            dispatch_open_execution_record(
                &requests,
                OpenExecutionRecordInput {
                    project_id,
                    flow_id: record.flow_id,
                    execution_id: record.execution_id,
                },
            )
            .await
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.records_generation != generation {
                    return;
                }
                view.records = Some(match result {
                    Ok(Ok(output)) => {
                        let archived = output.detail.and_then(|detail| {
                            let stage = output
                                .columns
                                .columns
                                .get("stage_number")?
                                .first()?
                                .as_ref()?
                                .parse::<usize>()
                                .ok()?;
                            let selected = CanvasSelection {
                                stage_number: stage,
                                kind: CanvasSelectionKind::Flow,
                            };
                            let script = super::canvas_host::script(
                                &detail,
                                Some(&selected),
                                TicketTab::Flows,
                                CanvasSurface::Page,
                            );
                            let capture_unavailable = script.is_err();
                            let builtins = detail.canvas_builtins(CanvasSurface::Page, 0.0, Some(selected.clone()));
                            let canvas = cx.new(|_| {
                                CanvasView::new(
                                    script.ok().flatten(),
                                    builtins,
                                    Workspace::Ticket,
                                    CommandContext::None,
                                    Rc::new(ArchivedCanvasHost),
                                )
                                .read_only()
                            });
                            Some(Box::new(ArchivedRecord {
                                detail,
                                selected,
                                tab: TicketTab::Flows,
                                canvas,
                                capture_unavailable,
                            }))
                        });
                        RecordsView::Open(records, output.columns, archived)
                    }
                    Ok(Err(error)) => RecordsView::OpenFailed(records, error.to_string()),
                    Err(_) => RecordsView::OpenFailed(records, labels::RECORDS_OPEN_FAILED.to_owned()),
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn select_archived(&mut self, selected: CanvasSelection, cx: &mut Context<Self>) {
        if let Some(RecordsView::Open(_, _, Some(archived))) = &mut self.records {
            archived.selected = selected;
            Self::sync_archived(archived, cx);
        }
    }

    fn select_archived_tab(&mut self, tab: TicketTab, cx: &mut Context<Self>) {
        if let Some(RecordsView::Open(_, _, Some(archived))) = &mut self.records {
            archived.tab = tab;
            Self::sync_archived(archived, cx);
        }
    }

    fn sync_archived(archived: &mut ArchivedRecord, cx: &mut Context<Self>) {
        let selected = Some(archived.selected.clone());
        let script = super::canvas_host::script(&archived.detail, selected.as_ref(), archived.tab, CanvasSurface::Page);
        archived.capture_unavailable = script.is_err();
        let builtins = archived
            .detail
            .canvas_builtins(CanvasSurface::Page, 0.0, selected);
        archived.canvas.update(cx, |canvas, cx| {
            canvas.update(
                script.ok().flatten(),
                builtins,
                Workspace::Ticket,
                CommandContext::None,
                cx,
            )
        });
        cx.notify();
    }

    pub(super) fn refresh_user(&mut self, cx: &mut Context<Self>) {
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
        self.records = None;
        self.records_generation = self.records_generation.wrapping_add(1);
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
        let name = self
            .project
            .as_ref()
            .map(|project| project.name.clone())
            .unwrap_or_else(|| labels::YACH.to_string());
        div()
            .w_full()
            .flex()
            .items_center()
            .gap_3()
            .child(
                Button::new("project-dashboard")
                    .label(labels::DASHBOARD)
                    .link()
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ProjectViewEvent::Dashboard))),
            )
            .child(div().h_6().border_l_1().border_color(cx.theme().border))
            .child(theme::page_heading(name.clone()))
            .child(labels::PROJECTS)
            .child(name)
            .child(div().flex_1())
            .child(
                Button::new("project-workshop")
                    .label(labels::WORKSHOP)
                    .disabled(
                        !self
                            .user
                            .as_ref()
                            .is_some_and(crate::user::UserState::workshop_visible),
                    )
                    .when(
                        !self
                            .user
                            .as_ref()
                            .is_some_and(crate::user::UserState::workshop_visible),
                        |button| button.tooltip(crate::application_ui::labels::workshop::WORKSHOP_LOCKED),
                    )
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ProjectViewEvent::OpenWorkshop { room: None }))),
            )
            .child(
                Button::new("project-just-do-it")
                    .icon(frame::play_icon())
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
            .flex_wrap()
            .min_w_0()
            .items_center()
            .gap_3();
        for (id, label, tab, icon) in [
            ("now", labels::NOW, ProjectTab::Now, frame::TabIcon::Now),
            ("flows", labels::FLOWS, ProjectTab::Flows, frame::TabIcon::Flows),
            ("river", labels::RIVER, ProjectTab::River, frame::TabIcon::River),
            ("context", labels::CONTEXT, ProjectTab::Context, frame::TabIcon::Context),
            ("terrain", labels::TERRAIN, ProjectTab::Terrain, frame::TabIcon::Terrain),
            ("manage", labels::MANAGE, ProjectTab::Manage, frame::TabIcon::Manage),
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
            let mut item = div()
                .flex()
                .items_center()
                .gap_1()
                .pb_2()
                .child(frame::tab_icon(icon, enabled, cx))
                .child(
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
                item = item.border_b_2().border_color(cx.theme().primary);
            }
            tabs = tabs.child(item);
        }
        let project_id = self.project_id.clone();
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_3()
            .child(tabs)
            .child(
                Button::new("project-show-everything")
                    .label(labels::SHOW_EVERYTHING)
                    .ghost()
                    .on_click(
                        cx.listener(move |_, _, _, cx| cx.emit(ProjectViewEvent::ShowEverything(project_id.clone()))),
                    ),
            )
    }

    fn flows_body(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut filters = div().flex().flex_wrap().gap_3();
        for (id, label, filter) in [
            ("all", labels::FILTER_ALL, FlowsFilter::All),
            ("needs-me", labels::FILTER_NEEDS_ME, FlowsFilter::NeedsMe),
            ("running", labels::FILTER_RUNNING, FlowsFilter::Running),
            ("landed", labels::FILTER_LANDED, FlowsFilter::Landed),
            ("tasks", labels::FILTER_TASKS, FlowsFilter::Tasks),
        ] {
            let button = Button::new(id)
                .label(label)
                .ghost()
                .selected(self.filter == filter)
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.filter = filter;
                    cx.notify();
                }));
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
                let mut dots = div()
                    .w(px(8.0))
                    .h(px(14.0))
                    .flex()
                    .flex_col()
                    .justify_between();
                for _ in 0..3 {
                    let dot = || {
                        div()
                            .size(px(2.0))
                            .rounded_full()
                            .bg(cx.theme().muted_foreground)
                    };
                    dots = dots.child(div().flex().justify_between().child(dot()).child(dot()));
                }
                let mut grip = Button::new(ElementId::NamedChild(
                    Arc::new(id.0.clone().into()),
                    "project-grip".into(),
                ))
                .ghost()
                .accessibility_label(labels::REORDER)
                .w(px(8.0))
                .h(px(14.0))
                .p_0()
                .child(dots)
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
                    .flex_shrink_0()
                    .on_drag(drag, |drag, _, _, cx| {
                        cx.new(|_| TicketDrag {
                            id: drag.id.clone(),
                            title: drag.title.clone(),
                        })
                    })
                    .child(grip);
                let strip = row_strip(&row.view, open.clone());
                let mut line = div()
                    .id(ElementId::NamedChild(
                        Arc::new(id.0.clone().into()),
                        "project-row".into(),
                    ))
                    .flex()
                    .items_center()
                    .gap(px(14.0))
                    .py(px(10.0))
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .on_drop(cx.listener(move |view, drag: &TicketDrag, _, cx| view.move_before(&drag.id, &target, cx)))
                    .child(grip)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(14.0))
                            .child(
                                div()
                                    .w(px(230.0))
                                    .max_w_full()
                                    .min_w_0()
                                    .child(row.view.ticket.title.clone()),
                            )
                            .child(
                                div()
                                    .id(ElementId::NamedChild(
                                        Arc::new(id.0.clone().into()),
                                        "project-strip".into(),
                                    ))
                                    .min_w_0()
                                    .max_w_full()
                                    .overflow_x_scroll()
                                    .child(strip),
                            )
                            .child(
                                div()
                                    .flex_auto()
                                    .w(px(260.0))
                                    .min_w_0()
                                    .max_w_full()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_right()
                                            .text_size(px(12.0))
                                            .text_color(cx.theme().muted_foreground)
                                            .child(row.view.current_fact.text.clone()),
                                    )
                                    .child(
                                        Button::new(ElementId::NamedChild(
                                            Arc::new(id.0.clone().into()),
                                            "project-ticket".into(),
                                        ))
                                        .label(crate::application_ui::labels::dashboard::OPEN_TICKET)
                                        .ghost()
                                        .on_click(move |_, window, cx| open(window, cx)),
                                    ),
                            ),
                    );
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
        self.workshop_entry.update(cx, |entry, cx| {
            entry.set_context(
                self.project
                    .as_ref()
                    .map(|project| project.name.clone())
                    .unwrap_or_default(),
                self.user.clone(),
                cx,
            );
            entry.set_compact_empty(self.tab == ProjectTab::Flows, cx);
        });
        body.child(
            div()
                .max_w(px(360.0))
                .pt_3()
                .child(self.workshop_entry.clone()),
        )
    }

    fn records_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut body = div()
            .id("project-records-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_3()
            .child(theme::ticket_heading(labels::RECORDS_TITLE));
        let Some(state) = &self.records else {
            return body.into_any_element();
        };
        match state {
            RecordsView::Loading => body = body.child(labels::RECORDS_LOADING),
            RecordsView::Failed => body = body.child(labels::RECORDS_FAILED),
            RecordsView::List(records) => {
                if records.is_empty() && self.records_unavailable_peers.is_empty() && !self.records_truncated {
                    body = body.child(labels::RECORDS_EMPTY);
                }
                for peer in &self.records_unavailable_peers {
                    body = body.child(
                        div()
                            .child(labels::RECORDS_UNAVAILABLE_PEER)
                            .child(peer.to_string()),
                    );
                }
                if self.records_truncated {
                    body = body.child(labels::RECORDS_TRUNCATED);
                }
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .ok()
                    .and_then(|value| i64::try_from(value.as_secs()).ok());
                for (index, record) in records.iter().enumerate() {
                    let expired = record
                        .retention_deadline
                        .zip(now)
                        .is_some_and(|(deadline, now)| now >= deadline);
                    let status = if expired {
                        labels::RECORDS_EXPIRED
                    } else if !record.complete {
                        labels::RECORDS_INCOMPLETE
                    } else {
                        match record.disposition {
                            Some(ExecutionDisposition::Accepted) => labels::RECORDS_ACCEPTED,
                            Some(ExecutionDisposition::Discarded) => labels::RECORDS_DISCARDED,
                            None => labels::RECORDS_UNDECIDED,
                        }
                    };
                    let association = record
                        .ticket_id
                        .as_deref()
                        .map(|id| labels::record_ticket(id, record.stage_number));
                    let machine = record
                        .executor
                        .as_ref()
                        .map(|executor| executor.to_string());
                    let record = record.clone();
                    body = body.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                Button::new(("open-execution-record", index))
                                    .label(record.execution_id.to_string())
                                    .ghost()
                                    .disabled(expired || !record.complete)
                                    .on_click(cx.listener(move |view, _, _, cx| view.open_record(record.clone(), cx))),
                            )
                            .child(status)
                            .children(association)
                            .when_some(machine, |row, machine| {
                                row.child(labels::RECORDS_REMOTE_MACHINE).child(machine)
                            }),
                    );
                }
            }
            RecordsView::Opening(_) => body = body.child(labels::RECORDS_OPENING),
            RecordsView::Open(_, columns, canvas) => {
                body = body.child(labels::RECORDS_READ_ONLY);
                if let Some(archived) = canvas {
                    body = body
                        .child(theme::page_heading(archived.detail.view.ticket.title.clone()))
                        .child(archived.canvas.clone());
                } else {
                    body = body.child(if columns.schema_version.as_deref() == Some("5") {
                        labels::RECORDS_RAW_OLDER
                    } else {
                        labels::RECORDS_RAW_INCOMPLETE
                    });
                    for (name, values) in &columns.columns {
                        let mut row = div().flex().flex_col().gap_1().child(name.clone());
                        if let Some(error) = columns.column_errors.get(name) {
                            row = row.child(error.clone());
                        } else {
                            for value in values {
                                row = row.child(
                                    value
                                        .clone()
                                        .unwrap_or_else(|| labels::RECORDS_NULL.to_owned()),
                                );
                            }
                        }
                        body = body.child(row);
                    }
                }
            }
            RecordsView::OpenFailed(_, error) => body = body.child(labels::RECORDS_OPEN_FAILED).child(error.clone()),
        }
        body = body.child(self.shared_stories_body(cx));
        let in_record = matches!(
            state,
            RecordsView::Opening(_) | RecordsView::Open(_, _, _) | RecordsView::OpenFailed(_, _)
        );
        body = body.child(
            Button::new("records-back")
                .label(if in_record {
                    labels::RECORDS_LIST
                } else {
                    labels::RECORDS_BACK
                })
                .ghost()
                .on_click(cx.listener(|view, _, _, cx| {
                    view.records_generation = view.records_generation.wrapping_add(1);
                    view.records = match view.records.take() {
                        Some(
                            RecordsView::Opening(records)
                            | RecordsView::Open(records, _, _)
                            | RecordsView::OpenFailed(records, _),
                        ) => Some(RecordsView::List(records)),
                        _ => None,
                    };
                    view.back_to_shared_stories();
                    cx.notify();
                })),
        );
        body.into_any_element()
    }

    fn archived_frame(&self, archived: &ArchivedRecord, cx: &mut Context<Self>) -> AnyElement {
        use crate::application_ui::labels::tickets_ui as ticket_labels;
        let ticket = &archived.detail.view.ticket;
        let mut tabs = div().flex().gap_3();
        for (id, text, tab) in [
            ("archived-flows", ticket_labels::FLOWS, TicketTab::Flows),
            ("archived-river", ticket_labels::RIVER, TicketTab::River),
            ("archived-context", ticket_labels::CONTEXT, TicketTab::Context),
            ("archived-terrain", ticket_labels::TERRAIN, TicketTab::Terrain),
        ] {
            tabs = tabs.child(
                Button::new(id)
                    .label(text)
                    .ghost()
                    .on_click(cx.listener(move |view, _, _, cx| view.select_archived_tab(tab, cx))),
            );
        }
        let content = if archived.tab == TicketTab::Terrain {
            div()
                .child(labels::RECORDS_TERRAIN_UNAVAILABLE)
                .into_any_element()
        } else if archived.capture_unavailable {
            div()
                .child(labels::RECORDS_STAGE_UNAVAILABLE)
                .into_any_element()
        } else {
            div().child(archived.canvas.clone()).into_any_element()
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                Button::new("archived-back-to-records")
                    .label(labels::RECORDS_LIST)
                    .ghost()
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.records = match view.records.take() {
                            Some(RecordsView::Open(records, _, _)) => Some(RecordsView::List(records)),
                            other => other,
                        };
                        cx.notify();
                    })),
            )
            .child(theme::page_heading(ticket.title.clone()))
            .child(labels::RECORDS_READ_ONLY)
            .child(labels::record_ticket_project(
                &archived.detail.view.project_name,
                &ticket.project_id.0,
            ))
            .child(tabs)
            .child(super::strip::archived(&archived.detail, &archived.selected, cx))
            .child(
                div()
                    .id("archived-canvas-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(content),
            )
            .into_any_element()
    }
}

impl Render for ProjectView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(RecordsView::Open(_, _, Some(archived))) = &self.records {
            return self.archived_frame(archived, cx);
        }
        if matches!(self.records.as_ref(), Some(RecordsView::Open(_, _, None))) {
            return div()
                .size_full()
                .flex()
                .flex_col()
                .child(self.records_body(cx))
                .into_any_element();
        }
        let toolbar = self.toolbar(cx);
        let toolbar = frame::toolbar_row(toolbar, cx);
        let tabs = self.tabs(cx);
        let body = self.flows_body(cx).into_any_element();
        let selected = self.selected_body(body, cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(28.0))
            .child(toolbar)
            .child(frame::title_tabs(
                self.project
                    .as_ref()
                    .map(|project| theme::page_heading(project.name.clone()))
                    .unwrap_or_else(|| theme::page_heading(labels::YACH.to_string())),
                tabs,
                cx,
            ))
            .child(selected)
            // Manage is Sonya's own conversation, so its composer replaces the steer bar there.
            .children(
                self.sonya_bar
                    .clone()
                    .filter(|_| self.tab != ProjectTab::Manage)
                    .map(|bar| frame::sonya_bar(bar, cx)),
            )
            .into_any_element()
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
