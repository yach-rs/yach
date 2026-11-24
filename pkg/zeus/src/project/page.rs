use std::{collections::HashMap, rc::Rc, sync::Arc};

use aves::machine::MachineStatus;
use corv::SessionLaunchConfig;
use gpui::{
    AnyElement, AsyncWindowContext, Context, ElementId, Entity, EventEmitter, FocusHandle, InteractiveElement as _,
    IntoElement, KeyDownEvent, ParentElement as _, Render, Styled as _, Subscription, Task, Window, div, prelude::*,
    px,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, button::ButtonVariants as _,
};

use crate::chat::{ChatPage, ChatPageEvent};
use crate::components::layout;
use crate::components::project_store::ProjectStore;
use crate::components::sonya_bar::SonyaBar;
use crate::project::context::{
    Bundles, BundlesEvent, Gaps, GapsEvent, Instructions, Overview, Planning, PlanningEvent, ProjectDocs,
    ProjectDocsEvent, Section,
};
use crate::settings::store::Workspace;
use crate::ticket::page::Tab as TicketTab;
use crate::workshop::{ProjectEntry, ProjectEntryEvent};
use hades::enclave::RootStatus;
use hades::project::canvas::{CanvasSelection, CanvasSelectionKind, CanvasSession, CanvasSurface};
use hades::project::{
    CanvasTab, EnsureMode, EnsureSonyaScopeSessionInput, ExecutionDisposition, ListExecutionRecordsInput,
    OpenExecutionRecordInput, Project, ProjectExecutionRecord, ProjectTaskView, RecordColumns, ScriptSurface,
    SonyaScope, dispatch_ensure_sonya_scope_session, dispatch_list_execution_records, dispatch_open_execution_record,
};
use hades::ticket::{CloseReason, ProjectId, Ticket, TicketDetail, TicketId, TicketReadView, TicketState};
use hades::user::{GetUserStateInput, MarkViewVisitedInput, UserState, ViewKey, WorkshopRoom, dispatch_get_user_state};
use {
    crate::application::shell::services::DomainServices, crate::application::theme, crate::chat::EmbeddedChatInputs,
    crate::commands::CommandContext, crate::components::Button, crate::components::Destination,
    crate::components::Icon, crate::components::nav_button, crate::labels::project_view as labels,
    crate::labels::workshop as workshop_labels,
};
use {crate::components::frame, crate::ticket::ContinueIn, crate::ticket::WorkLocation};
use {
    crate::components::machine_row::RepoFacts,
    crate::components::machine_row::{self},
};
use {
    crate::components::marks::compact_track, crate::components::marks::grip_dots, crate::components::marks::ticket_dot,
};
use {crate::project::canvas::CanvasHost, crate::project::canvas::CanvasView};
use {
    crate::project::canvas::host::ProjectCanvas, crate::project::canvas::host::ProjectCanvasEvent,
    crate::project::canvas::host::ProjectCanvasSource,
};
use {crate::ticket::flows_tab::FlowsFilter, crate::ticket::flows_tab::task_row};

mod body;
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
    Chat(ChatPageEvent),
    OpenSession(corv::DiscussSessionId),
    Dashboard,
    OpenTicket(TicketId),
    /// Opens the ticket's full page rather than its flyover.
    OpenTicketPage(TicketId),
    /// Archive a closed ticket from the list, staying on the project page.
    ArchiveTicket(TicketId),
    /// Reopen a closed ticket from the list with a new Just-do-it-style stage.
    ReopenTicket(TicketId),
    ExecuteCommand(&'static str, CommandContext),
    ShowEverything(ProjectId),
    OpenWorkshop {
        room: Option<hades::user::WorkshopRoom>,
        schemas: bool,
    },
    CallWorkshopResearcher {
        room: hades::user::WorkshopRoom,
    },
}

/// The retained frame's selected body, ready for the native and canvas hosts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ProjectTab {
    Now,
    /// Tickets and tasks, then the change map.
    Changes,
    Context,
    Machines,
    Manage,
}

