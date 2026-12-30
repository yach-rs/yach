use std::{collections::HashMap, rc::Rc, sync::Arc};

use corv::SessionLaunchConfig;
use gpui::{
    AnyElement, AsyncWindowContext, Context, ElementId, Entity, EventEmitter, FocusHandle, InteractiveElement as _,
    IntoElement, KeyDownEvent, ParentElement as _, Render, ScrollHandle, Styled as _, Subscription, WeakEntity, Window,
    div, prelude::*, px,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Selectable as _, Sizable as _, WindowExt as _,
    button::ButtonVariants as _,
};

use crate::application::shell::services::{file_loader, reader_settings};
use crate::chat::EmbeddedAction;
use crate::chat::{ChatPage, ChatPageEvent};
use crate::components::file_viewer::{ArchivedEntry, FileSource, HostsFileViewer, ViewerHost, ViewerInputs};
use crate::components::layout;
use crate::components::masthead::Masthead;
use crate::components::project_store::ProjectStore;
use crate::components::sonya_bar::SonyaBar;
use crate::components::workbook_editor::OpenFile;
use crate::project::context::AgentLoad;
use crate::project::files::FilesView;
use crate::settings::store::{AssistantReadingSettings, ReaderScope, Workspace, save_assistant_reading_settings};
use crate::ticket::page::Tab as TicketTab;
use hades::project::canvas::{
    CanvasSelection, CanvasSelectionKind, CanvasSession, CanvasSurface, ProjectCanvasContext,
};
use hades::project::{
    CanvasTab, EnsureMode, EnsureSonyaScopeSessionInput, ExecutionDisposition, ListExecutionRecordsInput,
    OpenExecutionRecordInput, Project, ProjectExecutionRecord, ProjectMachineKind, ProjectTaskView, RecordColumns,
    ScriptSurface, SetProjectTicketOrderInput, SonyaScope, dispatch_ensure_sonya_scope_session,
    dispatch_list_execution_records, dispatch_open_execution_record, dispatch_set_project_ticket_order,
};
use hades::ticket::{
    ArchivedTicketDetail, ArchivedTicketRead, ArchivedTicketSummary, ListArchivedTicketsInput, ProjectId,
    ReadArchivedTicketInput, TicketDetail, TicketError, TicketId, TicketReadView,
};
use hades::user::{MarkViewVisitedInput, UserState, ViewKey};
use hermes::{Scope, UserUnit};
use {
    crate::application::shell::services::DomainServices, crate::application::theme, crate::chat::EmbeddedChatInputs,
    crate::commands::CommandContext, crate::components::Button, crate::components::Destination,
    crate::components::Icon, crate::components::nav_button, crate::labels::project_view as labels,
};
use {crate::components::frame, crate::ticket::ContinueIn, crate::ticket::WorkLocation};
use {
    crate::components::marks::grip_dots,
    crate::components::ticket_row::RowAction,
    crate::components::ticket_row::RowParts,
    crate::components::ticket_row::ticket_row,
    crate::ticket::commands::{approve_current_stage, start_current_stage},
};
use {crate::project::canvas::CanvasHost, crate::project::canvas::CanvasView};
use {
    crate::project::canvas::host::ProjectCanvas, crate::project::canvas::host::ProjectCanvasEvent,
    crate::project::canvas::host::ProjectCanvasSource,
};
use {crate::ticket::flows_tab::FlowsFilter, crate::ticket::flows_tab::task_row};

mod body;
mod change_map;
mod shared_stories;

struct ArchivedCanvasHost;

impl CanvasHost for ArchivedCanvasHost {
    fn live_session(&self, _: &CanvasSession, _: &mut Window, _: &mut gpui::App) -> Option<AnyElement> {
        None
    }
}

enum RecordsView {
    Loading,
    List(Vec<ProjectExecutionRecord>),
    Opening(Vec<ProjectExecutionRecord>),
    Open(Vec<ProjectExecutionRecord>, RecordColumns, Option<Box<ArchivedRecord>>),
    OpenFailed(Vec<ProjectExecutionRecord>, String),
    ArtifactOpening(Vec<ProjectExecutionRecord>),
    ArtifactFailed(Vec<ProjectExecutionRecord>, TicketId),
    ArtifactOpen(Vec<ProjectExecutionRecord>, Box<ArchivedRecord>),
}

struct ArchivedRecord {
    detail: TicketDetail,
    artifact: Option<ArchivedTicketDetail>,
    selected: CanvasSelection,
    tab: TicketTab,
    canvas: Entity<CanvasView>,
    files: Option<Entity<crate::ticket::FilesView>>,
    capture_unavailable: bool,
}

const LOCK_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="5" y="11" width="14" height="10" rx="2"/><path d="M8 11V7a4 4 0 0 1 8 0v4"/></svg>"#;

/// Work paints this many change-map commits at first and this many more each time the user scrolls near the bottom.
pub(super) const WORK_CHUNK: usize = 40;
/// The docked routines list scrolls on its own beyond this height.
const ROUTINES_MAX_HEIGHT: f32 = 240.0;

pub(crate) enum ProjectViewEvent {
    Chat(ChatPageEvent),
    OpenSession(corv::DiscussSessionId),
    Dashboard,
    OpenTicket(TicketId),
    /// Opens the ticket's full page rather than its flyover.
    OpenTicketPage(TicketId),
    /// Open a received collaborator change without creating a local ticket.
    OpenReceivedChange {
        project_id: ProjectId,
        domain: aves::coordination::DomainId,
        change_id: uuid::Uuid,
        artifact: hades::ticket::CollaboratorArtifact,
    },
    /// Archive a closed ticket from the list, staying on the project page.
    ArchiveTicket(TicketId),
    /// Reopen a closed ticket from the list with a new Just-do-it-style stage.
    ReopenTicket(TicketId),
    /// Cancel an active ticket from the list, after confirmation.
    CancelTicket(TicketId),
    ExecuteCommand(&'static str, CommandContext),
    /// Opens the stories received for a project, which may be another project.
    OpenProjectRecords(ProjectId),
    OpenWorkshop {
        room: Option<hades::user::WorkshopRoom>,
        schemas: bool,
    },
}

/// The retained frame's selected body, ready for the native and canvas hosts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ProjectTab {
    Now,
    /// Tickets and tasks, then the change map.
    Changes,
    Files,
    Context,
    Manage,
}

