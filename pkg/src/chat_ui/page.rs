use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, Mutex},
};

use aves::bus::BusRpcContext;
use corv::{
    DiscussConfigOption, DiscussError, DiscussSessionId, DiscussSessionInfo, DiscussStreamEvent, ProviderRuntimeState,
};
use gpui::{
    AnyElement, AnyView, AsyncWindowContext, Context, Entity, EventEmitter, FocusHandle, IntoElement, KeyDownEvent,
    ParentElement as _, Render, ScrollHandle, SharedString, SharedUri, StyleRefinement, Subscription, Task, Window,
    div, prelude::*, px,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, WindowExt,
    button::{ButtonVariant, ButtonVariants as _},
    input::{InputEvent, InputState},
    select::{SearchableVec, SelectEvent, SelectItem, SelectState},
};
use tokio::{
    runtime::Handle,
    sync::{oneshot, watch},
};

use crate::{
    application_runtime::AssistantReadingSettings,
    application_ui::{components::Button, labels::chat as labels, theme::ticket_heading},
    bridges::{BridgeError, DiscussBridge},
    chat_ui::{
        composer::{Composer, ComposerEvent},
        fullscreen::{FullscreenContent, FullscreenEvent, FullscreenView},
        reading::AssistantReadingView,
        requests::{RequestsEvent, RequestsView},
        tool_rail::render_tool_rail,
        transcript::{
            HistoryLoad, TranscriptAction, TranscriptControls, TranscriptExpansion, TranscriptPane, TranscriptUiAction,
            TranscriptUiHandler, TranscriptView, render_history as render_transcript_history,
        },
        view_model::{
            AcknowledgedUserTurn, AdvertisedCommand, DispatchProjection, TranscriptItem, TranscriptProjection,
            TurnIdentity,
        },
    },
    ticket::{ProjectId, TicketId},
};

mod header;
mod input_area;
mod lifecycle;
mod model_menu;
mod session_details;

use model_menu::ModelMenu;

struct SessionSurface {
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
    reading_open: bool,
    assistant_reading: AssistantReadingSettings,
    _assistant_reading_watch: Task<()>,
}

fn session_title(session: &DiscussSessionInfo) -> &str {
    session
        .display_title
        .as_deref()
        .filter(|title| !title.is_empty())
        .unwrap_or(&session.session_name)
}