const ALL_TABS: [ProjectTab; 5] = [
    ProjectTab::Now,
    ProjectTab::Changes,
    ProjectTab::Context,
    ProjectTab::Machines,
    ProjectTab::Manage,
];

impl ProjectTab {
    /// The unlockable view behind a tab; Changes and Manage are always open.
    fn view(self) -> Option<ViewKey> {
        match self {
            Self::Now => Some(ViewKey::Now),
            Self::Context => Some(ViewKey::Context),
            Self::Machines => Some(ViewKey::Terrain),
            Self::Changes | Self::Manage => None,
        }
    }
}

pub(crate) struct ProjectRow {
    pub(crate) view: TicketReadView,
    pub(crate) location: Option<WorkLocation>,
    pub(crate) detail: Option<TicketDetail>,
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
    pub(crate) project_id: ProjectId,
    pub(crate) domains: DomainServices,
    pub(crate) window: AsyncWindowContext,
    pub(crate) project: Option<Project>,
    pub(crate) rows: Option<Vec<ProjectRow>>,
    pub(crate) tasks: Option<Vec<ProjectTaskView>>,
    pub(crate) tasks_failed: bool,
    records: Option<RecordsView>,
    records_generation: u64,
    records_unavailable_peers: Vec<aves::auth::MachineIssuerId>,
    records_truncated: bool,
    shared_stories: shared_stories::State,
    pub(crate) sharing: Entity<crate::project::machines::sharing::View>,
    pub(crate) machine: Option<MachineStatus>,
    pub(crate) root: Option<RootStatus>,
    pub(crate) certification: machine_row::CertificationFacts,
    pub(crate) repo: Option<RepoFacts>,
    pub(crate) terrain_details: bool,
    manage_details: bool,
    filter: FlowsFilter,
    pub(crate) order: Vec<TicketId>,
    pub(crate) controls: HashMap<TicketId, Entity<ContinueIn>>,
    pub(crate) focus: HashMap<TicketId, FocusHandle>,
    pub(crate) generation: u64,
    pub(crate) failed: bool,
    user: Option<UserState>,
    user_failed: bool,
    user_generation: u64,
    tab: ProjectTab,
    pending_tab: Option<ProjectTab>,
    /// True until the user or a caller picks a tab; the first view lands on Now when it has a layout.
    landing: bool,
    chat_inputs: Option<EmbeddedChatInputs>,
    manage_chat: Option<Entity<ChatPage>>,
    manage_chat_events: Option<Subscription>,
    manage_loading: bool,
    manage_failed: bool,
    manage_generation: u64,
    manage_provider: Option<String>,
    /// Delivers canvas and shell "Ask Sonya" requests into the project's Sonya session; never rendered.
    sonya_bar: Option<Entity<SonyaBar>>,
    _project_store: Option<Subscription>,
    pub(crate) canvases: [Entity<ProjectCanvas>; 2],
    _canvas_events: Vec<Subscription>,
    workshop_entry: Entity<ProjectEntry>,
    context_docs: Entity<ProjectDocs>,
    context_bundles: Entity<Bundles>,
    context_gaps: Entity<Gaps>,
    context_overview: Entity<Overview>,
    context_planning: Entity<Planning>,
    context_instructions: Entity<Instructions>,
    context_section: Section,
    _context_events: Subscription,
    _planning_events: Subscription,
    _bundles_events: Subscription,
    _gaps_events: Subscription,
    _overview_events: Subscription,
    sonya_session: Option<corv::DiscussSessionId>,
    open_sonya_when_ready: bool,
    _workshop_entry_events: Subscription,
    _watch: Task<()>,
    _sharing_watch: Task<()>,
}

impl EventEmitter<ProjectViewEvent> for ProjectView {}

