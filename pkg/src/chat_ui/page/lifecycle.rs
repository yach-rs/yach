use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
};

use aves::bus::BusRpcContext;
use corv::{
    DiscussError, DiscussSessionId, DiscussSessionInfo, DiscussSessionSetup, GetConfigOptionsInput, ListProvidersInput,
    ListSessionsInput, LoadSessionInput, NewSessionInput, RemoveSessionInput, RenameSessionInput, SetConfigOptionInput,
    dispatch_get_config_options, dispatch_list_providers, dispatch_list_sessions, dispatch_load_session,
    dispatch_remove_session, dispatch_rename_session, dispatch_set_config_option, send_new_session,
};
use gpui::{AppContext as _, Context, VisualContext as _, Window};
use tokio::{runtime::Handle, sync::watch};

use crate::project::project_sonya_sessions;
use crate::ticket::{ListTicketViewsInput, dispatch_list_ticket_views};

use super::{ChatPage, ConfigOptionsLoad, ProviderLoad, SessionListLoad, SessionSurface};
use crate::{
    application_runtime::{AssistantReadingSettings, load_provider_image_dirs},
    application_ui::{labels::chat as labels, shell::services::DomainServices},
    bridges::{BridgeError, DiscussBridge},
    chat_ui::transcript::HistoryLoad,
    utils::acp_registry,
};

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

impl ChatPage {
    /// Constructs the connected page from the shell's existing runtime inputs.
    pub(crate) fn new(
        bridge: DiscussBridge,
        runtime: Handle,
        bus: BusRpcContext,
        assistant_reading: watch::Receiver<AssistantReadingSettings>,
        config_dir: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) -> Self {
        let bridge_watch = bridge.watch_view_with(cx, |page, cx| page.bridge_changed(cx));
        let surface = SessionSurface::new(bridge.clone(), runtime.clone(), bus.clone(), assistant_reading, cx);
        let mut page = Self {
            bridge,
            runtime,
            bus,
            config_dir,
            providers: ProviderLoad::Loading,
            providers_generation: 0,
            provider_action_generation: 0,
            observed_provider_names: HashSet::new(),
            observed_ready_generations: HashMap::new(),
            sessions: SessionListLoad::Loading,
            session_menu_open: false,
            session_id: None,
            requested_session: None,
            requested_session_missing: false,
            embedded_session: None,
            fixed_title: None,
            embedded_read_only: false,
            composer_window: None,
            histories: HashMap::new(),
            transcripts: HashMap::new(),
            transcript_controls: HashMap::new(),
            transcript_scroll: HashMap::new(),
            transcript_panes: HashMap::new(),
            reconnect_errors: HashMap::new(),
            created_sessions: HashSet::new(),
            harness_driven: HashSet::new(),
            take_back_failed: false,
            model_menu: cx.new(|_| super::ModelMenu::default()),
            composers: HashMap::new(),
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
            rename_in_flight: false,
            action_error: None,
            histories_generation: 0,
            sessions_generation: 0,
            options_generation: 0,
            options_session_id: None,
            options: ConfigOptionsLoad::default(),
            surface,
            _bridge_watch: bridge_watch,
        };
        page.load_providers(cx);
        page.load_sessions(cx);
        page
    }