const ALL_TABS: [ProjectTab; 5] = [
    ProjectTab::Now,
    ProjectTab::Changes,
    ProjectTab::Files,
    ProjectTab::Context,
    ProjectTab::Manage,
];

impl ProjectTab {
    /// The unlockable view behind a tab; Changes and Manage are always open.
    fn view(self) -> Option<ViewKey> {
        match self {
            Self::Now => Some(ViewKey::Now),
            Self::Context => Some(ViewKey::Context),
            Self::Changes | Self::Files | Self::Manage => None,
        }
    }
}

pub(crate) struct ProjectRow {
    pub(crate) view: TicketReadView,
    pub(crate) location: Option<WorkLocation>,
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
    records_failed: bool,
    archived_tickets: Option<Result<Vec<ArchivedTicketSummary>, ()>>,
    shared_stories: shared_stories::State,
    pub(crate) sharing: Entity<crate::project::machines::sharing::View>,
    _sharing_events: Subscription,
    pub(crate) builds: Entity<crate::project::machines::build_targets::View>,
    filter: FlowsFilter,
    /// The ticket row the keyboard selection is on.
    selected_ticket: Option<TicketId>,
    pub(crate) order: Vec<TicketId>,
    pub(crate) controls: HashMap<TicketId, Entity<ContinueIn>>,
    /// A row action that failed, shown on its row.
    row_errors: HashMap<TicketId, &'static str>,
    /// The one file viewer, opened from Context's workbook files.
    viewer: ViewerHost,
    /// The change map's selected commit; the newest when none is chosen.
    selected_commit: Option<String>,
    /// The branch whose lane the change map lights up.
    selected_branch: Option<String>,
    /// Why the last branch action failed, shown under the branches list.
    branch_error: Option<String>,
    /// How many change-map commits are painted; grows by `WORK_CHUNK` as the user nears the bottom.
    pub(super) work_limit: usize,
    pub(super) work_scroll: ScrollHandle,
    /// Whether Work's docked routines are unfolded.
    routines_open: bool,
    pub(crate) focus: HashMap<TicketId, FocusHandle>,
    pub(crate) failed: bool,
    /// False while the shell keeps this page for a later visit; a kept page reads nothing.
    pub(crate) shown: bool,
    /// A change arrived while the page was kept; it refreshes once when shown again.
    pub(crate) stale: bool,
    /// The store context the rows, routines and repository facts were last taken from.
    pub(crate) store_context: Option<Arc<ProjectCanvasContext>>,
    user: Option<UserState>,
    user_failed: bool,
    tab: ProjectTab,
    pending_tab: Option<ProjectTab>,
    chat_inputs: Option<EmbeddedChatInputs>,
    manage_chat: Option<Entity<ChatPage>>,
    manage_chat_events: Option<Subscription>,
    manage_chat_changes: Option<Subscription>,
    manage_loading: bool,
    manage_failed: bool,
    manage_generation: u64,
    manage_provider: Option<String>,
    /// Delivers canvas and shell "Ask Sonya" requests into the project's Sonya session; never rendered.
    sonya_bar: Option<Entity<SonyaBar>>,
    _project_store: Option<Subscription>,
    _project_unit: Option<Subscription>,
    /// The page's own identity block, the only one whose name can be clicked to rename the project.
    pub(super) identity: Entity<Masthead>,
    pub(crate) canvases: [Entity<ProjectCanvas>; 1],
    _canvas_events: Vec<Subscription>,
    files: Entity<FilesView>,
    context: Entity<AgentLoad>,
    sonya_session: Option<corv::DiscussSessionId>,
    open_sonya_when_ready: bool,
    _watch: Option<Subscription>,
}

impl EventEmitter<ProjectViewEvent> for ProjectView {}

impl ProjectView {
    /// The Manage conversation only while it is actually visible in this project.
    pub(crate) fn active_chat(&self) -> Option<Entity<ChatPage>> {
        (self.shown && self.records.is_none() && self.tab == ProjectTab::Manage)
            .then(|| self.manage_chat.clone())
            .flatten()
    }

    pub(super) fn reconcile_chat_visibility(&self, cx: &mut Context<Self>) {
        if let Some(chat) = &self.manage_chat {
            let shown = self.shown && self.records.is_none() && self.tab == ProjectTab::Manage;
            chat.update(cx, |chat, cx| chat.set_workspace_shown(shown, cx));
        }
    }

    fn clear_manage_chat(&mut self, cx: &mut Context<Self>) {
        self.manage_chat_changes = None;
        if let Some(chat) = self.manage_chat.take() {
            chat.update(cx, |chat, cx| chat.set_workspace_shown(false, cx));
        }
    }

    pub(crate) fn refresh_sharing(&mut self, cx: &mut Context<Self>) {
        self.sharing.update(cx, |sharing, cx| sharing.refresh(cx));
    }

    pub(crate) fn refresh_files(&mut self, cx: &mut Context<Self>) {
        self.files.update(cx, |files, cx| files.refresh(cx));
    }

