use std::{
    collections::{BTreeMap, HashMap, HashSet},
    mem,
    path::PathBuf,
    rc::Rc,
    sync::{Arc, Mutex},
};

use aves::bus::BusRpcContext;
use aves::flow::FlowExecutionId;
use corv::{
    DiscussConfigOption, DiscussError, DiscussSessionId, DiscussSessionInfo, DiscussSessionModes, DiscussStreamEvent,
    DiscussSubagentRecord, ProviderRuntimeState, SetSessionModeInput, dispatch_set_session_mode,
};
use gpui::{
    Anchor, AnyElement, AnyView, App, AsyncWindowContext, Context, Div, Entity, EventEmitter, FocusHandle, IntoElement,
    KeyDownEvent, ParentElement as _, Render, RenderOnce, SharedString, SharedUri, StyleRefinement, Subscription, Task,
    WeakEntity, Window, div, prelude::*, px, relative,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Selectable, Sizable as _, WindowExt,
    button::{ButtonVariant, ButtonVariants as _},
    input::{InputEvent, InputState},
    popover::Popover,
    select::{SearchableVec, SelectEvent, SelectState},
};
use tokio::{
    runtime::Handle,
    sync::{oneshot, watch},
};

use hades::ticket::{ApproveStageInput, ProjectId, SequenceDefinition, TicketId, TicketReadView, TicketState};
use hades::user::WorkshopRoom;
use hermes::{BridgeError, DiscussBridge, SessionIssue, SessionRevision, SessionSnapshot};

use crate::settings::store::ReadingScope;
use {
    crate::application::shell::services::file_loader,
    crate::application::theme::mono_text,
    crate::application::theme::section_heading,
    crate::application::theme::ticket_heading,
    crate::chat::EmbeddedAction,
    crate::chat::builds_rail::BuildsRail,
    crate::chat::composer::Composer,
    crate::chat::composer::ComposerEvent,
    crate::chat::fullscreen::FullscreenContent,
    crate::chat::fullscreen::FullscreenEvent,
    crate::chat::fullscreen::FullscreenView,
    crate::chat::reading::AssistantReadingView,
    crate::chat::requests::RequestsEvent,
    crate::chat::requests::RequestsView,
    crate::chat::tasks_rail::TasksRail,
    crate::chat::tool_rail::PanelClick,
    crate::chat::tool_rail::PanelNav,
    crate::chat::tool_rail::SubagentSide,
    crate::chat::tool_rail::SubagentSwitch,
    crate::chat::tool_rail::render_panel,
    crate::chat::tool_rail::render_tool_details,
    crate::chat::transcript::HistoryLoad,
    crate::chat::transcript::TranscriptAction,
    crate::chat::transcript::TranscriptControls,
    crate::chat::transcript::TranscriptExpansion,
    crate::chat::transcript::TranscriptInputs,
    crate::chat::transcript::TranscriptPane,
    crate::chat::transcript::TranscriptUiAction,
    crate::chat::transcript::TranscriptUiHandler,
    crate::chat::view_model::AcknowledgedUserTurn,
    crate::chat::view_model::AdvertisedCommand,
    crate::chat::view_model::DispatchProjection,
    crate::chat::view_model::TranscriptItem,
    crate::chat::view_model::TranscriptProjection,
    crate::chat::view_model::TurnIdentity,
    crate::chat::workbook_rail::WorkbookRail,
    crate::chat::workbook_rail::WorkbookRailEvent,
    crate::commands::CommandContext,
    crate::components::Button,
    crate::components::Destination,
    crate::components::file_viewer::{FileSource, HostsFileViewer, ViewerHost},
    crate::components::layout::info_bar,
    crate::components::layout::page_header,
    crate::components::marks::compact_track_window,
    crate::components::nav_button,
    crate::components::project_store::ProjectStore,
    crate::components::rail::RailDetail,
    crate::components::rail::scroll_panel,
    crate::components::reviews_rail::ReviewsRail,
    crate::labels::chat as labels,
    crate::labels::reviews as reviews_labels,
    crate::labels::tickets_commands as command_labels,
    crate::labels::tickets_ui as ticket_labels,
    crate::labels::workshop as workshop_labels,
    crate::project::flyover::ProjectFlyover,
    crate::project::flyover::ProjectFlyoverEvent,
    crate::settings::store::AssistantReadingSettings,
    crate::ticket::TicketFlyover,
    crate::ticket::TicketFlyoverEvent,
    crate::ticket::TicketPageEvent,
    crate::ticket::commands::gate_controls,
    crate::ticket::commands::stage_run,
    crate::ticket::review::reviews_rail,
    crate::workshop::WorkshopDestination,
};

mod agent_menu;
mod approve_moment;
mod header;
mod input_area;
mod lifecycle;
mod model_menu;
mod response_save;
mod session_details;
mod tabs;

use crate::components::model_menu::OptionChoice;
use agent_menu::AgentMenu;
use model_menu::ModelMenu;

/// The supplemental rails that can be opened from the stage bar or a Chat command.
#[derive(Clone, Copy)]
pub(super) enum Rail {
    Workbooks,
    Tasks,
    Reviews,
    Builds,
}

/// Reading width below which supplemental content moves out to the page's free space.
const SIDEBAR_OUTSIDE_BELOW: f32 = 0.6;
/// The detached sidebar stops this far from the page's right edge.
const SIDEBAR_EDGE: f32 = 8.0;

struct SessionSurface {
    builds: HashMap<DiscussSessionId, Entity<BuildsRail>>,
    tasks: HashMap<DiscussSessionId, Entity<TasksRail>>,
    workbooks: HashMap<DiscussSessionId, Entity<WorkbookRail>>,
    reviews: HashMap<DiscussSessionId, Entity<ReviewsRail>>,
    /// The phase each open Tasks and Reviews panel shows, with that phase's name when it is not the
    /// conversation's own (picked from another flow on the track).
    tasks_stage: HashMap<DiscussSessionId, (u32, Option<String>)>,
    reviews_stage: HashMap<DiscussSessionId, (u32, Option<String>)>,
    bridge: DiscussBridge,
    runtime: Handle,
    requests: Option<Entity<RequestsView>>,
    _requests_events: Option<Subscription>,
    requests_snapshot: Option<(DiscussSessionId, Vec<Arc<DiscussStreamEvent>>)>,
    fullscreen: Option<Entity<FullscreenView>>,
    _fullscreen_events: Option<Subscription>,
    focus_before_fullscreen: Option<FocusHandle>,
    page_focus: FocusHandle,
    restore_fullscreen_focus: bool,
    reading_view: Entity<AssistantReadingView>,
    alternate_reading_view: Option<(ReadingScope, Entity<AssistantReadingView>)>,
    reading_open: bool,
    reading_scope: ReadingScope,
    assistant_reading: AssistantReadingSettings,
    /// The reading settings' watch, handed to a ticket docked in the sidebar.
    reading_receiver: watch::Receiver<AssistantReadingSettings>,
    _assistant_reading_watch: Task<()>,
}

fn session_title(session: &DiscussSessionInfo) -> &str {
    if let Some(title) = session
        .display_title
        .as_deref()
        .filter(|title| !title.is_empty())
    {
        return title;
    }
    let title = session.session_name.as_str();
    if matches!(title, "Sonya" | "Sonya | Sonya") && session.team_leader_id.as_deref() == Some("chief-of-staff") {
        return crate::labels::session_names::CHIEF_OF_STAFF;
    }
    for researcher in [
        hades::user::Researcher::Phases,
        hades::user::Researcher::Context,
        hades::user::Researcher::Machines,
    ] {
        let name = researcher.stable_name();
        if title == name || title.split_once(" | ") == Some((name, name)) {
            return crate::labels::workshop::researcher_name(researcher);
        }
    }
    title
}

impl SessionSurface {
    fn new(
        bridge: DiscussBridge,
        runtime: Handle,
        context: BusRpcContext,
        assistant_reading: watch::Receiver<AssistantReadingSettings>,
        scope: ReadingScope,
        cx: &mut Context<ChatPage>,
    ) -> Self {
        let settings = assistant_reading.borrow().clone();
        let reading_receiver = assistant_reading.clone();
        let reading_watch = assistant_reading.clone();
        let reading_runtime = runtime.clone();
        let reading_view = cx.new(|cx| AssistantReadingView::new(reading_runtime, context, reading_watch, scope, cx));
        let assistant_reading_watch = ChatPage::follow_reading(assistant_reading, cx);
        Self {
            builds: HashMap::new(),
            tasks: HashMap::new(),
            workbooks: HashMap::new(),
            reviews: HashMap::new(),
            tasks_stage: HashMap::new(),
            reviews_stage: HashMap::new(),
            bridge,
            runtime,
            requests: None,
            _requests_events: None,
            requests_snapshot: None,
            fullscreen: None,
            _fullscreen_events: None,
            focus_before_fullscreen: None,
            page_focus: cx.focus_handle(),
            restore_fullscreen_focus: false,
            reading_view,
            alternate_reading_view: None,
            reading_open: false,
            assistant_reading: settings,
            reading_receiver,
            reading_scope: scope,
            _assistant_reading_watch: assistant_reading_watch,
        }
    }

    fn render_requests(
        &mut self,
        id: DiscussSessionId,
        window: &mut Window,
        cx: &mut Context<ChatPage>,
    ) -> Entity<RequestsView> {
        let pending = self
            .bridge
            .session_snapshot(id)
            .ok()
            .flatten()
            .map(|session| session.pending)
            .unwrap_or_default();
        let changed = self
            .requests_snapshot
            .as_ref()
            .is_none_or(|(session, previous)| {
                *session != id
                    || previous.len() != pending.len()
                    || previous
                        .iter()
                        .zip(&pending)
                        .any(|(old, new)| !Arc::ptr_eq(old, new))
            });
        let view = if let Some(view) = self.requests.clone() {
            if changed {
                view.update(cx, |view, cx| view.update_pending(Some(id), &pending, window, cx));
            }
            view
        } else {
            let bridge = self.bridge.clone();
            let runtime = self.runtime.clone();
            let view = cx.new(|cx| RequestsView::new(bridge, runtime, Some(id), &pending, window, cx));
            self._requests_events = Some(cx.subscribe_in(
                &view,
                window,
                |page, _, RequestsEvent::Acknowledged { session_id, focus }, window, cx| {
                    if page.session_id == Some(*session_id)
                        && !page.panel_full
                        && (focus.contains_focused(window, cx) || window.focused(cx).is_none())
                    {
                        page.focus_selected_composer(window, cx);
                    }
                    cx.notify();
                },
            ));
            view
        };
        self.requests = Some(view.clone());
        self.requests_snapshot = Some((id, pending));
        view
    }

    fn content_expansion(
        &mut self,
        session: DiscussSessionId,
        expansion: TranscriptExpansion,
        cx: &mut Context<ChatPage>,
    ) {
        let owner = match &expansion {
            TranscriptExpansion::Table { session, .. }
            | TranscriptExpansion::Image { session, .. }
            | TranscriptExpansion::Diagram { session, .. } => *session,
        };
        if owner != session {
            return;
        }
        let content = match expansion {
            TranscriptExpansion::Table { data, .. } => FullscreenContent::Table(data),
            TranscriptExpansion::Image { source, .. } => FullscreenContent::Image(SharedUri::from(source)),
            TranscriptExpansion::Diagram { image, .. } => FullscreenContent::Diagram(image),
        };
        self.open_fullscreen(content, cx);
    }

    fn open_fullscreen(&mut self, content: FullscreenContent, cx: &mut Context<ChatPage>) {
        let view = cx.new(|cx| FullscreenView::new(content, cx));
        self._fullscreen_events = Some(cx.subscribe(&view, |page, _, event, cx| match event {
            FullscreenEvent::Close => page.surface.close_fullscreen(cx),
        }));
        self.fullscreen = Some(view);
        cx.notify();
    }

    fn close_fullscreen(&mut self, cx: &mut Context<ChatPage>) {
        self.fullscreen = None;
        self._fullscreen_events = None;
        self.restore_fullscreen_focus = true;
        cx.notify();
    }

    fn fullscreen_for_render(
        &mut self,
        window: &mut Window,
        cx: &mut Context<ChatPage>,
    ) -> Option<Entity<FullscreenView>> {
        if self.restore_fullscreen_focus {
            let focus = self
                .focus_before_fullscreen
                .take()
                .unwrap_or_else(|| self.page_focus.clone());
            window.focus(&focus, cx);
            self.restore_fullscreen_focus = false;
        }
        if self.fullscreen.is_none() {
            self.focus_before_fullscreen = window.focused(cx);
        }
        self.fullscreen.clone()
    }
}

enum ProviderLoad {
    Loading,
    Failed(Arc<DiscussError>),
    Ready(Vec<ProviderRuntimeState>),
}