impl ProjectView {
    fn select_context_section(&mut self, section: Section, cx: &mut Context<Self>) {
        if self.context_section != section {
            self.context_section = section;
            match section {
                Section::Overview => self
                    .context_overview
                    .update(cx, |view, cx| view.refresh(cx)),
                Section::Bundles => self.context_bundles.update(cx, |view, cx| view.refresh(cx)),
                Section::Gaps => self.context_gaps.update(cx, |view, cx| view.refresh(cx)),
                _ => {}
            }
            cx.notify();
        }
    }

    pub(crate) fn refresh_sharing(&mut self, cx: &mut Context<Self>) {
        self.sharing.update(cx, |sharing, cx| sharing.refresh(cx));
    }

    pub(crate) fn member_machine_badges(&self, cx: &mut Context<Self>) -> Vec<(String, bool)> {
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
                    Ok(hades::utils::events::YachBroadcast::Project(
                        hades::project::ProjectBroadcast::ProjectChanged { project_id },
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
        // Now is an agent-written canvas; Changes ends with Yach's own change map.
        let canvases = [
            ProjectCanvasSource::Script {
                tab: CanvasTab::Now,
                surface: ScriptSurface::ProjectPage,
            },
            ProjectCanvasSource::ChangeMap,
        ]
        .map(|source| cx.new(|_| ProjectCanvas::new(project_id.clone(), domains.clone(), source)));
        let canvas_events = canvases
            .iter()
            .map(|canvas| {
                cx.subscribe(canvas, |view: &mut Self, canvas, event, cx| match event {
                    ProjectCanvasEvent::ExecuteCommand(id, context) => {
                        cx.emit(ProjectViewEvent::ExecuteCommand(id, context.clone()))
                    }
                    ProjectCanvasEvent::AskSonya(text) => view.ask_sonya(text.clone(), cx),
                    // A project lands on Now only while Now has a layout to show; otherwise on Changes.
                    ProjectCanvasEvent::Resolved { populated } => {
                        if view.landing && canvas == view.canvases[0] {
                            view.landing = false;
                            if !populated && view.tab == ProjectTab::Now {
                                view.tab = ProjectTab::Changes;
                                cx.notify();
                            }
                        }
                    }
                })
            })
            .collect();
        let sonya_bar = chat_inputs
            .as_ref()
            .map(|inputs| cx.new(|cx| SonyaBar::new(inputs.bridge.clone(), domains.runtime.clone(), window, cx)));
        let project_store = ProjectStore::global(cx).map(|store| cx.observe(&store, |_, _, cx| cx.notify()));
        let workshop_entry = cx.new(|cx| ProjectEntry::new(project_id.0.clone(), domains.clone(), cx));
        let context_docs = cx.new(|cx| ProjectDocs::new(project_id.0.clone(), domains.clone(), window, cx));
        let context_bundles = cx.new(|cx| {
            let mut view = Bundles::new(project_id.clone(), domains.clone());
            view.refresh(cx);
            view
        });
        let context_gaps = cx.new(|_| Gaps::new(project_id.0.clone(), domains.clone()));
        let context_overview = cx.new(|cx| {
            let mut view = Overview::new(project_id.clone(), domains.clone());
            view.refresh(cx);
            view
        });
        let bundles_events = cx.subscribe(&context_bundles, |_: &mut Self, _, event, cx| match event {
            BundlesEvent::EditWorkshop => cx.emit(ProjectViewEvent::OpenWorkshop {
                room: Some(WorkshopRoom::Context),
                schemas: true,
            }),
        });
        let gaps_events = cx.subscribe(&context_gaps, |view: &mut Self, _, event, cx| match event {
            GapsEvent::AskSonya(text) => {
                view.ask_sonya(text.clone(), cx);
                if let Some(id) = view.sonya_session {
                    cx.emit(ProjectViewEvent::OpenSession(id));
                } else {
                    view.open_sonya_when_ready = true;
                }
            }
        });
        let overview_events = cx.subscribe(&context_overview, |view: &mut Self, _, section, cx| {
            view.select_context_section(*section, cx)
        });
        let context_planning = cx.new(|_| Planning::new(project_id.0.clone(), domains.clone()));
        let context_instructions = cx.new(|cx| Instructions::new(project_id.0.clone(), domains.clone(), window, cx));
        let planning_events = cx.subscribe(&context_planning, |view: &mut Self, _, event, cx| match event {
            PlanningEvent::AskSonya(text) => {
                view.ask_sonya(text.clone(), cx);
                if let Some(id) = view.sonya_session {
                    cx.emit(ProjectViewEvent::OpenSession(id));
                } else {
                    view.open_sonya_when_ready = true;
                }
            }
        });
        let context_events = cx.subscribe(&context_docs, |view: &mut Self, _, event, cx| match event {
            ProjectDocsEvent::AskSonya(text) => {
                view.ask_sonya(text.clone(), cx);
                if let Some(id) = view.sonya_session {
                    cx.emit(ProjectViewEvent::OpenSession(id));
                } else {
                    view.open_sonya_when_ready = true;
                }
            }
        });
        let sharing =
            cx.new(|cx| crate::project::machines::sharing::View::new(project_id.clone(), domains.clone(), window, cx));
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
            tab: ProjectTab::Changes,
            landing: true,
            pending_tab: None,
            chat_inputs,
            manage_chat: None,
            manage_chat_events: None,
            manage_loading: false,
            manage_failed: false,
            manage_generation: 0,
            manage_provider: None,
            sonya_bar,
            _project_store: project_store,
            canvases,
            _canvas_events: canvas_events,
            workshop_entry,
            context_docs,
            context_bundles,
            context_gaps,
            context_overview,
            context_planning,
            context_instructions,
            context_section: Section::default(),
            _context_events: context_events,
            _planning_events: planning_events,
            _bundles_events: bundles_events,
            _gaps_events: gaps_events,
            _overview_events: overview_events,
            sonya_session: None,
            open_sonya_when_ready: false,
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
        self.sonya_session = None;
        let generation = self.manage_generation;
        self.manage_chat = None;
        self.manage_chat_events = None;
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
                        view.sonya_session = Some(id);
                        if let Some(bar) = &view.sonya_bar {
                            bar.update(cx, |bar, cx| bar.bind(Some(id), cx));
                        }
                        let chat = inputs.bind(id, &domains, window, cx);
                        view.manage_chat_events = Some(cx.subscribe(&chat, |_, _, event: &ChatPageEvent, cx| {
                            cx.emit(ProjectViewEvent::Chat(event.clone()));
                        }));
                        view.manage_chat = Some(chat);
                        if view.open_sonya_when_ready {
                            view.open_sonya_when_ready = false;
                            cx.emit(ProjectViewEvent::OpenSession(id));
                        }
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

    /// Open the workspace setup dialog: the project's setup commands and their approval.
    pub(crate) fn edit_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        super::workspace_setup::open(window, cx, self.domains.clone(), self.project_id.clone(), None);
    }

    /// Open the approval dialog for a ticket whose phase waits on workspace setup; approving launches it.
    pub(crate) fn approve_setup(&mut self, ticket: TicketId, window: &mut Window, cx: &mut Context<Self>) {
        super::workspace_setup::open(window, cx, self.domains.clone(), self.project_id.clone(), Some(ticket));
    }

    /// Sends `text` to the project's Sonya and shows her conversation in Manage.
    pub(crate) fn ask_sonya(&mut self, text: String, cx: &mut Context<Self>) {
        if let Some(bar) = &self.sonya_bar {
            bar.update(cx, |bar, cx| bar.ask(text, cx));
        }
        self.open_tab(ProjectTab::Manage, cx);
    }

    pub(crate) fn current_tab(&self) -> ProjectTab {
        self.tab
    }

    pub(crate) fn open_tab(&mut self, tab: ProjectTab, cx: &mut Context<Self>) {
        self.landing = false;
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
                            let builtins = detail.canvas_builtins(CanvasSurface::Page, 0.0, Some(selected.clone()));
                            let canvas = cx.new(|_| {
                                CanvasView::new(
                                    None,
                                    builtins,
                                    Workspace::Ticket,
                                    CommandContext::None,
                                    Rc::new(ArchivedCanvasHost),
                                )
                                .read_only()
                            });
                            let mut archived = ArchivedRecord {
                                detail,
                                selected,
                                tab: TicketTab::Flows,
                                canvas,
                                capture_unavailable: false,
                            };
                            Self::sync_archived(&mut archived, cx);
                            Some(Box::new(archived))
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

    pub(crate) fn select_archived(&mut self, selected: CanvasSelection, cx: &mut Context<Self>) {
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
        archived.capture_unavailable = crate::ticket::canvas_host::show(
            &archived.canvas,
            &archived.detail,
            Some(archived.selected.clone()),
            archived.tab,
            (CanvasSurface::Page, 0.0),
            CommandContext::None,
            cx,
        );
        cx.notify();
    }

    pub(crate) fn refresh_user(&mut self, cx: &mut Context<Self>) {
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
                                view.manage_chat_events = None;
                                view.manage_loading = false;
                                view.manage_failed = false;
                            }
                        }
                        if let Some(tab) = view.pending_tab.take() {
                            view.select_tab(tab, cx);
                        } else if view.landing {
                            let now = view
                                .user
                                .as_ref()
                                .is_some_and(|user| user.unlocked_views.contains(&ViewKey::Now));
                            if now {
                                view.select_tab(ProjectTab::Now, cx);
                            } else {
                                view.landing = false;
                            }
                        }
                    }
                    _ => view.user_failed = true,
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Moves `step` tabs along, skipping locked ones (Ctrl+Tab, Ctrl+Shift+Tab).
    pub(crate) fn cycle_tab(&mut self, step: isize, cx: &mut Context<Self>) {
        let open = ALL_TABS
            .into_iter()
            .filter(|tab| {
                tab.view().is_none_or(|key| {
                    self.user
                        .as_ref()
                        .is_some_and(|user| user.unlocked_views.contains(&key))
                })
            })
            .collect::<Vec<_>>();
        if let Some(tab) = crate::components::frame::cycled(&open, Some(&self.tab), step) {
            self.landing = false;
            self.select_tab(tab, cx);
        }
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
        if tab == ProjectTab::Context && self.tab != tab && self.context_section == Section::Gaps {
            self.context_gaps.update(cx, |view, cx| view.refresh(cx));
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
        let store = ProjectStore::global(cx);
        let stored = store
            .as_ref()
            .and_then(|store| store.read(cx).project(&self.project_id.0).cloned());
        let identity = store.and_then(|store| store.read(cx).identity(&self.project_id.0));
        // Before the store has the project, its name holds the identity's place.
        let fallback = identity.is_none().then(|| {
            theme::ticket_heading(
                stored
                    .as_ref()
                    .or(self.project.as_ref())
                    .map(|project| project.name.clone())
                    .unwrap_or_else(|| labels::YACH.to_string()),
            )
        });
        let tabs = self.tabs(cx);
        // The same bar as the ticket page: navigation | identity on the left; tabs | actions on the right.
        let actions = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                Button::new("project-new-ticket")
                    .label(labels::NEW_TICKET)
                    .outline()
                    .small()
                    .on_click(cx.listener(|view, _, window, cx| {
                        crate::ticket::new_ticket::open(view.project_id.clone(), view.domains.clone(), window, cx)
                    })),
            )
            .child(
                Button::new("project-just-do-it")
                    .icon(frame::play_icon())
                    .label(labels::JUST_DO_IT)
                    .primary()
                    .small()
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(ProjectViewEvent::ExecuteCommand(
                            crate::ticket::just_do_it_commands::ID,
                            context.clone(),
                        ))
                    })),
            );
        div()
            .w_full()
            .h_full()
            .flex()
            .items_center()
            .gap_3()
            .child(frame::nav_group([nav_button(
                "project-dashboard",
                Destination::Dashboard,
                labels::DASHBOARD,
            )
            .on_click(cx.listener(|_, _, _, cx| cx.emit(ProjectViewEvent::Dashboard)))]))
            .child(frame::rule(cx))
            .children(identity)
            .children(fallback)
            .child(div().flex_1())
            .child(tabs)
            .child(actions)
    }

    fn tabs(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut tabs = frame::tab_group(cx);
        for (index, (id, label, tab, icon)) in [
            ("now", labels::NOW, ProjectTab::Now, frame::TabIcon::Now),
            ("changes", labels::CHANGES, ProjectTab::Changes, frame::TabIcon::Changes),
            ("context", labels::CONTEXT, ProjectTab::Context, frame::TabIcon::Context),
            (
                "machines",
                labels::MACHINES,
                ProjectTab::Machines,
                frame::TabIcon::Machines,
            ),
            ("manage", labels::MANAGE, ProjectTab::Manage, frame::TabIcon::Manage),
        ]
        .into_iter()
        .enumerate()
        {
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
            let mut item = frame::tab_segment(id, label, icon, enabled, self.tab == tab, index == 0, cx);
            if enabled {
                item = item.on_click(cx.listener(move |view, _, _, cx| {
                    view.landing = false;
                    view.select_tab(tab, cx)
                }));
            } else {
                item = item.child(Icon::default().data(LOCK_ICON));
            }
            if is_new {
                item = item.child(div().size(px(6.0)).rounded_full().bg(cx.theme().primary));
            }
            tabs = tabs.child(item);
        }
        let project_id = self.project_id.clone();
        // Once every view is earned there is nothing left to ask Sonya to reveal.
        let all_unlocked = self.user.as_ref().is_some_and(|user| {
            ALL_TABS
                .iter()
                .filter_map(|tab| tab.view())
                .all(|key| user.unlocked_views.contains(&key))
        });
        div()
            .h_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap_3()
            .child(tabs)
            .when(!all_unlocked, |row| {
                row.child(
                    Button::new("project-show-everything")
                        .label(labels::SHOW_EVERYTHING)
                        .ghost()
                        .small()
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(ProjectViewEvent::ShowEverything(project_id.clone()))
                        })),
                )
            })
    }

    fn flows_body(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut filters = div().flex().flex_wrap().gap_2();
        for (id, label, filter) in [
            ("all", labels::FILTER_ALL, FlowsFilter::All),
            ("needs-me", labels::FILTER_NEEDS_ME, FlowsFilter::NeedsMe),
            ("running", labels::FILTER_RUNNING, FlowsFilter::Running),
            ("landed", labels::FILTER_LANDED, FlowsFilter::Landed),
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
        let muted = cx.theme().muted_foreground;
        let note = move |text: &'static str| {
            div()
                .py(px(12.0))
                .text_size(px(12.0))
                .text_color(muted)
                .child(text)
        };
        let mut tickets =
            div()
                .flex()
                .flex_col()
                .child(layout::section_header_with(labels::TICKETS, Some(filters), cx));
        if self.failed {
            tickets = tickets.child(note(labels::FAILED));
        } else if let Some(rows) = &self.rows {
            if !rows.iter().any(|row| self.filter.matches_ticket(&row.view)) {
                tickets = tickets.child(note(if rows.is_empty() {
                    labels::EMPTY
                } else {
                    labels::NO_MATCHES
                }));
            }
            for id in &self.order {
                let Some(row) = rows.iter().find(|row| row.view.ticket.id == *id) else {
                    continue;
                };
                if !self.filter.matches_ticket(&row.view) {
                    continue;
                }
                tickets = tickets.child(self.ticket_line(row, cx));
            }
        } else {
            tickets = tickets.child(layout::loading_line(labels::LOADING_TICKETS, cx));
        }
        let mut tasks = div()
            .flex()
            .flex_col()
            .child(layout::section_header(labels::TASKS, cx));
        if self.tasks_failed {
            tasks = tasks.child(note(labels::TASKS_FAILED));
        } else if let Some(items) = &self.tasks {
            if !items.iter().any(|task| self.filter.matches_task(task)) {
                tasks = tasks.child(note(labels::NO_TASKS));
            }
            for task in items.iter().filter(|task| self.filter.matches_task(task)) {
                tasks = tasks.child(task_row(task, cx));
            }
        } else {
            tasks = tasks.child(layout::loading_line(labels::LOADING_TASKS, cx));
        }
        div()
            .flex()
            .flex_col()
            .gap(px(28.0))
            .child(tickets)
            .child(tasks)
            .child(self.workshop_section(
                &[WorkshopRoom::Stages, WorkshopRoom::Tasks, WorkshopRoom::Publication],
                cx,
            ))
    }

    /// The Workshop links that belong to the current tab, one line per room under one section header.
    pub(crate) fn workshop_section(&self, rooms: &[WorkshopRoom], cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let name = self
            .project
            .as_ref()
            .map(|project| project.name.clone())
            .unwrap_or_default();
        let user = self.user.clone();
        self.workshop_entry.update(cx, |entry, cx| {
            entry.set_context(name, user, cx);
            entry.set_rooms(rooms, cx);
        });
        div()
            .flex()
            .flex_col()
            .child(layout::section_header(workshop_labels::PROJECT_ENTRIES, cx))
            .child(self.workshop_entry.clone())
    }

    /// One project ticket row, drawn like the dashboard's: dot, title, track, current fact, Open ticket.
    fn ticket_line(&self, row: &ProjectRow, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let id = &row.view.ticket.id;
        let grip_id = id.clone();
        let focus = self.focus.get(id).cloned();
        let focus_click = focus.clone();
        let mut grip = Button::new(ElementId::NamedChild(
            Arc::new(id.0.clone().into()),
            "project-grip".into(),
        ))
        .ghost()
        .accessibility_label(labels::REORDER)
        .w(px(8.0))
        .h(px(14.0))
        .p_0()
        .child(grip_dots(cx))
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
        let target = id.clone();
        let open = id.clone();
        let page = id.clone();
        let control = row
            .location
            .is_some()
            .then(|| self.controls.get(id).cloned())
            .flatten();
        div()
            .id(ElementId::NamedChild(
                Arc::new(id.0.clone().into()),
                "project-row".into(),
            ))
            .flex()
            .items_center()
            .gap(px(14.0))
            .h(px(50.0))
            .border_b_1()
            .border_color(cx.theme().border)
            .cursor_pointer()
            .on_drop(cx.listener(move |view, drag: &TicketDrag, _, cx| view.move_before(&drag.id, &target, cx)))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(ProjectViewEvent::OpenTicket(open.clone()))))
            .child(grip)
            .child(ticket_dot(&row.view, cx))
            .child(
                div()
                    .w(px(230.0))
                    .min_w_0()
                    .truncate()
                    .child(row.view.ticket.title.clone()),
            )
            .child(compact_track(&row.view, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_right()
                    .truncate()
                    .text_size(px(12.0))
                    .text_color(cx.theme().muted_foreground)
                    .child(crate::labels::ticket::current_fact(
                        row.view.current_fact.text,
                        row.view.current_fact.instruction_uncertain,
                    )),
            )
            .children(control)
            .children(row.view.ticket.setup_approval_due().then(|| {
                let ticket = id.clone();
                Button::new(ElementId::NamedChild(
                    Arc::new(id.0.clone().into()),
                    "project-approve-setup".into(),
                ))
                .label(labels::SETUP_APPROVE_SETUP)
                .primary()
                .on_click(cx.listener(move |view, _, window, cx| {
                    cx.stop_propagation();
                    view.approve_setup(ticket.clone(), window, cx);
                }))
            }))
            .child(
                div()
                    .w(px(112.0))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child(
                        Button::new(ElementId::NamedChild(
                            Arc::new(id.0.clone().into()),
                            "project-ticket".into(),
                        ))
                        .label(crate::labels::dashboard::OPEN_TICKET)
                        .outline()
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.stop_propagation();
                            cx.emit(ProjectViewEvent::OpenTicketPage(page.clone()));
                        })),
                    ),
            )
            .children(closed_actions(&row.view.ticket, cx))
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
                            row = row.child(crate::labels::ticket::record_column_error(error));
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
            if in_record {
                nav_button("records-back", Destination::Previous, labels::RECORDS_LIST)
            } else {
                nav_button("records-back", Destination::Project, labels::RECORDS_BACK)
            }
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
        use crate::labels::tickets_ui as ticket_labels;
        let ticket = &archived.detail.view.ticket;
        let mut tabs = div().flex().gap_3();
        for (id, text, tab) in [
            ("archived-changes", ticket_labels::CHANGES, TicketTab::Flows),
            ("archived-context", ticket_labels::CONTEXT, TicketTab::Context),
        ] {
            tabs = tabs.child(
                Button::new(id)
                    .label(text)
                    .ghost()
                    .on_click(cx.listener(move |view, _, _, cx| view.select_archived_tab(tab, cx))),
            );
        }
        let content = if archived.capture_unavailable {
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
                nav_button("archived-back-to-records", Destination::Previous, labels::RECORDS_LIST).on_click(
                    cx.listener(|view, _, _, cx| {
                        view.records = match view.records.take() {
                            Some(RecordsView::Open(records, _, _)) => Some(RecordsView::List(records)),
                            other => other,
                        };
                        cx.notify();
                    }),
                ),
            )
            .child(theme::page_heading(ticket.title.clone()))
            .child(labels::RECORDS_READ_ONLY)
            .child(labels::record_ticket_project(
                &archived.detail.view.project_name,
                &ticket.project_id.0,
            ))
            .child(tabs)
            .child(crate::ticket::strip::archived(&archived.detail, &archived.selected, cx))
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
        if let Some(project) = &self.project {
            let root = project
                .local_binding
                .as_ref()
                .and_then(|binding| binding.root.clone());
            let remote = root.is_none();
            self.context_docs
                .update(cx, |view, cx| view.set_project_root(root.clone(), remote, cx));
            self.context_planning
                .update(cx, |view, cx| view.set_project_root(root.clone(), cx));
            self.context_instructions
                .update(cx, |view, cx| view.set_project_root(root, cx));
        }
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
        let body = self.flows_body(cx).into_any_element();
        let selected = self.selected_body(body, cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(28.0))
            .child(toolbar)
            .child(selected)
            .into_any_element()
    }
}