    pub(crate) fn new(
        project_id: ProjectId,
        domains: DomainServices,
        chat_inputs: Option<EmbeddedChatInputs>,
        provider: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // The user's own state decides which tabs are unlocked; everything about the project comes through
        // the store's unit for it.
        let watch = ProjectStore::watch_user(UserUnit::State, cx, |view: &mut Self, cx| view.refresh_user(cx));
        // Now is an agent-written canvas; Work's change map is native (`project/change_map.rs`).
        let canvases = [ProjectCanvasSource::Script {
            tab: CanvasTab::Now,
            surface: ScriptSurface::ProjectPage,
        }]
        .map(|source| cx.new(|_| ProjectCanvas::new(project_id.clone(), domains.clone(), source)));
        let canvas_events = canvases
            .iter()
            .map(|canvas| {
                cx.subscribe(canvas, |view: &mut Self, _, event, cx| match event {
                    ProjectCanvasEvent::ExecuteCommand(id, context) => {
                        cx.emit(ProjectViewEvent::ExecuteCommand(id, context.clone()))
                    }
                    ProjectCanvasEvent::AskSonya(text) => view.ask_sonya(text.clone(), cx),
                })
            })
            .collect();
        let sonya_bar = chat_inputs
            .as_ref()
            .map(|inputs| cx.new(|cx| SonyaBar::new(inputs.bridge.clone(), domains.runtime.clone(), window, cx)));
        // The project list names the project itself.
        let project_store = ProjectStore::global(cx).map(|store| {
            cx.observe(&store, |view: &mut Self, _, cx| {
                view.sync_store(cx);
                cx.notify();
            })
        });
        // The page follows its own project's unit, so another project's changes never redraw it.
        let project_unit = ProjectStore::watch_project(&project_id.0, cx, |view: &mut Self, cx| {
            view.store_changed(cx);
            cx.notify();
        });
        let page = cx.weak_entity();
        let open_file: OpenFile = Rc::new(move |source: FileSource, _: &mut Window, cx: &mut gpui::App| {
            let _ = page.update(cx, |view, cx| view.open_file(source, cx));
        });
        let context = cx.new(|cx| AgentLoad::new(project_id.0.clone(), None, domains.clone(), open_file, cx));
        let files = cx.new(|cx| FilesView::new(project_id.0.clone(), domains.clone(), window, cx));
        let sharing =
            cx.new(|cx| crate::project::machines::sharing::View::new(project_id.clone(), domains.clone(), window, cx));
        let sharing_events = cx.subscribe_in(
            &sharing,
            window,
            |_, _, event: &crate::project::machines::sharing_notices::OpenReceivedStories, window, cx| {
                window.close_dialog(cx);
                cx.emit(ProjectViewEvent::OpenProjectRecords(event.0.clone()));
            },
        );
        let builds =
            cx.new(|cx| crate::project::machines::build_targets::View::new(project_id.clone(), domains.clone(), cx));
        let identity = cx.new(|_| Masthead::renamable_identity(domains.clone()));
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
            records_failed: false,
            archived_tickets: None,
            shared_stories: shared_stories::State::default(),
            sharing,
            _sharing_events: sharing_events,
            builds,
            filter: FlowsFilter::All,
            selected_ticket: None,
            order: Vec::new(),
            controls: HashMap::new(),
            row_errors: HashMap::new(),
            viewer: ViewerHost::default(),
            selected_commit: None,
            selected_branch: None,
            branch_error: None,
            work_limit: WORK_CHUNK,
            routines_open: false,
            work_scroll: ScrollHandle::new(),
            focus: HashMap::new(),
            failed: false,
            shown: true,
            stale: false,
            store_context: None,
            user: None,
            user_failed: false,
            tab: ProjectTab::Changes,
            pending_tab: None,
            chat_inputs,
            manage_chat: None,
            manage_chat_events: None,
            manage_chat_changes: None,
            manage_loading: false,
            manage_failed: false,
            manage_generation: 0,
            manage_provider: None,
            sonya_bar,
            _project_store: project_store,
            _project_unit: project_unit,
            identity,
            canvases,
            _canvas_events: canvas_events,
            files,
            context,
            sonya_session: None,
            open_sonya_when_ready: false,
            _watch: watch,
        };
        view.refresh(cx);
        view.refresh_user(cx);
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
        self.clear_manage_chat(cx);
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
                        let actions = view.manage_actions(cx);
                        chat.update(cx, |chat, cx| chat.set_embedded_actions(actions, cx));
                        view.manage_chat_events = Some(cx.subscribe(&chat, |_, _, event: &ChatPageEvent, cx| {
                            cx.emit(ProjectViewEvent::Chat(event.clone()));
                        }));
                        view.manage_chat_changes = Some(cx.observe(&chat, |_, _, cx| cx.notify()));
                        view.manage_chat = Some(chat);
                        view.reconcile_chat_visibility(cx);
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

    /// Opens the New ticket dialog over this project page.
    pub(crate) fn open_new_ticket(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        crate::ticket::new_ticket::open(self.project_id.clone(), self.domains.clone(), window, cx)
    }