enum SessionListLoad {
    Loading,
    Failed(Arc<DiscussError>),
    Ready(Vec<DiscussSessionInfo>),
}

struct ComposerEntry {
    view: Entity<Composer>,
    _events: Subscription,
}

#[derive(Default)]
struct ConfigOptionsLoad {
    loading: bool,
    options: Option<Vec<DiscussConfigOption>>,
    error: Option<Arc<DiscussError>>,
}

/// One provider-advertised option bound to its retained Kit select.
struct OptionSelect {
    option_id: String,
    name: String,
    category: String,
    current: String,
    current_label: String,
    choice_count: usize,
    state: Entity<SelectState<SearchableVec<OptionChoice>>>,
    _events: Subscription,
}

struct RetainedOptions {
    connection_generation: Option<u64>,
    options: ConfigOptionsLoad,
    agent_config_option_id: Option<String>,
    option_selects: Vec<OptionSelect>,
    options_generation: u64,
    options_session_id: Option<DiscussSessionId>,
    pending_session_agent: Option<(DiscussSessionId, Option<String>)>,
    session_agent_settings_ready: bool,
    action_error: Option<Arc<BridgeError>>,
    provider_save_failed: bool,
}

/// Retained chat surface and provider-direct session launcher.
pub(crate) struct ChatPage {
    bridge: DiscussBridge,
    runtime: Handle,
    bus: BusRpcContext,
    providers: ProviderLoad,
    providers_generation: u64,
    provider_action_generation: u64,
    observed_provider_names: HashSet<String>,
    observed_ready_generations: HashMap<DiscussSessionId, u64>,
    /// Last projected revision per session, so a chunk re-syncs only the session it changed.
    session_revisions: HashMap<DiscussSessionId, SessionRevision>,
    /// Each session's flags as of the last bridge change, so rendering never copies the bridge.
    session_facts: HashMap<DiscussSessionId, SessionFacts>,
    /// The bridge's provider runtime states and app-wide issue as of the last bridge change.
    runtime_providers: Vec<ProviderRuntimeState>,
    bridge_issue: Option<SessionIssue>,
    active_transcript_sessions: HashSet<DiscussSessionId>,
    sessions: SessionListLoad,
    tabs: tabs::TabState,
    /// Chats of archived tickets, left out of the conversations list.
    archived_sessions: HashSet<DiscussSessionId>,
    data_dir: PathBuf,
    builtin_sessions: Option<HashSet<DiscussSessionId>>,
    /// The user's own team leaders, offered in work-owned conversations' agent menu.
    team_leaders: Vec<OptionChoice>,
    /// An agent-owned conversation is moving to another provider.
    switching_provider: bool,
    session_menu_open: bool,
    session_search: Option<Entity<InputState>>,
    session_search_subscription: Option<Subscription>,
    session_id: Option<DiscussSessionId>,
    requested_session: Option<DiscussSessionId>,
    requested_session_missing: bool,
    embedded_session: Option<DiscussSessionId>,
    /// A name that always replaces the session's own, e.g. for the onboarding chat.
    embedded_read_only: bool,
    hosted_info_bar: bool,
    /// The host page's own actions in an embedded chat's info bar.
    embedded_actions: Vec<EmbeddedAction>,
    composer_window: Option<AsyncWindowContext>,
    histories: HashMap<DiscussSessionId, HistoryLoad>,
    /// Where each chat's saved history continues before what is shown; absent once its start is shown.
    earlier_history: HashMap<DiscussSessionId, corv::DiscussTranscriptCursor>,
    transcripts: HashMap<DiscussSessionId, TranscriptProjection>,
    transcript_controls: HashMap<DiscussSessionId, TranscriptControls>,
    /// Per-session transcript scroll position, kept so the view can follow new messages.
    /// Cached transcript views; redrawn when this page notifies, not when the composer does.
    transcript_panes: HashMap<DiscussSessionId, Entity<TranscriptPane>>,
    reconnect_errors: HashMap<DiscussSessionId, Arc<BridgeError>>,
    created_sessions: HashSet<DiscussSessionId>,
    pending_new_defaults: HashMap<DiscussSessionId, lifecycle::PendingNewDefaults>,
    pending_session_agent: Option<(DiscussSessionId, Option<String>)>,
    session_agent_settings_ready: bool,
    restored_session_agents: HashMap<DiscussSessionId, u64>,
    /// Sessions a harness is driving after Continue in; their input stays read-only until taken back.
    harness_driven: HashSet<DiscussSessionId>,
    take_back_failed: bool,
    /// The model menu drawn in every composer's footer, mirroring the bound session.
    model_menu: Entity<ModelMenu>,
    agent_menu: Entity<AgentMenu>,
    agent_config_option_id: Option<String>,
    composers: HashMap<DiscussSessionId, ComposerEntry>,
    selecting_provider: bool,
    session_before_new_session: Option<DiscussSessionId>,
    launch_error: Option<Arc<BridgeError>>,
    provider_save_failed: bool,
    launching: bool,
    rename_input: Option<Entity<InputState>>,
    rename_input_session: Option<DiscussSessionId>,
    rename_subscription: Option<Subscription>,
    rename_draft: String,
    rename_open: bool,
    conversation_menu_open: bool,
    /// Line sent once if the bound session's saved history loads empty.
    opening_line: Option<&'static str>,
    /// Project and ticket of each saved session that is a ticket stage's session.
    session_links: HashMap<DiscussSessionId, header::SessionLink>,
    /// Project ID and name of each Sonya project chat.
    project_links: HashMap<DiscussSessionId, (ProjectId, String)>,
    /// Each provider's image folder, from Yach's chat-provider settings.
    image_dirs: BTreeMap<String, PathBuf>,
    option_selects: Vec<OptionSelect>,
    mode_cache: HashMap<DiscussSessionId, (u64, Option<DiscussSessionModes>)>,
    mode_loading: HashMap<DiscussSessionId, u64>,
    mode_select: Option<(DiscussSessionId, OptionSelect)>,
    rename_in_flight: bool,
    action_error: Option<Arc<BridgeError>>,
    workspace_open_error: Option<String>,
    histories_generation: u64,
    history_requests: HashMap<DiscussSessionId, u64>,
    sessions_generation: u64,
    options_generation: u64,
    options_sequence: u64,
    options_connection_generation: Option<u64>,
    options_session_id: Option<DiscussSessionId>,
    options: ConfigOptionsLoad,
    retained_options: HashMap<DiscussSessionId, RetainedOptions>,
    surface: SessionSurface,
    workshop_domains: Option<crate::application::shell::services::DomainServices>,
    response_save: Option<response_save::PendingResponseSave>,
    response_form: Option<(TurnIdentity, Entity<response_save::ResponseSaveForm>)>,
    response_form_events: Option<Subscription>,
    _bridge_watch: Task<()>,
    _project_store: Option<Subscription>,
    /// Follows the project store's tickets, which name each phase's session and drive the phase overview.
    _tickets_unit: Option<Subscription>,
    /// Follows the store's chat sessions.
    _sessions_unit: Option<Subscription>,
    /// Follows the store's Discuss catalog, which supplies the agent picker's team leaders.
    _catalog_unit: Option<Subscription>,
    _running_builds_unit: Option<Subscription>,
    _acp_registry: Task<()>,
    /// The project details docked in the sidebar, opened from the about bar.
    project_panel: Option<Entity<ProjectFlyover>>,
    _project_panel_events: Option<Subscription>,
    /// The ticket docked in the sidebar, opened from the about bar.
    ticket_panel: Option<Entity<TicketFlyover>>,
    /// Whether the last render showed the supplemental sidebar, which Escape closes.
    sidebar_shown: bool,
    /// Whether the sidebar's panels fill the chat area in place of the conversation.
    panel_full: bool,
    /// The track flow whose Tasks | Reviews menu is open, by entry index.
    track_menu: Option<usize>,
    /// A workbook file, ticket document or linked file open in the viewer on the right.
    viewer: ViewerHost,
    _ticket_panel_events: Option<Subscription>,
    /// The ticket whose current stage the about bar is approving.
    approving: Option<TicketId>,
    /// Why the about bar's last Approve for this ticket did not go through.
    approve_error: Option<(TicketId, &'static str)>,
    /// The band's moment after a successful Approve.
    approve_moment: Option<approve_moment::ApproveMoment>,
}

/// Whether the shown session's connection to its provider is up.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionConnection {
    Ready,
    Starting,
    Lost,
}

/// The about bar's session links: the link-back icons, then the named detail buttons.
struct SessionLinks {
    back: [AnyElement; 2],
    details: Vec<AnyElement>,
}

/// The shown conversation as the application status bar reports it.
#[derive(Clone, PartialEq)]
pub(crate) struct ShownSession {
    pub(crate) harness: String,
    pub(crate) id: DiscussSessionId,
    pub(crate) connection: SessionConnection,
    /// The connection's state in words, for the status bar's tooltip.
    pub(crate) phase: &'static str,
}

#[derive(Clone)]
pub(crate) enum ChatPageEvent {
    /// Navigate to the dashboard workspace.
    OpenDashboard,
    /// Navigate to the associated project workspace.
    OpenProject(ProjectId),
    /// Run a registered command a docked project panel asked for.
    ExecuteCommand(&'static str, CommandContext),
    /// Open the project page on its Manage tab.
    /// Open the project page with its New ticket dialog.
    NewTicket(ProjectId),
    OpenDiscussSettings,
    /// Return a harness-driven session to Yach.
    TakeBack(DiscussSessionId),
    /// Open the ticket a saved session belongs to.
    OpenTicket(Box<hades::ticket::Ticket>),
    /// Open a Workshop room, such as Phases where a phase chooses its workbook.
    OpenWorkshop(WorkshopDestination),
}

impl EventEmitter<ChatPageEvent> for ChatPage {}

impl ChatPage {
    fn retain_session_state(&mut self, id: DiscussSessionId) {
        self.retained_options.insert(
            id,
            RetainedOptions {
                connection_generation: self.options_connection_generation.or_else(|| {
                    self.bridge
                        .session_snapshot(id)
                        .ok()
                        .flatten()
                        .map(|session| session.connection_generation)
                }),
                options: mem::take(&mut self.options),
                agent_config_option_id: self.agent_config_option_id.take(),
                option_selects: mem::take(&mut self.option_selects),
                options_generation: self.options_generation,
                options_session_id: self.options_session_id.take(),
                pending_session_agent: self.pending_session_agent.take(),
                session_agent_settings_ready: mem::take(&mut self.session_agent_settings_ready),
                action_error: self.action_error.take(),
                provider_save_failed: mem::take(&mut self.provider_save_failed),
            },
        );
    }

    fn retained_generation_changed(&self, id: DiscussSessionId) -> bool {
        if self.history_requests.contains_key(&id) {
            return false;
        }
        let previous = self.restored_session_agents.get(&id).copied().or_else(|| {
            self.retained_options
                .get(&id)
                .and_then(|state| state.connection_generation)
        });
        previous.is_some_and(|generation| {
            self.bridge
                .session_snapshot(id)
                .ok()
                .flatten()
                .is_some_and(|session| session.connection_generation != generation)
        })
    }

    fn bind_session_state(&mut self, id: DiscussSessionId) -> bool {
        let Some(state) = self.retained_options.remove(&id) else {
            return false;
        };
        self.options = state.options;
        self.agent_config_option_id = state.agent_config_option_id;
        self.option_selects = state.option_selects;
        self.options_generation = state.options_generation;
        self.options_connection_generation = state.connection_generation;
        self.options_session_id = state.options_session_id;
        self.pending_session_agent = state.pending_session_agent;
        self.session_agent_settings_ready = state.session_agent_settings_ready;
        self.action_error = state.action_error;
        self.provider_save_failed = state.provider_save_failed;
        true
    }

    /// Temporarily binds the owning session and restores the selected presentation before returning.
    fn with_session_state(
        &mut self,
        id: DiscussSessionId,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Self, &mut Context<Self>),
    ) {
        if self.session_id == Some(id) {
            f(self, cx);
            return;
        }
        if !self.retained_options.contains_key(&id) {
            return;
        }
        let active = self.session_id;
        if let Some(active) = active {
            self.retain_session_state(active);
        }
        self.session_id = Some(id);
        self.bind_session_state(id);
        f(self, cx);
        self.retain_session_state(id);
        self.session_id = active;
        if let Some(active) = active {
            self.bind_session_state(active);
        }
    }

    fn providers_for_render(&self) -> Vec<ProviderRuntimeState> {
        let ProviderLoad::Ready(providers) = &self.providers else {
            return Vec::new();
        };
        providers
            .iter()
            .map(|configured| {
                self.runtime_providers
                    .iter()
                    .find(|runtime| runtime.provider_name == configured.provider_name)
                    .cloned()
                    .unwrap_or_else(|| configured.clone())
            })
            .collect()
    }

