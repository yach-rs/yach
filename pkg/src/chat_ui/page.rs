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
    Anchor, AnyElement, App, AsyncWindowContext, Context, Div, Entity, EventEmitter, FocusHandle, IntoElement,
    KeyDownEvent, ParentElement as _, Render, SharedString, SharedUri, Stateful, Subscription, Task, Window, div,
    prelude::*, px,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Selectable as _, WindowExt,
    button::{ButtonVariant, ButtonVariants as _},
    input::{Input, InputEvent, InputState},
    popover::Popover,
    select::{SearchableVec, Select, SelectEvent, SelectItem, SelectState},
};
use tokio::{
    runtime::Handle,
    sync::{oneshot, watch},
};

use crate::{
    application_runtime::AssistantReadingSettings,
    application_ui::{
        components::{Button, ProviderMark},
        labels::chat as labels,
        theme::ticket_heading,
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
    utils::acp_registry,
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

/// What the header status reports for the bound session.
#[derive(Clone, Copy)]
enum HeaderStatus {
    Working,
    Idle,
    Connecting,
    Decision,
    Disconnected,
}

/// A left-aligned row in the ⋯ menu; the caller attaches its click handler.
fn menu_item(id: &'static str, label: &'static str, icon: Option<IconName>, cx: &App) -> Stateful<Div> {
    let hover = cx.theme().accent;
    div()
        .id(id)
        .flex()
        .items_center()
        .gap_2()
        .w_full()
        .min_h(px(32.0))
        .px_2()
        .rounded(px(2.0))
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .children(icon.map(Icon::new))
        .child(label)
}

/// Read-only facts listed under Session details.
struct SessionDetails {
    connection: &'static str,
    tools: Option<DiscussMcpStatus>,
    agent: Option<String>,
    session: String,
}

impl SessionDetails {
    fn render(&self, cx: &App) -> Div {
        let warning = cx.theme().warning;
        let tools = match self.tools {
            None | Some(DiscussMcpStatus::Off) => labels::TOOLS_OFF,
            Some(DiscussMcpStatus::Acp) => labels::TOOLS_NATIVE,
            Some(DiscussMcpStatus::Fallback) => labels::TOOLS_FALLBACK,
            Some(DiscussMcpStatus::Broken) => labels::TOOLS_BROKEN,
        };
        let degraded = self.tools == Some(DiscussMcpStatus::Broken);
        let row = |key: &'static str, value: AnyElement| {
            div()
                .flex()
                .gap_3()
                .min_w_0()
                .child(div().w(px(96.0)).flex_shrink_0().child(key))
                .child(value)
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .child(row(
                labels::DETAIL_CONNECTION,
                div().child(self.connection).into_any_element(),
            ))
            .child(row(
                labels::DETAIL_TOOLS,
                div()
                    .when(degraded, |value| value.text_color(warning))
                    .child(tools)
                    .into_any_element(),
            ))
            .children(
                self.agent
                    .clone()
                    .map(|agent| row(labels::DETAIL_HARNESS, div().child(agent).into_any_element())),
            )
            .child(row(
                labels::DETAIL_SESSION,
                div()
                    .min_w_0()
                    .truncate()
                    .child(self.session.clone())
                    .into_any_element(),
            ))
    }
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
    /// Line sent once if the bound session's saved history loads empty.
    opening_line: Option<&'static str>,
    details_open: bool,
    option_selects: Vec<OptionSelect>,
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
        let mut section = div().flex().flex_col().items_start().gap_2().child(
            Button::new("chat-session-menu")
                .outline()
                .label(labels::SESSION_LIST)
                .selected(self.session_menu_open)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.session_menu_open = !this.session_menu_open;
                    cx.notify();
                })),
        );
        if !self.session_menu_open {
            return section;
        }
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

    fn reconnect(&mut self, id: DiscussSessionId, cx: &mut Context<Self>) {
        if let Some(session) = self.session_info(id).cloned() {
            self.reconnect_errors.remove(&id);
            self.session_id = None;
            self.select_session(session, cx);
        }
    }

    fn render_launch_limitations(&self, id: DiscussSessionId, cx: &mut Context<Self>) -> Option<Button> {
        let session = self.session_info(id)?;
        if session.launch_limitations.is_empty() {
            return None;
        }
        Some(
            Button::new("chat-launch-limitations")
                .ghost()
                .icon(Icon::new(IconName::TriangleAlert).text_color(cx.theme().warning))
                .accessibility_label(labels::LAUNCH_LIMITATIONS_ACCESSIBLE)
                .tooltip(labels::launch_limitations(&session.launch_limitations)),
        )
    }

    /// The right-aligned header controls: status, tools warning, model, reading and the ⋯ menu.
    fn render_session_controls(
        &mut self,
        id: DiscussSessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.sync_option_selects(id, window, cx);
        let snapshot = self.bridge.snapshot().ok();
        let session = snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.sessions.iter().find(|session| session.id == id));
        let status = match session {
            None => HeaderStatus::Connecting,
            Some(session) if session.connection_failed() || self.reconnect_errors.contains_key(&id) => {
                HeaderStatus::Disconnected
            }
            Some(session) if !session.pending.is_empty() => HeaderStatus::Decision,
            Some(session) if !session.is_ready() => HeaderStatus::Connecting,
            Some(session) => {
                let epoch_start = session
                    .epoch_start_offset
                    .saturating_sub(session.truncated_events)
                    .min(session.events.len() as u64) as usize;
                if latest_stream_activity_is_active(&session.events, epoch_start) {
                    HeaderStatus::Working
                } else {
                    HeaderStatus::Idle
                }
            }
        };
        let tools = session.and_then(|session| session.mcp_status);
        let details = SessionDetails {
            connection: session.map_or(labels::STATUS_CONNECTING, |session| session.phase_label()),
            tools,
            agent: self
                .session_info(id)
                .map(|session| session.agent_name.clone()),
            session: id.to_string(),
        };
        let theme = cx.theme();
        let (cyan, yellow, muted) = (theme.cyan, theme.yellow, theme.muted_foreground);
        let warning = theme.warning;

        let dot = div().size(px(8.0)).rounded_full();
        let (dot, status_text) = match status {
            HeaderStatus::Working => (dot.bg(cyan), labels::STATUS_WORKING),
            HeaderStatus::Idle => (dot.border_1().border_color(muted), labels::STATUS_IDLE),
            HeaderStatus::Connecting => (dot.border_1().border_color(muted), labels::STATUS_CONNECTING),
            HeaderStatus::Decision => (dot.bg(yellow), labels::STATUS_DECISION),
            HeaderStatus::Disconnected => (
                dot.border_1().border_dashed().border_color(muted),
                labels::STATUS_DISCONNECTED,
            ),
        };
        let mut row = div().flex().items_center().gap_3().child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_color(muted)
                .child(dot)
                .child(status_text),
        );
        if matches!(status, HeaderStatus::Disconnected) {
            row = row.child(
                Button::new("chat-reconnect")
                    .outline()
                    .label(labels::RECONNECT)
                    .on_click(cx.listener(move |this, _, _, cx| this.reconnect(id, cx))),
            );
        }
        if tools == Some(DiscussMcpStatus::Broken) {
            row = row.child(
                Button::new("chat-tools-warning")
                    .ghost()
                    .icon(Icon::new(IconName::TriangleAlert).text_color(warning))
                    .tooltip(labels::TOOLS_BROKEN_NOTE),
            );
        }
        if let Some(model) = self.render_model_menu() {
            row = row.child(model);
        }
        row = row.child(
            Button::new("chat-reading-toggle")
                .ghost()
                .icon(IconName::BookOpen)
                .tooltip(labels::READING_SETTINGS)
                .selected(self.surface.reading_open)
                .on_click(cx.listener(|this, _, _, cx| this.surface.toggle_reading(cx))),
        );
        row = row.child(self.render_conversation_menu(id, details, window, cx));
        row.into_any_element()
    }

    /// Model ▾: one popover holding a select per provider-advertised option.
    fn render_model_menu(&self) -> Option<AnyElement> {
        if self.option_selects.is_empty() && self.options.error.is_none() {
            return None;
        }
        let model = self
            .option_selects
            .iter()
            .find(|select| select.category == "model" || select.option_id == "model")
            .or(self.option_selects.first());
        let trigger = model.map_or_else(
            || labels::MODEL.to_owned(),
            |select| labels::model_button(&select.current_label),
        );
        let selects: Vec<_> = self
            .option_selects
            .iter()
            .map(|select| (select.option_id.clone(), select.name.clone(), select.state.clone()))
            .collect();
        let loading = self.options.loading;
        let failed = self.options.error.is_some();
        Some(
            Popover::new("chat-model-menu")
                .anchor(Anchor::TopRight)
                .trigger(Button::new("chat-model-trigger").outline().label(trigger))
                .content(move |_, _, _| {
                    let mut menu = div().flex().flex_col().gap_3().w(px(300.0));
                    for (option_id, name, state) in &selects {
                        menu = menu.child(
                            div().flex().flex_col().gap_1().child(name.clone()).child(
                                Select::new(state)
                                    .id(labels::config_select_id(option_id))
                                    .disabled(loading),
                            ),
                        );
                    }
                    if loading {
                        menu = menu.child(labels::OPTIONS_LOADING);
                    }
                    if failed {
                        menu = menu.child(labels::OPTIONS_FAILED);
                    }
                    menu
                })
                .into_any_element(),
        )
    }

    fn render_conversation_menu(
        &mut self,
        id: DiscussSessionId,
        details: SessionDetails,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rename_input = (self.conversation_menu_open && self.rename_open).then(|| self.rename_input(id, window, cx));
        let rename_in_flight = self.rename_in_flight;
        let details = self.details_open.then_some(details);
        let weak = cx.weak_entity();
        let on_open = weak.clone();
        Popover::new("chat-conversation-menu")
            .anchor(Anchor::TopRight)
            .open(self.conversation_menu_open)
            .on_open_change(move |open, _, cx| {
                let open = *open;
                let _ = on_open.update(cx, |this, cx| {
                    this.conversation_menu_open = open;
                    if !open {
                        this.rename_open = false;
                        this.details_open = false;
                    }
                    cx.notify();
                });
            })
            .trigger(
                Button::new("chat-conversation-trigger")
                    .ghost()
                    .icon(IconName::Ellipsis)
                    .tooltip(labels::SESSION_MENU),
            )
            .content(move |_, _, cx| {
                let theme = cx.theme();
                let (danger, border, selected) = (theme.danger, theme.border, theme.accent);
                let mut menu = div().flex().flex_col().gap_1().w(px(320.0));
                if let Some(input) = &rename_input {
                    let save = weak.clone();
                    let cancel = weak.clone();
                    return menu
                        .gap_2()
                        .child(
                            Input::new(input)
                                .aria_label(labels::RENAME_SESSION)
                                .w_full(),
                        )
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .gap_2()
                                .child(
                                    Button::new("chat-rename-cancel")
                                        .outline()
                                        .label(labels::CANCEL_RENAME)
                                        .on_click(move |_, _, cx| {
                                            let _ = cancel.update(cx, |this, cx| {
                                                this.rename_open = false;
                                                cx.notify();
                                            });
                                        }),
                                )
                                .child(
                                    Button::new("chat-rename-save")
                                        .primary()
                                        .label(labels::SAVE_RENAME)
                                        .disabled(rename_in_flight)
                                        .on_click(move |_, _, cx| {
                                            let _ = save.update(cx, |this, cx| this.rename_session(id, cx));
                                        }),
                                ),
                        )
                        .into_any_element();
                }
                let rename = weak.clone();
                let remove = weak.clone();
                let toggle_details = weak.clone();
                menu = menu
                    .child(
                        menu_item("chat-rename", labels::RENAME_SESSION, None, cx).on_click(move |_, _, cx| {
                            let _ = rename.update(cx, |this, cx| {
                                this.rename_open = true;
                                this.rename_input_session = None;
                                cx.notify();
                            });
                        }),
                    )
                    .child(
                        menu_item("chat-remove", labels::REMOVE_SESSION, None, cx)
                            .text_color(danger)
                            .on_click(move |_, window, cx| {
                                let _ = remove.update(cx, |this, cx| this.open_remove_confirmation(id, window, cx));
                            }),
                    )
                    .child(div().h(px(1.0)).w_full().bg(border))
                    .child(
                        menu_item(
                            "chat-session-details",
                            labels::SESSION_DETAILS,
                            Some(IconName::Info),
                            cx,
                        )
                        .when(details.is_some(), |item| item.bg(selected))
                        .on_click(move |_, _, cx| {
                            let _ = toggle_details.update(cx, |this, cx| {
                                this.details_open = !this.details_open;
                                cx.notify();
                            });
                        }),
                    );
                if let Some(details) = &details {
                    menu = menu.child(details.render(cx));
                }
                menu.into_any_element()
            })
            .into_any_element()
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
        let mut body = div()
            .flex()
            .flex_row()
            .gap_3()
            .flex_1()
            .min_h_0()
            .child(history);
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
        let mut content = div().flex().flex_col().gap_3().flex_1().min_h_0().w_full();
        if self.embedded_session.is_some() {
            let limitation_icon = self.render_launch_limitations(id, cx);
            if limitation_icon.is_some() || !self.embedded_read_only {
                let mut row = div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_3()
                    .children(limitation_icon);
                if !self.embedded_read_only {
                    row = row.child(self.render_session_controls(id, window, cx));
                }
                content = content.child(row);
            }
        }
        if self.surface.reading_open && !self.embedded_read_only {
            content = content.child(self.surface.reading_view.clone());
        }
        let danger = cx.theme().danger;
        content = content
            .children(
                self.session_issues(id)
                    .into_iter()
                    .map(|issue| div().text_color(danger).child(issue)),
            )
            .children(requests)
            .child(body);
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
        let controls = shown_session.map(|id| self.render_session_controls(id, window, cx));
        let limitation_icon = shown_session.and_then(|id| self.render_launch_limitations(id, cx));
        let theme = cx.theme();
        let header = div()
            .flex()
            .items_center()
            .gap_3()
            .child(
                Button::new("chat-back-dashboard")
                    .ghost()
                    .icon(IconName::ArrowLeft)
                    .label(labels::DASHBOARD)
                    .tooltip(labels::BACK_TO_DASHBOARD)
                    .on_click(cx.listener(|this, _, _, cx| this.request_back_to_dashboard(cx))),
            )
            .child(div().w(px(1.0)).h(px(20.0)).bg(theme.border))
            .child(ticket_heading(title))
            .children(limitation_icon)
            .child(div().flex_1())
            .children(controls);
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
                        let mark = ProviderMark::new(
                            acp_registry::icon(&name),
                            acp_registry::display_name(&name).unwrap_or_else(|| name.clone()),
                        );
                        choices = choices
                            .child(
                                Button::new(name.clone())
                                    .outline()
                                    .child(mark)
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
