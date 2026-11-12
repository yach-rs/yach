use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
};

use aves::bus::BusRpcContext;
use corv::{
    DiscussConfigOption, DiscussError, DiscussMcpStatus, DiscussSessionId, DiscussSessionInfo, DiscussStreamEvent,
    ProviderRuntimeState, ProviderRuntimeStatus,
};
use gpui::{
    AnyElement, AsyncWindowContext, Context, Entity, EventEmitter, FocusHandle, IntoElement, KeyDownEvent,
    ParentElement as _, Render, SharedUri, Subscription, Task, Window, div, prelude::*,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, WindowExt,
    button::ButtonVariant,
    input::{Input, InputEvent, InputState},
};
use tokio::{
    runtime::Handle,
    sync::{oneshot, watch},
};

use crate::{
    application_runtime::AssistantReadingSettings,
    application_ui::{
        components::Button,
        labels::{chat as labels, discuss as discuss_labels},
    },
    bridges::{BridgeError, DiscussBridge},
    chat_ui::{
        composer::{Composer, ComposerEvent},
        fullscreen::{FullscreenContent, FullscreenEvent, FullscreenView},
        reading::AssistantReadingView,
        requests::{RequestsEvent, RequestsView},
        tool_rail::render_tool_rail,
        transcript::{
            HistoryLoad, TranscriptAction, TranscriptControls, TranscriptExpansion, TranscriptUiAction,
            TranscriptUiHandler, render_history as render_transcript_history,
        },
        view_model::{
            AcknowledgedUserTurn, AdvertisedCommand, DispatchProjection, TranscriptItem, TranscriptProjection,
            TurnIdentity, latest_stream_activity_is_active,
        },
    },
};