impl SessionSurface {
    fn new(
        bridge: DiscussBridge,
        runtime: Handle,
        context: BusRpcContext,
        mut assistant_reading: watch::Receiver<AssistantReadingSettings>,
        cx: &mut Context<ChatPage>,
    ) -> Self {
        let settings = assistant_reading.borrow_and_update().clone();
        let reading_runtime = runtime.clone();
        let reading_context = context.clone();
        let reading_watch = assistant_reading.clone();
        let reading_view = cx.new(|cx| AssistantReadingView::new(reading_runtime, reading_context, reading_watch, cx));
        let assistant_reading_watch = cx.spawn(async move |weak, app| {
            while assistant_reading.changed().await.is_ok() {
                let settings = assistant_reading.borrow_and_update().clone();
                if weak
                    .update(app, |page, cx| {
                        page.surface.assistant_reading = settings.clone();
                        for composer in page.composers.values() {
                            composer
                                .view
                                .update(cx, |view, cx| view.update_settings(settings.clone(), cx));
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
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
            reading_open: false,
            assistant_reading: settings,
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
            .snapshot()
            .ok()
            .and_then(|snapshot| {
                snapshot
                    .sessions
                    .into_iter()
                    .find(|session| session.id == id)
                    .map(|session| session.pending)
            })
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
            self._requests_events = Some(cx.subscribe(&view, |_, _, RequestsEvent::Acknowledged, cx| cx.notify()));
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
            TranscriptExpansion::Table { session, .. } | TranscriptExpansion::Image { session, .. } => *session,
        };
        if owner != session {
            return;
        }
        let content = match expansion {
            TranscriptExpansion::Table { data, .. } => FullscreenContent::Table(data),
            TranscriptExpansion::Image { source, .. } => FullscreenContent::Image(SharedUri::from(source)),
        };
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

#[derive(Clone)]
struct OptionChoice {
    value: String,
    label: SharedString,
}

impl SelectItem for OptionChoice {
    type Value = String;

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn value(&self) -> &Self::Value {
        &self.value
    }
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
    sessions: SessionListLoad,
    session_menu_open: bool,
    session_id: Option<DiscussSessionId>,
    requested_session: Option<DiscussSessionId>,
    requested_session_missing: bool,
    embedded_session: Option<DiscussSessionId>,
    /// A name that always replaces the session's own, e.g. for the onboarding chat.
    fixed_title: Option<String>,
    embedded_read_only: bool,
    composer_window: Option<AsyncWindowContext>,
    histories: HashMap<DiscussSessionId, HistoryLoad>,
    transcripts: HashMap<DiscussSessionId, TranscriptProjection>,
    transcript_controls: HashMap<DiscussSessionId, TranscriptControls>,
    /// Per-session transcript scroll position, kept so the view can follow new messages.
    transcript_scroll: HashMap<DiscussSessionId, ScrollHandle>,
    /// Cached transcript views; redrawn when this page notifies, not when the composer does.
    transcript_panes: HashMap<DiscussSessionId, Entity<TranscriptPane>>,
    reconnect_errors: HashMap<DiscussSessionId, Arc<BridgeError>>,
    created_sessions: HashSet<DiscussSessionId>,
    /// Sessions a harness is driving after Continue in; their input stays read-only until taken back.
    harness_driven: HashSet<DiscussSessionId>,
    take_back_failed: bool,
    /// The model menu drawn in every composer's footer, mirroring the bound session.
    model_menu: Entity<ModelMenu>,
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
    rename_in_flight: bool,
    action_error: Option<Arc<BridgeError>>,
    workspace_open_error: Option<String>,
    histories_generation: u64,
    sessions_generation: u64,
    options_generation: u64,
    options_session_id: Option<DiscussSessionId>,
    options: ConfigOptionsLoad,
    surface: SessionSurface,
    workshop_domains: Option<crate::application_ui::shell::services::DomainServices>,
    _bridge_watch: Task<()>,
}

pub(crate) enum ChatPageEvent {
    /// Open the standard project flyover over the chat.
    OpenProjectFlyover(ProjectId),
    /// Open the standard ticket flyover over the chat.
    OpenTicketFlyover(TicketId),
    OpenDiscussSettings,
    /// Return a harness-driven session to Yach.
    TakeBack(DiscussSessionId),
    /// Open the ticket a saved session belongs to.
    OpenTicket(Box<crate::ticket::Ticket>),
}

impl EventEmitter<ChatPageEvent> for ChatPage {}

impl ChatPage {
    fn providers_for_render(&self) -> Vec<ProviderRuntimeState> {
        let ProviderLoad::Ready(providers) = &self.providers else {
            return Vec::new();
        };
        let Ok(snapshot) = self.bridge.snapshot() else {
            return providers.clone();
        };
        providers
            .iter()
            .map(|configured| {
                snapshot
                    .providers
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

    pub(crate) fn workspace_open_generation(&self) -> u64 {
        self.provider_action_generation
    }

    pub(crate) fn set_workspace_open_error(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        self.workspace_open_error = error;
        cx.notify();
    }

    /// Icon buttons opening the standard project and ticket flyovers; hover names the project or ticket.
    fn render_flyover_buttons(&self, session: DiscussSessionId, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let ticket = self
            .session_links
            .get(&session)
            .map(header::SessionLink::ticket);
        let project = self
            .project_links
            .get(&session)
            .cloned()
            .or_else(|| ticket.map(|ticket| (ticket.project_id.clone(), labels::PROJECT_FLYOVER.to_owned())));
        let ticket = ticket.map(|ticket| (ticket.id.clone(), ticket.title.clone()));
        let mut buttons = Vec::new();
        if let Some((id, name)) = project {
            buttons.push(
                Button::new("chat-project-flyover")
                    .ghost()
                    .icon(IconName::Folder)
                    .accessibility_label(labels::PROJECT_FLYOVER)
                    .tooltip(name)
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(ChatPageEvent::OpenProjectFlyover(id.clone()))))
                    .into_any_element(),
            );
        }
        if let Some((id, title)) = ticket {
            buttons.push(
                Button::new("chat-ticket-flyover")
                    .ghost()
                    .icon(IconName::File)
                    .accessibility_label(labels::TICKET_FLYOVER)
                    .tooltip(title)
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(ChatPageEvent::OpenTicketFlyover(id.clone()))))
                    .into_any_element(),
            );
        }
        buttons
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
        let workshop_domains = self.workshop_domains.clone();
        let view = cx.new(|cx| {
            let mut composer = Composer::new(id, bridge, runtime, commands, settings, window, cx);
            composer.set_workshop_domains(workshop_domains);
            composer.set_leading(model_menu);
            composer
        });
        let subscription = cx.subscribe(&view, move |this, _, event: &ComposerEvent, cx| match event {
            ComposerEvent::Expand(expansion) => {
                let owner = match expansion {
                    TranscriptExpansion::Table { session, .. } | TranscriptExpansion::Image { session, .. } => *session,
                };
                this.surface.content_expansion(owner, expansion.clone(), cx);
            }
            ComposerEvent::RetireSession(session_id) => this.remove_session(*session_id, cx),
            ComposerEvent::Acknowledge(turn) => this.acknowledge_transcript(turn.clone(), cx),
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
        let Ok(snapshot) = self.bridge.snapshot() else {
            return;
        };
        for session in snapshot
            .sessions
            .iter()
            .filter(|session| !session.is_inspector && session.ready_broadcast)
        {
            if self.observed_ready_generations.get(&session.id) != Some(&session.connection_generation) {
                self.observed_ready_generations
                    .insert(session.id, session.connection_generation);
                self.load_sessions(cx);
            }
        }
        let sessions = snapshot
            .sessions
            .iter()
            .filter(|session| !session.is_inspector)
            .map(|session| session.id)
            .collect::<Vec<_>>();
        let runtime_provider_names: HashSet<_> = snapshot
            .providers
            .iter()
            .map(|provider| provider.provider_name.clone())
            .collect();
        let provider_names_changed = self.observed_provider_names != runtime_provider_names;
        self.observed_provider_names = runtime_provider_names.clone();
        let has_unlisted_provider = match &self.providers {
            ProviderLoad::Ready(providers) => runtime_provider_names.iter().any(|name| {
                !providers
                    .iter()
                    .any(|provider| provider.provider_name == *name)
            }),
            ProviderLoad::Loading | ProviderLoad::Failed(_) => !runtime_provider_names.is_empty(),
        };
        if provider_names_changed && has_unlisted_provider && !self.selecting_provider {
            self.load_providers(cx);
        }
        if let Some(id) = self.session_id {
            self.load_options_if_ready(id, cx);
        }
        for id in sessions {
            self.sync_transcript(id);
            let commands = self.advertised_commands(id);
            if let Some(composer) = self.composers.get(&id) {
                composer
                    .view
                    .update(cx, |composer, cx| composer.update_advertised_commands(id, commands, cx));
            }
        }
        cx.notify();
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
            TranscriptAction::ToggleTools(identity) | TranscriptAction::ToggleThoughts(identity) => identity,
            TranscriptAction::ToggleTool(identity) | TranscriptAction::SelectTool(identity) => &identity.turn,
        };
        let owner = match identity {
            TurnIdentity::Live { session, .. } | TurnIdentity::Persisted { session, .. } => *session,
        };
        if owner != session {
            return;
        }
        let controls = self.transcript_controls.entry(session).or_default();
        match action {
            TranscriptAction::ToggleTools(identity) => controls.toggle_tools(identity),
            TranscriptAction::ToggleThoughts(identity) => controls.toggle_thoughts(identity),
            TranscriptAction::ToggleTool(identity) => controls.toggle_tool(identity),
            TranscriptAction::SelectTool(identity) => controls.select_tool(identity),
        }
        cx.notify();
    }

    fn sync_transcript(&mut self, id: DiscussSessionId) {
        let Ok(snapshot) = self.bridge.snapshot() else {
            return;
        };
        let Some(session) = snapshot.sessions.iter().find(|session| session.id == id) else {
            return;
        };
        let events: Vec<_> = session.events.iter().cloned().collect();
        let projection = self.transcripts.entry(id).or_default();
        projection.consume_snapshot(
            id,
            session.connection_generation,
            session.truncated_events,
            session.epoch_start_offset,
            &events,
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
    pub(super) fn render_history(&mut self, id: DiscussSessionId, cx: &mut Context<Self>) -> AnyElement {
        let scroll = self.transcript_scroll.entry(id).or_default().clone();
        let weak = cx.weak_entity();
        let on_action: TranscriptUiHandler = Arc::new(move |action, app| {
            let _ = weak.update(app, |page, cx| match action {
                TranscriptUiAction::Action(action) => page.transcript_action(action, cx),
                TranscriptUiAction::Expand(expansion) => page.surface.content_expansion(id, expansion, cx),
                TranscriptUiAction::RetryHistory(id) => page.retry_restore(id, cx),
                TranscriptUiAction::RetryMessage(identity) => page.retry_message(id, &identity, cx),
            });
        });
        let empty = TranscriptControls::default();
        let assistant_name = self
            .session_info(id)
            .map_or_else(|| labels::DEFAULT_AGENT_NAME.to_owned(), labels::agent_display_name);
        let turn_active = self.bridge.snapshot().ok().is_some_and(|snapshot| {
            snapshot
                .sessions
                .iter()
                .any(|session| session.id == id && session.turn_active)
        });
        let image_dir = self
            .session_info(id)
            .and_then(|session| self.image_dirs.get(&session.agent_name))
            .cloned();
        let view = TranscriptView {
            turn_active,
            image_dir: image_dir.as_deref(),
            controls: self.transcript_controls.get(&id).unwrap_or(&empty),
            on_action: &on_action,
            settings: &self.surface.assistant_reading,
            assistant_name: &assistant_name,
        };
        render_transcript_history(
            id,
            self.histories.get(&id),
            self.transcripts.get(&id),
            &view,
            &scroll,
            cx,
        )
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
        if let Ok(snapshot) = self.bridge.snapshot() {
            if let Some(session) = snapshot.sessions.iter().find(|session| session.id == id) {
                issues.extend(session.command_error.clone());
                issues.extend(session.warning.clone());
            }
            issues.extend(snapshot.issue);
        }
        issues
    }

    fn is_disconnected(&self, id: DiscussSessionId) -> bool {
        self.reconnect_errors.contains_key(&id)
            || self.bridge.snapshot().ok().is_some_and(|snapshot| {
                snapshot
                    .sessions
                    .iter()
                    .any(|session| session.id == id && session.connection_failed())
            })
    }

    fn reconnect(&mut self, id: DiscussSessionId, cx: &mut Context<Self>) {
        if let Some(session) = self.session_info(id).cloned() {
            self.reconnect_errors.remove(&id);
            self.session_id = None;
            self.select_session(session, cx);
        }
    }

    fn render_session(&mut self, id: DiscussSessionId, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.sync_transcript(id);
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
        let attached = self.created_sessions.contains(&id)
            || self.bridge.snapshot().ok().is_some_and(|snapshot| {
                snapshot
                    .sessions
                    .iter()
                    .any(|session| session.id == id && !session.is_inspector)
            });
        let can_compose = attached;
        let composer_view = can_compose
            .then(|| self.composers.get(&id).map(|entry| entry.view.clone()))
            .flatten();
        let mut body = div()
            .flex()
            .flex_row()
            .gap_3()
            .flex_1()
            .min_h_0()
            .child(history);
        let selected_tool = self.transcripts.get(&id).and_then(|transcript| {
            let identity = self
                .transcript_controls
                .get(&id)?
                .visible_selected_tool(transcript.items())?;
            transcript
                .tool_call(identity)
                .map(|tool| (tool, identity.clone()))
        });
        if let Some((tool, identity)) = selected_tool {
            let close = cx.listener(move |this, _, _, cx| {
                if let Some(controls) = this.transcript_controls.get_mut(&id) {
                    controls.close_tool();
                }
                cx.notify();
            });
            body = body.child(render_tool_rail(tool, &identity, close, cx));
        }
        if let Some(inspector) = composer_view
            .as_ref()
            .and_then(|composer| composer.read(cx).inspector_view())
        {
            body = body.child(inspector);
        }
        let mut content = div().flex().flex_col().gap_3().flex_1().min_h_0().w_full();
        if self.embedded_session.is_some() {
            let limitation_icon = self.render_launch_limitations(id, cx);
            let has_limitations = limitation_icon.is_some();
            let title = self
                .fixed_title
                .as_deref()
                .or_else(|| self.session_info(id).map(session_title))
                .unwrap_or(labels::TITLE)
                .to_owned();
            let mut row = div()
                .flex()
                .items_center()
                .gap_3()
                .child(ticket_heading(title))
                .children(limitation_icon)
                .child(div().flex_1());
            if !read_only {
                row = row.child(self.render_session_controls(id, window, cx));
            }
            // A read-only embedded session shows no row unless it has launch limitations (chat_ui/AGENTS.md).
            if has_limitations || !read_only {
                content = content.child(row);
            }
        }
        // Questions and permission requests dock between the transcript and the message input.
        content = content.child(body).children(requests);
        content = content.child(self.render_input_area(id, composer_view, attached, has_provider_session, cx));
        content.into_any_element()
    }
}

impl Render for ChatPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
        if let Some(id) = self.embedded_session {
            let mut view = div().size_full().min_h_0().flex().flex_col();
            if self.session_id == Some(id) {
                view = view.child(self.render_session(id, window, cx));
            } else {
                view = match &self.sessions {
                    SessionListLoad::Loading => view.child(labels::SESSIONS_LOADING),
                    SessionListLoad::Failed(error) => view
                        .child(labels::SESSION_LIST_FAILED)
                        .child(error.to_string()),
                    SessionListLoad::Ready(_) => view.child(labels::HISTORY_ONLY_SESSION),
                };
            }
            return view;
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
        let controls = shown_session.map(|id| self.render_session_controls(id, window, cx));
        // With no chat open the Resume column lists the saved sessions, so the header needs no menu.
        let sessions_menu = shown_session.map(|_| self.render_sessions(cx));
        let limitation_icon = shown_session.and_then(|id| self.render_launch_limitations(id, cx));
        let flyover_buttons = shown_session
            .map(|id| self.render_flyover_buttons(id, cx))
            .unwrap_or_default();
        let has_flyovers = !flyover_buttons.is_empty();
        let theme = cx.theme();
        let header = div()
            .flex()
            .items_center()
            .gap_3()
            .children(flyover_buttons)
            .when(has_flyovers, |header| {
                header.child(div().w(px(1.0)).h(px(20.0)).bg(theme.border))
            })
            .child(title_element)
            .children(limitation_icon)
            .child(div().flex_1())
            .children(controls)
            .children(sessions_menu);
        let mut page = div()
            .size_full()
            .track_focus(&self.surface.page_focus)
            .flex()
            .flex_col()
            .gap_4()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(header);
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
            page = page.child(crate::application_ui::labels::just_do_it::PROVIDER_SAVE_FAILED);
        }

        if self.requested_session_missing {
            page = page.child(crate::application_ui::labels::tickets_ui::SESSION_NOT_FOUND);
        } else if self.requested_session.is_some() {
            page = page.child(labels::SESSIONS_LOADING);
        } else if let Some(id) = self.session_id.filter(|_| !self.selecting_provider) {
            page = page.child(self.render_session(id, window, cx));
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
        page
    }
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
    use crate::bridges::BridgeError;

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