    /// The session shown, or the one still loading after a request to open it.
    pub(crate) fn current_session(&self) -> Option<DiscussSessionId> {
        self.session_id.or(self.requested_session)
    }

    /// Focuses the selected input only when it is part of the displayed session.
    pub(crate) fn focus_selected_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.surface.fullscreen.is_some()
            || self.selecting_provider
            || self.requested_session.is_some()
            || self.requested_session_missing
        {
            return;
        }
        let Some(id) = self.session_id else { return };
        if self.read_only(id) || !self.session_attached(id) {
            return;
        }
        // A tab not shown since launch has no input yet; make it now so it can take focus.
        let composer = self.ensure_composer(id, window, cx);
        composer.update(cx, |composer, cx| composer.focus_input(window, cx));
    }

    fn session_attached(&self, id: DiscussSessionId) -> bool {
        self.created_sessions.contains(&id)
            || self
                .session_facts
                .get(&id)
                .is_some_and(|session| !session.is_inspector)
    }

    pub(crate) fn workspace_open_generation(&self) -> u64 {
        self.provider_action_generation
    }

    pub(crate) fn set_workspace_open_error(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        self.workspace_open_error = error;
        cx.notify();
    }

    /// Opens a subagent's read-only session in the sidebar; the sidebar shows one item, so tool, project
    /// and ticket details close.
    fn open_subagent(&mut self, session: DiscussSessionId, capture_id: &str, cx: &mut Context<Self>) {
        if let Some(controls) = self.transcript_controls.get_mut(&session) {
            controls.close_tool();
        }
        self.close_sidebar_panels();
        if let Some(entry) = self.composers.get(&session) {
            entry
                .view
                .update(cx, |composer, cx| composer.open_subagent(capture_id, cx));
        }
        cx.notify();
    }

    /// Shows the tool call that launched a subagent in place of the subagent's chat.
    fn show_subagent_tool(&mut self, session: DiscussSessionId, capture_id: &str, cx: &mut Context<Self>) {
        let record = self.composers.get(&session).and_then(|entry| {
            entry
                .view
                .read(cx)
                .subagent_records()
                .into_iter()
                .find(|record| record.capture_id == capture_id)
        });
        let identity = record
            .as_ref()
            .and_then(|record| self.transcripts.get(&session)?.tool_identity(record));
        if let Some(entry) = self.composers.get(&session) {
            entry
                .view
                .update(cx, |composer, cx| composer.navigation_away(cx));
        }
        if let Some(identity) = identity {
            self.transcript_controls
                .entry(session)
                .or_default()
                .select_tool(identity);
        }
        cx.notify();
    }

    /// Closes the tool or subagent panel.
    fn close_supplemental(&mut self, session: DiscussSessionId, cx: &mut Context<Self>) {
        if let Some(controls) = self.transcript_controls.get_mut(&session) {
            controls.close_tool();
        }
        if let Some(entry) = self.composers.get(&session) {
            entry
                .view
                .update(cx, |composer, cx| composer.navigation_away(cx));
        }
        cx.notify();
    }

    /// Clears the sidebar before a docked panel takes it: tool details, a subagent session and the
    /// other docked panel.
    fn clear_sidebar_for_panel(&mut self, cx: &mut Context<Self>) {
        if let Some(session) = self.session_id {
            if let Some(controls) = self.transcript_controls.get_mut(&session) {
                controls.close_tool();
            }
            if let Some(entry) = self.composers.get(&session) {
                entry
                    .view
                    .update(cx, |composer, cx| composer.navigation_away(cx));
            }
        }
        self.close_sidebar_panels();
    }

    /// Docks the project's details in the sidebar, closing whatever the sidebar showed.
    fn open_project_panel(&mut self, project: ProjectId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(domains) = self.workshop_domains.clone() else {
            return;
        };
        let reuse = self
            .project_panel
            .as_ref()
            .filter(|panel| panel.read(cx).project_id() == &project)
            .cloned();
        let events = reuse.as_ref().and(self._project_panel_events.take());
        self.clear_sidebar_for_panel(cx);
        if let (Some(panel), Some(events)) = (reuse, events) {
            self.project_panel = Some(panel);
            self._project_panel_events = Some(events);
            cx.notify();
            return;
        }
        let panel = cx.new(|cx| {
            let mut panel = ProjectFlyover::new(project, domains, cx);
            panel.dock(cx);
            panel
        });
        self._project_panel_events = Some(cx.subscribe_in(&panel, window, |this, _, event, window, cx| {
            match event {
                ProjectFlyoverEvent::DismissRequested => this.close_sidebar_panels(),
                // A ticket opens in the same sidebar, as the chip beside the project's does.
                ProjectFlyoverEvent::OpenTicket(ticket) => this.open_ticket_panel(ticket.id.clone(), window, cx),
                ProjectFlyoverEvent::OpenProject(id) => cx.emit(ChatPageEvent::OpenProject(id.clone())),
                ProjectFlyoverEvent::NewTicket(id) => cx.emit(ChatPageEvent::NewTicket(id.clone())),
            }
            cx.notify();
        }));
        self.project_panel = Some(panel);
        cx.notify();
    }

    /// Docks the ticket in the sidebar, closing whatever the sidebar showed.
    fn open_ticket_panel(&mut self, ticket: TicketId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(domains) = self.workshop_domains.clone() else {
            return;
        };
        let reuse = self
            .ticket_panel
            .as_ref()
            .filter(|panel| panel.read(cx).ticket_id() == &ticket)
            .cloned();
        let events = reuse.as_ref().and(self._ticket_panel_events.take());
        self.clear_sidebar_for_panel(cx);
        if let (Some(panel), Some(events)) = (reuse, events) {
            self.ticket_panel = Some(panel);
            self._ticket_panel_events = Some(events);
            cx.notify();
            return;
        }
        let bridge = self.bridge.clone();
        let reading = self.surface.reading_receiver.clone();
        let panel = cx.new(|cx| {
            let mut panel = TicketFlyover::new(ticket, domains, bridge, reading, window, cx);
            panel.dock(cx);
            panel
        });
        self._ticket_panel_events = Some(cx.subscribe_in(&panel, window, |this, _, event, window, cx| {
            match event {
                TicketFlyoverEvent::DismissRequested => this.close_sidebar_panels(),
                TicketFlyoverEvent::Page(TicketPageEvent::Chat(event)) => cx.emit(event.clone()),
                TicketFlyoverEvent::Page(TicketPageEvent::Dashboard) => cx.emit(ChatPageEvent::OpenDashboard),
                TicketFlyoverEvent::Page(TicketPageEvent::ExecuteCommand(id, context)) => {
                    cx.emit(ChatPageEvent::ExecuteCommand(id, context.clone()))
                }
                TicketFlyoverEvent::Page(TicketPageEvent::OpenSession(id)) => {
                    this.open_existing_session(*id, window, cx)
                }
                TicketFlyoverEvent::Page(TicketPageEvent::OpenProject(id)) => {
                    this.open_project_panel(id.clone(), window, cx)
                }
                TicketFlyoverEvent::Page(TicketPageEvent::NavigateProject(id)) => {
                    cx.emit(ChatPageEvent::OpenProject(id.clone()))
                }
                TicketFlyoverEvent::Page(TicketPageEvent::OpenFile(source)) => this.open_file(source.clone(), cx),
            }
            cx.notify();
        }));
        self.ticket_panel = Some(panel);
        cx.notify();
    }

    /// Escape: closes the file viewer, then full screen, then the supplemental sidebar; reports whether it did.
    fn close_sidebar(&mut self, cx: &mut Context<Self>) -> bool {
        if self.viewer.close() {
            cx.notify();
            return true;
        }
        if self.panel_full {
            self.panel_full = false;
            cx.notify();
            return true;
        }
        if !self.sidebar_shown {
            return false;
        }
        self.clear_sidebar_for_panel(cx);
        self.sidebar_shown = false;
        cx.notify();
        true
    }

    /// Opens a link in the conversation's phase workspace, or its project folder for project conversations.
    fn open_linked_file(&mut self, id: DiscussSessionId, path: String, cx: &mut Context<Self>) {
        if let Some(link) = self.session_links.get(&id) {
            let ticket = &link.view().ticket;
            if let Some(entry) = link.here().and_then(|index| ticket.entries.get(index)) {
                self.open_file(FileSource::phase(ticket.id.clone(), entry.stage_number, &path), cx);
            }
            return;
        }
        let root = self.project_links.get(&id).and_then(|(project, _)| {
            ProjectStore::global(cx)?
                .read(cx)
                .project(&project.0)?
                .local_binding
                .as_ref()?
                .root
                .clone()
        });
        if let Some(root) = root {
            self.open_file(FileSource::linked(root, &path), cx);
        }
    }

    /// Opens a file in the viewer, reusing the open viewer.
    fn open_file(&mut self, source: FileSource, cx: &mut Context<Self>) {
        let reading = self.surface.assistant_reading.clone();
        let Some(domains) = self.workshop_domains.clone() else {
            return;
        };
        ViewerHost::open(self, source, reading, file_loader(domains), cx);
    }

    /// Lays the file viewer over the right of `root`, resizable from its left edge; the width is remembered.
    fn with_file_viewer(&self, root: Div, window: &Window, cx: &mut Context<Self>) -> Div {
        ViewerHost::overlay(self, root, window, cx)
    }

    /// The header's full-screen toggle every sidebar panel carries, with whether the panels fill the chat now.
    fn full_toggle(&self, cx: &mut Context<Self>) -> Option<(bool, PanelClick)> {
        let toggle: PanelClick = Box::new(cx.listener(|page, _, _, cx| {
            page.panel_full = !page.panel_full;
            cx.notify();
        }));
        Some((self.panel_full, toggle))
    }

    fn close_sidebar_panels(&mut self) {
        if let Some(id) = self.session_id {
            self.surface.builds.remove(&id);
            self.surface.tasks.remove(&id);
            self.surface.workbooks.remove(&id);
            self.surface.reviews.remove(&id);
            self.surface.tasks_stage.remove(&id);
            self.surface.reviews_stage.remove(&id);
        }
        self.project_panel = None;
        self._project_panel_events = None;
        self.ticket_panel = None;
        self._ticket_panel_events = None;
    }

    /// The shown conversation's harness, ID and connection, for the application status bar.
    pub(crate) fn shown_session(&self) -> Option<ShownSession> {
        let id = self.session_id.filter(|_| {
            !self.selecting_provider && self.requested_session.is_none() && !self.requested_session_missing
        })?;
        let harness = self.session_info(id)?.agent_name.clone();
        let snapshot = self
            .bridge
            .read_session(id, SessionSnapshot::without_events)
            .ok()
            .flatten();
        let (connection, phase) = match &snapshot {
            None => (SessionConnection::Starting, labels::STATUS_CONNECTING),
            Some(session) if session.connection_failed() => {
                (SessionConnection::Lost, labels::session_phase(session.phase))
            }
            Some(session) if session.is_ready() => (SessionConnection::Ready, labels::session_phase(session.phase)),
            Some(session) => (SessionConnection::Starting, labels::session_phase(session.phase)),
        };
        Some(ShownSession {
            harness,
            id,
            connection,
            phase,
        })
    }

    /// The session's project and ticket for the about bar: plain link-back icons, always present and
    /// disabled when the session has no such link, then buttons naming them that dock their details in
    /// the sidebar.
    fn render_link_buttons(&self, session: DiscussSessionId, cx: &mut Context<Self>) -> SessionLinks {
        let link = self.session_links.get(&session);
        let project = self
            .project_links
            .get(&session)
            .cloned()
            .or_else(|| link.map(|link| (link.ticket().project_id.clone(), link.project_name().to_owned())));
        let ticket = link.map(header::SessionLink::ticket).cloned();
        let project_id = project.as_ref().map(|(id, _)| id.clone());
        let mut ticket_back = Button::new("chat-ticket-page")
            .ghost()
            .small()
            .icon(Icon::new(IconName::File).with_size(px(16.0)))
            .accessibility_label(ticket_labels::OPEN_FULL_PAGE)
            .disabled(ticket.is_none());
        if let Some(ticket) = ticket.clone() {
            ticket_back = ticket_back
                .tooltip(ticket_labels::OPEN_FULL_PAGE)
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(ChatPageEvent::OpenTicket(Box::new(ticket.clone())))));
        }
        let back = [
            nav_button("chat-project-page", Destination::Project, ticket_labels::PROJECT_PAGE)
                .small()
                // An embedded chat (Manage) already sits on its project page.
                .disabled(project_id.is_none() || self.embedded_session.is_some())
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.embedded_session.is_some() {
                        return;
                    }
                    if let Some(id) = project_id.clone() {
                        cx.emit(ChatPageEvent::OpenProject(id));
                    }
                }))
                .into_any_element(),
            ticket_back.into_any_element(),
        ];
        // An embedded chat (Manage) already sits on its project page, so it needs no project chip.
        let project_details = project
            .filter(|_| self.embedded_session.is_none())
            .map(|(id, name)| {
                let avatar = ProjectStore::global(cx)
                    .and_then(|store| store.read(cx).identity(&id.0))
                    .map(|identity| identity.read(cx).avatar(18.0, cx));
                let open = self.project_panel.is_some();
                Button::new("chat-project-details")
                    .outline()
                    .small()
                    .selected(open)
                    .tooltip(labels::PROJECT_FLYOVER)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .children(avatar)
                            .child(div().max_w(px(200.0)).truncate().child(name)),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.project_panel.is_some() {
                            this.close_sidebar_panels();
                            cx.notify();
                        } else {
                            this.open_project_panel(id.clone(), window, cx);
                        }
                    }))
                    .into_any_element()
            });
        let ticket_details = ticket.map(|ticket| {
            let open = self.ticket_panel.is_some();
            let id = ticket.id.clone();
            Button::new("chat-ticket-details")
                .outline()
                .small()
                .selected(open)
                .tooltip(labels::TICKET_FLYOVER)
                .child(
                    div()
                        .max_w(px(280.0))
                        .truncate()
                        .child(ticket.title.clone()),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    if this.ticket_panel.is_some() {
                        this.close_sidebar_panels();
                        cx.notify();
                    } else {
                        this.open_ticket_panel(id.clone(), window, cx);
                    }
                }))
                .into_any_element()
        });
        let stage = link.map(|link| self.render_stage_overview(link, cx));
        SessionLinks {
            back,
            details: [project_details, ticket_details, stage]
                .into_iter()
                .flatten()
                .collect(),
        }
    }

    /// The ticket's track from the flow before this session's phase to the flow after it, then Approve when this
    /// session's stage is the current one and a gate follows it.
    fn render_stage_overview(&self, link: &header::SessionLink, cx: &mut Context<Self>) -> AnyElement {
        let view = link.view();
        let mut overview = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_3()
            .child(crate::components::frame::rule(cx));
        if let Some(here) = link.here() {
            overview = overview.child(self.render_track(view, here, cx));
        }
        let approvable = link.approvable_entry().and_then(|index| {
            let entry = view.ticket.entries.get(index)?;
            (view.ticket.state == TicketState::Active && matches!(entry.definition, SequenceDefinition::Stage { .. }))
                .then_some((entry.stage_number, entry.execution_id))
        });
        if let Some((stage, execution)) = approvable {
            let ticket = view.ticket.id.clone();
            let project = view.ticket.project_id.clone();
            let busy = self.approving.as_ref() == Some(&ticket);
            let error = self
                .approve_error
                .as_ref()
                .filter(|(failed, _)| *failed == ticket)
                .map(|(_, reason)| *reason);
            let mut approve = Button::new("chat-stage-approve")
                .primary()
                .small()
                .label(command_labels::APPROVE)
                .disabled(busy)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.approve_stage(ticket.clone(), project.clone(), stage, execution, cx)
                }));
            if let Some(reason) = error {
                approve = approve.tooltip(reason);
            }
            overview = overview.child(approve).children(error.map(|reason| {
                div()
                    .text_size(px(12.0))
                    .text_color(cx.theme().danger)
                    .child(reason)
            }));
        }
        if let Some(session) = self.session_id
            && link
                .here()
                .and_then(|index| view.ticket.entries.get(index))
                .is_some_and(|entry| matches!(entry.definition, SequenceDefinition::Stage { .. }))
        {
            overview = overview
                .child(crate::components::frame::rule(cx))
                .child(
                    Button::new("chat-workbook-rail")
                        .ghost()
                        .small()
                        .label(workshop_labels::WORKBOOK_RAIL_BUTTON)
                        .selected(self.surface.workbooks.contains_key(&session))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_rail(Rail::Workbooks, cx))),
                )
                .child(
                    Button::new("chat-tasks-rail")
                        .ghost()
                        .small()
                        .label(crate::labels::tasks::RAIL_BUTTON)
                        .selected(self.surface.tasks.contains_key(&session))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_rail(Rail::Tasks, cx))),
                )
                .child(
                    Button::new("chat-reviews-rail")
                        .ghost()
                        .small()
                        .label(reviews_labels::RAIL_BUTTON)
                        .selected(self.surface.reviews.contains_key(&session))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_rail(Rail::Reviews, cx))),
                );
        }
        if let Some(session) = self.session_id {
            let available = Self::builds_available(view);
            let mut button = Button::new("chat-builds-rail")
                .ghost()
                .small()
                .label(labels::BUILDS)
                .selected(self.surface.builds.contains_key(&session))
                .disabled(!available);
            if !available {
                button = button.tooltip(labels::BUILD_NO_CONTEXT);
            }
            overview =
                overview.child(button.on_click(cx.listener(|this, _, _, cx| this.toggle_rail(Rail::Builds, cx))));
        }
        overview.into_any_element()
    }

    fn builds_available(view: &TicketReadView) -> bool {
        view.ticket.state == TicketState::Active
            && view.ticket.entries.iter().any(|entry| {
                entry.stage_number == view.ticket.current_stage
                    && entry.status == hades::ticket::EntryStatus::Running
                    && matches!(entry.definition, SequenceDefinition::Stage { .. })
            })
    }

    /// Toggles the selected conversation's rail; historical phase panels give way to its own phase.
    pub(super) fn toggle_rail(&mut self, rail: Rail, cx: &mut Context<Self>) {
        let Some(session) = self.session_id else { return };
        let Some(link) = self.session_links.get(&session) else {
            return;
        };
        let view = link.view();
        let ticket = view.ticket.id.clone();
        let project = view.ticket.project_id.0.clone();
        if let Rail::Builds = rail {
            if Self::builds_available(view) {
                if self.surface.builds.remove(&session).is_none()
                    && let Some(domains) = self.workshop_domains.clone()
                {
                    self.clear_sidebar_for_panel(cx);
                    let rail = cx.new(|cx| BuildsRail::new(ticket, project, domains, cx));
                    self.surface.builds.insert(session, rail);
                }
                cx.notify();
            }
            return;
        }
        let Some(entry) = link.here().and_then(|index| view.ticket.entries.get(index)) else {
            return;
        };
        let SequenceDefinition::Stage { stage } = &entry.definition else {
            return;
        };
        let number = entry.stage_number;
        match rail {
            Rail::Workbooks => {
                if self.surface.workbooks.remove(&session).is_none()
                    && let Some(domains) = self.workshop_domains.clone()
                {
                    let workbook = stage.workbook.as_deref().cloned();
                    let globals = stage.global_workbooks.clone();
                    self.clear_sidebar_for_panel(cx);
                    let rail = cx.new(|cx| WorkbookRail::new(ticket, project, number, workbook, globals, domains, cx));
                    cx.subscribe(&rail, |page, _, event, cx| match event {
                        WorkbookRailEvent::OpenPhases => cx.emit(ChatPageEvent::OpenWorkshop(
                            WorkshopDestination::Researcher(WorkshopRoom::Stages),
                        )),
                        WorkbookRailEvent::OpenFile(source) => page.open_file(source.clone(), cx),
                    })
                    .detach();
                    self.surface.workbooks.insert(session, rail);
                }
            }
            Rail::Tasks => {
                let own = self
                    .surface
                    .tasks_stage
                    .get(&session)
                    .is_some_and(|(_, other)| other.is_none());
                if own {
                    self.surface.tasks.remove(&session);
                    self.surface.tasks_stage.remove(&session);
                } else {
                    let name = stage.name.clone().unwrap_or_default();
                    self.show_tasks(session, ticket, project, (number, name), false, cx);
                }
            }
            Rail::Reviews => {
                let own = self
                    .surface
                    .reviews_stage
                    .get(&session)
                    .is_some_and(|(_, other)| other.is_none());
                if own {
                    self.surface.reviews.remove(&session);
                    self.surface.reviews_stage.remove(&session);
                } else {
                    self.show_reviews(session, ticket, number, None, cx);
                }
            }
            Rail::Builds => return,
        }
        cx.notify();
    }

    /// Shows one phase's tasks in the sidebar, closing whatever it showed. `phase` is its stage number and name;
    /// `foreign` marks a phase other than the conversation's own, which the panel header names.
    fn show_tasks(
        &mut self,
        session: DiscussSessionId,
        ticket: TicketId,
        project: String,
        (stage, name): (u32, String),
        foreign: bool,
        cx: &mut Context<Self>,
    ) {
        self.clear_sidebar_for_panel(cx);
        let Some(domains) = self.workshop_domains.clone() else {
            return;
        };
        let label = foreign.then(|| name.clone());
        let weak = cx.weak_entity();
        let open_file = Rc::new(move |source, cx: &mut App| {
            let _ = weak.update(cx, |page, cx| page.open_file(source, cx));
        });
        let rail = cx.new(|cx| TasksRail::new(ticket, project, (stage, name), domains, open_file, cx));
        self.surface.tasks.insert(session, rail);
        self.surface.tasks_stage.insert(session, (stage, label));
        cx.notify();
    }

    /// Shows one phase's reviews in the sidebar, closing whatever it showed; `foreign` names a phase other than
    /// the conversation's own.
    fn show_reviews(
        &mut self,
        session: DiscussSessionId,
        ticket: TicketId,
        stage: u32,
        foreign: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.clear_sidebar_for_panel(cx);
        let Some(domains) = self.workshop_domains.clone() else {
            return;
        };
        let weak = cx.weak_entity();
        let task_host = weak.clone();
        let bridge = self.bridge.clone();
        let file_ticket = ticket.clone();
        let rail = cx.new(|cx| {
            reviews_rail(ticket, stage, domains, bridge, cx)
                .with_open_location(move |path, cx| {
                    let source = FileSource::phase(file_ticket.clone(), stage, &path);
                    let _ = weak.update(cx, |page, cx| page.open_file(source, cx));
                })
                .with_open_task(move |stage, task, cx| {
                    let _ = task_host.update(cx, |page, cx| {
                        let Some(link) = page.session_links.get(&session) else {
                            return;
                        };
                        let view = link.view();
                        let Some(entry) = view
                            .ticket
                            .entries
                            .iter()
                            .find(|entry| entry.stage_number == stage)
                        else {
                            return;
                        };
                        let SequenceDefinition::Stage { stage: definition } = &entry.definition else {
                            return;
                        };
                        let foreign = link
                            .here()
                            .and_then(|index| view.ticket.entries.get(index))
                            .is_none_or(|entry| entry.stage_number != stage);
                        page.show_tasks(
                            session,
                            view.ticket.id.clone(),
                            view.ticket.project_id.0.clone(),
                            (stage, definition.name.clone().unwrap_or_default()),
                            foreign,
                            cx,
                        );
                        if let Some(rail) = page.surface.tasks.get(&session) {
                            rail.update(cx, |rail, cx| rail.open_task(task, cx));
                        }
                    });
                })
        });
        self.surface.reviews.insert(session, rail);
        self.surface.reviews_stage.insert(session, (stage, foreign));
        cx.notify();
    }

    /// The ticket's track around this conversation's phase; every other phase's flow opens a Tasks | Reviews menu
    /// that shows that phase's tasks or reviews in the sidebar.
    fn render_track(&self, view: &TicketReadView, here: usize, cx: &mut Context<Self>) -> Div {
        let weak = cx.weak_entity();
        let open = self.track_menu;
        let session = self.session_id;
        let ticket = view.ticket.id.clone();
        let project = view.ticket.project_id.0.clone();
        let stages: Vec<Option<(u32, String)>> = view
            .ticket
            .entries
            .iter()
            .map(|entry| match &entry.definition {
                SequenceDefinition::Stage { stage } => {
                    Some((entry.stage_number, stage.name.clone().unwrap_or_default()))
                }
                _ => None,
            })
            .collect();
        let selection = cx.theme().selection;
        let wrap = move |index: usize, pill: AnyElement| -> AnyElement {
            let (Some(session), Some(Some((number, name)))) = (session, stages.get(index).cloned()) else {
                return pill;
            };
            let toggle = weak.clone();
            let menu = weak.clone();
            let (ticket, project) = (ticket.clone(), project.clone());
            Popover::new(("chat-track-menu", index))
                .anchor(Anchor::TopLeft)
                .open(open == Some(index))
                .on_open_change(move |opened, _, cx| {
                    let _ = toggle.update(cx, |page, cx| {
                        page.track_menu = opened.then_some(index);
                        cx.notify();
                    });
                })
                .trigger(FlowTrigger { pill, selected: false })
                .content(move |_, _, _| {
                    let row = |id: &'static str, label: &'static str| {
                        div()
                            .id(id)
                            .px(px(12.0))
                            .py(px(6.0))
                            .cursor_pointer()
                            .hover(move |row| row.bg(selection))
                            .child(label)
                    };
                    let (tasks, reviews) = (menu.clone(), menu.clone());
                    let (tasks_ticket, tasks_project, tasks_name) = (ticket.clone(), project.clone(), name.clone());
                    let (reviews_ticket, reviews_name) = (ticket.clone(), name.clone());
                    div()
                        .flex()
                        .flex_col()
                        .min_w(px(140.0))
                        .child(
                            row("chat-track-menu-tasks", crate::labels::tasks::RAIL_BUTTON).on_click(
                                move |_, _, cx| {
                                    let _ = tasks.update(cx, |page, cx| {
                                        page.track_menu = None;
                                        page.show_tasks(
                                            session,
                                            tasks_ticket.clone(),
                                            tasks_project.clone(),
                                            (number, tasks_name.clone()),
                                            true,
                                            cx,
                                        );
                                    });
                                },
                            ),
                        )
                        .child(
                            row("chat-track-menu-reviews", reviews_labels::RAIL_BUTTON).on_click(move |_, _, cx| {
                                let _ = reviews.update(cx, |page, cx| {
                                    page.track_menu = None;
                                    page.show_reviews(
                                        session,
                                        reviews_ticket.clone(),
                                        number,
                                        Some(reviews_name.clone()),
                                        cx,
                                    );
                                });
                            }),
                        )
                })
                .into_any_element()
        };
        compact_track_window(view, here, &wrap, cx)
    }

    /// Approves the current stage's gate after re-reading the ticket, as the dashboard row does: the
    /// ticket, stage and execution must still match and the gate must allow approval now.
    fn approve_stage(
        &mut self,
        ticket: TicketId,
        project: ProjectId,
        stage: u32,
        execution: Option<FlowExecutionId>,
        cx: &mut Context<Self>,
    ) {
        let Some(domains) = self.workshop_domains.clone() else {
            return;
        };
        self.approving = Some(ticket.clone());
        self.approve_error = None;
        let shown = self.session_id;
        let id = ticket.clone();
        let spawned = domains.runtime.clone().spawn(async move {
            // A fresh read: the approval must not rest on a held ticket.
            let detail = domains
                .store
                .fresh_ticket_detail(&id)
                .await
                .map_err(|_| command_labels::LOAD_FAILED)?;
            let controls = gate_controls(&detail);
            let current = detail
                .view
                .ticket
                .entries
                .iter()
                .find(|entry| entry.stage_number == stage);
            if detail.view.ticket.project_id != project
                || controls.stage_number != stage
                || current.and_then(|entry| entry.execution_id) != execution
            {
                return Err(command_labels::UNAVAILABLE);
            }
            if !controls.approve_enabled {
                return Err(controls
                    .approve_reason
                    .unwrap_or(command_labels::UNAVAILABLE));
            }
            let run = current
                .and_then(stage_run)
                .ok_or(command_labels::WORK_NOT_FINISHED)?;
            domains
                .ticket
                .approve_stage(ApproveStageInput {
                    ticket_id: id,
                    stage_number: stage,
                    run,
                    destination_override: None,
                    prepared_message_edit: None,
                })
                .await
                .map_err(|_| command_labels::DECISION_FAILED)?;
            Ok(detail.view.clone())
        });
        cx.spawn(async move |weak, cx| {
            let result = spawned
                .await
                .unwrap_or(Err(command_labels::DECISION_FAILED));
            let _ = weak.update(cx, |this, cx| {
                this.approving = None;
                match result {
                    Ok(view) => {
                        if let Some(shown) = shown {
                            this.begin_moment(&view, stage, shown, cx);
                        }
                    }
                    Err(reason) => this.approve_error = Some((ticket, reason)),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn response_context(&self, id: DiscussSessionId) -> (Option<TicketId>, Option<ProjectId>) {
        let ticket = self.session_links.get(&id).map(|link| link.ticket());
        let project = ticket.map(|ticket| ticket.project_id.clone()).or_else(|| {
            self.project_links
                .get(&id)
                .map(|(project, _)| project.clone())
        });
        (ticket.map(|ticket| ticket.id.clone()), project)
    }

    fn refresh_composer_contexts(&self, cx: &mut Context<Self>) {
        for (id, entry) in &self.composers {
            let (ticket, project) = self.response_context(*id);
            entry
                .view
                .update(cx, |composer, _| composer.set_response_context(ticket, project));
        }
    }

    fn ensure_composer(
        &mut self,
        id: DiscussSessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<Composer> {
        if let Some(entry) = self.composers.get(&id) {
            return entry.view.clone();
        }
        let commands = self.advertised_commands(id);
        let bridge = self.bridge.clone();
        let runtime = self.runtime.clone();
        let settings = self.surface.assistant_reading.clone();
        let model_menu: AnyView = self.model_menu.clone().into();
        let agent_menu: AnyView = self.agent_menu.clone().into();
        let workshop_domains = self.workshop_domains.clone();
        let (ticket, project) = self.response_context(id);
        let restoring_agent = self
            .pending_session_agent
            .as_ref()
            .is_some_and(|(session, _)| *session == id);
        let restored_generation = self.restored_session_agents.get(&id).copied();
        let view = cx.new(|cx| {
            let mut composer = Composer::new(id, bridge, runtime, commands, settings, window, cx);
            if restoring_agent {
                composer.hold_agent_admission();
            } else if let Some(generation) = restored_generation {
                composer.admit_agent_generation(generation, cx);
            }
            composer.set_domains(workshop_domains, cx);
            composer.set_response_context(ticket, project);
            composer.set_leading(vec![agent_menu, model_menu]);
            composer
        });
        let subscription = cx.subscribe(&view, move |this, _, event: &ComposerEvent, cx| match event {
            ComposerEvent::Expand(expansion) => {
                let owner = match expansion {
                    TranscriptExpansion::Table { session, .. }
                    | TranscriptExpansion::Image { session, .. }
                    | TranscriptExpansion::Diagram { session, .. } => *session,
                };
                this.surface.content_expansion(owner, expansion.clone(), cx);
            }
            ComposerEvent::RetireSession(session_id) => this.remove_session(*session_id, cx),
            ComposerEvent::Acknowledge(turn) => this.acknowledge_transcript(turn.clone(), cx),
            ComposerEvent::Timing(timing) => {
                this.transcripts
                    .entry(timing.session)
                    .or_default()
                    .record_timing(timing.clone());
                cx.notify();
            }
            ComposerEvent::TimingStart(start) => {
                this.sync_transcript(start.session);
                this.transcripts
                    .entry(start.session)
                    .or_default()
                    .record_start(start.clone());
                cx.notify();
            }
            ComposerEvent::TimingDiscard(session, generation, dispatch_id) => {
                if let Some(projection) = this.transcripts.get_mut(session) {
                    projection.discard_start(*generation, *dispatch_id);
                }
                cx.notify();
            }
            ComposerEvent::SaveResponse(identity, text) => this.open_response_save(identity.clone(), text.clone(), cx),
            ComposerEvent::Compact(compact) => {
                let compact = *compact;
                this.agent_menu.update(cx, |menu, cx| {
                    menu.compact = compact;
                    cx.notify();
                });
                this.model_menu.update(cx, |menu, cx| {
                    menu.compact = compact;
                    cx.notify();
                });
            }
        });
        self.composers.insert(
            id,
            ComposerEntry {
                view: view.clone(),
                _events: subscription,
            },
        );
        view
    }

    fn advertised_commands(&self, id: DiscussSessionId) -> Vec<AdvertisedCommand> {
        self.transcripts
            .get(&id)
            .and_then(|transcript| {
                transcript.items().iter().rev().find_map(|item| match item {
                    TranscriptItem::Metadata(DispatchProjection::Commands(commands)) => Some(commands.clone()),
                    _ => None,
                })
            })
            .unwrap_or_default()
    }

    fn bridge_changed(&mut self, cx: &mut Context<Self>) {
        // Read the flags in place; only a session whose revision changed is copied, to project its events.
        let Ok((sessions, runtime_providers, issue)) = self.bridge.read_snapshot(|snapshot| {
            (
                snapshot
                    .sessions
                    .iter()
                    .map(|session| SessionFacts::of(session))
                    .collect::<Vec<_>>(),
                snapshot
                    .providers
                    .iter()
                    .map(|provider| (*provider).clone())
                    .collect::<Vec<_>>(),
                snapshot.issue.cloned(),
            )
        }) else {
            return;
        };
        let mut changed = self.bridge_issue != issue || self.runtime_providers != runtime_providers;
        self.bridge_issue = issue;
        self.runtime_providers = runtime_providers;
        for session in sessions
            .iter()
            .filter(|session| !session.is_inspector && session.ready_broadcast)
        {
            if self.observed_ready_generations.get(&session.id) != Some(&session.connection_generation) {
                self.observed_ready_generations
                    .insert(session.id, session.connection_generation);
                self.load_sessions(cx);
            }
        }
        let runtime_provider_names: HashSet<_> = self
            .runtime_providers
            .iter()
            .map(|provider| provider.provider_name.clone())
            .collect();
        let provider_names_changed = self.observed_provider_names != runtime_provider_names;
        changed |= provider_names_changed;
        self.observed_provider_names = runtime_provider_names.clone();
        // The bridge holds the installed providers; a change to them, or their first listing, is taken here.
        if (provider_names_changed || !matches!(self.providers, ProviderLoad::Ready(_))) && !self.selecting_provider {
            self.load_providers(cx);
        }
        if let Some(id) = self.session_id {
            let needs_restore = self.pending_session_agent.is_none()
                && !self.pending_new_defaults.contains_key(&id)
                && self
                    .restored_session_agents
                    .get(&id)
                    .copied()
                    .or(self.options_connection_generation)
                    .is_some_and(|generation| {
                        sessions
                            .iter()
                            .any(|session| session.id == id && session.connection_generation != generation)
                    });
            if needs_restore {
                self.retry_restore(id, cx);
            }
            self.load_options_if_ready(id, cx);
        }
        let deferred: Vec<_> = sessions
            .iter()
            .filter(|session| !session.is_inspector && session.usable)
            .filter_map(|session| {
                let id = session.id;
                let state = self.retained_options.get(&id)?;
                let previous = self
                    .restored_session_agents
                    .get(&id)
                    .copied()
                    .or(state.connection_generation);
                let generation_current = self.history_requests.contains_key(&id)
                    || previous.is_none_or(|generation| generation == session.connection_generation);
                (generation_current
                    && state.options_session_id == Some(id)
                    && !state.options.loading
                    && state.options.options.is_none()
                    && state.options.error.is_none()
                    && state.action_error.is_none()
                    && (state.pending_session_agent.is_none() || state.session_agent_settings_ready))
                    .then_some(id)
            })
            .collect();
        for id in deferred {
            self.with_session_state(id, cx, |page, cx| page.load_options_if_ready(id, cx));
        }
        let live: HashSet<_> = sessions.iter().map(|session| session.id).collect();
        let before = self.session_revisions.len();
        self.session_revisions.retain(|id, _| live.contains(id));
        self.session_facts = sessions
            .iter()
            .map(|session| (session.id, session.clone()))
            .collect();
        changed |= self.session_revisions.len() != before;
        for session in sessions.iter().filter(|session| !session.is_inspector) {
            let id = session.id;
            if self.session_revisions.get(&id) == Some(&session.revision) {
                continue;
            }
            self.session_revisions.insert(id, session.revision.clone());
            changed = true;
            self.sync_transcript(id);
            let commands = self.advertised_commands(id);
            if let Some(composer) = self.composers.get(&id) {
                composer
                    .view
                    .update(cx, |composer, cx| composer.update_advertised_commands(id, commands, cx));
            }
        }
        if changed {
            cx.notify();
        }
    }

    fn rename_input(
        &mut self,
        id: DiscussSessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let title = self
            .session_info(id)
            .map(session_title)
            .unwrap_or(labels::DEFAULT_SESSION_NAME)
            .to_owned();
        if let Some(input) = &self.rename_input {
            if self.rename_input_session != Some(id) {
                self.rename_draft = title.clone();
                input.update(cx, |state, cx| state.set_value(title.clone(), window, cx));
                self.rename_input_session = Some(id);
            }
            return input.clone();
        }
        self.rename_draft = title.clone();
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value(title.clone(), window, cx);
            state
        });
        self.rename_subscription = Some(cx.subscribe(&input, |this, input, event: &InputEvent, cx| match event {
            InputEvent::Change => this.rename_draft = input.read(cx).value().to_string(),
            InputEvent::PressEnter { .. } => {
                if let Some(id) = this.rename_input_session {
                    this.rename_session(id, cx);
                }
            }
            _ => {}
        }));
        self.rename_input_session = Some(id);
        self.rename_input = Some(input.clone());
        input
    }

    fn session_info(&self, id: DiscussSessionId) -> Option<&DiscussSessionInfo> {
        let SessionListLoad::Ready(sessions) = &self.sessions else {
            return None;
        };
        sessions
            .iter()
            .find(|session| session.discuss_session_id == id)
    }

    fn transcript_action(&mut self, action: TranscriptAction, cx: &mut Context<Self>) {
        let Some(session) = self.session_id else {
            return;
        };
        let identity = match &action {
            TranscriptAction::ToggleTools(identity)
            | TranscriptAction::ToggleSubagents(identity)
            | TranscriptAction::ToggleThoughts(identity) => identity,
            TranscriptAction::ToggleTool(identity) | TranscriptAction::SelectTool(identity) => &identity.turn,
        };
        let owner = match identity {
            TurnIdentity::Live { session, .. } | TurnIdentity::Persisted { session, .. } => *session,
        };
        if owner != session {
            return;
        }
        // Selecting a tool puts its details in the sidebar, which shows one item at a time.
        if matches!(
            action,
            TranscriptAction::ToggleTool(_) | TranscriptAction::SelectTool(_)
        ) {
            self.close_sidebar_panels();
            if let Some(entry) = self.composers.get(&session) {
                entry
                    .view
                    .update(cx, |composer, cx| composer.navigation_away(cx));
            }
        }
        let selected = match &action {
            TranscriptAction::ToggleTool(identity) | TranscriptAction::SelectTool(identity) => Some(identity.clone()),
            _ => None,
        };
        let controls = self.transcript_controls.entry(session).or_default();
        match action {
            TranscriptAction::ToggleTools(identity) => controls.toggle_tools(identity),
            TranscriptAction::ToggleSubagents(identity) => controls.toggle_subagents(identity),
            TranscriptAction::ToggleThoughts(identity) => controls.toggle_thoughts(identity),
            TranscriptAction::ToggleTool(identity) => controls.toggle_tool(identity),
            TranscriptAction::SelectTool(identity) => controls.select_tool(identity),
        }
        // A subagent delegation opens on its chat; the Tool side of the switch shows the call itself.
        let launched = selected.and_then(|identity| {
            let tool = self.transcripts.get(&session)?.tool_call(&identity)?;
            let records = self
                .composers
                .get(&session)?
                .view
                .read(cx)
                .subagent_records();
            records
                .into_iter()
                .find(|record| record.child_session_id.is_some() && tool.launched(record))
                .map(|record| record.capture_id)
        });
        if let Some(capture) = launched {
            self.open_subagent(session, &capture, cx);
        }
        cx.notify();
    }

    fn sync_transcript(&mut self, id: DiscussSessionId) {
        if let Ok(Some(session)) = self.bridge.session_snapshot(id) {
            self.sync_session_transcript(&session);
        }
    }

    /// Projects one already-taken session snapshot, so a bridge change copies the state once.
    fn sync_session_transcript(&mut self, session: &SessionSnapshot) {
        let id = session.id;
        if session.turn_active {
            self.active_transcript_sessions.insert(id);
        } else {
            self.active_transcript_sessions.remove(&id);
        }
        let projection = self.transcripts.entry(id).or_default();
        projection.consume_snapshot(
            id,
            session.connection_generation,
            session.truncated_events,
            session.epoch_start_offset,
            &session.events,
        );
        self.transcript_controls
            .entry(id)
            .or_default()
            .retain_projection(projection.items());
    }

    fn acknowledge_transcript(&mut self, turn: AcknowledgedUserTurn, cx: &mut Context<Self>) {
        self.sync_transcript(turn.session);
        let Some(projection) = self.transcripts.get_mut(&turn.session) else {
            return;
        };
        projection.acknowledge_outgoing(turn);
        cx.notify();
    }

    fn open_remove_confirmation(&mut self, id: DiscussSessionId, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_remove_session(id) {
            return;
        }
        let weak = cx.weak_entity();
        let (confirmed, confirmation) = oneshot::channel();
        let confirmed = Arc::new(Mutex::new(Some(confirmed)));
        cx.spawn(async move |_, app| {
            if confirmation.await.is_ok() {
                let _ = weak.update(app, |this, cx| {
                    if let Some(composer) = this.composers.get(&id) {
                        composer.view.update(cx, |view, cx| view.retire_session(cx));
                    } else {
                        this.remove_session(id, cx);
                    }
                });
            }
        })
        .detach();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let on_confirm = Arc::clone(&confirmed);
            alert
                .title(labels::REMOVE_SESSION_TITLE)
                .description(labels::REMOVE_SESSION_DESCRIPTION)
                .confirm()
                .ok_text(labels::REMOVE_SESSION)
                .cancel_text(labels::CANCEL)
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, _, _| {
                    if let Ok(mut confirmed) = on_confirm.lock()
                        && let Some(confirmed) = confirmed.take()
                    {
                        let _ = confirmed.send(());
                    }
                    true
                })
        });
    }
    /// The transcript for `id`; rendered by its cached [`TranscriptPane`] so typing does not rebuild it.
    pub(super) fn transcript_is_displayed(&self, id: DiscussSessionId) -> bool {
        self.session_id == Some(id)
    }

    /// Routes transcript clicks for session `id` back to the page.
    pub(super) fn transcript_handler(page: WeakEntity<Self>, id: DiscussSessionId) -> TranscriptUiHandler {
        Arc::new(move |action, app| {
            let _ = page.update(app, |page, cx| match action {
                TranscriptUiAction::Action(action) => page.transcript_action(action, cx),
                TranscriptUiAction::Expand(expansion) => page.surface.content_expansion(id, expansion, cx),
                TranscriptUiAction::RetryHistory(id) => page.retry_restore(id, cx),
                TranscriptUiAction::LoadEarlier(id) => page.load_earlier(id, cx),
                TranscriptUiAction::RetryMessage(identity) => page.retry_message(id, &identity, cx),
                TranscriptUiAction::SaveResponse(identity, text) => page.open_response_save(identity, text, cx),
                TranscriptUiAction::OpenFile(path) => page.open_linked_file(id, path, cx),
                TranscriptUiAction::CopyMarkdown(identity) => {
                    let markdown = page
                        .transcripts
                        .get(&id)
                        .and_then(|transcript| transcript.turn_markdown(&identity));
                    if let Some(markdown) = markdown {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(markdown));
                    }
                }
            });
        })
    }

    /// What `render_history` renders `id` from, so the cached body can skip page changes that leave it alone.
    pub(super) fn transcript_inputs(&self, id: DiscussSessionId, cx: &App) -> TranscriptInputs {
        let session = self.session_info(id);
        TranscriptInputs {
            history: self.histories.get(&id).cloned(),
            projection: self.transcripts.get(&id).cloned(),
            controls: self.transcript_controls.get(&id).cloned(),
            reading: self.surface.assistant_reading.clone(),
            assistant_name: session.map_or_else(|| labels::DEFAULT_AGENT_NAME.to_owned(), labels::agent_display_name),
            turn_active: self.active_transcript_sessions.contains(&id),
            image_dir: session
                .and_then(|session| self.image_dirs.get(&session.agent_name))
                .cloned(),
            subagents: self
                .composers
                .get(&id)
                .map(|entry| entry.view.read(cx).subagent_records())
                .unwrap_or_default(),
        }
    }

    /// Resends the user text that preceded a failed reply through the composer's ordinary send path.
    fn retry_message(&mut self, id: DiscussSessionId, identity: &TurnIdentity, cx: &mut Context<Self>) {
        let Some(text) = self
            .transcripts
            .get(&id)
            .and_then(|transcript| transcript.user_text_before(identity))
        else {
            return;
        };
        if let Some(composer) = self.composers.get(&id) {
            composer
                .view
                .update(cx, |composer, cx| composer.send_text(&text, cx));
        }
    }

    /// Keep the provider mode select aligned with the latest stream update.
    fn sync_mode_select(&mut self, id: DiscussSessionId, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, Some(modes))) = self.mode_cache.get(&id) else {
            self.mode_select = None;
            return;
        };
        if modes.available.is_empty() {
            self.mode_select = None;
            return;
        }
        let current = self
            .transcripts
            .get(&id)
            .and_then(TranscriptProjection::current_mode)
            .unwrap_or(&modes.current_mode_id)
            .to_owned();
        if self.mode_select.as_ref().is_some_and(|(session, select)| {
            *session == id && select.current == current && select.choice_count == modes.available.len()
        }) {
            return;
        }
        let choices: Vec<OptionChoice> = modes
            .available
            .iter()
            .map(|mode| OptionChoice {
                value: mode.id.clone(),
                label: mode.name.clone().into(),
            })
            .collect();
        let current_label = modes
            .available
            .iter()
            .find(|mode| mode.id == current)
            .map_or_else(|| current.clone(), |mode| mode.name.clone());
        let count = modes.available.len();
        let state = cx.new(|cx| SelectState::new(SearchableVec::new(choices), None, window, cx).searchable(true));
        state.update(cx, |state, cx| state.set_selected_value(&current, window, cx));
        let selected = current.clone();
        let events = cx.subscribe(
            &state,
            move |this, _, event: &SelectEvent<SearchableVec<OptionChoice>>, cx| {
                if let SelectEvent::Confirm(Some(value)) = event
                    && *value != selected
                {
                    let value = value.clone();
                    let bus = this.bus.clone();
                    let spawned = this.runtime.spawn(async move {
                        dispatch_set_session_mode(
                            &bus,
                            SetSessionModeInput {
                                discuss_session_id: id,
                                mode_id: value.clone(),
                            },
                        )
                        .await
                        .map(|_| value)
                    });
                    cx.spawn(async move |weak, app| {
                        let result = spawned.await;
                        let _ = weak.update(app, |this, cx| {
                            match result {
                                Ok(Ok(value)) => {
                                    if let Some((_, Some(modes))) = this.mode_cache.get_mut(&id) {
                                        modes.current_mode_id = value;
                                    }
                                }
                                Ok(Err(error)) => tracing::warn!(%error, %id, "Could not set session mode"),
                                Err(error) => tracing::warn!(%error, %id, "Could not set session mode"),
                            }
                            this.mode_select = None;
                            cx.notify();
                        });
                    })
                    .detach();
                }
            },
        );
        self.mode_select = Some((
            id,
            OptionSelect {
                option_id: "session-mode".to_owned(),
                name: labels::SESSION_MODE.to_owned(),
                category: String::new(),
                current,
                current_label,
                choice_count: count,
                state,
                _events: events,
            },
        ));
    }

    /// Rebuild the Kit selects only when the provider's advertised options change.
    fn sync_option_selects(&mut self, id: DiscussSessionId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(options) = &self.options.options else {
            return;
        };
        let unchanged = self.option_selects.len() == options.len()
            && self
                .option_selects
                .iter()
                .zip(options)
                .all(|(select, option)| {
                    select.option_id == option.id
                        && select.current == option.value
                        && select.choice_count == option.options.len()
                });
        if unchanged {
            return;
        }
        let options = options.clone();
        self.option_selects = options
            .into_iter()
            .map(|option| {
                let choices: Vec<OptionChoice> = option
                    .options
                    .iter()
                    .map(|choice| OptionChoice {
                        value: choice.value.clone(),
                        label: choice.label.clone().into(),
                    })
                    .collect();
                let current_label = option
                    .options
                    .iter()
                    .find(|choice| choice.value == option.value)
                    .map_or_else(|| option.value.clone(), |choice| choice.label.clone());
                let state =
                    cx.new(|cx| SelectState::new(SearchableVec::new(choices), None, window, cx).searchable(true));
                let current = option.value.clone();
                state.update(cx, |state, cx| state.set_selected_value(&current, window, cx));
                let config_id = option.id.clone();
                let events = cx.subscribe(
                    &state,
                    move |this, _, event: &SelectEvent<SearchableVec<OptionChoice>>, cx| {
                        if let SelectEvent::Confirm(Some(value)) = event
                            && *value != current
                        {
                            this.set_config_option(id, config_id.clone(), value.clone(), cx);
                        }
                    },
                );
                OptionSelect {
                    choice_count: option.options.len(),
                    option_id: option.id,
                    name: option.name,
                    category: option.category,
                    current: option.value,
                    current_label,
                    state,
                    _events: events,
                }
            })
            .collect();
    }

    /// Inline failures for the bound session; healthy sessions report none.
    fn session_issues(&self, id: DiscussSessionId) -> Vec<String> {
        let mut issues = Vec::new();
        if self.embedded_session.is_some()
            && let Some(error) = &self.action_error
        {
            issues.push(labels::SESSION_ACTION_FAILED.to_owned());
            issues.push(error.to_string());
        }
        if let Some(error) = self.reconnect_errors.get(&id) {
            issues.push(labels::RECONNECT_FAILED.to_owned());
            issues.push(error.to_string());
        }
        if let Some(session) = self.session_facts.get(&id) {
            issues.extend(session.command_error.clone());
            issues.extend(session.warning.as_ref().map(labels::session_issue));
        }
        issues.extend(self.bridge_issue.as_ref().map(labels::session_issue));
        issues
    }

    fn is_disconnected(&self, id: DiscussSessionId) -> bool {
        self.reconnect_errors.contains_key(&id)
            || self
                .session_facts
                .get(&id)
                .is_some_and(|session| session.connection_failed)
    }

    fn reconnect(&mut self, id: DiscussSessionId, cx: &mut Context<Self>) {
        if let Some(session) = self.session_info(id).cloned() {
            self.reconnect_errors.remove(&id);
            self.retained_options.remove(&id);
            self.history_requests.remove(&id);
            self.restored_session_agents.remove(&id);
            self.session_id = None;
            self.select_session(session, cx);
        }
    }

    /// Compose the session’s supplemental panels without creating retained views.
    fn render_supplemental_sidebar(
        &self,
        id: DiscussSessionId,
        composer_view: Option<&Entity<Composer>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        // Supplemental content (tool details, a subagent inspector, the save-response form, project details)
        // shares one sidebar.
        let mut sidebar: Vec<AnyElement> = Vec::new();
        if let Some(rail) = self.surface.builds.get(&id) {
            let weak = cx.weak_entity();
            let close: PanelClick = Box::new(move |_, _, cx| {
                let _ = weak.update(cx, |page, cx| {
                    page.surface.builds.remove(&id);
                    cx.notify();
                });
            });
            sidebar.push(render_panel(
                labels::BUILDS,
                PanelNav {
                    back: detail_back(rail, cx),
                    full: self.full_toggle(cx),
                    scope: None,
                    identity: None,
                },
                None,
                None,
                close,
                rail.clone().into_any_element(),
                window,
                cx,
            ));
        }
        if let Some(rail) = self.surface.tasks.get(&id) {
            let weak = cx.weak_entity();
            let close: PanelClick = Box::new(move |_, _, cx| {
                let _ = weak.update(cx, |page, cx| {
                    page.surface.tasks.remove(&id);
                    page.surface.tasks_stage.remove(&id);
                    cx.notify();
                });
            });
            sidebar.push(render_panel(
                crate::labels::tasks::RAIL_TITLE,
                PanelNav {
                    back: detail_back(rail, cx),
                    full: self.full_toggle(cx),
                    scope: phase_scope(self.surface.tasks_stage.get(&id), cx),
                    identity: None,
                },
                None,
                None,
                close,
                rail.clone().into_any_element(),
                window,
                cx,
            ));
        }
        if let Some(rail) = self.surface.workbooks.get(&id) {
            let weak = cx.weak_entity();
            let close: PanelClick = Box::new(move |_, _, cx| {
                let _ = weak.update(cx, |page, cx| {
                    page.surface.workbooks.remove(&id);
                    cx.notify();
                });
            });
            sidebar.push(render_panel(
                workshop_labels::WORKBOOK_RAIL_TITLE,
                PanelNav {
                    back: None,
                    full: self.full_toggle(cx),
                    scope: None,
                    identity: None,
                },
                None,
                None,
                close,
                rail.clone().into_any_element(),
                window,
                cx,
            ));
        }
        if let Some(rail) = self.surface.reviews.get(&id) {
            let weak = cx.weak_entity();
            let close: PanelClick = Box::new(move |_, _, cx| {
                let _ = weak.update(cx, |page, cx| {
                    page.surface.reviews.remove(&id);
                    page.surface.reviews_stage.remove(&id);
                    cx.notify();
                });
            });
            sidebar.push(render_panel(
                reviews_labels::RAIL_TITLE,
                PanelNav {
                    back: detail_back(rail, cx),
                    full: self.full_toggle(cx),
                    scope: phase_scope(self.surface.reviews_stage.get(&id), cx),
                    identity: None,
                },
                None,
                None,
                close,
                rail.clone().into_any_element(),
                window,
                cx,
            ));
        }
        let records = composer_view
            .map(|composer| composer.read(cx).subagent_records())
            .unwrap_or_default();
        let selected_tool = self.transcripts.get(&id).and_then(|transcript| {
            let identity = self.transcript_controls.get(&id)?.visible_selected_tool(
                transcript.items(),
                &self.surface.assistant_reading,
                &records,
            )?;
            transcript
                .tool_call(identity)
                .map(|tool| (tool, identity.clone()))
        });
        // A subagent is one panel: its launching tool call and its own chat, switched by Tool | Chat.
        let page = cx.weak_entity();
        let close: PanelClick = {
            let page = page.clone();
            Box::new(move |_, _, cx| {
                let _ = page.update(cx, |page, cx| page.close_supplemental(id, cx));
            })
        };
        let inspector = composer_view.and_then(|composer| composer.read(cx).inspector_view());
        if let Some((view, capture)) = inspector {
            let transcript = self.transcripts.get(&id);
            let record = records.iter().find(|record| record.capture_id == capture);
            let launcher = record
                .and_then(|record| transcript?.tool_identity(record))
                .and_then(|identity| transcript?.tool_call(&identity));
            let switch = record.filter(|_| launcher.is_some()).map(|record| {
                let page = page.clone();
                SubagentSwitch {
                    agent_name: record.agent_name.clone(),
                    description: subagent_description(record),
                    model: composer_view.and_then(|composer| composer.read(cx).subagent_model(&record.capture_id)),
                    current: SubagentSide::Chat,
                    on_switch: Box::new(move |_, _, cx| {
                        let _ = page.update(cx, |page, cx| page.show_subagent_tool(id, &capture, cx));
                    }),
                }
            });
            sidebar.push(render_panel(
                labels::TOOL_DETAILS,
                PanelNav {
                    back: None,
                    full: self.full_toggle(cx),
                    scope: None,
                    identity: None,
                },
                launcher,
                switch,
                close,
                view.into_any_element(),
                window,
                cx,
            ));
        } else if let Some((tool, identity)) = selected_tool {
            let launched = records
                .iter()
                .find(|record| record.child_session_id.is_some() && tool.launched(record));
            let switch = launched.map(|record| {
                let page = page.clone();
                let capture = record.capture_id.clone();
                SubagentSwitch {
                    agent_name: record.agent_name.clone(),
                    description: subagent_description(record),
                    model: composer_view.and_then(|composer| composer.read(cx).subagent_model(&record.capture_id)),
                    current: SubagentSide::Tool,
                    on_switch: Box::new(move |_, _, cx| {
                        let _ = page.update(cx, |page, cx| page.open_subagent(id, &capture, cx));
                    }),
                }
            });
            sidebar.push(render_panel(
                labels::TOOL_DETAILS,
                PanelNav {
                    back: None,
                    full: self.full_toggle(cx),
                    scope: None,
                    identity: None,
                },
                Some(tool),
                switch,
                close,
                render_tool_details(tool, &identity, cx),
                window,
                cx,
            ));
        }
        if let Some((_, form)) = &self.response_form {
            sidebar.push(scroll_panel(
                "chat-response-scroll",
                form.clone().into_any_element(),
                window,
                cx,
            ));
        }
        if self.embedded_session.is_none() {
            if let Some(panel) = &self.project_panel {
                // The project panel wears the shared rail header: its tile and name, full screen and close.
                let (project_id, name) = {
                    let panel = panel.read(cx);
                    (panel.project_id().clone(), panel.title())
                };
                let avatar = ProjectStore::global(cx)
                    .and_then(|store| store.read(cx).identity(&project_id.0))
                    .map(|identity| identity.read(cx).avatar(18.0, cx));
                let identity = div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .children(avatar)
                    .child(div().min_w_0().truncate().child(section_heading(name)))
                    .into_any_element();
                let page = cx.weak_entity();
                let close: PanelClick = Box::new(move |_, _, cx| {
                    let _ = page.update(cx, |page, cx| {
                        page.close_sidebar_panels();
                        cx.notify();
                    });
                });
                sidebar.push(render_panel(
                    labels::PROJECT_FLYOVER,
                    PanelNav {
                        back: None,
                        full: self.full_toggle(cx),
                        scope: None,
                        identity: Some(identity),
                    },
                    None,
                    None,
                    close,
                    panel.clone().into_any_element(),
                    window,
                    cx,
                ));
            }
            if let Some(panel) = &self.ticket_panel {
                // The ticket panel wears the same shared header: the ticket's title, full screen and close.
                let title = panel
                    .read(cx)
                    .ticket(cx)
                    .map(|ticket| ticket.title)
                    .unwrap_or_default();
                let identity = div()
                    .min_w_0()
                    .truncate()
                    .child(section_heading(title))
                    .into_any_element();
                let page = cx.weak_entity();
                let close: PanelClick = Box::new(move |_, _, cx| {
                    let _ = page.update(cx, |page, cx| {
                        page.close_sidebar_panels();
                        cx.notify();
                    });
                });
                sidebar.push(render_panel(
                    labels::TICKET_FLYOVER,
                    PanelNav {
                        back: None,
                        full: self.full_toggle(cx),
                        scope: None,
                        identity: Some(identity),
                    },
                    None,
                    None,
                    close,
                    panel.clone().into_any_element(),
                    window,
                    cx,
                ));
            }
        }
        sidebar
    }

    /// The conversation and, when it is narrower than the sidebar threshold, the sidebar the page places beside it.
    fn render_session(
        &mut self,
        id: DiscussSessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (AnyElement, Option<AnyElement>) {
        // A session seen before any bridge change is projected once here; later chunks arrive through `bridge_changed`.
        let unseen = self
            .bridge
            .session_revision(id)
            .ok()
            .flatten()
            .is_some_and(|revision| self.session_revisions.get(&id) != Some(&revision));
        if unseen {
            self.bridge_changed(cx);
        }
        self.prepare_response_form(window, cx);
        let read_only = self.read_only(id);
        let requests = (!read_only).then(|| self.surface.render_requests(id, window, cx));
        let pane = self
            .transcript_panes
            .entry(id)
            .or_insert_with(|| {
                let page = cx.entity();
                cx.new(|cx| TranscriptPane::new(page, id, cx))
            })
            .clone();
        let history = pane.cached(StyleRefinement::default().flex_1().min_w_0().h_full());
        let disconnected = self.is_disconnected(id);
        if let Some(composer) = self.composers.get(&id) {
            composer
                .view
                .update(cx, |composer, cx| composer.set_connection_available(!disconnected, cx));
        }
        let has_provider_session = self.session_info(id).is_some_and(|session| {
            session
                .acp_session_id
                .as_deref()
                .is_some_and(|id| !id.is_empty())
        });
        // The message input renders only once this window is attached to the session's worker.
        let attached = self.session_attached(id);
        let composer_view = attached.then(|| {
            let composer = self.ensure_composer(id, window, cx);
            composer.update(cx, |composer, cx| {
                composer.set_read_only(read_only, cx);
                composer.set_connection_available(!disconnected, cx);
            });
            composer
        });
        let mut body = div()
            .flex()
            .flex_row()
            .gap_3()
            .flex_1()
            .min_h_0()
            .child(history);
        let sidebar = self.render_supplemental_sidebar(id, composer_view.as_ref(), window, cx);
        self.sidebar_shown = !sidebar.is_empty();
        // Full screen: the panels take the whole chat area, conversation and composer set aside until it closes.
        self.panel_full &= self.sidebar_shown;
        if self.panel_full {
            let full = div()
                .flex()
                .flex_col()
                .gap_3()
                .flex_1()
                .min_h_0()
                .w_full()
                .children(sidebar);
            return (full.into_any_element(), None);
        }
        // A wide conversation keeps the sidebar beside its transcript; a narrow one hands it to the page.
        let outside = self.sidebar_outside();
        let mut detached = None;
        if !sidebar.is_empty() {
            let column = div()
                .flex()
                .flex_col()
                .gap_3()
                .h_full()
                .min_h_0()
                .children(sidebar);
            if outside {
                detached = Some(column.size_full().into_any_element());
            } else {
                body = body.child(column.flex_shrink_0().w(gpui::rems(20.0)));
            }
        }
        let mut content = div().flex().flex_col().gap_3().flex_1().min_h_0().w_full();
        // A read-only embedded session (onboarding) shows its title only with launch limitations
        // (chat/AGENTS.md); an interactive one wears Chat's info bar instead.
        if self.embedded_session.is_some() && read_only {
            let limitation_icon = self.render_launch_limitations(id, cx);
            if limitation_icon.is_some() {
                let title = self
                    .session_info(id)
                    .map(session_title)
                    .unwrap_or(labels::TITLE)
                    .to_owned();
                content = content.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(ticket_heading(title))
                        .children(limitation_icon),
                );
            }
        }
        // Questions and permission requests dock between the transcript and the message input.
        content = content.child(body).children(requests);
        content = content.child(self.render_input_area(id, composer_view, attached, has_provider_session, cx));
        (content.into_any_element(), detached)
    }
}

