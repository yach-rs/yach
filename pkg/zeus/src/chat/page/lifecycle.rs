use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

use aves::bus::BusRpcContext;
use corv::{
    DiscussConfigOption, DiscussError, DiscussSessionId, DiscussSessionInfo, DiscussSessionSetup,
    DiscussTranscriptPage, ListProvidersInput, LoadSessionInput, NewSessionInput, RemoveSessionInput,
    RenameSessionInput, SetConfigOptionInput, dispatch_list_providers, dispatch_load_session, dispatch_remove_session,
    dispatch_rename_session, dispatch_set_config_option,
};
use gpui::{AppContext as _, Context, VisualContext as _, Window};
use tokio::{runtime::Handle, sync::watch};

use crate::chat::EmbeddedAction;
use crate::components::file_viewer::ViewerHost;
use crate::utils::bus_watch::watch_bridge_with;
use hades::project::SonyaScope;
use hades::ticket::ProjectId;
use hades::ticket::{ListArchivedTicketSessionsInput, dispatch_list_archived_ticket_sessions};

use super::agent_menu::load_team_leaders;
use super::{ChatPage, ConfigOptionsLoad, ProviderLoad, SessionListLoad, SessionSurface};
use hades::{
    utils::acp_registry,
    utils::config::{
        ChatProviderSettings, load_chat_provider_settings, load_last_chat_provider, load_provider_image_dirs,
        remove_chat_session_settings, save_provider_agent, save_provider_agent_model, save_provider_model_effort,
    },
};
use hermes::{BridgeError, DiscussBridge, GlobalUnit, Scope, shared};
use {
    crate::application::shell::services::DomainServices,
    crate::chat::transcript::EarlierHistory,
    crate::chat::transcript::HistoryLoad,
    crate::chat::view_model::decode_persisted,
    crate::components::project_store::ProjectStore,
    crate::labels::chat as labels,
    crate::settings::store::{AssistantReadingSettings, ReadingScope},
};

/// Attempts to select a Yach team leader after writing its files, while the provider picks them up.
/// How many saved transcript entries the chat asks Corv for at a time.
const HISTORY_PAGE: u32 = 200;
const TEAM_SELECT_RETRIES: usize = 3;
const TEAM_SELECT_DELAY: Duration = Duration::from_secs(1);

#[derive(Debug, Eq, PartialEq)]
enum ProviderStartSelection {
    Start(String),
    Choose,
    Empty,
    StaleSelection,
}

fn provider_start_selection(names: &[String], selected: Option<&str>) -> ProviderStartSelection {
    match selected {
        Some(name) if names.iter().any(|provider| provider == name) => ProviderStartSelection::Start(name.to_owned()),
        Some(_) => ProviderStartSelection::StaleSelection,
        None if names.len() == 1 => ProviderStartSelection::Start(names[0].clone()),
        None if names.is_empty() => ProviderStartSelection::Empty,
        None => ProviderStartSelection::Choose,
    }
}

fn options_response_is_current(
    current_session: Option<DiscussSessionId>,
    request_session: DiscussSessionId,
    current_generation: u64,
    request_generation: u64,
) -> bool {
    current_session == Some(request_session) && current_generation == request_generation
}

fn provider_action_is_current(current_generation: u64, action_generation: u64) -> bool {
    current_generation == action_generation
}

fn next_provider_action_generation(generation: u64) -> u64 {
    generation.wrapping_add(1)
}

fn project_links(
    associations: Vec<hades::project::SonyaScopeSession>,
    projects: &[hades::project::Project],
    sonya: Option<&hades::project::Project>,
) -> HashMap<DiscussSessionId, (ProjectId, String)> {
    associations
        .into_iter()
        .filter_map(|association| {
            let id = match association.scope {
                SonyaScope::Project { project_id } => project_id,
                SonyaScope::Application => ProjectId(sonya?.id.clone()),
            };
            projects
                .iter()
                .find(|project| project.id == id.0)
                .map(|project| (association.session_id, (id, project.name.clone())))
        })
        .collect()
}

fn is_model(option: &DiscussConfigOption) -> bool {
    option.category == "model" || option.id == "model"
}

fn is_effort(option: &DiscussConfigOption, agent_id: Option<&str>) -> bool {
    Some(option.id.as_str()) != agent_id
        && (matches!(option.category.as_str(), "thought_level" | "model_config" | "effort")
            || matches!(option.id.as_str(), "thought_level" | "model_config" | "effort"))
}

pub(super) struct PendingNewDefaults {
    provider: String,
    settings: ChatProviderSettings,
    attempted: HashSet<String>,
    in_flight: Option<(String, String)>,
}

impl ChatPage {
    /// Constructs the connected page from the shell's existing runtime inputs.
    pub(crate) fn new(
        bridge: DiscussBridge,
        runtime: Handle,
        bus: BusRpcContext,
        assistant_reading: watch::Receiver<AssistantReadingSettings>,
        domains: &DomainServices,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_scoped(
            bridge,
            runtime,
            bus,
            (assistant_reading, ReadingScope::Primary),
            domains,
            cx,
        )
    }

    fn new_scoped(
        bridge: DiscussBridge,
        runtime: Handle,
        bus: BusRpcContext,
        reading: (watch::Receiver<AssistantReadingSettings>, ReadingScope),
        domains: &DomainServices,
        cx: &mut Context<Self>,
    ) -> Self {
        let bridge_watch = watch_bridge_with(&bridge, cx, |page, cx| {
            page.bridge_changed(cx);
            page.reconcile_allowance(cx);
            page.advance_moment(cx);
        });
        let project_store = ProjectStore::global(cx).map(|store| {
            cx.observe(&store, |page: &mut Self, _, cx| {
                page.read_sessions(cx);
                if let Some(room_id) = page.tabs.selected_debate {
                    page.refresh_debate_evidence(room_id, cx);
                }
            })
        });
        let tickets_unit = ProjectStore::watch_tickets(cx, |page: &mut Self, cx| {
            page.sync_ticket_links(cx);
            page.reconcile_allowance(cx);
            page.advance_moment(cx);
            cx.notify();
        });
        // The store holds the session list and announces when it may have changed.
        let sessions_unit = ProjectStore::watch_sessions(cx, |page: &mut Self, cx| page.read_sessions(cx));
        // The agent picker's team leaders come from the store's Discuss catalog.
        let catalog_unit = ProjectStore::watch_global(GlobalUnit::DiscussCatalog, cx, |page: &mut Self, cx| {
            page.read_sessions(cx)
        });
        let running_builds_unit = ProjectStore::watch_global(GlobalUnit::RunningBuilds, cx, |_, cx| cx.notify());
        let surface = SessionSurface::new(bridge.clone(), runtime.clone(), bus.clone(), reading.0, reading.1, cx);
        let plugin_rail = crate::chat::plugin_rail::PluginRail::new(&bridge, cx);
        let mut page = Self {
            bridge,
            runtime,
            bus,
            providers: ProviderLoad::Loading,
            providers_generation: 0,
            provider_action_generation: 0,
            observed_provider_names: HashSet::new(),
            observed_ready_generations: HashMap::new(),
            session_revisions: HashMap::new(),
            session_facts: HashMap::new(),
            runtime_providers: Vec::new(),
            bridge_issue: None,
            active_transcript_sessions: HashSet::new(),
            sessions: SessionListLoad::Loading,
            tabs: super::tabs::TabState::default(),
            archived_sessions: HashSet::new(),
            data_dir: domains.roots.data_dir().to_path_buf(),
            builtin_sessions: None,
            team_leaders: Vec::new(),
            switching_provider: false,
            session_menu_open: false,
            session_search: None,
            session_search_subscription: None,
            session_id: None,
            requested_session: None,
            requested_session_missing: false,
            embedded_session: None,
            embedded_read_only: false,
            hosted_info_bar: false,
            embedded_actions: Vec::new(),
            composer_window: None,
            histories: HashMap::new(),
            earlier_history: HashMap::new(),
            transcripts: HashMap::new(),
            requested_ticket_links: HashSet::new(),
            transcript_controls: HashMap::new(),
            transcript_panes: HashMap::new(),
            reconnect_errors: HashMap::new(),
            created_sessions: HashSet::new(),
            pending_new_defaults: HashMap::new(),
            pending_session_agent: None,
            session_agent_settings_ready: false,
            restored_session_agents: HashMap::new(),
            harness_driven: HashSet::new(),
            take_back_failed: false,
            model_menu: cx.new(|_| super::ModelMenu::default()),
            agent_menu: cx.new(|_| super::AgentMenu::default()),
            agent_config_option_id: None,
            composers: HashMap::new(),
            speaking: Default::default(),
            speech_error: None,
            selecting_provider: false,
            session_before_new_session: None,
            launch_error: None,
            provider_save_failed: false,
            launching: false,
            rename_input: None,
            rename_input_session: None,
            rename_subscription: None,
            rename_draft: String::new(),
            rename_open: false,
            conversation_menu_open: false,
            opening_line: None,
            session_links: HashMap::new(),
            project_links: HashMap::new(),
            image_dirs: Default::default(),
            option_selects: Vec::new(),
            mode_cache: HashMap::new(),
            mode_loading: HashMap::new(),
            mode_select: None,
            rename_in_flight: false,
            action_error: None,
            workspace_open_error: None,
            histories_generation: 0,
            history_requests: HashMap::new(),
            sessions_generation: 0,
            options_generation: 0,
            options_sequence: 0,
            options_connection_generation: None,
            options_session_id: None,
            options: ConfigOptionsLoad::default(),
            retained_options: HashMap::new(),
            surface,
            plugin_rail,
            workshop_domains: Some(domains.clone()),
            response_save: None,
            response_form: None,
            response_form_events: None,
            project_panel: None,
            _project_panel_events: None,
            ticket_panel: None,
            sidebar_shown: false,
            panel_full: false,
            track_menu: None,
            viewer: ViewerHost::default(),
            _ticket_panel_events: None,
            approving: None,
            approve_error: None,
            approve_moment: None,
            _bridge_watch: bridge_watch,
            allowance: Default::default(),
            _project_store: project_store,
            _tickets_unit: tickets_unit,
            _sessions_unit: sessions_unit,
            _catalog_unit: catalog_unit,
            _running_builds_unit: running_builds_unit,
            _acp_registry: crate::utils::bus_watch::follow_acp_registry(cx, |_, _| {}),
        };
        page.load_providers(cx);
        page.sync_ticket_links(cx);
        page.load_sessions(cx);
        page.load_tabs(cx);
        page
    }