/// Reopen for every closed ticket, then Archive for a finished one or one whose phase's work was lost;
/// Archive is always the row's last button.
fn closed_actions(ticket: &Ticket, cx: &mut Context<ProjectView>) -> Vec<AnyElement> {
    let id = &ticket.id;
    let (reopenable, archivable) = match &ticket.state {
        TicketState::Closed { reason } => (
            true,
            matches!(
                reason,
                CloseReason::Completed | CloseReason::Published | CloseReason::Cancelled
            ),
        ),
        TicketState::Active if ticket.landing_lost() => (false, true),
        _ => return Vec::new(),
    };
    let mut actions = Vec::new();
    if reopenable {
        let reopen = id.clone();
        actions.push(
            Button::new(ElementId::NamedChild(
                Arc::new(id.0.clone().into()),
                "project-reopen".into(),
            ))
            .label(crate::labels::ticket::REOPEN)
            .outline()
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.stop_propagation();
                cx.emit(ProjectViewEvent::ReopenTicket(reopen.clone()));
            }))
            .into_any_element(),
        );
    }
    if archivable {
        let archive = id.clone();
        actions.push(
            Button::new(ElementId::NamedChild(
                Arc::new(id.0.clone().into()),
                "project-archive".into(),
            ))
            .label(crate::labels::ticket::ARCHIVE)
            .outline()
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.stop_propagation();
                cx.emit(ProjectViewEvent::ArchiveTicket(archive.clone()));
            }))
            .into_any_element(),
        );
    }
    actions
}