/// The header mark of a Tasks or Reviews panel showing another phase than the conversation's own: that phase's
/// name in the code face, outlined in the selection colour, so the panel is not read as the current phase.
fn phase_scope(stage: Option<&(u32, Option<String>)>, cx: &App) -> Option<AnyElement> {
    let name = stage?.1.clone()?;
    let theme = cx.theme();
    Some(
        div()
            .px(px(8.0))
            .py(px(1.0))
            .rounded(px(999.0))
            .border_1()
            .border_color(theme.primary)
            .text_size(px(12.0))
            .text_color(theme.primary)
            .child(mono_text(name))
            .into_any_element(),
    )
}

/// Another phase's flow on the track, as the trigger of its Tasks | Reviews menu.
#[derive(IntoElement)]
struct FlowTrigger {
    pill: AnyElement,
    selected: bool,
}

impl Selectable for FlowTrigger {
    fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.selected
    }
}

impl RenderOnce for FlowTrigger {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        div().cursor_pointer().child(self.pill)
    }
}

impl HostsFileViewer for ChatPage {
    fn viewer_host(&mut self) -> &mut ViewerHost {
        &mut self.viewer
    }

    fn viewer_host_ref(&self) -> &ViewerHost {
        &self.viewer
    }

    fn saved_viewer_width(&self) -> f32 {
        self.surface.assistant_reading.file_viewer_width
    }