    /// Construct a retained chat surface pinned to a durable session identity.
    pub(crate) fn new_embedded(
        bridge: DiscussBridge,
        domains: &DomainServices,
        assistant_reading: watch::Receiver<AssistantReadingSettings>,
        session_id: DiscussSessionId,
        read_only: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut page = Self::new(
            bridge,
            domains.runtime.clone(),
            domains.requests.clone(),
            assistant_reading,
            None,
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

    /// Shows `title` for this chat in place of the session's stored or provider-suggested name.
    pub(crate) fn fix_title(&mut self, title: String) {
        self.fixed_title = Some(title);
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
                self.session_id = None;
                self.select_session(session, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn load_providers(&mut self, cx: &mut Context<Self>) {
        self.providers_generation = self.providers_generation.wrapping_add(1);
        let generation = self.providers_generation;
        self.providers = ProviderLoad::Loading;
        let bus = self.bus.clone();
        let runtime = self.runtime.clone();
        let task = runtime.spawn(async move { dispatch_list_providers(&bus, ListProvidersInput {}).await });
        // Choices render with bundled marks at once; registry marks appear when the cached registry is read.
        let registry = runtime.spawn(acp_registry::load());
        cx.spawn(async move |weak, app| {
            if registry.await.is_ok_and(|loaded| loaded.is_ok()) {
                let _ = weak.update(app, |_, cx| cx.notify());
            }
        })
        .detach();
        cx.spawn(async move |weak, app| {
            let result = task.await;
            let _ = weak.update(app, |this, cx| {
                if this.providers_generation != generation {
                    return;
                }
                this.providers = match result {
                    Ok(Ok(output)) => ProviderLoad::Ready(output.providers),
                    Ok(Err(error)) => ProviderLoad::Failed(Arc::new(error)),
                    Err(error) => {
                        tracing::error!(%error, "Provider list request task failed");
                        return;
                    }
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_providers_for_start(&mut self, selected: Option<String>, cx: &mut Context<Self>) {
        self.providers_generation = self.providers_generation.wrapping_add(1);
        let providers_generation = self.providers_generation;
        let action_generation = self.provider_action_generation;
        self.providers = ProviderLoad::Loading;
        let bus = self.bus.clone();
        let runtime = self.runtime.clone();
        let task = runtime.spawn(async move { dispatch_list_providers(&bus, ListProvidersInput {}).await });
        cx.spawn(async move |weak, app| {
            let result = task.await;
            let _ = weak.update(app, |this, cx| {
                if this.providers_generation != providers_generation
                    || !provider_action_is_current(this.provider_action_generation, action_generation)
                {
                    return;
                }
                let providers = match result {
                    Ok(Ok(output)) => output.providers,
                    Ok(Err(error)) => {
                        this.providers = ProviderLoad::Failed(Arc::new(error));
                        this.selecting_provider = false;
                        cx.notify();
                        return;
                    }
                    Err(error) => {
                        tracing::error!(%error, "Provider list request task failed");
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

    pub(super) fn load_sessions(&mut self, cx: &mut Context<Self>) {
        self.sessions_generation = self.sessions_generation.wrapping_add(1);
        let generation = self.sessions_generation;
        self.sessions = SessionListLoad::Loading;
        let bus = self.bus.clone();
        let runtime = self.runtime.clone();
        let config_dir = self.config_dir.clone();
        let task = runtime.spawn(async move {
            let sessions = dispatch_list_sessions(&bus, ListSessionsInput {}).await;
            // Sonya's project chats belong to their project; a failed read only leaves them unlinked.
            let projects = match config_dir {
                Some(dir) => project_sonya_sessions(&dir).await.ok(),
                None => None,
            };
            // Ticket views name each stage's session; a failed read only leaves sessions unlinked.
            let tickets = dispatch_list_ticket_views(&bus, ListTicketViewsInput { project_id: None }).await;
            let image_dirs = load_provider_image_dirs(&bus).await;
            (
                sessions,
                tickets.ok().map(|output| output.tickets),
                image_dirs.ok(),
                projects,
            )
        });
        cx.spawn(async move |weak, app| {
            if let Ok((result, tickets, image_dirs, projects)) = task.await {
                let _ = weak.update(app, |this, cx| {
                    if this.sessions_generation != generation {
                        return;
                    }
                    if let Some(image_dirs) = image_dirs {
                        this.image_dirs = image_dirs;
                    }
                    if let Some(tickets) = tickets {
                        this.session_links = super::header::session_links(tickets);
                    }
                    if let Some(projects) = projects {
                        this.project_links = projects
                            .into_iter()
                            .map(|(session, project, name)| (session, (project, name)))
                            .collect();
                    }
                    this.sessions = match result {
                        Ok(output) => SessionListLoad::Ready(output.sessions),
                        Err(error) => SessionListLoad::Failed(Arc::new(error)),
                    };
                    if let Some(id) = this.requested_session.take() {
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
        let bridge = self.bridge.clone();
        let runtime = self.runtime.clone();
        let mut window = self.composer_window.clone();
        let task = runtime.spawn(async move {
            dispatch_new_session_request(
                &bridge,
                &bus,
                NewSessionInput {
                    launch_config: None,
                    discuss_session_id: session_id,
                    agent_key: provider_name.clone(),
                    session_name: Some(labels::DEFAULT_SESSION_NAME.to_owned()),
                    session_cwd: None,
                    application_mcp_enabled: None,
                    setup: Some(DiscussSessionSetup::Provider {
                        config_overrides: Default::default(),
                    }),
                },
            )
            .await
            .map(|output| (output, provider_name, bus))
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
                    page.ensure_composer(session_id, window, cx);
                });
            }
            let _ = weak.update(app, |this, cx| {
                this.launching = false;
                match result {
                    Ok((_, provider, bus)) => {
                        let task = this.runtime.spawn(async move {
                            crate::application_runtime::save_last_chat_provider(&bus, &provider).await
                        });
                        cx.spawn(async move |weak, cx| {
                            let failed = !matches!(task.await, Ok(Ok(())));
                            let _ = weak.update(cx, |page, cx| {
                                page.provider_save_failed = failed;
                                cx.notify();
                            });
                        })
                        .detach();
                        this.reset_options_for_session(session_id);
                        this.session_id = Some(session_id);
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
        self.session_id = self.session_before_new_session.take();
        self.selecting_provider = false;
        self.launch_error = None;
        cx.notify();
    }

    fn navigation_away_from_current_session(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.session_id
            && let Some(composer) = self.composers.get(&id)
        {
            composer
                .view
                .update(cx, |view, cx| view.navigation_away(cx));
        }
    }

    pub(super) fn select_session(&mut self, session: DiscussSessionInfo, cx: &mut Context<Self>) {
        let id = session.discuss_session_id;
        let saved_session = session.clone();
        let read_only = self.embedded_read_only;
        if self.session_id == Some(id) {
            return;
        }
        self.provider_action_generation = next_provider_action_generation(self.provider_action_generation);
        self.navigation_away_from_current_session(cx);
        self.session_id = Some(id);
        self.reset_options_for_session(id);
        self.session_menu_open = false;
        self.selecting_provider = false;
        self.rename_open = false;
        self.conversation_menu_open = false;
        self.action_error = None;
        self.histories_generation = self.histories_generation.wrapping_add(1);
        let generation = self.histories_generation;
        self.histories.entry(id).or_insert(HistoryLoad::Loading);
        self.load_options_if_ready(id, cx);

        let bus = self.bus.clone();
        let bridge = self.bridge.clone();
        let runtime = self.runtime.clone();
        let task = runtime.spawn(async move {
            let loaded = dispatch_load_session(&bus, LoadSessionInput { discuss_session_id: id }).await;
            match loaded {
                Err(error) => Err(error),
                Ok(output) => {
                    // A harness-driven session stays with the harness; attaching here would fight it.
                    let harness = bridge.is_harness_driven(id).await;
                    let (generation, recovery_error) = if read_only || harness {
                        (None, None)
                    } else {
                        reconnect_saved_session(&bridge, &bus, id, &saved_session).await
                    };
                    Ok((output, generation, recovery_error, harness))
                }
            }
        });
        cx.spawn(async move |weak, app| {
            if let Ok(result) = task.await {
                let _ = weak.update(app, |this, cx| {
                    if this.session_id != Some(id) || this.histories_generation != generation {
                        return;
                    }
                    match result {
                        Ok((output, _reconnect_generation, reconnect_error, harness)) => {
                            if harness {
                                this.harness_driven.insert(id);
                            } else {
                                this.harness_driven.remove(&id);
                            }
                            let bounded_window = output.turns.len() == 10;
                            let turn_count = output.turns.len();
                            this.replace_session_info(output.session);
                            this.transcripts
                                .entry(id)
                                .or_default()
                                .refresh_persisted(id, &output.turns);
                            this.histories.insert(
                                id,
                                HistoryLoad::Ready {
                                    turn_count,
                                    bounded_window,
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
                        }
                        Err(error) => {
                            this.histories
                                .insert(id, HistoryLoad::Failed(Arc::new(error)));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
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
        self.options_generation = self.options_generation.wrapping_add(1);
        self.options_session_id = Some(id);
        self.options = ConfigOptionsLoad::default();
    }

    fn load_options(&mut self, id: DiscussSessionId, cx: &mut Context<Self>) {
        self.options_generation = self.options_generation.wrapping_add(1);
        let generation = self.options_generation;
        self.options = ConfigOptionsLoad {
            loading: true,
            options: None,
            error: None,
        };
        let bus = self.bus.clone();
        let runtime = self.runtime.clone();
        let task = runtime.spawn(async move {
            dispatch_get_config_options(&bus, GetConfigOptionsInput { discuss_session_id: id }).await
        });
        cx.spawn(async move |weak, app| {
            if let Ok(result) = task.await {
                let _ = weak.update(app, |this, cx| {
                    if !options_response_is_current(this.session_id, id, this.options_generation, generation)
                        || this.options_session_id != Some(id)
                    {
                        return;
                    }
                    this.options = match result {
                        Ok(output) => ConfigOptionsLoad {
                            loading: false,
                            options: Some(output.options),
                            error: None,
                        },
                        Err(error) => ConfigOptionsLoad {
                            loading: false,
                            options: None,
                            error: Some(Arc::new(error)),
                        },
                    };
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn load_options_if_ready(&mut self, id: DiscussSessionId, cx: &mut Context<Self>) {
        if self.session_id != Some(id)
            || self.options_session_id != Some(id)
            || self.options.loading
            || self.options.options.is_some()
            || self.options.error.is_some()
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

    pub(super) fn set_config_option(
        &mut self,
        id: DiscussSessionId,
        config_id: String,
        value: String,
        cx: &mut Context<Self>,
    ) {
        if self.session_id != Some(id) || self.options.loading {
            return;
        }
        self.options_generation = self.options_generation.wrapping_add(1);
        let generation = self.options_generation;
        self.options = ConfigOptionsLoad {
            loading: true,
            options: None,
            error: None,
        };
        let bus = self.bus.clone();
        let runtime = self.runtime.clone();
        let task = runtime.spawn(async move {
            let saved = dispatch_set_config_option(
                &bus,
                SetConfigOptionInput {
                    discuss_session_id: id,
                    config_id,
                    value,
                },
            )
            .await;
            let refreshed = dispatch_get_config_options(&bus, GetConfigOptionsInput { discuss_session_id: id }).await;
            (saved, refreshed)
        });
        cx.spawn(async move |weak, app| {
            if let Ok((saved, refreshed)) = task.await {
                let _ = weak.update(app, |this, cx| {
                    if !options_response_is_current(this.session_id, id, this.options_generation, generation)
                        || this.options_session_id != Some(id)
                    {
                        return;
                    }
                    let (options, refresh_error) = match refreshed {
                        Ok(output) => (Some(output.options), None),
                        Err(error) => (None, Some(Arc::new(error))),
                    };
                    let save_error = saved.err().map(Arc::new);
                    this.options = ConfigOptionsLoad {
                        loading: false,
                        options,
                        error: save_error.or(refresh_error),
                    };
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    pub(super) fn rename_session(&mut self, id: DiscussSessionId, cx: &mut Context<Self>) {
        let display_title = self.rename_draft.trim().to_owned();
        if display_title.is_empty() || self.rename_in_flight {
            return;
        }
        self.rename_in_flight = true;
        self.action_error = None;
        let display_title_for_ui = display_title.clone();
        let bus = self.bus.clone();
        let runtime = self.runtime.clone();
        let task = runtime.spawn(async move {
            let renamed = dispatch_rename_session(
                &bus,
                RenameSessionInput {
                    discuss_session_id: id,
                    display_title,
                },
            )
            .await;
            let sessions = dispatch_list_sessions(&bus, ListSessionsInput {}).await;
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
                                Ok(output) => {
                                    this.sessions = SessionListLoad::Ready(output.sessions);
                                    this.rename_open = false;
                                }
                                Err(error) => this.action_error = Some(Arc::new(BridgeError::from(error))),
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

    pub(super) fn remove_session(&mut self, id: DiscussSessionId, cx: &mut Context<Self>) {
        let bus = self.bus.clone();
        let bridge = self.bridge.clone();
        let runtime = self.runtime.clone();
        let weak = cx.weak_entity();
        let task = runtime.spawn(async move {
            let result = dispatch_remove_session(&bus, RemoveSessionInput { discuss_session_id: id }).await;
            let dismissal = result.as_ref().ok().map(|_| bridge.dismiss(id));
            if let Some(Err(error)) = &dismissal {
                tracing::error!(%error, %id, "Provider session was removed but local Discuss state could not be dismissed");
            }
            (result, dismissal)
        });
        cx.spawn(async move |_, app| {
            if let Ok((result, dismissal)) = task.await {
                let _ = weak.update(app, |this, cx| {
                    match result {
                        Ok(_) => {
                            this.histories.remove(&id);
                            this.transcripts.remove(&id);
                            this.transcript_controls.remove(&id);
                            this.transcript_scroll.remove(&id);
                            this.transcript_panes.remove(&id);
                            this.reconnect_errors.remove(&id);
                            this.created_sessions.remove(&id);
                            this.composers.remove(&id);
                            if this.session_id == Some(id) {
                                this.session_id = None;
                                this.rename_open = false;
                                this.conversation_menu_open = false;
                            }
                            this.load_sessions(cx);
                            this.action_error = dismissal.and_then(|result| result.err()).map(Arc::new);
                        }
                        Err(error) => this.action_error = Some(Arc::new(BridgeError::from(error))),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn retry_restore(&mut self, id: DiscussSessionId, cx: &mut Context<Self>) {
        let Some(session) = self
            .session_info(id)
            .filter(|_| self.session_id == Some(id))
            .cloned()
        else {
            return;
        };
        self.session_id = None;
        self.select_session(session, cx);
    }
}

async fn reconnect_saved_session(
    bridge: &DiscussBridge,
    bus: &BusRpcContext,
    id: DiscussSessionId,
    saved: &DiscussSessionInfo,
) -> (Option<u64>, Option<Arc<BridgeError>>) {
    if saved.acp_session_id.as_deref().is_none_or(str::is_empty) {
        return (None, None);
    }
    let snapshot = match bridge.snapshot() {
        Ok(snapshot) => snapshot,
        Err(error) => return (None, Some(Arc::new(error))),
    };
    if snapshot
        .sessions
        .iter()
        .any(|session| session.id == id && !session.is_inspector && session.accepting_stream())
    {
        return (None, None);
    }
    let should_reconnect = match bridge.prepare_reconnect(id) {
        Ok(should_reconnect) => should_reconnect,
        Err(error) => return (None, Some(Arc::new(error))),
    };
    if !should_reconnect {
        return (None, None);
    }
    let generation = bridge
        .snapshot()
        .ok()
        .and_then(|snapshot| {
            snapshot
                .sessions
                .into_iter()
                .find(|session| session.id == id)
        })
        .map(|session| session.connection_generation);
    let session_cwd = match bridge.ticket_session_root(id).await {
        Ok(root) => root,
        Err(error) => return (generation, Some(Arc::new(error))),
    };
    let result = dispatch_new_session_request(
        bridge,
        bus,
        NewSessionInput {
            launch_config: None,
            discuss_session_id: id,
            agent_key: saved.agent_name.clone(),
            session_name: Some(saved.session_name.clone()),
            session_cwd,
            application_mcp_enabled: None,
            setup: None,
        },
    )
    .await;
    match result {
        Ok(_) => (generation, None),
        Err(error) => (generation, Some(Arc::new(error))),
    }
}

async fn dispatch_new_session_request(
    bridge: &DiscussBridge,
    bus: &BusRpcContext,
    input: NewSessionInput,
) -> Result<(), BridgeError> {
    let session_id = input.discuss_session_id;
    let result = async {
        let jwt = bus.jwt().map_err(DiscussError::from)?;
        let sender = bus.bus_sender().map_err(DiscussError::from)?;
        send_new_session(jwt, &sender, input)
            .await
            .map_err(DiscussError::from)?;
        Ok::<(), DiscussError>(())
    }
    .await
    .map_err(BridgeError::from);
    if let Err(error) = &result {
        let _ = bridge.record_command_failure(session_id, error);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::{
        ProviderStartSelection, next_provider_action_generation, options_response_is_current,
        provider_action_is_current, provider_start_selection,
    };
    use corv::DiscussSessionId;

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