    /// Construct a retained chat surface pinned to a durable session identity.
    pub(crate) fn new_embedded(
        bridge: DiscussBridge,
        domains: &DomainServices,
        reading: (watch::Receiver<AssistantReadingSettings>, ReadingScope),
        session_id: DiscussSessionId,
        read_only: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut page = Self::new_scoped(
            bridge,
            domains.runtime.clone(),
            domains.requests.clone(),
            reading,
            domains,
            cx,
        );
        page.embedded_session = Some(session_id);
        page.embedded_read_only = read_only;
        page.ensure_composer(session_id, window, cx)
            .update(cx, |composer, cx| composer.set_read_only(read_only, cx));
        page
    }

    /// Opens a never-prompted session with `line`, sent once the saved history proves it empty.
    pub(crate) fn open_with(&mut self, line: &'static str) {
        self.opening_line = Some(line);
    }

    /// The harness released this session: attach to it again so the input works.
    pub(crate) fn taken_back(&mut self, id: DiscussSessionId, cx: &mut Context<Self>) {
        self.harness_driven.remove(&id);
        self.take_back_failed = false;
        self.reconnect(id, cx);
    }

    pub(crate) fn take_back_failed(&mut self, cx: &mut Context<Self>) {
        self.take_back_failed = true;
        cx.notify();
    }

    /// Apply the freshly read durable driver without losing the retained draft.
    /// The host page's own actions, drawn in the embedded chat's info bar.
    pub(crate) fn set_embedded_actions(&mut self, actions: Vec<EmbeddedAction>, cx: &mut Context<Self>) {
        self.embedded_actions = actions;
        cx.notify();
    }