    fn save_viewer_width(&mut self, width: f32, cx: &mut Context<Self>) {
        self.surface
            .reading_view
            .update(cx, |view, cx| view.set_file_viewer_width(width, cx));
    }
}

/// The flags of one bridge session that rendering reads, kept without its events.
#[derive(Clone)]
pub(super) struct SessionFacts {
    id: DiscussSessionId,
    is_inspector: bool,
    ready_broadcast: bool,
    connection_generation: u64,
    /// Ready and not failed.
    usable: bool,
    connection_failed: bool,
    warning: Option<SessionIssue>,
    command_error: Option<String>,
    revision: SessionRevision,
    pub(super) has_pending: bool,
    pub(super) turn_active: bool,
    pub(super) live_subagents: usize,
    pub(super) mcp_status: Option<corv::DiscussMcpStatus>,
}

impl SessionFacts {
    fn of(session: &SessionSnapshot) -> Self {
        Self {
            id: session.id,
            is_inspector: session.is_inspector,
            ready_broadcast: session.ready_broadcast,
            connection_generation: session.connection_generation,
            usable: session.is_ready() && !session.connection_failed(),
            connection_failed: session.connection_failed(),
            warning: session.warning.clone(),
            command_error: session.command_error.clone(),
            revision: session.revision(),
            has_pending: !session.pending.is_empty(),
            turn_active: session.turn_active,
            live_subagents: session.live_subagents(),
            mcp_status: session.mcp_status,
        }
    }
}