mod lifecycle;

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

    fn toggle_reading(&mut self, cx: &mut Context<ChatPage>) {
        self.reading_open = !self.reading_open;
        cx.notify();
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

/// Retained chat surface and provider-direct session launcher.
pub(crate) struct ChatPage {
    bridge: DiscussBridge,
    runtime: Handle,
    bus: BusRpcContext,
    providers: ProviderLoad,
    providers_generation: u64,
    provider_action_generation: u64,
    observed_provider_names: HashSet<String>,
    sessions: SessionListLoad,
    session_menu_open: bool,
    session_id: Option<DiscussSessionId>,
    requested_session: Option<DiscussSessionId>,
    requested_session_missing: bool,
    embedded_session: Option<DiscussSessionId>,
    embedded_read_only: bool,
    composer_window: Option<AsyncWindowContext>,
    histories: HashMap<DiscussSessionId, HistoryLoad>,
    transcripts: HashMap<DiscussSessionId, TranscriptProjection>,
    transcript_controls: HashMap<DiscussSessionId, TranscriptControls>,
    reconnect_errors: HashMap<DiscussSessionId, Arc<BridgeError>>,
    created_sessions: HashSet<DiscussSessionId>,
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
    rename_in_flight: bool,
    action_error: Option<Arc<BridgeError>>,
    histories_generation: u64,
    sessions_generation: u64,
    options_generation: u64,
    options_session_id: Option<DiscussSessionId>,
    options: ConfigOptionsLoad,
    surface: SessionSurface,
    _bridge_watch: Task<()>,
}

pub(crate) enum ChatPageEvent {
    BackToDashboard,
    OpenDiscussSettings,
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

    fn request_back_to_dashboard(&mut self, cx: &mut Context<Self>) {
        if let Some(composer) = self.session_id.and_then(|id| self.composers.get(&id)) {
            composer
                .view
                .update(cx, |view, cx| view.request_back_to_dashboard(cx));
            return;
        }
        cx.emit(ChatPageEvent::BackToDashboard);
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
        let view = cx.new(|cx| Composer::new(id, bridge, runtime, commands, settings, window, cx));
        let subscription = cx.subscribe(&view, move |this, _, event: &ComposerEvent, cx| match event {
            ComposerEvent::Expand(expansion) => {
                let owner = match expansion {
                    TranscriptExpansion::Table { session, .. } | TranscriptExpansion::Image { session, .. } => *session,
                };
                this.surface.content_expansion(owner, expansion.clone(), cx);
            }
            ComposerEvent::BackToDashboard => cx.emit(ChatPageEvent::BackToDashboard),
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
        self.rename_subscription = Some(cx.subscribe(&input, |this, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.rename_draft = input.read(cx).value().to_string();
            }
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

    fn render_sessions(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let current_title = self
            .session_id
            .and_then(|id| self.session_info(id))
            .map(session_title)
            .unwrap_or(labels::SESSION_MENU);
        let mut section = div().flex().flex_col().gap_2().child(
            Button::new("chat-session-menu")
                .label(current_title)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.session_menu_open = !this.session_menu_open;
                    cx.notify();
                })),
        );
        if !self.session_menu_open {
            return section;
        }
        section = section.child(labels::SESSION_LIST);
        match &self.sessions {
            SessionListLoad::Loading => section = section.child(labels::SESSIONS_LOADING),
            SessionListLoad::Failed(error) => {
                section = section
                    .child(labels::SESSION_LIST_FAILED)
                    .child(error.to_string())
                    .child(
                        Button::new("chat-sessions-retry")
                            .label(labels::RETRY_SESSIONS)
                            .on_click(cx.listener(|this, _, _, cx| this.load_sessions(cx))),
                    );
            }
            SessionListLoad::Ready(sessions) if sessions.is_empty() => {
                section = section.child(labels::NO_SAVED_SESSIONS);
            }
            SessionListLoad::Ready(sessions) => {
                for session in sessions {
                    let id = session.discuss_session_id;
                    let title = session_title(session).to_owned();
                    let saved_session = session.clone();
                    let selected = self.session_id == Some(id);
                    section = section.child(
                        Button::new(labels::session_button_id(id))
                            .label(title)
                            .disabled(selected)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.ensure_composer(id, window, cx);
                                this.select_session(saved_session.clone(), cx);
                            })),
                    );
                }
            }
        }
        section
    }

    fn render_history(&self, id: DiscussSessionId, cx: &mut Context<Self>) -> AnyElement {
        let weak = cx.weak_entity();
        let on_action: TranscriptUiHandler = Arc::new(move |action, app| {
            let _ = weak.update(app, |page, cx| match action {
                TranscriptUiAction::Action(action) => page.transcript_action(action, cx),
                TranscriptUiAction::Expand(expansion) => page.surface.content_expansion(id, expansion, cx),
                TranscriptUiAction::RetryHistory(id) => page.retry_restore(id, cx),
            });
        });
        render_transcript_history(
            id,
            self.histories.get(&id),
            self.transcripts.get(&id),
            self.transcript_controls.get(&id),
            &on_action,
            &self.surface.assistant_reading,
        )
    }

    fn render_options(&self, id: DiscussSessionId, cx: &mut Context<Self>) -> impl IntoElement {
        let mut view = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(labels::SESSION_OPTIONS);
        if self.options.loading {
            return view.child(labels::OPTIONS_LOADING).into_any_element();
        }
        if let Some(error) = &self.options.error {
            view = view.child(labels::OPTIONS_FAILED).child(error.to_string());
        }
        let Some(options) = &self.options.options else {
            return view.into_any_element();
        };
        if options.is_empty() {
            return view.child(labels::NO_SESSION_OPTIONS).into_any_element();
        }
        for option in options {
            let mut row = div()
                .flex()
                .flex_col()
                .gap_1()
                .child(option.name.clone())
                .child(labels::current_option(&option.value));
            for value in &option.options {
                if value.value == option.value {
                    continue;
                }
                let config_id = option.id.clone();
                let selected_value = value.value.clone();
                row = row.child(
                    Button::new(labels::config_value_button_id(&option.id, &value.value))
                        .label(value.label.clone())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.set_config_option(id, config_id.clone(), selected_value.clone(), cx);
                        })),
                );
            }
            view = view.child(row);
        }
        view.into_any_element()
    }

    fn render_session_header(
        &mut self,
        id: DiscussSessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let snapshot = match self.bridge.snapshot() {
            Ok(snapshot) => snapshot,
            Err(error) => return div().child(error.to_string()).into_any_element(),
        };
        let session = snapshot.sessions.iter().find(|session| session.id == id);
        let title = self
            .session_info(id)
            .map(session_title)
            .unwrap_or(labels::DEFAULT_SESSION_NAME);
        let mut header = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(labels::SESSION_TITLE)
            .child(title.to_owned())
            .child(labels::NO_PHASE_CONTEXT);
        if let Some(session) = session {
            header = header.child(labels::connection_state(session.phase_label()));
            let activity = if !session.pending.is_empty() {
                labels::CHAT_AWAITING_DECISION
            } else {
                let epoch_start = session
                    .epoch_start_offset
                    .saturating_sub(session.truncated_events)
                    .min(session.events.len() as u64) as usize;
                if latest_stream_activity_is_active(&session.events, epoch_start) {
                    labels::CHAT_TURN_ACTIVE
                } else {
                    labels::CHAT_NO_ACTIVE_TURN
                }
            };
            header = header.child(labels::chat_turn_state(activity));
            if let Some(error) = &session.command_error {
                header = header.child(error.clone());
            }
            if let Some(warning) = &session.warning {
                header = header.child(warning.clone());
            }
            if let Some(status) = session.mcp_status {
                header = header.child(labels::mcp_status(match status {
                    DiscussMcpStatus::Off => labels::MCP_OFF,
                    DiscussMcpStatus::Acp => labels::MCP_ACP,
                    DiscussMcpStatus::Fallback => labels::MCP_FALLBACK,
                    DiscussMcpStatus::Broken => labels::MCP_BROKEN,
                }));
            }
            if !session.pending.is_empty() {
                header = header.child(labels::pending_decisions(session.pending.len()));
            }
            if session.truncated_events > 0 {
                header = header.child(discuss_labels::HISTORY_EVICTED);
            }
            header = header.child(labels::live_event_count(session.events.len()));
        } else {
            header = header.child(labels::SESSION_AWAITING_EVENTS);
        }
        if let Some(issue) = snapshot.issue {
            header = header.child(issue);
        }
        header = header.child(self.render_conversation_menu(id, window, cx));
        header = header.child(
            Button::new("chat-reading-toggle")
                .label(labels::READING_SETTINGS)
                .on_click(cx.listener(|this, _, _, cx| this.surface.toggle_reading(cx))),
        );
        if self.surface.reading_open {
            header = header.child(self.surface.reading_view.clone());
        }
        if let Some(error) = &self.action_error {
            header = header
                .child(labels::SESSION_ACTION_FAILED)
                .child(error.to_string());
        }
        if let Some(error) = self.reconnect_errors.get(&id) {
            header = header
                .child(labels::RECONNECT_FAILED)
                .child(error.to_string())
                .child(
                    Button::new("chat-reconnect-retry")
                        .label(labels::RETRY_RECONNECT)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(session) = this.session_info(id).cloned() {
                                this.reconnect_errors.remove(&id);
                                this.session_id = None;
                                this.select_session(session, cx);
                            }
                        })),
                );
        }

        header.into_any_element()
    }

    fn render_conversation_menu(
        &mut self,
        id: DiscussSessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut menu = div().flex().gap_2().child(
            Button::new("chat-conversation-menu")
                .label(labels::SESSION_MENU)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.conversation_menu_open = !this.conversation_menu_open;
                    cx.notify();
                })),
        );
        if self.conversation_menu_open && self.rename_open {
            let input = self.rename_input(id, window, cx);
            menu = menu
                .child(
                    Input::new(&input)
                        .aria_label(labels::RENAME_SESSION)
                        .w_full(),
                )
                .child(
                    Button::new("chat-rename-save")
                        .label(labels::SAVE_RENAME)
                        .disabled(self.rename_in_flight)
                        .on_click(cx.listener(move |this, _, _, cx| this.rename_session(id, cx))),
                )
                .child(
                    Button::new("chat-rename-cancel")
                        .label(labels::CANCEL_RENAME)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.rename_open = false;
                            cx.notify();
                        })),
                );
        } else if self.conversation_menu_open {
            menu = menu
                .child(
                    Button::new("chat-rename")
                        .label(labels::RENAME_SESSION)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.rename_open = true;
                            this.rename_input_session = None;
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("chat-remove")
                        .label(labels::REMOVE_SESSION)
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.open_remove_confirmation(id, window, cx)),
                        ),
                );
        }
        menu.into_any_element()
    }

    fn render_session(&mut self, id: DiscussSessionId, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.sync_transcript(id);
        let requests = (!self.embedded_read_only).then(|| self.surface.render_requests(id, window, cx));
        let history = self.render_history(id, cx);
        let can_compose = !self.reconnect_errors.contains_key(&id)
            && (self.created_sessions.contains(&id)
                || self.session_info(id).is_some_and(|session| {
                    session
                        .acp_session_id
                        .as_deref()
                        .is_some_and(|id| !id.is_empty())
                })
                || self.bridge.snapshot().ok().is_some_and(|snapshot| {
                    snapshot
                        .sessions
                        .iter()
                        .any(|session| session.id == id && !session.is_inspector && session.accepting_stream())
                }));
        let composer_view = can_compose
            .then(|| self.composers.get(&id).map(|entry| entry.view.clone()))
            .flatten();
        let mut body = div().flex().flex_row().gap_3().flex_1().child(history);
        let selected_tool = self
            .transcript_controls
            .get(&id)
            .and_then(TranscriptControls::selected_tool)
            .cloned()
            .and_then(|identity| {
                self.transcripts
                    .get(&id)?
                    .tool_call(&identity)
                    .map(|tool| (tool, identity))
            });
        if let Some((tool, identity)) = selected_tool {
            body = body.child(render_tool_rail(tool, &identity));
        }
        if let Some(inspector) = composer_view
            .as_ref()
            .and_then(|composer| composer.read(cx).inspector_view())
        {
            body = body.child(inspector);
        }
        let mut content = div()
            .flex()
            .flex_col()
            .gap_3()
            .children((!self.embedded_read_only).then(|| self.render_session_header(id, window, cx)))
            .children(requests)
            .child(body);
        if !self.embedded_read_only {
            content = content.child(self.render_options(id, cx));
        }
        if self.embedded_read_only {
            content = content.child(crate::application_ui::labels::canvas::HARNESS_DRIVING);
        } else if let Some(composer) = composer_view {
            content = content.child(composer);
        } else if can_compose {
            content = content.child(labels::COMPOSER_UNAVAILABLE);
        } else {
            content = content.child(labels::HISTORY_ONLY_SESSION);
        }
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
            let mut view = div().size_full().flex().flex_col();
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
        let theme = cx.theme();
        let providers_for_render = self.providers_for_render();
        let header = div()
            .flex()
            .items_center()
            .gap_3()
            .child(
                Button::new("chat-back-dashboard")
                    .label(labels::BACK_TO_DASHBOARD)
                    .on_click(cx.listener(|this, _, _, cx| this.request_back_to_dashboard(cx))),
            )
            .child(div().text_size(gpui::rems(1.0)).child(labels::TITLE));
        let mut page = div()
            .size_full()
            .track_focus(&self.surface.page_focus)
            .flex()
            .flex_col()
            .gap_4()
            .p(gpui::px(48.0))
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(header)
            .child(self.render_sessions(cx));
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
                    let mut choices = div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(labels::CHOOSE_PROVIDER);
                    for provider in &providers_for_render {
                        let name = provider.provider_name.clone();
                        let status = match provider.status {
                            ProviderRuntimeStatus::Running => labels::PROVIDER_RUNNING,
                            ProviderRuntimeStatus::Starting => labels::PROVIDER_STARTING,
                            ProviderRuntimeStatus::AutoRestarting => labels::PROVIDER_RESTARTING,
                            ProviderRuntimeStatus::Stopped => labels::PROVIDER_STOPPED,
                        };
                        choices = choices
                            .child(
                                Button::new(name.clone())
                                    .label(name.clone())
                                    .disabled(self.launching)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.start_selected_provider_action(name.clone(), window, cx);
                                    })),
                            )
                            .child(div().child(status));
                    }
                    page.child(choices)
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