    pub(crate) fn open_tab(&mut self, tab: ProjectTab, cx: &mut Context<Self>) {
        self.records = None;
        self.reconcile_chat_visibility(cx);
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
        self.reconcile_chat_visibility(cx);
        self.records_failed = false;
        self.archived_tickets = None;
        let service = self.domains.ticket.clone();
        let archive_project = self.project_id.0.clone();
        let archives = self.domains.runtime.spawn(async move {
            service
                .list_archived_tickets(ListArchivedTicketsInput {
                    project_id: archive_project,
                })
                .await
        });
        cx.spawn(async move |weak, cx| {
            let result = archives.await;
            let _ = weak.update(cx, |view, cx| {
                if view.records_generation != generation {
                    return;
                }
                view.archived_tickets = Some(match result {
                    Ok(Ok(output)) => Ok(output.tickets),
                    _ => Err(()),
                });
                cx.notify();
            });
        })
        .detach();
        let store = self.domains.store.clone();
        let project_id = self.project_id.0.clone();
        let task = self.domains.runtime.spawn(async move {
            store
                .query(Scope::Project, &project_id, "", |requests| {
                    let project_id = project_id.clone();
                    async move {
                        dispatch_list_execution_records(&requests, ListExecutionRecordsInput { project_id }).await
                    }
                })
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
                        view.records_unavailable_peers = output.unavailable_peers.clone();
                        view.records_truncated = output.truncated;
                        RecordsView::List(output.records.clone())
                    }
                    _ => {
                        view.records_failed = true;
                        RecordsView::List(Vec::new())
                    }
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
        let ticket_service = self.domains.ticket.clone();
        let project_id = self.project_id.0.clone();
        let task = self.domains.runtime.spawn(async move {
            let archive = if let Some(ticket_id) = record.ticket_id.clone() {
                Some(
                    ticket_service
                        .read_archived_ticket(ReadArchivedTicketInput {
                            ticket_id: TicketId(ticket_id),
                        })
                        .await,
                )
            } else {
                None
            };
            if archive.as_ref().is_some_and(Result::is_err) {
                return Err(crate::labels::ticket::ARCHIVE_UNREADABLE);
            }
            let archive = archive.and_then(Result::ok).map(|output| output.archive);
            dispatch_open_execution_record(
                &requests,
                OpenExecutionRecordInput {
                    project_id,
                    flow_id: record.flow_id,
                    execution_id: record.execution_id,
                },
            )
            .await
            .map(|output| (output, archive))
            .map_err(|_| labels::RECORDS_OPEN_FAILED)
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.records_generation != generation {
                    return;
                }
                view.records = Some(match result {
                    Ok(Ok((output, archive))) => {
                        let artifact = match archive {
                            Some(ArchivedTicketRead::Artifact(archive)) => Some(*archive),
                            _ => None,
                        };
                        let archived = artifact
                            .as_ref()
                            .map(|archive| archive.detail.clone())
                            .or(output.detail)
                            .and_then(|detail| {
                                let stage = output
                                    .columns
                                    .columns
                                    .get("stage_number")
                                    .and_then(|values| values.first())
                                    .and_then(Option::as_ref)
                                    .and_then(|value| value.parse::<usize>().ok())
                                    .or_else(|| {
                                        detail
                                            .view
                                            .ticket
                                            .entries
                                            .first()
                                            .map(|entry| entry.stage_number as usize)
                                    })?;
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
                                    artifact,
                                    selected,
                                    tab: TicketTab::Flows,
                                    canvas,
                                    files: None,
                                    capture_unavailable: false,
                                };
                                Self::sync_archived(&mut archived, cx);
                                Some(Box::new(archived))
                            });
                        RecordsView::Open(records, output.columns, archived)
                    }
                    Ok(Err(error)) => RecordsView::OpenFailed(records, error.to_owned()),
                    Err(_) => RecordsView::OpenFailed(records, labels::RECORDS_OPEN_FAILED.to_owned()),
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn open_archived_ticket(&mut self, ticket_id: TicketId, cx: &mut Context<Self>) {
        let records = match self.records.take() {
            Some(RecordsView::List(records) | RecordsView::ArtifactFailed(records, _)) => records,
            other => {
                self.records = other;
                return;
            }
        };
        self.records_generation = self.records_generation.wrapping_add(1);
        let generation = self.records_generation;
        self.records = Some(RecordsView::ArtifactOpening(records.clone()));
        let service = self.domains.ticket.clone();
        let requested = ticket_id.clone();
        let task = self.domains.runtime.spawn(async move {
            service
                .read_archived_ticket(ReadArchivedTicketInput { ticket_id })
                .await
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |view, cx| {
                if view.records_generation != generation {
                    return;
                }
                view.records = Some(match result {
                    Ok(Ok(output)) => match output.archive {
                        ArchivedTicketRead::Artifact(artifact) => {
                            let detail = artifact.detail.clone();
                            let selected = CanvasSelection {
                                stage_number: detail
                                    .view
                                    .ticket
                                    .entries
                                    .first()
                                    .map_or(1, |entry| entry.stage_number as usize),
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
                                artifact: Some(*artifact),
                                selected,
                                tab: TicketTab::Flows,
                                canvas,
                                files: None,
                                capture_unavailable: false,
                            };
                            Self::sync_archived(&mut archived, cx);
                            RecordsView::ArtifactOpen(records, Box::new(archived))
                        }
                        ArchivedTicketRead::Legacy => RecordsView::ArtifactFailed(records, requested),
                    },
                    _ => RecordsView::ArtifactFailed(records, requested),
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn select_archived(&mut self, selected: CanvasSelection, cx: &mut Context<Self>) {
        if let Some(RecordsView::Open(_, _, Some(archived)) | RecordsView::ArtifactOpen(_, archived)) =
            &mut self.records
        {
            archived.selected = selected;
            Self::sync_archived(archived, cx);
        }
    }

    fn select_archived_tab(&mut self, tab: TicketTab, cx: &mut Context<Self>) {
        if let Some(RecordsView::Open(_, _, Some(archived)) | RecordsView::ArtifactOpen(_, archived)) =
            &mut self.records
        {
            archived.tab = tab;
            if tab == TicketTab::Files && archived.files.is_none() {
                let ticket_id = archived.detail.view.ticket.id.clone();
                let domains = self.domains.clone();
                let bridge = self
                    .chat_inputs
                    .as_ref()
                    .map(|inputs| inputs.bridge.clone());
                archived.files = Some(cx.new(|cx| crate::ticket::FilesView::new(ticket_id, domains, bridge, cx)));
            }
            if let Some(files) = &archived.files {
                files.update(cx, |files, cx| {
                    files.set_shown(self.shown && tab == TicketTab::Files, cx)
                });
            }
            Self::sync_archived(archived, cx);
        }
    }

    pub(super) fn reconcile_archived_files_visibility(&mut self, cx: &mut Context<Self>) {
        if let Some(RecordsView::Open(_, _, Some(archived)) | RecordsView::ArtifactOpen(_, archived)) =
            &mut self.records
            && let Some(files) = &archived.files
        {
            files.update(cx, |files, cx| {
                files.set_shown(self.shown && archived.tab == TicketTab::Files, cx)
            });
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
        match self.domains.store.user_state() {
            None => return,
            Some(Err(())) => self.user_failed = true,
            Some(Ok(state)) => {
                let provider = state.first_touch.selected_provider.clone();
                self.user = Some(state.as_ref().clone());
                self.user_failed = false;
                if provider != self.manage_provider {
                    if let Some(provider) = provider {
                        self.bind_manage_provider(provider, cx);
                    } else {
                        self.manage_generation = self.manage_generation.wrapping_add(1);
                        self.manage_provider = None;
                        if let Some(bar) = &self.sonya_bar {
                            bar.update(cx, |bar, cx| bar.bind(None, cx));
                        }
                        self.clear_manage_chat(cx);
                        self.manage_chat_events = None;
                        self.manage_loading = false;
                        self.manage_failed = false;
                    }
                }
                if let Some(tab) = self.pending_tab.take() {
                    self.select_tab(tab, cx);
                }
            }
        }
        cx.notify();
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
                // The store announces the visit once it is recorded.
                let service = self.domains.user.clone();
                self.domains.runtime.spawn(async move {
                    let _ = service
                        .mark_view_visited(MarkViewVisitedInput { view: key })
                        .await;
                });
            }
        }
        self.records = None;
        self.records_generation = self.records_generation.wrapping_add(1);
        self.tab = tab;
        self.reconcile_chat_visibility(cx);
        if tab == ProjectTab::Files {
            self.refresh_files(cx);
        }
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
        self.save_order(cx);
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
        self.save_order(cx);
    }

    /// Saves the shown order as the project's one ticket order, which every view segments. The store takes it
    /// at once; a failed save leaves the saved order to come back on the next store change.
    fn save_order(&mut self, cx: &mut Context<Self>) {
        let (store, requests) = (self.domains.store.clone(), self.domains.requests.clone());
        let project_id = self.project_id.0.clone();
        let ticket_ids = self.order.clone();
        store.put_ticket_order(&project_id, ticket_ids.clone());
        self.domains.runtime.spawn(async move {
            if let Err(error) = dispatch_set_project_ticket_order(
                &requests,
                SetProjectTicketOrderInput {
                    project_id: project_id.clone(),
                    ticket_ids,
                },
            )
            .await
            {
                tracing::warn!(%error, %project_id, "The project's ticket order could not be saved");
                store.reload_ticket_order(&project_id);
            }
        });
        cx.notify();
    }
    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let context = CommandContext::Project(self.project_id.clone());
        let store = ProjectStore::global(cx);
        let stored = store
            .as_ref()
            .and_then(|store| store.read(cx).project(&self.project_id.0).cloned());
        let identity = stored.is_some().then(|| self.identity.clone());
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
        let archived = stored
            .as_ref()
            .or(self.project.as_ref())
            .is_some_and(|project| project.archived);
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
                    .disabled(archived)
                    .on_click(cx.listener(|view, _, window, cx| view.open_new_ticket(window, cx))),
            )
            .child(
                Button::new("project-just-do-it")
                    .icon(frame::play_icon())
                    .label(labels::JUST_DO_IT)
                    .primary()
                    .small()
                    .disabled(archived)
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
            ("now", labels::ABOUT, ProjectTab::Now, frame::TabIcon::Now),
            ("changes", labels::CHANGES, ProjectTab::Changes, frame::TabIcon::Changes),
            ("files", labels::FILES, ProjectTab::Files, frame::TabIcon::Files),
            ("context", labels::CONTEXT, ProjectTab::Context, frame::TabIcon::Context),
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
                item = item.on_click(cx.listener(move |view, _, _, cx| view.select_tab(tab, cx)));
            } else {
                item = item
                    .child(Icon::default().data(LOCK_ICON))
                    .tooltip(|window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(crate::labels::workshop::ROOM_LOCKED)
                            .build(window, cx)
                    });
            }
            if is_new {
                item = item.child(div().size(px(6.0)).rounded_full().bg(cx.theme().primary));
            }
            tabs = tabs.child(item);
        }
        div()
            .h_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap_3()
            .child(tabs)
    }

    /// Work's tickets, at the top of the tab.
    fn tickets_body(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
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
        tickets
    }

    /// Work's routines, docked at the bottom above the status bar: a header that folds them away, then the
    /// routines in their own short scroll when open.
    pub(super) fn routines_body(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        let note = move |text: &'static str| {
            div()
                .py(px(12.0))
                .text_size(px(12.0))
                .text_color(muted)
                .child(text)
        };
        let header = div()
            .id("project-routines-toggle")
            .flex()
            .items_center()
            .gap_2()
            .cursor_pointer()
            .on_click(cx.listener(|view, _, _, cx| {
                view.routines_open = !view.routines_open;
                cx.notify();
            }))
            .child(
                Icon::new(if self.routines_open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .text_color(muted),
            )
            .child({
                let new_routine = Button::new("project-new-routine")
                    .label(labels::NEW_ROUTINE)
                    .outline()
                    .on_click(cx.listener(|view, _, window, cx| {
                        cx.stop_propagation();
                        view.open_new_routine(window, cx)
                    }));
                // Folded, the heading sits alone; the rule appears only above the open list.
                let heading = if self.routines_open {
                    layout::section_header_with(labels::ROUTINES, Some(new_routine), cx)
                } else {
                    layout::section_title(labels::ROUTINES, Some(new_routine))
                };
                div().flex_1().min_w_0().child(heading)
            });
        let mut tasks = div().flex().flex_col().flex_none().child(header);
        if !self.routines_open {
            // Folded, the heading keeps the page's inset above the status bar.
            return tasks.pb(px(layout::PAGE_PADDING));
        }
        let mut list = div()
            .id("project-routines-list")
            .flex()
            .flex_col()
            .max_h(px(ROUTINES_MAX_HEIGHT))
            .overflow_y_scroll();
        if self.tasks_failed {
            list = list.child(note(labels::ROUTINES_FAILED));
        } else if let Some(items) = &self.tasks {
            if items.is_empty() {
                list = list.child(note(labels::NO_ROUTINES));
            } else if !items.iter().any(|task| self.filter.matches_task(task)) {
                list = list.child(note(labels::NO_MATCHING_ROUTINES));
            }
            for task in items.iter().filter(|task| self.filter.matches_task(task)) {
                list = list.child(task_row(task, cx));
            }
        } else {
            list = list.child(layout::loading_line(labels::LOADING_ROUTINES, cx));
        }
        tasks = tasks.child(list);
        tasks
    }

    /// One project ticket row: the shared ticket row with this page's drag handle.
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
        let control = row
            .location
            .is_some()
            .then(|| self.controls.get(id).cloned())
            .flatten();
        let shown = row.view.clone();
        let handler = cx.listener(move |view, action: &RowAction, window, cx| {
            view.row_action(&shown, action, window, cx);
        });
        ticket_row(
            &row.view,
            RowParts {
                grip: Some(grip.into_any_element()),
                selected: self.selected_ticket.as_ref() == Some(id),
                error: self.row_errors.get(id).copied(),
                continue_in: control,
            },
            Rc::new(handler),
            cx,
        )
        .on_drop(cx.listener(move |view, drag: &TicketDrag, _, cx| view.move_before(&drag.id, &target, cx)))
    }

    /// Carries out a shared row's action for the ticket `shown` holds.
    fn row_action(&mut self, shown: &TicketReadView, action: &RowAction, window: &mut Window, cx: &mut Context<Self>) {
        let id = shown.ticket.id.clone();
        match action {
            RowAction::ApproveSetup => self.approve_setup(id, window, cx),
            RowAction::Approve => {
                self.row_errors.remove(&id);
                let task = approve_current_stage(self.domains.clone(), shown, None, None);
                cx.spawn(async move |weak, cx| {
                    let result = task.await;
                    let _ = weak.update(cx, |view, cx| {
                        if !matches!(result, Ok(Ok(()))) {
                            view.row_errors
                                .insert(id, crate::labels::dashboard::APPROVE_FAILED);
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            RowAction::Start => {
                self.row_errors.remove(&id);
                let task = start_current_stage(self.domains.clone(), id.clone());
                cx.spawn_in(window, async move |weak, cx| {
                    let result = task.await;
                    let _ = weak.update_in(cx, |view, window, cx| {
                        match result {
                            Ok(Ok(_)) => {}
                            Ok(Err(TicketError::SetupNotApproved)) => view.approve_setup(id, window, cx),
                            _ => {
                                view.row_errors
                                    .insert(id, crate::labels::dashboard::START_FAILED);
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            // Retry setup and Move to belong to the ticket page; a row never offers them.
            RowAction::GiveDirection
            | RowAction::Inspect
            | RowAction::RetrySetup
            | RowAction::RerunMergeBack { .. }
            | RowAction::ConfirmManualMergeBack { .. }
            | RowAction::MoveTo
            | RowAction::Share
            | RowAction::VoteNo
            | RowAction::Override
            | RowAction::RequestByMessage => cx.emit(ProjectViewEvent::OpenTicket(id)),
            RowAction::OpenTicket => cx.emit(ProjectViewEvent::OpenTicketPage(id)),
            RowAction::OpenChat(session) => cx.emit(ProjectViewEvent::OpenSession(*session)),
            RowAction::Reopen => cx.emit(ProjectViewEvent::ReopenTicket(id)),
            RowAction::Refresh => crate::ticket::commands::refresh_ticket(&self.domains, id),
            RowAction::Archive => cx.emit(ProjectViewEvent::ArchiveTicket(id)),
            RowAction::Cancel => cx.emit(ProjectViewEvent::CancelTicket(id)),
        }
    }

    fn records_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut body = div()
            .id("project-records-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_3();
        let Some(state) = &self.records else {
            return body.into_any_element();
        };
        match state {
            RecordsView::Loading => body = body.child(labels::RECORDS_LOADING),
            RecordsView::List(records) => {
                match &self.archived_tickets {
                    None => body = body.child(crate::labels::ticket::ARCHIVES_LOADING),
                    Some(Err(())) => {
                        body = body
                            .child(crate::labels::ticket::ARCHIVES_LOAD_FAILED)
                            .child(
                                Button::new("archived-list-retry")
                                    .label(crate::labels::tickets_ui::RETRY)
                                    .on_click(cx.listener(|view, _, _, cx| view.open_records(cx))),
                            );
                    }
                    Some(Ok(tickets)) => {
                        for (index, ticket) in tickets.iter().enumerate() {
                            let ticket_id = ticket.ticket_id.clone();
                            let button = Button::new(("open-archived-ticket", index))
                                .label(crate::labels::ticket::ARCHIVE_OPEN)
                                .ghost()
                                .on_click(
                                    cx.listener(move |view, _, _, cx| view.open_archived_ticket(ticket_id.clone(), cx)),
                                );
                            body = body.child(crate::components::library::list_row(
                                index == 0,
                                ticket.title.clone(),
                                Some(crate::labels::ticket::archive_state(ticket.state).into()),
                                Some(button.into_any_element()),
                                cx,
                            ));
                        }
                    }
                }
                if self.records_failed {
                    body = body.child(labels::RECORDS_FAILED);
                }
                if records.is_empty()
                    && self.records_unavailable_peers.is_empty()
                    && !self.records_truncated
                    && matches!(&self.archived_tickets, Some(Ok(tickets)) if tickets.is_empty())
                {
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
            RecordsView::ArtifactOpening(_) => body = body.child(labels::RECORDS_OPENING),
            RecordsView::ArtifactFailed(_, ticket_id) => {
                let ticket_id = ticket_id.clone();
                body = body
                    .child(
                        div()
                            .text_color(cx.theme().danger)
                            .child(crate::labels::ticket::ARCHIVE_UNREADABLE),
                    )
                    .child(
                        Button::new("archived-ticket-retry")
                            .label(crate::labels::tickets_ui::RETRY)
                            .on_click(
                                cx.listener(move |view, _, _, cx| view.open_archived_ticket(ticket_id.clone(), cx)),
                            ),
                    );
            }
            RecordsView::ArtifactOpen(_, _) => {}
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
            RecordsView::Opening(_)
                | RecordsView::Open(_, _, _)
                | RecordsView::OpenFailed(_, _)
                | RecordsView::ArtifactOpening(_)
                | RecordsView::ArtifactFailed(_, _)
                | RecordsView::ArtifactOpen(_, _)
        );
        body = body.children(in_record.then(|| {
            nav_button("records-back", Destination::Previous, labels::RECORDS_LIST).on_click(cx.listener(
                |view, _, _, cx| {
                    view.records_generation = view.records_generation.wrapping_add(1);
                    view.records = match view.records.take() {
                        Some(
                            RecordsView::Opening(records)
                            | RecordsView::Open(records, _, _)
                            | RecordsView::OpenFailed(records, _)
                            | RecordsView::ArtifactOpening(records)
                            | RecordsView::ArtifactFailed(records, _)
                            | RecordsView::ArtifactOpen(records, _),
                        ) => Some(RecordsView::List(records)),
                        _ => None,
                    };
                    view.back_to_shared_stories();
                    cx.notify();
                },
            ))
        }));
        body.into_any_element()
    }

    fn archived_frame(&self, archived: &ArchivedRecord, cx: &mut Context<Self>) -> AnyElement {
        use crate::labels::tickets_ui as ticket_labels;
        let ticket = &archived.detail.view.ticket;
        let mut tabs = div().flex().gap_3();
        for (id, text, tab) in [
            ("archived-changes", ticket_labels::CHANGES, TicketTab::Flows),
            ("archived-files", ticket_labels::FILES_TAB, TicketTab::Files),
            ("archived-context", ticket_labels::CONTEXT, TicketTab::Context),
        ] {
            tabs = tabs.child(
                Button::new(id)
                    .label(text)
                    .ghost()
                    .on_click(cx.listener(move |view, _, _, cx| view.select_archived_tab(tab, cx))),
            );
        }
        let content = if archived.tab == TicketTab::Files {
            div().children(archived.files.clone()).into_any_element()
        } else if archived.capture_unavailable {
            div()
                .child(labels::RECORDS_STAGE_UNAVAILABLE)
                .into_any_element()
        } else {
            div().child(archived.canvas.clone()).into_any_element()
        };
        let mut sections = div().flex().flex_col().gap_3();
        if let Some(artifact) = &archived.artifact {
            sections = sections.child(crate::labels::ticket::ARCHIVE_TASKS);
            for (index, task) in artifact.tasks.iter().enumerate() {
                sections = sections.child(crate::components::library::list_row(
                    index == 0,
                    task.title.clone(),
                    Some(task.progress.clone().into()),
                    None,
                    cx,
                ));
            }
            sections = sections.child(crate::labels::ticket::ARCHIVE_REVIEWS);
            for (index, review) in artifact.reviews.iter().enumerate() {
                sections = sections.child(crate::components::library::list_row(
                    index == 0,
                    review.request.clone(),
                    Some(review.result.clone().into()),
                    None,
                    cx,
                ));
            }
            sections = sections.child(crate::labels::ticket::ARCHIVE_BUILDS);
            for (index, build) in artifact.builds.iter().enumerate() {
                let mut actions = div().flex().gap_2();
                if let Some(hades::ticket::ArchivedLogAvailability::Present { stdout, stderr }) = &build.logs {
                    for (is_stdout, exists, label) in [
                        (true, stdout.is_some(), crate::labels::ticket::ARCHIVE_STDOUT),
                        (false, stderr.is_some(), crate::labels::ticket::ARCHIVE_STDERR),
                    ] {
                        if exists {
                            let entry = if is_stdout {
                                ArchivedEntry::BuildStdout { id: build.id.clone() }
                            } else {
                                ArchivedEntry::BuildStderr { id: build.id.clone() }
                            };
                            let source = FileSource::Archived {
                                ticket: ticket.id.clone(),
                                path: [build.id.as_str(), if is_stdout { ".stdout.txt" } else { ".stderr.txt" }]
                                    .concat(),
                                entry,
                            };
                            actions = actions.child(
                                Button::new((if is_stdout { "archive-stdout" } else { "archive-stderr" }, index))
                                    .label(label)
                                    .ghost()
                                    .on_click(cx.listener(move |view, _, _, cx| view.open_file(source.clone(), cx))),
                            );
                        }
                    }
                }
                sections = sections.child(crate::components::library::list_row(
                    index == 0,
                    build.name.clone(),
                    Some(build.outcome.clone().into()),
                    Some(actions.into_any_element()),
                    cx,
                ));
            }
            sections = sections.child(crate::labels::ticket::ARCHIVE_DOCUMENTS);
            for (index, document) in artifact.documents.iter().enumerate() {
                let mut versions = div().flex().gap_2();
                for version in &document.versions {
                    let source = FileSource::Archived {
                        ticket: ticket.id.clone(),
                        path: [document.title.as_str(), ".md"].concat(),
                        entry: ArchivedEntry::Document {
                            id: document.id.clone(),
                            version: version.version,
                        },
                    };
                    versions = versions.child(
                        Button::new(
                            [
                                "archive-document-version:",
                                document.id.as_str(),
                                ":",
                                &version.version.to_string(),
                            ]
                            .concat(),
                        )
                        .label(crate::labels::ticket::archive_document_version(version.version))
                        .ghost()
                        .on_click(cx.listener(move |view, _, _, cx| view.open_file(source.clone(), cx))),
                    );
                }
                sections = sections.child(crate::components::library::list_row(
                    index == 0,
                    document.title.clone(),
                    None,
                    Some(versions.into_any_element()),
                    cx,
                ));
            }
            sections = sections.child(crate::labels::ticket::ARCHIVE_CHATS);
            for (index, chat) in artifact.chats.iter().enumerate() {
                let source = FileSource::Archived {
                    ticket: ticket.id.clone(),
                    path: [chat.id.as_str(), ".json"].concat(),
                    entry: ArchivedEntry::Chat { id: chat.id.clone() },
                };
                let open = Button::new(("archive-chat", index))
                    .label(crate::labels::ticket::ARCHIVE_OPEN)
                    .ghost()
                    .on_click(cx.listener(move |view, _, _, cx| view.open_file(source.clone(), cx)));
                sections = sections.child(crate::components::library::list_row(
                    index == 0,
                    chat.id.clone(),
                    Some(chat.provider.clone().into()),
                    Some(open.into_any_element()),
                    cx,
                ));
            }
        }
        let weak = cx.weak_entity();
        let context = CommandContext::Ticket {
            ticket_id: ticket.id.clone(),
            project_id: ticket.project_id.clone(),
            gate_controls: Some(crate::ticket::commands::gate_controls(&archived.detail)),
        };
        let actions = crate::components::library::header_picker(
            "archived-actions",
            "⋯",
            vec![(
                crate::labels::ticket::EXPORT_ARCHIVE.into(),
                Rc::new(move |_, cx| {
                    let _ = weak.update(cx, |view, cx| {
                        let _ = view;
                        cx.emit(ProjectViewEvent::ExecuteCommand(
                            crate::ticket::commands::EXPORT_ARCHIVE_ID,
                            context.clone(),
                        ));
                    });
                }),
            )],
            false,
        );
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                nav_button("archived-back-to-records", Destination::Previous, labels::RECORDS_LIST).on_click(
                    cx.listener(|view, _, _, cx| {
                        view.records_generation = view.records_generation.wrapping_add(1);
                        view.records = match view.records.take() {
                            Some(RecordsView::Open(records, _, _) | RecordsView::ArtifactOpen(records, _)) => {
                                Some(RecordsView::List(records))
                            }
                            other => other,
                        };
                        cx.notify();
                    }),
                ),
            )
            .child(theme::page_heading(ticket.title.clone()))
            .children(archived.artifact.as_ref().map(|_| actions))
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
                    .child(content)
                    .when(archived.tab != TicketTab::Files, |body| body.child(sections)),
            )
            .into_any_element()
    }
}

impl ProjectView {
    /// Opens a workbook file in the shared file viewer, reading Markdown with the chat's reading settings.
    fn open_file(&mut self, source: FileSource, cx: &mut Context<Self>) {
        let reading = self
            .chat_inputs
            .as_ref()
            .map(|inputs| inputs.reading.borrow().clone())
            .unwrap_or_default();
        let domains = self.domains.clone();
        let inputs = ViewerInputs {
            load: file_loader(domains.clone()),
            attribution: None,
            open_task: None,
            settings: reader_settings(&domains, ReaderScope::SidebarViewer),
        };
        ViewerHost::open(self, source, reading, inputs, cx);
    }
}

impl ProjectView {
    /// Manage actions open modals without replacing Sonya's chat.
    fn manage_actions(&self, cx: &mut Context<Self>) -> Vec<EmbeddedAction> {
        #[derive(Clone, Copy)]
        enum Action {
            Setup,
            Builds,
            Sharing,
            Archives,
            Vault,
            Folder,
            ArchiveProject,
        }
        [
            ("manage-workspace-setup", labels::SETUP_COMMAND, Action::Setup),
            ("manage-build-access", labels::BUILD_ACCESS, Action::Builds),
            ("manage-project-sharing", labels::PROJECT_SHARING, Action::Sharing),
            ("manage-execution-records", labels::RECORDS_COMMAND, Action::Archives),
            (
                "manage-project-vault",
                crate::labels::project_vault::TITLE,
                Action::Vault,
            ),
            ("manage-project-folder", labels::CHANGE_FOLDER, Action::Folder),
            (
                "manage-archive-project",
                labels::ARCHIVE_PROJECT,
                Action::ArchiveProject,
            ),
        ]
        .into_iter()
        .filter(|(_, _, action)| {
            if matches!(action, Action::ArchiveProject) {
                return self.project.as_ref().is_some_and(|project| {
                    !project.archived && project.machine_kind == ProjectMachineKind::UserRepository
                });
            }
            !matches!(action, Action::Vault)
                || self.project.as_ref().is_some_and(|project| {
                    project.machine_kind == ProjectMachineKind::UserRepository
                        && project
                            .local_binding
                            .as_ref()
                            .and_then(|binding| binding.root.as_ref())
                            .is_some()
                })
        })
        .map(|(id, label, action)| {
            let page = cx.weak_entity();
            EmbeddedAction {
                id,
                label,
                on_click: Rc::new(move |window, cx| {
                    let _ = page.update(cx, |view, cx| match action {
                        Action::Setup => view.edit_setup(window, cx),
                        Action::Builds => {
                            view.builds.update(cx, |builds, cx| builds.refresh(cx));
                            view.open_manage_dialog(labels::BUILD_ACCESS, view.builds.clone(), window, cx);
                        }
                        Action::Sharing => {
                            view.refresh_sharing(cx);
                            view.open_manage_dialog(labels::PROJECT_SHARING, view.sharing.clone(), window, cx);
                        }
                        Action::Archives => view.open_archives_dialog(window, cx),
                        Action::ArchiveProject => crate::project::commands::open_project_archive_dialog(
                            view.project.clone(),
                            view.domains.clone(),
                            None,
                            window,
                            cx,
                        ),
                        Action::Folder => crate::project::commands::open_folder_dialog(
                            view.project_id.0.clone(),
                            view.domains.clone(),
                            window,
                            cx,
                        ),
                        Action::Vault => {
                            if let Some(root) = view
                                .project
                                .as_ref()
                                .filter(|project| project.machine_kind == ProjectMachineKind::UserRepository)
                                .and_then(|project| project.local_binding.as_ref())
                                .and_then(|binding| binding.root.clone())
                            {
                                crate::project::vault_modal::open(
                                    window,
                                    cx,
                                    view.domains.clone(),
                                    view.project_id.clone(),
                                    root,
                                );
                            }
                        }
                    });
                }),
            }
        })
        .collect()
    }

    fn open_manage_dialog<V: Render>(
        &self,
        title: &'static str,
        view: Entity<V>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.has_active_dialog(cx) {
            return;
        }
        window.open_dialog(cx, move |dialog, window, _| {
            let viewport = window.viewport_size();
            let height = (viewport.height * 0.65).min(px(640.0));
            let width = (viewport.width - px(48.0)).min(px(960.0));
            dialog.title(title).w(width).child(
                div()
                    .id("project-manage-dialog-content")
                    .h(height)
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .overflow_y_scroll()
                    .child(view.clone()),
            )
        });
    }

    pub(crate) fn open_archives_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_active_dialog(cx) {
            return;
        }
        self.open_records(cx);
        let project = cx.entity();
        let body = cx.new(|cx| ArchiveDialog {
            project: project.downgrade(),
            _project_changes: cx.observe(&project, |_, _, cx| cx.notify()),
        });
        self.open_manage_dialog(labels::RECORDS_COMMAND, body, window, cx);
    }
}

struct ArchiveDialog {
    project: WeakEntity<ProjectView>,
    _project_changes: Subscription,
}

impl Render for ArchiveDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.project
            .update(cx, |project, cx| {
                let body =
                    if let Some(RecordsView::Open(_, _, Some(archived)) | RecordsView::ArtifactOpen(_, archived)) =
                        &project.records
                    {
                        project.archived_frame(archived, cx)
                    } else {
                        project.records_body(cx)
                    };
                ViewerHost::overlay(project, div().size_full().child(body), window, cx).into_any_element()
            })
            .unwrap_or_else(|_| div().into_any_element())
    }
}

impl HostsFileViewer for ProjectView {
    fn viewer_host(&mut self) -> &mut ViewerHost {
        &mut self.viewer
    }

    fn viewer_host_ref(&self) -> &ViewerHost {
        &self.viewer
    }

    fn saved_viewer_width(&self) -> f32 {
        self.chat_inputs.as_ref().map_or_else(
            || AssistantReadingSettings::default().file_viewer_width,
            |inputs| inputs.reading.borrow().file_viewer_width,
        )
    }

    /// Persists the width into the same reading settings Chat keeps it in.
    fn save_viewer_width(&mut self, width: f32, cx: &mut Context<Self>) {
        let Some(inputs) = &self.chat_inputs else { return };
        let settings = AssistantReadingSettings {
            file_viewer_width: width,
            ..inputs.reading.borrow().clone()
        };
        let requests = self.domains.requests.clone();
        self.domains
            .runtime
            .spawn(async move { save_assistant_reading_settings(&requests, &settings).await });
        cx.notify();
    }
}

impl Render for ProjectView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(project) = &self.project {
            let root = project
                .local_binding
                .as_ref()
                .and_then(|binding| binding.root.clone());
            self.context
                .update(cx, |view, cx| view.set_project_root(root, cx));
        }
        let toolbar = self.toolbar(cx);
        let toolbar = frame::toolbar_row(toolbar, cx);
        let body = self.tickets_body(cx).into_any_element();
        let selected = self.selected_body(body, cx);
        let page = div()
            .size_full()
            .flex()
            .flex_col()
            // Manage's chat bar sits directly under the project bar, as Chat's does under its tabs.
            .gap(if self.tab == ProjectTab::Manage {
                px(0.0)
            } else {
                px(28.0)
            })
            .child(toolbar)
            .child(selected);
        ViewerHost::overlay(self, page, window, cx).into_any_element()
    }
}