impl Render for ChatPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sidebar_shown = false;
        if let Some(fullscreen) = self.surface.fullscreen_for_render(window, cx) {
            return div()
                .size_full()
                .track_focus(&self.surface.page_focus)
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                    if event.keystroke.key == "escape" {
                        this.surface.close_fullscreen(cx);
                        cx.stop_propagation();
                    }
                }))
                .child(fullscreen);
        }
        let dismiss_sidebar = cx.listener(|this, event: &KeyDownEvent, _, cx| {
            if event.keystroke.key == "escape" && !event.keystroke.modifiers.modified() && this.close_sidebar(cx) {
                cx.stop_propagation();
            }
        });
        if let Some(id) = self.embedded_session {
            let mut view = div().size_full().min_h_0().flex().flex_col();
            let mut sidebar = None;
            let mut bar = None;
            if self.session_id == Some(id) {
                // A focused chat (Manage) wears Chat's own info bar across the page.
                if !self.embedded_read_only && !self.hosted_info_bar {
                    bar = Some(info_bar(self.render_info_bar(id, window, cx), cx));
                }
                let (session, detached) = self.render_session(id, window, cx);
                view = view.child(session);
                sidebar = detached;
            } else {
                view = match &self.sessions {
                    SessionListLoad::Loading => view.child(labels::SESSIONS_LOADING),
                    SessionListLoad::Failed(error) => view
                        .child(labels::SESSION_LIST_FAILED)
                        .child(error.to_string()),
                    SessionListLoad::Ready(_) => view.child(labels::HISTORY_ONLY_SESSION),
                };
                if let Some(error) = &self.action_error {
                    view = view
                        .child(labels::SESSION_ACTION_FAILED)
                        .child(error.to_string());
                }
            }
            let column = self.reading_column(view.pb(px(crate::components::layout::PAGE_PADDING)), sidebar);
            let page = div()
                .size_full()
                .min_h_0()
                .flex()
                .flex_col()
                .children(bar)
                .child(div().flex_1().min_h_0().child(column));
            return self
                .with_file_viewer(page, window, cx)
                .track_focus(&self.surface.page_focus)
                .on_key_down(dismiss_sidebar);
        }
        let providers_for_render = self.providers_for_render();
        let shown_session = self.session_id.filter(|_| {
            !self.selecting_provider && self.requested_session.is_none() && !self.requested_session_missing
        });
        let title = shown_session
            .and_then(|id| self.session_info(id))
            .map_or(labels::TITLE, session_title)
            .to_owned();
        let title_element = self.render_title(shown_session, title, window, cx);
        // With no chat open the Resume column lists the saved sessions, so there is no about bar.
        let info_bar = shown_session.map(|id| info_bar(self.render_info_bar(id, window, cx), cx));
        let reading = shown_session.map(|_| self.render_reading_toggle(cx));
        // The tab bar: the conversation tabs (right-click or the session menu renames in place), then reading.
        let renaming = self.rename_open && shown_session.is_some();
        let tabs = (!renaming).then(|| self.render_tabs(cx).into_any_element());
        let title_element = renaming.then_some(title_element);
        let theme = cx.theme();
        let header = div()
            .w_full()
            .h_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap_3()
            .children(title_element)
            .child(div().flex_1().h_full().min_w_0().children(tabs))
            .children(reading);
        let (background, foreground) = (theme.background, theme.foreground);
        let mut page = div()
            .size_full()
            .track_focus(&self.surface.page_focus)
            .on_key_down(dismiss_sidebar)
            .flex()
            .flex_col()
            .gap_4()
            .bg(background)
            .text_color(foreground);
        let header = div()
            .flex_none()
            .flex()
            .flex_col()
            .mb(px(12.0))
            .child(page_header(header, cx))
            .children(info_bar);
        let mut sidebar = None;
        let mut expanded_panel = false;
        for provider in &providers_for_render {
            if let Some(failure) = &provider.last_failure {
                page = page.child(labels::provider_runtime_failure(
                    &provider.provider_name,
                    &failure.message,
                ));
            }
        }
        if let Some(error) = &self.action_error {
            page = page
                .child(labels::SESSION_ACTION_FAILED)
                .child(error.to_string());
        }
        if let Some(error) = &self.workspace_open_error {
            page = page
                .child(labels::SESSION_ACTION_FAILED)
                .child(error.clone());
        }
        if self.provider_save_failed {
            page = page.child(crate::labels::just_do_it::PROVIDER_SAVE_FAILED);
        }

        if self.requested_session_missing {
            page = page.child(crate::labels::tickets_ui::SESSION_NOT_FOUND);
        } else if self.requested_session.is_some() {
            page = page.child(labels::SESSIONS_LOADING);
        } else if let Some(id) = self.session_id.filter(|_| !self.selecting_provider) {
            if let Some(band) = self.moment_band(id, window, cx) {
                page = page.child(band);
            } else {
                let (session, detached) = self.render_session(id, window, cx);
                page = page.child(session);
                sidebar = detached;
                expanded_panel = self.panel_full;
            }
        } else {
            page = match &self.providers {
                ProviderLoad::Loading => page.child(labels::PROVIDERS_LOADING),
                ProviderLoad::Failed(error) => page.child(error.to_string()).child(
                    Button::new("chat-providers-retry")
                        .label(labels::RETRY_PROVIDERS)
                        .on_click(cx.listener(|this, _, _, cx| this.load_providers(cx))),
                ),
                ProviderLoad::Ready(_) if providers_for_render.is_empty() => page
                    .child(labels::PROVIDER_REQUIRED)
                    .child(
                        Button::new("chat-start-session-refresh")
                            .label(labels::NEW_SESSION)
                            .disabled(self.launching)
                            .on_click(cx.listener(|this, _, window, cx| this.start_new_session_action(window, cx))),
                    )
                    .child(
                        Button::new("chat-open-discuss-settings")
                            .label(labels::SETTINGS_DISCUSS)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(ChatPageEvent::OpenDiscussSettings))),
                    ),
                ProviderLoad::Ready(_) if providers_for_render.len() == 1 => page.child(
                    Button::new("chat-start-session")
                        .label(labels::NEW_SESSION)
                        .disabled(self.launching)
                        .on_click(cx.listener(|this, _, window, cx| this.start_new_session_action(window, cx))),
                ),
                ProviderLoad::Ready(_) => {
                    let start = self.render_provider_choices(&providers_for_render, cx);
                    let resume = self.render_resume_column(cx);
                    page.child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(48.0))
                            .child(div().flex_1().min_w_0().child(start))
                            .child(resume),
                    )
                }
            };
        }
        if self.selecting_provider && self.session_before_new_session.is_some() {
            page = page.child(
                Button::new("chat-return-to-session")
                    .label(labels::RETURN_TO_CHAT)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.return_to_chat(cx);
                    })),
            );
        }
        if self.launching {
            page = page.child(labels::SESSION_STARTING);
        }
        if let Some(error) = &self.launch_error {
            page = page.child(error.to_string());
        }
        let page = page.pb(px(crate::components::layout::PAGE_PADDING));
        let content = if expanded_panel {
            page.px(px(crate::components::layout::PAGE_PADDING))
        } else {
            self.reading_column(page, sidebar)
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(background)
            .child(header)
            .child(self.with_file_viewer(div().flex_1().min_h_0().child(content), window, cx))
    }
}