    pub(crate) fn set_embedded_read_only(&mut self, read_only: bool, reconnect: bool, cx: &mut Context<Self>) {
        if self.embedded_read_only == read_only {
            return;
        }
        self.embedded_read_only = read_only;
        if let Some(id) = self.embedded_session {
            if let Some(composer) = self.composers.get(&id) {
                composer.view.update(cx, |view, cx| {
                    view.set_read_only(read_only || reconnect, cx);
                    if !read_only && !reconnect {
                        view.resume_queued(cx);
                    }
                });
            }
            if !read_only
                && reconnect
                && let Some(session) = self.session_info(id).cloned()
            {
                self.retained_options.remove(&id);
                self.history_requests.remove(&id);
                self.session_id = None;
                self.select_session(session, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn load_providers(&mut self, cx: &mut Context<Self>) {
        self.providers_generation = self.providers_generation.wrapping_add(1);
        // The bridge holds the installed providers; until it has listed them, they are loading.
        let Some(providers) = self.bridge.installed_providers() else {
            self.providers = ProviderLoad::Loading;
            cx.notify();
            return;
        };
        self.providers = ProviderLoad::Ready(providers);
        // Choices render with bundled marks at once; registry marks appear when the cached registry is read.
        let registry = self.runtime.spawn(acp_registry::load());
        cx.spawn(async move |weak, app| {
            if registry.await.is_ok_and(|loaded| loaded.is_ok()) {
                let _ = weak.update(app, |_, cx| cx.notify());
            }
        })
        .detach();
        cx.notify();
    }

    fn refresh_providers_for_start(&mut self, selected: Option<String>, cx: &mut Context<Self>) {
        self.providers_generation = self.providers_generation.wrapping_add(1);
        let providers_generation = self.providers_generation;
        let action_generation = self.provider_action_generation;
        self.providers = ProviderLoad::Loading;
        let bus = self.bus.clone();
        let runtime = self.runtime.clone();
        let task = runtime.spawn(async move {
            let selected = match selected {
                Some(selected) => Some(selected),
                None => load_last_chat_provider(&bus).await.ok().flatten(),
            };
            (dispatch_list_providers(&bus, ListProvidersInput {}).await, selected)
        });
        cx.spawn(async move |weak, app| {
            let Ok((result, selected)) = task.await else { return };
            let _ = weak.update(app, |this, cx| {
                if this.providers_generation != providers_generation
                    || !provider_action_is_current(this.provider_action_generation, action_generation)
                {
                    return;
                }
                let providers = match result {
                    Ok(output) => output.providers,
                    Err(error) => {
                        this.providers = ProviderLoad::Failed(Arc::new(error));
                        this.selecting_provider = false;
                        cx.notify();
                        return;
                    }
                };
                let names = providers
                    .iter()
                    .map(|provider| provider.provider_name.clone())
                    .collect::<Vec<_>>();
                this.providers = ProviderLoad::Ready(providers);
                match provider_start_selection(&names, selected.as_deref()) {
                    ProviderStartSelection::Start(name) => {
                        this.selecting_provider = false;
                        this.start_new_session(name, cx);
                    }
                    ProviderStartSelection::StaleSelection => this.selecting_provider = false,
                    ProviderStartSelection::Choose | ProviderStartSelection::Empty => this.selecting_provider = true,
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Built-in conversations belong to Workshop, not the standalone Chat workspace.
    pub(super) fn workshop_owns_session(&self, id: DiscussSessionId) -> bool {
        self.embedded_session != Some(id)
            && self
                .builtin_sessions
                .as_ref()
                .is_some_and(|sessions| sessions.contains(&id))
    }

    fn listed(&self, sessions: Vec<DiscussSessionInfo>) -> Vec<DiscussSessionInfo> {
        sessions
            .into_iter()
            .filter(|session| {
                let id = session.discuss_session_id;
                !self.archived_sessions.contains(&id) && !self.workshop_owns_session(id)
            })
            .collect()
    }

    /// Re-reads the conversations list, for example after a ticket was archived.
    pub(crate) fn refresh_sessions(&mut self, cx: &mut Context<Self>) {
        self.load_sessions(cx);
    }

    /// Takes each phase session's ticket from the store: once at construction, then on each ticket change.
    fn sync_ticket_links(&mut self, cx: &mut Context<Self>) {
        let tickets = self
            .workshop_domains
            .as_ref()
            .and_then(|domains| domains.store.tickets());
        if let Some(Ok(tickets)) = tickets {
            self.session_links = super::header::session_links(tickets);
            self.refresh_composer_contexts(cx);
        }
    }

    /// Reads the conversations list anew after this page changed it, or when asked to retry: the store's
    /// held sessions are asked for again.
    pub(super) fn load_sessions(&mut self, cx: &mut Context<Self>) {
        if let Some(domains) = &self.workshop_domains {
            domains.store.invalidate(Scope::Sessions, "");
        }
        self.read_sessions(cx);
    }

    /// Shows the conversations list the store holds.
    fn read_sessions(&mut self, cx: &mut Context<Self>) {
        let Some(store) = self
            .workshop_domains
            .as_ref()
            .map(|domains| domains.store.clone())
        else {
            return;
        };
        self.sessions_generation = self.sessions_generation.wrapping_add(1);
        let generation = self.sessions_generation;
        // A loaded list stays on screen while it reloads.
        if !matches!(self.sessions, SessionListLoad::Ready(_)) {
            self.sessions = SessionListLoad::Loading;
        }
        let bus = self.bus.clone();
        let runtime = self.runtime.clone();
        let data_dir = self.data_dir.clone();
        let roots = self
            .workshop_domains
            .as_ref()
            .map(|domains| domains.roots.clone());
        let projects = store.projects();
        let task = runtime.spawn(async move {
            let sessions = shared::sessions().ask(&store).await;
            let builtin = hades::project::list_builtin_agent_sessions(&data_dir)
                .await
                .ok();
            let leaders = load_team_leaders(&store).await;
            let associations = shared::scopes().ask(&store).await;
            let sonya = match roots {
                Some(roots) => hades::project::ensure_sonya_project(&roots).await.ok(),
                None => None,
            };
            let image_dirs = load_provider_image_dirs(&bus).await;
            // A failed read keeps the previous set rather than showing archived chats again.
            let archived = store
                .query(Scope::Sessions, "", "", |bus| async move {
                    dispatch_list_archived_ticket_sessions(&bus, ListArchivedTicketSessionsInput {}).await
                })
                .await
                .ok()
                .map(|output| output.session_ids.iter().copied().collect::<HashSet<_>>());
            (
                sessions,
                image_dirs.ok(),
                associations.ok().map(|output| output.sessions.clone()),
                projects.and_then(Result::ok),
                archived,
                (builtin, leaders),
                sonya,
            )
        });
        cx.spawn(async move |weak, app| {
            if let Ok((result, image_dirs, associations, projects, archived, (builtin, leaders), sonya)) = task.await {
                let _ = weak.update(app, |this, cx| {
                    if this.sessions_generation != generation {
                        return;
                    }
                    if let Some(archived) = archived {
                        this.archived_sessions = archived;
                    }
                    if builtin.is_some() {
                        this.builtin_sessions = builtin;
                    }
                    if let Some(leaders) = leaders {
                        this.team_leaders = leaders;
                    }
                    if let Some(image_dirs) = image_dirs {
                        this.image_dirs = image_dirs;
                    }
                    this.set_allowance_associations_if_present(associations.as_deref());
                    if let (Some(associations), Some(projects)) = (associations, projects) {
                        this.project_links = project_links(associations, &projects, sonya.as_ref());
                        this.refresh_composer_contexts(cx);
                    }
                    this.sessions = match result {
                        Ok(output) => SessionListLoad::Ready(this.listed(output.sessions.clone())),
                        // This machine reads its own bus, so a failed read always carries its error.
                        Err(error) => SessionListLoad::Failed(Arc::new(error.unwrap_or(DiscussError::ChannelRecv))),
                    };
                    this.reconcile_allowance(cx);
                    this.hide_workshop_tabs(cx);
                    this.restore_selected_tab(cx);
                    this.advance_moment(cx);
                    if let Some(id) = this.requested_session.take()
                        && !this.workshop_owns_session(id)
                    {
                        if let Some(session) = this.session_info(id).cloned() {
                            this.select_session(session, cx);
                        } else {
                            this.requested_session_missing = true;
                        }
                    }
                    if let Some(id) = this.embedded_session
                        && this.session_id != Some(id)
                        && let Some(session) = this.session_info(id).cloned()
                    {
                        this.select_session(session, cx);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Navigate to an existing provider session without creating a new one.
    pub(crate) fn open_existing_session(&mut self, id: DiscussSessionId, window: &mut Window, cx: &mut Context<Self>) {
        if self.workshop_owns_session(id) {
            return;
        }
        self.workspace_open_error = None;
        self.requested_session_missing = false;
        self.ensure_composer(id, window, cx);
        if let Some(session) = self.session_info(id).cloned() {
            self.select_session(session, cx);
        } else {
            self.requested_session = Some(id);
            self.load_sessions(cx);
        }
    }

    fn start_new_session(&mut self, provider_name: String, cx: &mut Context<Self>) {
        if self.launching {
            return;
        }
        self.launching = true;
        self.launch_error = None;
        self.provider_save_failed = false;
        self.action_error = None;
        let session_id = DiscussSessionId::new();
        if let Err(error) = self
            .bridge
            .prepare_reconnect(session_id)
            .and_then(|reserved| reserved.then_some(()).ok_or(BridgeError::SessionCapacity))
        {
            self.launching = false;
            self.launch_error = Some(Arc::new(error));
            cx.notify();
            return;
        }
        let bus = self.bus.clone();
        let agent_option = self.session_id.and_then(|id| {
            self.session_info(id)
                .filter(|session| session.agent_name == provider_name)
                .and(self.agent_config_option_id.clone())
        });
        let bridge = self.bridge.clone();
        let runtime = self.runtime.clone();
        let mut window = self.composer_window.clone();
        let action_generation = self.provider_action_generation;
        let task = runtime.spawn(async move {
            let mut config_overrides = BTreeMap::new();
            let settings = load_chat_provider_settings(&bus).await.map_err(|error| {
                tracing::error!(%error, "Unable to load chat provider defaults");
                BridgeError::ServiceUnavailable
            })?;
            if let Some(option) = agent_option
                && let Some(agent) = settings.provider_agents.get(&provider_name)
            {
                config_overrides.insert(option, agent.clone());
            }
            bridge
                .dispatch_new_session_request(
                    &bus,
                    NewSessionInput {
                        requires_mcp_isolation: false,
                        launch_config: None,
                        discuss_session_id: session_id,
                        agent_key: provider_name.clone(),
                        session_name: Some(labels::DEFAULT_SESSION_NAME.to_owned()),
                        session_cwd: None,
                        application_mcp_enabled: None,
                        setup: Some(DiscussSessionSetup::Provider { config_overrides }),
                    },
                )
                .await
                .map(|output| (output, provider_name, bus, settings))
        });
        cx.spawn(async move |weak, app| {
            let result = task.await.unwrap_or_else(|error| {
                tracing::error!(%error, "Chat session startup task failed");
                Err(BridgeError::ServiceUnavailable)
            });
            if result.is_ok()
                && let Some(window) = window.as_mut()
                && let Some(page) = weak.upgrade()
            {
                let _ = window.update_window_entity(&page, |page, window, cx| {
                    page.ensure_composer(session_id, window, cx)
                        .update(cx, |composer, cx| composer.set_read_only(true, cx));
                });
            }
            let _ = weak.update(app, |this, cx| {
                this.launching = false;
                match result {
                    Ok((_, provider, bus, settings)) => {
                        if !provider_action_is_current(this.provider_action_generation, action_generation) {
                            if let Some(composer) = this.composers.get(&session_id) {
                                composer
                                    .view
                                    .update(cx, |composer, cx| composer.set_read_only(false, cx));
                            }
                            this.load_sessions(cx);
                            cx.notify();
                            return;
                        }
                        this.pending_new_defaults.insert(
                            session_id,
                            PendingNewDefaults {
                                provider: provider.clone(),
                                settings,
                                attempted: HashSet::new(),
                                in_flight: None,
                            },
                        );
                        let task = this
                            .runtime
                            .spawn(async move { hades::utils::config::save_last_chat_provider(&bus, &provider).await });
                        cx.spawn(async move |weak, cx| {
                            let failed = !matches!(task.await, Ok(Ok(())));
                            let _ = weak.update(cx, |page, cx| {
                                page.with_session_state(session_id, cx, |page, cx| {
                                    page.provider_save_failed = failed;
                                    cx.notify();
                                });
                            });
                        })
                        .detach();
                        if let Some(previous) = this.session_id {
                            this.retain_session_state(previous);
                        }
                        this.reset_options_for_session(session_id);
                        this.session_id = Some(session_id);
                        this.reconcile_allowance(cx);
                        this.open_tab(session_id, cx);
                        this.created_sessions.insert(session_id);
                        this.session_menu_open = false;
                        this.selecting_provider = false;
                        this.session_before_new_session = None;
                        this.rename_open = false;
                        this.conversation_menu_open = false;
                        this.load_sessions(cx);
                        this.load_options_if_ready(session_id, cx);
                    }
                    Err(error) => this.launch_error = Some(Arc::new(error)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Starts directly for one configured provider or opens provider selection.
    pub(crate) fn start_new_session_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.launching {
            return;
        }
        self.workspace_open_error = None;
        self.composer_window = Some(window.to_async(cx));
        self.navigation_away_from_current_session(cx);
        self.session_before_new_session = self.session_id;
        self.selecting_provider = true;
        self.launch_error = None;
        self.provider_action_generation = next_provider_action_generation(self.provider_action_generation);
        self.refresh_providers_for_start(None, cx);
    }

    pub(super) fn start_selected_provider_action(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.launching {
            return;
        }
        self.composer_window = Some(window.to_async(cx));
        self.provider_action_generation = next_provider_action_generation(self.provider_action_generation);
        self.refresh_providers_for_start(Some(name), cx);
    }

    pub(super) fn return_to_chat(&mut self, cx: &mut Context<Self>) {
        self.provider_action_generation = next_provider_action_generation(self.provider_action_generation);
        if let Some(id) = self.session_before_new_session.take()
            && let Some(session) = self.session_info(id).cloned()
        {
            self.select_session(session, cx);
        }
        self.selecting_provider = false;
        self.launch_error = None;
        cx.notify();
    }

    fn navigation_away_from_current_session(&mut self, cx: &mut Context<Self>) {
        self.stop_read_aloud(cx);
        if let Some(id) = self.session_id
            && let Some(composer) = self.composers.get(&id)
        {
            composer.view.update(cx, |view, cx| {
                view.navigation_away(cx);
            });
        }
    }

    fn next_options_generation(&mut self) {
        self.options_sequence = self.options_sequence.wrapping_add(1);
        self.options_generation = self.options_sequence;
    }

    pub(in crate::chat) fn select_session(&mut self, session: DiscussSessionInfo, cx: &mut Context<Self>) {
        let id = session.discuss_session_id;
        if self.embedded_session.is_none() {
            self.bridge.prioritize_session_load(id);
            self.open_tab(id, cx);
        }
        self.workspace_open_error = None;
        let saved_session = session.clone();
        let read_only = self.embedded_read_only || self.phase_read_only(id);
        if self.session_id == Some(id) {
            self.selecting_provider = false;
            cx.notify();
            return;
        }
        self.provider_action_generation = next_provider_action_generation(self.provider_action_generation);
        self.navigation_away_from_current_session(cx);
        if let Some(previous) = self.session_id {
            self.retain_session_state(previous);
        }
        self.session_id = Some(id);
        self.reconcile_allowance(cx);
        let generation_changed = self.retained_generation_changed(id);
        if !generation_changed && self.bind_session_state(id) {
            self.session_menu_open = false;
            self.selecting_provider = false;
            self.rename_open = false;
            self.conversation_menu_open = false;
            self.load_options_if_ready(id, cx);
            cx.notify();
            return;
        }
        self.retained_options.remove(&id);
        self.restored_session_agents.remove(&id);
        self.provider_save_failed = false;
        self.pending_session_agent = Some((id, None));
        self.session_agent_settings_ready = false;
        let _ = self.bridge.hold_agent_admission(id);
        if let Some(composer) = self.composers.get(&id) {
            composer
                .view
                .update(cx, |view, _| view.hold_agent_admission());
        }
        self.reset_options_for_session(id);
        self.session_menu_open = false;
        self.selecting_provider = false;
        self.rename_open = false;
        self.conversation_menu_open = false;
        self.action_error = None;
        self.histories_generation = self.histories_generation.wrapping_add(1);
        let generation = self.histories_generation;
        self.history_requests.insert(id, generation);
        self.histories.insert(id, HistoryLoad::Loading);
        self.load_options_if_ready(id, cx);

        let bus = self.bus.clone();
        let bridge = self.bridge.clone();
        let runtime = self.runtime.clone();
        let task = runtime.spawn(async move {
            let settings = load_chat_provider_settings(&bus).await;
            let loaded = dispatch_load_session(
                &bus,
                LoadSessionInput {
                    discuss_session_id: id,
                    page: Some(DiscussTranscriptPage {
                        part_limit: HISTORY_PAGE,
                        before: None,
                    }),
                },
            )
            .await;
            match loaded {
                Err(error) => Err(error),
                Ok(output) => {
                    let decoded = decode_persisted(&output.turns);
                    // A harness-driven session stays with the harness; attaching here would fight it.
                    let harness = bridge.is_harness_driven(id).await;
                    let mut reconnect_session = output.session.clone();
                    if reconnect_session.acp_session_id.is_none() {
                        reconnect_session.acp_session_id = saved_session.acp_session_id;
                    }
                    let (generation, recovery_error) = if read_only || harness {
                        (None, None)
                    } else {
                        bridge
                            .reconnect_saved_session(&bus, id, &reconnect_session)
                            .await
                    };
                    // Tracking creates a Starting snapshot, which must not preempt reconnect admission.
                    let _ = bridge.session_opened(id);
                    Ok((output, decoded, generation, recovery_error, harness, settings))
                }
            }
        });
        cx.spawn(async move |weak, app| {
            if let Ok(result) = task.await {
                let _ = weak.update(app, |this, cx| {
                    if this.history_requests.get(&id) != Some(&generation) {
                        return;
                    }
                    this.with_session_state(id, cx, |this, cx| {
                        this.history_requests.remove(&id);
                        match result {
                            Ok((output, decoded, reconnect_generation, reconnect_error, harness, settings)) => {
                                if reconnect_generation.is_some_and(|generation| {
                                    this.bridge
                                        .session_snapshot(id)
                                        .ok()
                                        .flatten()
                                        .is_none_or(|session| session.connection_generation != generation)
                                }) {
                                    this.fail_history_restore(id, BridgeError::StateUnavailable);
                                    cx.notify();
                                    return;
                                }
                                this.pending_session_agent = match settings {
                                    Ok(settings) if !read_only && !harness && reconnect_error.is_none() => {
                                        this.session_agent_settings_ready = true;
                                        Some((id, settings.session_agents.get(&id).cloned()))
                                    }
                                    Ok(_) => None,
                                    Err(_) => {
                                        this.provider_save_failed = true;
                                        this.action_error = Some(Arc::new(BridgeError::ServiceUnavailable));
                                        Some((id, None))
                                    }
                                };
                                if harness {
                                    this.harness_driven.insert(id);
                                } else {
                                    this.harness_driven.remove(&id);
                                }
                                let turn_count = output.turns.len();
                                if let Some(composer) = this.composers.get(&id) {
                                    composer
                                        .view
                                        .update(cx, |view, cx| view.merge_retained_subagents(output.subagents, cx));
                                }
                                this.replace_session_info(output.session);
                                let transcript = this.transcripts.entry(id).or_default();
                                transcript.apply_persisted(id, decoded);
                                let bounded_window = output.earlier.is_none()
                                    && transcript
                                        .oldest_persisted_position()
                                        .is_some_and(|position| position > 0);
                                match output.earlier {
                                    Some(cursor) => this.earlier_history.insert(id, cursor),
                                    None => this.earlier_history.remove(&id),
                                };
                                this.histories.insert(
                                    id,
                                    HistoryLoad::Ready {
                                        turn_count,
                                        bounded_window,
                                        earlier: if output.earlier.is_some() {
                                            EarlierHistory::Available
                                        } else {
                                            EarlierHistory::None
                                        },
                                    },
                                );
                                if let Some(error) = reconnect_error {
                                    this.reconnect_errors.insert(id, error);
                                } else {
                                    this.reconnect_errors.remove(&id);
                                    let opening = (turn_count == 0)
                                        .then(|| this.opening_line.take())
                                        .flatten();
                                    if let Some(composer) = this.composers.get(&id) {
                                        composer.view.update(cx, |view, cx| {
                                            view.set_read_only(this.read_only(id), cx);
                                            view.resume_queued(cx);
                                            if let Some(line) = opening {
                                                view.send_text(line, cx);
                                            }
                                        });
                                    }
                                }
                                this.load_options_if_ready(id, cx);
                                this.advance_session_agent(id, cx);
                            }
                            Err(error) => {
                                this.pending_session_agent = None;
                                this.histories
                                    .insert(id, HistoryLoad::Failed(Arc::new(error)));
                            }
                        }
                        cx.notify();
                    });
                });
            } else {
                let _ = weak.update(app, |this, cx| {
                    if this.history_requests.get(&id) == Some(&generation) {
                        this.with_session_state(id, cx, |this, cx| {
                            this.history_requests.remove(&id);
                            this.fail_history_restore(id, BridgeError::ServiceUnavailable);
                            cx.notify();
                        });
                    }
                });
            }
        })
        .detach();
        cx.notify();
    }

    /// Loads the page of saved history before what `id` shows and puts it above; one page at a time.
    pub(in crate::chat) fn load_earlier(&mut self, id: DiscussSessionId, cx: &mut Context<Self>) {
        let Some(cursor) = self.earlier_history.get(&id).copied() else {
            return;
        };
        let Some(HistoryLoad::Ready {
            turn_count,
            earlier: EarlierHistory::Available,
            ..
        }) = self.histories.get(&id).cloned()
        else {
            return;
        };
        let ready = move |bounded_window, earlier| HistoryLoad::Ready {
            turn_count,
            bounded_window,
            earlier,
        };
        self.histories
            .insert(id, ready(false, EarlierHistory::Loading));
        let bus = self.bus.clone();
        let task = self.runtime.spawn(async move {
            let output = dispatch_load_session(
                &bus,
                LoadSessionInput {
                    discuss_session_id: id,
                    page: Some(DiscussTranscriptPage {
                        part_limit: HISTORY_PAGE,
                        before: Some(cursor),
                    }),
                },
            )
            .await?;
            Ok::<_, BridgeError>((decode_persisted(&output.turns), output.earlier))
        });
        cx.spawn(async move |weak, app| {
            let result = task.await.ok().and_then(Result::ok);
            let _ = weak.update(app, |this, cx| {
                // A reload since the request replaced what this page would have gone above.
                let waiting = matches!(
                    this.histories.get(&id),
                    Some(HistoryLoad::Ready {
                        earlier: EarlierHistory::Loading,
                        ..
                    })
                );
                if !waiting || this.earlier_history.get(&id) != Some(&cursor) {
                    return;
                }
                let Some((decoded, earlier)) = result else {
                    this.histories
                        .insert(id, ready(false, EarlierHistory::Available));
                    cx.notify();
                    return;
                };
                let transcript = this.transcripts.entry(id).or_default();
                let moved = transcript.prepend_persisted(id, decoded);
                let bounded_window = earlier.is_none()
                    && transcript
                        .oldest_persisted_position()
                        .is_some_and(|position| position > 0);
                let controls = this.transcript_controls.entry(id).or_default();
                for (turn, added) in &moved {
                    controls.shift_parts(turn, *added);
                }
                match earlier {
                    Some(cursor) => {
                        this.earlier_history.insert(id, cursor);
                        this.histories
                            .insert(id, ready(false, EarlierHistory::Available));
                    }
                    None => {
                        this.earlier_history.remove(&id);
                        this.histories
                            .insert(id, ready(bounded_window, EarlierHistory::None));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn fail_history_restore(&mut self, id: DiscussSessionId, error: BridgeError) {
        self.histories.remove(&id);
        self.reconnect_errors.insert(id, Arc::new(error));
    }

    fn replace_session_info(&mut self, session: DiscussSessionInfo) {
        if let SessionListLoad::Ready(sessions) = &mut self.sessions
            && let Some(existing) = sessions
                .iter_mut()
                .find(|existing| existing.discuss_session_id == session.discuss_session_id)
        {
            let provider_session_id = existing.acp_session_id.clone();
            *existing = session;
            if existing.acp_session_id.is_none() {
                existing.acp_session_id = provider_session_id;
            }
        }
    }

    fn reset_options_for_session(&mut self, id: DiscussSessionId) {
        self.agent_config_option_id = None;
        self.option_selects.clear();
        self.next_options_generation();
        self.options_session_id = Some(id);
        self.options_connection_generation = None;
        self.options = ConfigOptionsLoad::default();
    }

    fn options_connection_is_current(&self, id: DiscussSessionId, generation: Option<u64>) -> bool {
        self.bridge
            .session_snapshot(id)
            .ok()
            .flatten()
            .is_some_and(|session| {
                Some(session.connection_generation) == generation && session.is_ready() && !session.connection_failed()
            })
    }

    fn load_options(&mut self, id: DiscussSessionId, cx: &mut Context<Self>) {
        let connection_generation = self
            .bridge
            .session_snapshot(id)
            .ok()
            .flatten()
            .map(|session| session.connection_generation);
        self.options_connection_generation = connection_generation;
        self.next_options_generation();
        let generation = self.options_generation;
        self.options = ConfigOptionsLoad {
            loading: true,
            options: None,
            error: None,
        };
        // The bridge holds each session's options until the provider reports a change.
        let bridge = self.bridge.clone();
        let task = self
            .runtime
            .spawn(async move { bridge.config_options(id, false).await });
        cx.spawn(async move |weak, app| {
            if let Ok(result) = task.await {
                let _ = weak.update(app, |this, cx| {
                    this.with_session_state(id, cx, |this, cx| {
                        if !options_response_is_current(this.session_id, id, this.options_generation, generation)
                            || this.options_session_id != Some(id)
                        {
                            return;
                        }
                        if !this.options_connection_is_current(id, connection_generation) {
                            this.options = ConfigOptionsLoad::default();
                            this.action_error = Some(Arc::new(BridgeError::StateUnavailable));
                            cx.notify();
                            return;
                        }
                        this.options = match result {
                            Ok(output) => {
                                if this.agent_config_option_id != output.agent_config_option_id {
                                    this.option_selects.clear();
                                }
                                this.agent_config_option_id = output.agent_config_option_id.clone();
                                ConfigOptionsLoad {
                                    loading: false,
                                    options: Some(output.options.clone()),
                                    error: None,
                                }
                            }
                            Err(error) => ConfigOptionsLoad {
                                loading: false,
                                options: None,
                                error: Some(Arc::new(error)),
                            },
                        };
                        if this.options.error.is_none() {
                            this.advance_new_defaults(id, cx);
                            this.advance_session_agent(id, cx);
                        }
                        cx.notify();
                    });
                });
            } else {
                let _ = weak.update(app, |this, cx| {
                    this.with_session_state(id, cx, |this, cx| {
                        if options_response_is_current(this.session_id, id, this.options_generation, generation) {
                            this.options.loading = false;
                            this.action_error = Some(Arc::new(BridgeError::ServiceUnavailable));
                            cx.notify();
                        }
                    });
                });
            }
        })
        .detach();
    }

    fn advance_session_agent(&mut self, id: DiscussSessionId, cx: &mut Context<Self>) {
        if self.session_id != Some(id) || self.options_session_id != Some(id) || self.options.loading {
            return;
        }
        let Some((pending_id, value)) = self.pending_session_agent.as_ref() else {
            return;
        };
        if *pending_id != id || !self.session_agent_settings_ready {
            return;
        }
        let Some(session) = self.bridge.snapshot().ok().and_then(|snapshot| {
            snapshot.sessions.into_iter().find(|session| {
                session.id == id && !session.is_inspector && session.is_ready() && !session.connection_failed()
            })
        }) else {
            return;
        };
        let Some(options) = self.options.options.as_ref() else {
            return;
        };
        let Some(value) = value.clone() else {
            self.finish_session_agent(id, session.connection_generation, cx);
            return;
        };
        let selection = self.agent_config_option_id.as_ref().and_then(|option_id| {
            let option = options.iter().find(|option| &option.id == option_id)?;
            option
                .options
                .iter()
                .any(|choice| choice.value == value)
                .then(|| (option.id.clone(), option.value == value))
        });
        match selection {
            Some((_, true)) => self.finish_session_agent(id, session.connection_generation, cx),
            Some((option, false)) => self.set_config_option_inner(id, option, value, true, cx),
            None => self.action_error = Some(Arc::new(BridgeError::StateUnavailable)),
        }
    }

    fn finish_session_agent(&mut self, id: DiscussSessionId, generation: u64, cx: &mut Context<Self>) {
        if self
            .bridge
            .set_agent_admission(id, Some(generation))
            .is_err()
        {
            self.action_error = Some(Arc::new(BridgeError::StateUnavailable));
            return;
        }
        self.pending_session_agent = None;
        self.restored_session_agents.insert(id, generation);
        if let Some(composer) = self.composers.get(&id) {
            composer
                .view
                .update(cx, |view, cx| view.admit_agent_generation(generation, cx));
        }
    }

    fn advance_new_defaults(&mut self, id: DiscussSessionId, cx: &mut Context<Self>) {
        let Some(pending) = self.pending_new_defaults.get(&id) else {
            return;
        };
        if self.session_id != Some(id) {
            return;
        }
        let Some(options) = self.options.options.as_ref() else {
            return;
        };
        let agent_id = self.agent_config_option_id.as_deref();
        let agent = agent_id.and_then(|option_id| {
            let value = pending.settings.provider_agents.get(&pending.provider)?;
            let option = options.iter().find(|option| option.id == option_id)?;
            (!pending.attempted.contains(&option.id)
                && option.value != *value
                && option.options.iter().any(|choice| choice.value == *value))
            .then(|| (option.id.clone(), value.clone()))
        });
        // The model this agent last ran on, while the provider still offers it.
        let model = || {
            let agent = options
                .iter()
                .find(|option| Some(option.id.as_str()) == agent_id)?;
            let value = pending
                .settings
                .provider_agent_models
                .get(&pending.provider)?
                .get(&agent.value)?;
            let option = options.iter().find(|option| is_model(option))?;
            (!pending.attempted.contains(&option.id)
                && option.value != *value
                && option.options.iter().any(|choice| choice.value == *value))
            .then(|| (option.id.clone(), value.clone()))
        };
        let effort = || {
            let model = options.iter().find(|option| is_model(option))?;
            let remembered = pending
                .settings
                .provider_model_efforts
                .get(&pending.provider)?
                .get(&model.value)?;
            options.iter().find_map(|option| {
                let value = remembered.get(&option.id)?;
                (is_effort(option, agent_id)
                    && !pending.attempted.contains(&option.id)
                    && option.value != *value
                    && option.options.iter().any(|choice| choice.value == *value))
                .then(|| (option.id.clone(), value.clone()))
            })
        };
        if let Some((option, value)) = agent.or_else(model).or_else(effort) {
            if let Some(pending) = self.pending_new_defaults.get_mut(&id) {
                pending.attempted.insert(option.clone());
                pending.in_flight = Some((option.clone(), value.clone()));
            }
            self.set_config_option(id, option, value, cx);
        } else {
            self.pending_new_defaults.remove(&id);
            let read_only = self.read_only(id);
            if let Some(composer) = self.composers.get(&id) {
                composer.view.update(cx, |composer, cx| {
                    composer.set_read_only(read_only, cx);
                    if !read_only {
                        composer.resume_queued(cx);
                    }
                });
            }
        }
    }

    pub(super) fn retry_new_defaults(&mut self, id: DiscussSessionId, cx: &mut Context<Self>) {
        if let Some(pending) = self.pending_new_defaults.get_mut(&id) {
            pending.attempted.clear();
            pending.in_flight = None;
            self.action_error = None;
            self.load_options(id, cx);
        }
    }

    pub(super) fn load_options_if_ready(&mut self, id: DiscussSessionId, cx: &mut Context<Self>) {
        if self.session_id == Some(id)
            && let Ok(Some(session)) = self.bridge.session_snapshot(id)
            && !session.is_inspector
            && session.is_ready()
        {
            self.load_modes(id, session.connection_generation, cx);
        }
        // The provider reported an option change: the bridge dropped the held options, so they are read again.
        if self.session_id == Some(id)
            && self.options_session_id == Some(id)
            && !self.options.loading
            && self.options.options.is_some()
            && self.options_connection_generation.is_some()
            && !self.bridge.holds_options(id)
        {
            self.options.options = None;
        }
        if self.session_id != Some(id)
            || self.options_session_id != Some(id)
            || self.options.loading
            || self.options.options.is_some()
            || self.options.error.is_some()
            || self.action_error.is_some()
            || self
                .pending_session_agent
                .as_ref()
                .is_some_and(|(session, _)| *session == id)
                && !self.session_agent_settings_ready
        {
            return;
        }
        let ready = self.bridge.snapshot().ok().is_some_and(|snapshot| {
            snapshot
                .sessions
                .iter()
                .any(|session| session.id == id && !session.is_inspector && session.is_ready())
        });
        if ready {
            self.load_options(id, cx);
        }
    }

    fn load_modes(&mut self, id: DiscussSessionId, generation: u64, cx: &mut Context<Self>) {
        // The provider reported a mode change: the bridge dropped the held modes, so they are read again.
        if self.bridge.held_modes(id).is_none() && !self.mode_loading.contains_key(&id) {
            self.mode_cache.remove(&id);
        }
        if self
            .mode_cache
            .get(&id)
            .is_some_and(|(current, _)| *current == generation)
            || self.mode_loading.get(&id) == Some(&generation)
        {
            return;
        }
        self.mode_loading.insert(id, generation);
        let bridge = self.bridge.clone();
        let task = self
            .runtime
            .spawn(async move { bridge.session_modes(id).await });
        cx.spawn(async move |weak, app| {
            let result = task.await;
            let _ = weak.update(app, |this, cx| {
                if this.mode_loading.get(&id) != Some(&generation) {
                    return;
                }
                this.mode_loading.remove(&id);
                if this
                    .bridge
                    .session_snapshot(id)
                    .ok()
                    .flatten()
                    .is_none_or(|session| session.connection_generation != generation)
                {
                    return;
                }
                match result {
                    Ok(modes) => {
                        this.mode_cache.insert(id, (generation, modes));
                    }
                    Err(error) => {
                        tracing::warn!(%error, %id, "Could not load session modes");
                        this.mode_cache.insert(id, (generation, None));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(in crate::chat) fn set_config_option(
        &mut self,
        id: DiscussSessionId,
        config_id: String,
        value: String,
        cx: &mut Context<Self>,
    ) {
        self.set_config_option_inner(id, config_id, value, false, cx);
    }

    fn set_config_option_inner(
        &mut self,
        id: DiscussSessionId,
        config_id: String,
        value: String,
        restoring_session_agent: bool,
        cx: &mut Context<Self>,
    ) {
        if self.session_id != Some(id) || self.options.loading {
            return;
        }
        let provider = self
            .session_info(id)
            .map(|session| session.agent_name.clone())
            .or_else(|| {
                self.pending_new_defaults
                    .get(&id)
                    .map(|pending| pending.provider.clone())
            });
        let options = self.options.options.clone().unwrap_or_default();
        let agent_id = self.agent_config_option_id.clone();
        let selected = options.iter().find(|option| option.id == config_id);
        let agent = agent_id.as_deref() == Some(config_id.as_str());
        let advertised = selected.is_some_and(|option| option.options.iter().any(|choice| choice.value == value));
        // A Yach team leader the provider doesn't offer yet gets its files written where the session works.
        let install = provider
            .clone()
            .filter(|_| agent && !advertised && self.team_leaders.iter().any(|leader| leader.value == value))
            .map(|provider| (provider, value.clone()));
        let model_change = selected.is_some_and(is_model);
        if agent || model_change {
            if let Some(composer) = self.composers.get(&id) {
                composer
                    .view
                    .update(cx, |composer, cx| composer.cancel_voice(cx));
            }
            self.stop_read_aloud(cx);
        }
        let effort = selected.is_some_and(|option| is_effort(option, agent_id.as_deref()));
        let model = options
            .iter()
            .find(|option| is_model(option))
            .map(|option| option.value.clone());
        let current_agent = options
            .iter()
            .find(|option| Some(&option.id) == agent_id.as_ref())
            .map(|option| option.value.clone());
        let chosen_id = config_id.clone();
        let chosen_value = value.clone();
        let restoring_defaults = restoring_session_agent || self.pending_new_defaults.contains_key(&id);
        let save_provider = provider.clone();
        let save_value = chosen_value.clone();
        let save_id = chosen_id.clone();
        let save_model = model.clone();
        let connection_generation = self
            .bridge
            .session_snapshot(id)
            .ok()
            .flatten()
            .map(|session| session.connection_generation);
        self.next_options_generation();
        let generation = self.options_generation;
        self.options = ConfigOptionsLoad {
            loading: true,
            options: None,
            error: None,
        };
        self.action_error = None;
        let bus = self.bus.clone();
        let bridge = self.bridge.clone();
        let runtime = self.runtime.clone();
        let data_dir = self.data_dir.clone();
        let project_id = self
            .session_links
            .get(&id)
            .map(|link| link.ticket().project_id.0.clone())
            .or_else(|| {
                self.project_links
                    .get(&id)
                    .map(|(project, _)| project.0.clone())
            });
        let task = runtime.spawn(async move {
            bridge.require_active_ticket_session(&bus, id).await?;
            let request = || SetConfigOptionInput {
                discuss_session_id: id,
                config_id: config_id.clone(),
                value: value.clone(),
            };
            let mut saved = dispatch_set_config_option(&bus, request()).await;
            if saved.is_err()
                && let Some((provider, leader)) = &install
            {
                bridge
                    .install_team_for_session(&bus, &data_dir, id, provider, leader, project_id)
                    .await?;
                for _ in 0..TEAM_SELECT_RETRIES {
                    tokio::time::sleep(TEAM_SELECT_DELAY).await;
                    saved = dispatch_set_config_option(&bus, request()).await;
                    if saved.is_ok() {
                        break;
                    }
                }
            }
            let preference_failed = if saved.is_ok() && !restoring_defaults {
                if let Some(provider) = save_provider {
                    if agent {
                        save_provider_agent(&bus, &provider, id, &save_value)
                            .await
                            .is_err()
                    } else if model_change {
                        if let Some(agent) = current_agent {
                            save_provider_agent_model(&bus, &provider, &agent, &save_value)
                                .await
                                .is_err()
                        } else {
                            false
                        }
                    } else if effort {
                        if let Some(model) = save_model {
                            save_provider_model_effort(&bus, &provider, &model, &save_id, &save_value)
                                .await
                                .is_err()
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                } else {
                    false
                }
            } else {
                false
            };
            // A fresh read: the option was just set, and the provider's own report may not have arrived.
            let refreshed = bridge.config_options(id, true).await;
            Ok::<_, BridgeError>((saved, refreshed, preference_failed))
        });
        cx.spawn(async move |weak, app| {
            if let Ok(result) = task.await {
                let _ = weak.update(app, |this, cx| {
                    this.with_session_state(id, cx, |this, cx| {
                        if !options_response_is_current(this.session_id, id, this.options_generation, generation)
                            || this.options_session_id != Some(id)
                        {
                            return;
                        }
                        if !this.options_connection_is_current(id, connection_generation) {
                            this.options = ConfigOptionsLoad::default();
                            this.action_error = Some(Arc::new(BridgeError::StateUnavailable));
                            cx.notify();
                            return;
                        }
                        let (saved, refreshed, preference_failed) = match result {
                            Ok(result) => result,
                            Err(error) => {
                                this.options = ConfigOptionsLoad::default();
                                this.action_error = Some(Arc::new(error));
                                cx.notify();
                                return;
                            }
                        };
                        let (options, refresh_error) = match refreshed {
                            Ok(output) => {
                                if this.agent_config_option_id != output.agent_config_option_id {
                                    this.option_selects.clear();
                                }
                                this.agent_config_option_id = output.agent_config_option_id.clone();
                                (Some(output.options.clone()), None)
                            }
                            Err(error) => (None, Some(Arc::new(error))),
                        };
                        let success = saved.is_ok();
                        this.provider_save_failed = preference_failed;
                        let save_error = saved.err().map(Arc::new);
                        this.options = ConfigOptionsLoad {
                            loading: false,
                            options,
                            error: save_error.or(refresh_error),
                        };
                        if restoring_session_agent && success && this.options.error.is_none() {
                            let confirmed = this.options.options.as_ref().is_some_and(|options| {
                                options
                                    .iter()
                                    .any(|option| option.id == chosen_id && option.value == chosen_value)
                            });
                            if confirmed {
                                if let Some(connection_generation) = connection_generation {
                                    this.finish_session_agent(id, connection_generation, cx);
                                }
                            } else {
                                this.action_error = Some(Arc::new(BridgeError::StateUnavailable));
                            }
                        }
                        if success && this.options.error.is_none() && this.pending_new_defaults.contains_key(&id) {
                            let pending = this
                                .pending_new_defaults
                                .get_mut(&id)
                                .and_then(|pending| pending.in_flight.take());
                            let confirmed = pending.is_none_or(|(option_id, value)| {
                                this.options.options.as_ref().is_some_and(|options| {
                                    options
                                        .iter()
                                        .any(|option| option.id == option_id && option.value == value)
                                })
                            });
                            if confirmed {
                                this.advance_new_defaults(id, cx);
                            } else {
                                this.action_error = Some(Arc::new(BridgeError::StateUnavailable));
                            }
                        }
                        if success && let Some(provider) = provider {
                            let bus = this.bus.clone();
                            let options = this.options.options.clone().unwrap_or_default();
                            let runtime = this.runtime.clone();
                            let task = runtime.spawn(async move {
                                if agent && !restoring_defaults && !preference_failed {
                                    // A switched-to agent resumes the model it last ran on.
                                    load_chat_provider_settings(&bus)
                                        .await
                                        .ok()
                                        .and_then(|settings| {
                                            let value = settings
                                                .provider_agent_models
                                                .get(&provider)?
                                                .get(&chosen_value)?;
                                            let option = options.iter().find(|option| is_model(option))?;
                                            (option.value != *value
                                                && option.options.iter().any(|choice| choice.value == *value))
                                            .then(|| (option.id.clone(), value.clone()))
                                        })
                                } else if model_change && !preference_failed {
                                    load_chat_provider_settings(&bus)
                                        .await
                                        .ok()
                                        .and_then(|settings| {
                                            let remembered = settings
                                                .provider_model_efforts
                                                .get(&provider)?
                                                .get(&chosen_value)?;
                                            options.iter().find_map(|option| {
                                                let value = remembered.get(&option.id)?;
                                                (is_effort(option, agent_id.as_deref())
                                                    && option.value != *value
                                                    && option.options.iter().any(|choice| choice.value == *value))
                                                .then(|| (option.id.clone(), value.clone()))
                                            })
                                        })
                                } else {
                                    None
                                }
                            });
                            cx.spawn(async move |weak, app| {
                                if let Ok(restore) = task.await {
                                    let _ = weak.update(app, |this, cx| {
                                        this.with_session_state(id, cx, |this, cx| {
                                            if options_response_is_current(
                                                this.session_id,
                                                id,
                                                this.options_generation,
                                                generation,
                                            ) && let Some((option, value)) = restore
                                            {
                                                this.set_config_option(id, option, value, cx);
                                            }
                                            cx.notify();
                                        });
                                    });
                                }
                            })
                            .detach();
                        }
                        cx.notify();
                    });
                });
            } else {
                let _ = weak.update(app, |this, cx| {
                    this.with_session_state(id, cx, |this, cx| {
                        if options_response_is_current(this.session_id, id, this.options_generation, generation) {
                            this.options.loading = false;
                            this.action_error = Some(Arc::new(BridgeError::ServiceUnavailable));
                            cx.notify();
                        }
                    });
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(in crate::chat) fn rename_session(&mut self, id: DiscussSessionId, cx: &mut Context<Self>) {
        if self.hosted_info_bar {
            return;
        }
        let display_title = self.rename_draft.trim().to_owned();
        if display_title.is_empty() || self.rename_in_flight {
            return;
        }
        self.rename_in_flight = true;
        self.action_error = None;
        let display_title_for_ui = display_title.clone();
        let bus = self.bus.clone();
        let runtime = self.runtime.clone();
        let store = self
            .workshop_domains
            .as_ref()
            .map(|domains| domains.store.clone());
        let task = runtime.spawn(async move {
            let renamed = dispatch_rename_session(
                &bus,
                RenameSessionInput {
                    discuss_session_id: id,
                    display_title,
                },
            )
            .await;
            // The rename changed the list, so the store's held sessions are asked for again.
            // Without a store, the renamed title is shown locally and nothing is re-read.
            let sessions = match &store {
                Some(store) => {
                    store.invalidate(Scope::Sessions, "");
                    Some(
                        shared::sessions()
                            .ask(store)
                            .await
                            .map(|output| output.sessions.clone()),
                    )
                }
                None => None,
            };
            (renamed, sessions)
        });
        cx.spawn(async move |weak, app| {
            if let Ok((renamed, loaded_sessions)) = task.await {
                let _ = weak.update(app, |this, cx| {
                    this.rename_in_flight = false;
                    match renamed {
                        Ok(_) => {
                            if let SessionListLoad::Ready(sessions) = &mut this.sessions
                                && let Some(session) = sessions
                                    .iter_mut()
                                    .find(|session| session.discuss_session_id == id)
                            {
                                session.display_title = Some(display_title_for_ui);
                            }
                            match loaded_sessions {
                                Some(Ok(sessions)) => {
                                    this.sessions = SessionListLoad::Ready(this.listed(sessions));
                                    this.rename_open = false;
                                }
                                None => this.rename_open = false,
                                Some(Err(error)) => {
                                    let error = error.unwrap_or(DiscussError::ChannelRecv);
                                    this.action_error = Some(Arc::new(BridgeError::from(error)));
                                }
                            }
                        }
                        Err(error) => this.action_error = Some(Arc::new(BridgeError::from(error))),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Recovers a stuck chat without restarting Yach: Corv drops the session's worker and turn,
    /// then the same session reconnects with its history; queued messages stay queued.
    pub(super) fn reset_session(&mut self, id: DiscussSessionId, cx: &mut Context<Self>) {
        let bridge = self.bridge.clone();
        let task = self
            .runtime
            .spawn(async move { bridge.reset_session(id).await });
        cx.spawn(async move |page, app| {
            if let Ok(Err(error)) = task.await {
                tracing::warn!(%error, %id, "Resetting a session could not cancel its worker; reconnecting anyway");
            }
            let _ = page.update(app, |page, cx| {
                page.conversation_menu_open = false;
                page.reconnect(id, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Moves an agent-owned conversation to another provider: a fresh provider session for the same agent,
    /// with the earlier messages left above a divider in this view only.
    pub(super) fn switch_agent_provider(&mut self, id: DiscussSessionId, provider: String, cx: &mut Context<Self>) {
        if self.switching_provider {
            return;
        }
        self.switching_provider = true;
        self.action_error = None;
        let (bus, bridge, data_dir) = (self.bus.clone(), self.bridge.clone(), self.data_dir.clone());
        let target = provider.clone();
        let task = self.runtime.spawn(async move {
            if let Err(error) = bridge.reset_session(id).await {
                tracing::warn!(%error, %id, "Switching providers could not cancel the old worker");
            }
            hades::project::switch_agent_provider(&data_dir, &bus, id, &target).await?;
            Ok::<_, BridgeError>(
                dispatch_load_session(
                    &bus,
                    LoadSessionInput {
                        discuss_session_id: id,
                        page: None,
                    },
                )
                .await?
                .session,
            )
        });
        cx.spawn(async move |weak, app| {
            let result = task
                .await
                .unwrap_or_else(|_| Err(BridgeError::ServiceUnavailable));
            let _ = weak.update(app, |this, cx| {
                this.switching_provider = false;
                match result {
                    Ok(session) => {
                        let name = acp_registry::display_name(&provider)
                            .map(crate::labels::providers::provider_name)
                            .unwrap_or(provider);
                        this.transcripts
                            .entry(id)
                            .or_default()
                            .mark_provider_changed(name);
                        this.replace_session_info(session);
                        this.reconnect(id, cx);
                    }
                    Err(error) => this.action_error = Some(Arc::new(error)),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(in crate::chat) fn can_remove_session(&self, id: DiscussSessionId) -> bool {
        self.builtin_sessions
            .as_ref()
            .is_some_and(|sessions| !sessions.contains(&id))
    }

    pub(in crate::chat) fn remove_session(&mut self, id: DiscussSessionId, cx: &mut Context<Self>) {
        if !self.can_remove_session(id) {
            return;
        }
        let bus = self.bus.clone();
        let bridge = self.bridge.clone();
        let data_dir = self.data_dir.clone();
        let runtime = self.runtime.clone();
        let weak = cx.weak_entity();
        let task = runtime.spawn(async move {
            match hades::project::list_builtin_agent_sessions(&data_dir).await {
                Ok(sessions) if !sessions.contains(&id) => {}
                Ok(_) => return None,
                Err(error) => {
                    tracing::warn!(%error, %id, "Could not check whether the conversation can be removed");
                    return None;
                }
            }
            let result = dispatch_remove_session(&bus, RemoveSessionInput { discuss_session_id: id }).await;
            let dismissal = result.as_ref().ok().map(|_| bridge.dismiss(id));
            if let Some(Err(error)) = &dismissal {
                tracing::error!(%error, %id, "Provider session was removed but local Discuss state could not be dismissed");
            }
            let settings = if result.is_ok() {
                Some(remove_chat_session_settings(&bus, id).await)
            } else {
                None
            };
            Some((result, dismissal, settings))
        });
        cx.spawn(async move |_, app| {
            if let Ok(Some((result, dismissal, settings))) = task.await {
                let _ = weak.update(app, |this, cx| {
                    match result {
                        Ok(_) => {
                            this.histories.remove(&id);
                            this.transcripts.remove(&id);
                            this.session_revisions.remove(&id);
                            this.transcript_controls.remove(&id);
                            this.transcript_panes.remove(&id);
                            this.reconnect_errors.remove(&id);
                            this.created_sessions.remove(&id);
                            this.pending_new_defaults.remove(&id);
                            this.retained_options.remove(&id);
                            this.restored_session_agents.remove(&id);
                            this.history_requests.remove(&id);
                            this.composers.remove(&id);
                            if this.session_id == Some(id) {
                                this.session_id = None;
                                this.reconcile_allowance(cx);
                                this.rename_open = false;
                                this.conversation_menu_open = false;
                            }
                            this.remove_tab(id, cx);
                            this.load_sessions(cx);
                            this.action_error = match settings {
                                Some(Err(error)) => {
                                    Some(Arc::new(BridgeError::SessionSettingsCleanup { source: error }))
                                }
                                _ => dismissal.and_then(|result| result.err()).map(Arc::new),
                            };
                        }
                        Err(error) => this.action_error = Some(Arc::new(BridgeError::from(error))),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(in crate::chat) fn retry_restore(&mut self, id: DiscussSessionId, cx: &mut Context<Self>) {
        let Some(session) = self
            .session_info(id)
            .filter(|_| self.session_id == Some(id))
            .cloned()
        else {
            return;
        };
        self.retained_options.remove(&id);
        self.history_requests.remove(&id);
        self.restored_session_agents.remove(&id);
        self.session_id = None;
        self.select_session(session, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ProviderStartSelection, next_provider_action_generation, options_response_is_current, project_links,
        provider_action_is_current, provider_start_selection,
    };
    use corv::DiscussSessionId;
    use hades::project::{Project, ProjectMachineKind, SonyaScope, SonyaScopeSession, read_confined_file};
    use hades::ticket::ProjectId;

    #[tokio::test]
    async fn application_links_use_only_sonyas_confined_root() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("sonya");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("note.md"), "note").unwrap();
        std::fs::write(dir.path().join("outside.md"), "outside").unwrap();
        let project = Project {
            id: "sonya".into(),
            name: "Sonya".into(),
            local_binding: Some(serde_json::from_value(serde_json::json!({ "root": root })).unwrap()),
            created_at: 0,
            machine_kind: ProjectMachineKind::YachAgent,
            build_log_dir: None,
            archived: false,
        };
        let session = DiscussSessionId::new();
        let associations = vec![SonyaScopeSession {
            scope: SonyaScope::Application,
            provider: "provider".into(),
            session_id: session,
        }];
        assert!(project_links(associations.clone(), std::slice::from_ref(&project), None).is_empty());
        let links = project_links(associations, std::slice::from_ref(&project), Some(&project));
        assert_eq!(links.get(&session).unwrap().0, ProjectId("sonya".into()));
        let linked_root = project
            .local_binding
            .as_ref()
            .unwrap()
            .root
            .as_ref()
            .unwrap();
        assert_eq!(read_confined_file(linked_root, "note.md").await.unwrap(), "note");
        assert!(
            read_confined_file(linked_root, "../outside.md")
                .await
                .is_err()
        );
        assert!(
            read_confined_file(linked_root, dir.path().join("outside.md").to_str().unwrap())
                .await
                .is_err()
        );
    }

    #[test]
    fn refreshed_provider_inventory_drives_empty_single_and_multiple_start_paths() {
        let names = Vec::new();
        assert_eq!(provider_start_selection(&names, None), ProviderStartSelection::Empty);

        let names = vec!["configured-after-settings".to_owned()];
        assert_eq!(
            provider_start_selection(&names, None),
            ProviderStartSelection::Start("configured-after-settings".to_owned())
        );

        let names = vec!["first".to_owned(), "second".to_owned()];
        assert_eq!(provider_start_selection(&names, None), ProviderStartSelection::Choose);
        assert_eq!(
            provider_start_selection(&names, Some("removed-during-refresh")),
            ProviderStartSelection::StaleSelection
        );
    }

    #[test]
    fn config_option_response_is_rejected_after_session_or_generation_changes() {
        let previous = DiscussSessionId::new();
        let current = DiscussSessionId::new();

        assert!(!options_response_is_current(Some(current), previous, 2, 1));
        assert!(!options_response_is_current(Some(current), current, 2, 1));
        assert!(options_response_is_current(Some(current), current, 2, 2));
    }

    #[test]
    fn provider_refresh_launch_requires_uncancelled_start_action() {
        let action_generation = 4;
        assert!(provider_action_is_current(action_generation, action_generation));

        let returned_to_chat_generation = next_provider_action_generation(action_generation);
        assert!(!provider_action_is_current(
            returned_to_chat_generation,
            action_generation
        ));

        let selected_conversation_generation = next_provider_action_generation(returned_to_chat_generation);
        assert!(!provider_action_is_current(
            selected_conversation_generation,
            action_generation
        ));
    }
}