impl ChatPage {
    /// The reading width setting narrows the whole chat, header and composer included, centred in the workspace.
    fn reading_column(&self, page: Div, sidebar: Option<AnyElement>) -> Div {
        let width = self.surface.assistant_reading.content_width;
        // The detached sidebar fills the space right of the centred conversation, up to the page's 8px edge.
        let sidebar = sidebar.map(|sidebar| {
            div()
                .absolute()
                .top_0()
                .bottom(px(crate::components::layout::PAGE_PADDING))
                .left(relative((1.0 + width) / 2.0))
                .right(px(SIDEBAR_EDGE))
                .pl_3()
                .child(sidebar)
        });
        div()
            .relative()
            .size_full()
            .flex()
            .justify_center()
            .child(page.max_w(relative(width)))
            .children(sidebar)
    }

    /// Below this reading width the sidebar leaves the conversation column for the page's free space.
    fn sidebar_outside(&self) -> bool {
        self.surface.assistant_reading.content_width < SIDEBAR_OUTSIDE_BELOW
    }
}

/// The back arrow for a rail showing one of its items: the item's title, and a click that returns the rail to its list.
fn detail_back<R: RailDetail + 'static>(rail: &Entity<R>, cx: &App) -> Option<(SharedString, PanelClick)> {
    let title = rail.read(cx).detail_title()?;
    let rail = rail.downgrade();
    let back: PanelClick = Box::new(move |_, _, cx| {
        let _ = rail.update(cx, |rail, cx| rail.back(cx));
    });
    Some((title, back))
}

/// What the subagent was asked to do, as the provider reported it.
fn subagent_description(record: &DiscussSubagentRecord) -> Option<String> {
    record
        .description
        .clone()
        .or_else(|| record.fallback_capability.clone())
}

#[cfg(test)]
fn dismiss_local_after_provider_ack<T, E>(
    provider_removal: &Result<T, E>,
    dismiss: impl FnOnce() -> Result<(), BridgeError>,
) -> Option<Result<(), BridgeError>> {
    provider_removal.as_ref().ok().map(|_| dismiss())
}

#[cfg(test)]
mod tests {
    use super::dismiss_local_after_provider_ack;
    use hermes::BridgeError;

    #[test]
    fn provider_removal_failure_does_not_dismiss_local_bridge_state() {
        let provider_removal: Result<(), ()> = Err(());
        let mut dismiss_called = false;

        let result = dismiss_local_after_provider_ack(&provider_removal, || {
            dismiss_called = true;
            Ok(())
        });

        assert!(result.is_none());
        assert!(!dismiss_called);
    }

    #[test]
    fn local_dismiss_failure_is_preserved_after_provider_ack() {
        let provider_removal: Result<(), ()> = Ok(());

        let result = dismiss_local_after_provider_ack(&provider_removal, || Err(BridgeError::StateUnavailable));

        assert!(matches!(result, Some(Err(BridgeError::StateUnavailable))));
    }
}
