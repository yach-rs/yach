use std::{collections::VecDeque, sync::Arc};

use corv::{
    DiscussError, DiscussSessionId, DiscussStreamEvent, DiscussSubagentRecord, DiscussSubagentSurfaceState,
    DiscussTodoStatus, DiscussUtilityPayload, InspectorBinding,
};
use gpui::{
    AsyncWindowContext, Context, Entity, EventEmitter, IntoElement, ParentElement as _, Render, Subscription, Task,
    VisualContext as _, Window, div, prelude::*,
};
use gpui_kit::component::{
    Disableable as _,
    button::ButtonVariants as _,
    input::{Input, InputEvent, InputState},
};
use tokio::{runtime::Handle, sync::oneshot};

use crate::{
    application_runtime::AssistantReadingSettings,
    application_ui::{components::Button, labels::chat as labels},
    bridges::{BridgeError, DiscussBridge},
    chat_ui::{
        tool_rail::render_tool_rail,
        transcript::{
            TranscriptAction, TranscriptControls, TranscriptExpansion, TranscriptUiAction, TranscriptUiHandler,
            render_transcript,
        },
    },
};

use super::view_model::{
    AcknowledgedUserTurn, AdvertisedCommand, latest_stream_activity_is_active, turn_ended_after_dispatch,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct QueuePresentation {
    busy: bool,
    dispatching: bool,
    queued: bool,
    failed: bool,
    cancel_failed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FooterActions {
    cancel_turn: bool,
    send_enabled: bool,
    show_queued_status: bool,
    show_dispatch_status: bool,
    show_retry: bool,
}

impl QueuePresentation {
    fn footer_actions(self, has_draft: bool) -> FooterActions {
        FooterActions {
            cancel_turn: self.busy,
            send_enabled: has_draft && !self.failed,
            show_queued_status: self.queued,
            show_dispatch_status: self.dispatching,
            show_retry: self.failed,
        }
    }
}

#[derive(Clone, Debug)]
pub(super) enum ComposerEvent {
    /// Routes child transcript expansion through the page's retained fullscreen owner.
    Expand(TranscriptExpansion),
    /// Returns to the dashboard after child disposal succeeds.
    BackToDashboard,
    /// Removes a parent session after inspector disposal succeeds.
    RetireSession(DiscussSessionId),
    /// Projects the exact acknowledged send batch into its originating session stream.
    Acknowledge(AcknowledgedUserTurn),
}

struct InspectorSurface {
    viewer_session_id: DiscussSessionId,
    capture_id: String,
    view: Entity<InspectorView>,
    _events: Subscription,
    disposing: bool,
    disposal_generation: u64,
}

#[derive(Default)]
struct PendingTextQueue {
    messages: VecDeque<String>,
    dispatching: bool,
    failed: bool,
}

impl PendingTextQueue {
    fn enqueue(&mut self, text: String) {
        self.messages.push_back(text);
    }

    fn begin(&mut self) -> Option<(String, usize)> {
        if self.messages.is_empty() || self.dispatching || self.failed {
            return None;
        }
        self.dispatching = true;
        Some((
            self.messages
                .iter()
                .cloned()
                .collect::<Vec<_>>()
                .join("\n\n"),
            self.messages.len(),
        ))
    }

    fn batch_text(&self, count: usize) -> String {
        self.messages
            .iter()
            .take(count)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    fn finish(&mut self, count: usize) {
        self.dispatching = false;
        for _ in 0..count {
            self.messages.pop_front();
        }
        self.failed = false;
    }

    fn mark_failed(&mut self) {
        self.dispatching = false;
        self.failed = true;
    }

    fn defer_for_busy_turn(&mut self) {
        self.dispatching = false;
        self.failed = false;
    }

    fn retry(&mut self) {
        self.failed = false;
    }
}

fn is_busy_rejection(error: &BridgeError) -> bool {
    matches!(error, BridgeError::Discuss(DiscussError::Validation { message })
        if message == "user turn received while the prior turn is active")
}

fn retry_inspector_disposal(bridge: DiscussBridge, runtime: Handle, viewer: DiscussSessionId) {
    runtime.spawn(async move {
        if bridge.dispose_inspector(viewer).await.is_err() && bridge.dispose_inspector(viewer).await.is_err() {
            tracing::error!(%viewer, "Inspector disposal retry failed after its composer was released");
        }
    });
}

fn can_restore_failed_text(current: &str, previously_restored: Option<&str>) -> bool {
    current.is_empty() || previously_restored.is_some_and(|previous| previous == current)
}

fn is_restored_queue_duplicate(
    draft: &str,
    restored: Option<&str>,
    count: Option<usize>,
    queue: &PendingTextQueue,
) -> bool {
    restored == Some(draft) && count.is_some_and(|count| queue.batch_text(count) == draft)
}

/// Retained composer controls over the page's session-owned message input.
pub(super) struct Composer {
    session_id: DiscussSessionId,
    read_only: bool,
    bridge: DiscussBridge,
    runtime: Handle,
    input: Entity<InputState>,
    async_window: AsyncWindowContext,
    command_search: Entity<InputState>,
    commands: Vec<AdvertisedCommand>,
    utilities: Vec<DiscussUtilityPayload>,
    parent_session_id: Option<DiscussSessionId>,
    queue: QueuePresentation,
    pending_text: PendingTextQueue,
    restored_failed_text: Option<String>,
    restored_failed_count: Option<usize>,
    awaiting_turn: bool,
    awaiting_stream_baseline: Option<Arc<DiscussStreamEvent>>,
    awaiting_generation: u64,
    next_acknowledgement: u64,
    settings: AssistantReadingSettings,
    inspector: Option<InspectorSurface>,
    inspector_generation: u64,
    inspector_opening: bool,
    pending_inspector: Option<DiscussSubagentRecord>,
    inspector_error: bool,
    retire_after_disposal: bool,
    back_after_disposal: bool,
    commands_open: bool,
    subagents_open: bool,
    todos_open: bool,
    selected_command: usize,
    command_search_text: String,
    slash_query: Option<String>,
    _input_subscription: Subscription,
    _search_subscription: Subscription,
    _bridge_watch: Task<()>,
}

impl EventEmitter<ComposerEvent> for Composer {}

impl Composer {
    /// Builds retained per-session input, command and inspector state.
    pub(super) fn new(
        session_id: DiscussSessionId,
        bridge: DiscussBridge,
        runtime: Handle,
        commands: Vec<AdvertisedCommand>,
        settings: AssistantReadingSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(labels::MESSAGE_INPUT));
        let command_search = cx.new(|cx| InputState::new(window, cx).placeholder(labels::COMMAND_SEARCH));
        let async_window = window.to_async(cx);
        let initial = bridge.snapshot().ok().and_then(|snapshot| {
            snapshot
                .sessions
                .into_iter()
                .find(|session| session.id == session_id)
        });
        let utilities = initial
            .as_ref()
            .map(|session| project_utilities(&session.utilities))
            .unwrap_or_default();
        let awaiting_generation = initial
            .as_ref()
            .map_or(0, |session| session.connection_generation);
        let search_subscription = cx.subscribe_in(&command_search, window, |this, state, event, window, cx| {
            this.handle_command_search_event(state, event, window, cx);
        });
        let input_subscription = cx.subscribe_in(&input, window, |this, state, event, window, cx| {
            this.handle_message_input_event(state, event, window, cx);
        });
        let bridge_watch = bridge.watch_view_with(cx, |this, cx| this.bridge_changed(cx));
        Self {
            session_id,
            read_only: false,
            bridge,
            runtime,
            input,
            async_window,
            command_search,
            commands,
            utilities,
            parent_session_id: Some(session_id),
            settings,
            queue: QueuePresentation::default(),
            pending_text: PendingTextQueue::default(),
            restored_failed_text: None,
            restored_failed_count: None,
            awaiting_turn: false,
            awaiting_stream_baseline: None,
            awaiting_generation,
            next_acknowledgement: 0,
            inspector: None,
            inspector_generation: 0,
            inspector_opening: false,
            pending_inspector: None,
            inspector_error: false,
            retire_after_disposal: false,
            back_after_disposal: false,
            commands_open: false,
            subagents_open: false,
            todos_open: false,
            selected_command: 0,
            command_search_text: String::new(),
            slash_query: None,
            _input_subscription: input_subscription,
            _search_subscription: search_subscription,
            _bridge_watch: bridge_watch,
        }
    }

    /// Applies a provider-command delivery; selection resets only when its advertised list changes.
    pub(super) fn update_advertised_commands(
        &mut self,
        session_id: DiscussSessionId,
        commands: Vec<AdvertisedCommand>,
        cx: &mut Context<Self>,
    ) {
        if self.parent_session_id != Some(session_id) {
            return;
        }
        if self.commands != commands {
            self.commands = commands;
            self.selected_command = 0;
            cx.notify();
        }
    }

    fn handle_message_input_event(
        &mut self,
        state: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Change => {
                let value = state.read(cx).value().to_string();
                if self
                    .restored_failed_text
                    .as_deref()
                    .is_some_and(|restored| restored != value)
                {
                    self.restored_failed_text = None;
                    self.restored_failed_count = None;
                }
                let query = slash_completion_query(&value);
                if query != self.slash_query {
                    self.slash_query = query;
                    self.selected_command = 0;
                }
                cx.notify();
            }
            InputEvent::PressEnter { .. } => {
                if self.read_only {
                    return;
                }
                if self.commands_open || self.slash_query.is_some() {
                    if !self.choose_command(window, cx) && !self.commands_open {
                        self.submit_draft(window, cx);
                    }
                } else {
                    self.submit_draft(window, cx);
                }
            }
            _ => {}
        }
    }

    fn handle_command_search_event(
        &mut self,
        state: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Change => {
                let query = state.read(cx).value().to_string();
                if query != self.command_search_text {
                    self.command_search_text = query;
                    self.selected_command = 0;
                    cx.notify();
                }
            }
            InputEvent::PressEnter { .. } => {
                self.choose_command(window, cx);
            }
            _ => {}
        }
    }

    /// Applies the selected provider command; message Enter dispatch stays owned by this entity.
    fn choose_command(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let commands = self.matching_commands(cx);
        let Some(command) = commands.get(self.selected_command).copied() else {
            return false;
        };
        let mut value = String::from("/");
        value.push_str(&command.name);
        value.push(' ');
        self.input
            .update(cx, |state, cx| state.set_value(value, window, cx));
        self.commands_open = false;
        cx.notify();
        true
    }

    fn submit_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only || self.pending_text.failed {
            return;
        }
        let text = String::from(self.input.read(cx).value().to_string().trim());
        if text.is_empty() {
            return;
        }
        if is_restored_queue_duplicate(
            &text,
            self.restored_failed_text.as_deref(),
            self.restored_failed_count,
            &self.pending_text,
        ) {
            return;
        }
        self.pending_text.enqueue(text);
        self.input
            .update(cx, |state, cx| state.set_value(String::new(), window, cx));
        self.refresh_queue(cx);
        self.drain_queued_text(cx);
        cx.notify();
    }

    /// Sends application-supplied text through the ordinary queued send path.
    pub(crate) fn send_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.read_only || self.pending_text.failed {
            return;
        }
        self.pending_text.enqueue(text.to_owned());
        self.refresh_queue(cx);
        self.drain_queued_text(cx);
        cx.notify();
    }

    fn turn_busy(&self) -> bool {
        let Some(session) = self.bridge.snapshot().ok().and_then(|snapshot| {
            snapshot
                .sessions
                .into_iter()
                .find(|session| session.id == self.session_id && !session.is_inspector)
        }) else {
            return self.awaiting_turn;
        };
        let awaiting_busy = self.awaiting_turn
            && !turn_ended_after_dispatch(
                self.awaiting_generation,
                self.awaiting_stream_baseline.as_ref(),
                &session.events,
                session.connection_generation,
                session
                    .epoch_start_offset
                    .saturating_sub(session.truncated_events)
                    .min(session.events.len() as u64) as usize,
            );
        let epoch_start = session
            .epoch_start_offset
            .saturating_sub(session.truncated_events)
            .min(session.events.len() as u64) as usize;
        awaiting_busy || latest_stream_activity_is_active(&session.events, epoch_start)
    }

    fn refresh_queue(&mut self, cx: &mut Context<Self>) {
        self.queue = QueuePresentation {
            busy: self.turn_busy(),
            dispatching: self.pending_text.dispatching,
            queued: !self.pending_text.messages.is_empty(),
            failed: self.pending_text.failed,
            cancel_failed: self.queue.cancel_failed,
        };
        cx.notify();
    }

    fn drain_queued_text(&mut self, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        if self.turn_busy() {
            self.refresh_queue(cx);
            return;
        }
        let Some((text, count)) = self.pending_text.begin() else {
            return;
        };
        let batch_text = text.clone();
        let snapshot = self.bridge.snapshot().ok().and_then(|snapshot| {
            snapshot
                .sessions
                .into_iter()
                .find(|session| session.id == self.session_id && !session.is_inspector)
                .map(|session| {
                    (
                        session.events.back().cloned(),
                        session.connection_generation,
                        session
                            .truncated_events
                            .saturating_add(u64::try_from(session.events.len()).unwrap_or(u64::MAX)),
                    )
                })
        });
        let (baseline, generation, event_offset) = snapshot.unwrap_or((None, self.awaiting_generation, 0));
        self.refresh_queue(cx);
        let bridge = self.bridge.clone();
        let session_id = self.session_id;
        let runtime = self.runtime.clone();
        let input = self.input.clone();
        let mut async_window = self.async_window.clone();
        let restore_text_on_channel_error = batch_text.clone();
        let (tx, rx) = oneshot::channel();
        runtime.spawn(async move {
            let result = bridge.send_user_turn(session_id, text).await;
            let _ = tx.send((count, batch_text, baseline, generation, event_offset, result));
        });
        cx.spawn(async move |weak, app| match rx.await {
            Ok((count, batch_text, baseline, generation, event_offset, result)) => {
                let update = weak.update(app, |this, cx| {
                    let busy = result.as_ref().err().is_some_and(is_busy_rejection);
                    let current_generation = this.bridge.snapshot().ok().and_then(|snapshot| {
                        snapshot
                            .sessions
                            .into_iter()
                            .find(|session| session.id == session_id && !session.is_inspector)
                            .map(|session| session.connection_generation)
                    });
                    let same_generation = current_generation == Some(generation);
                    let mut clear_restored = None;
                    let mut restore_failed = None;
                    if result.is_ok() {
                        this.pending_text.finish(count);
                        clear_restored = this.restored_failed_text.take();
                        this.restored_failed_count = None;
                        this.awaiting_turn = same_generation;
                        this.awaiting_stream_baseline = if same_generation { baseline } else { None };
                        this.awaiting_generation = current_generation.unwrap_or(generation);
                        if same_generation {
                            this.next_acknowledgement = this.next_acknowledgement.saturating_add(1);
                            if let Some(turn) = AcknowledgedUserTurn::from_dispatch_result(
                                &result,
                                session_id,
                                generation,
                                event_offset,
                                this.next_acknowledgement,
                                &batch_text,
                            ) {
                                cx.emit(ComposerEvent::Acknowledge(turn));
                            }
                        }
                    } else if busy {
                        this.pending_text.defer_for_busy_turn();
                        this.awaiting_turn = same_generation;
                        this.awaiting_stream_baseline = if same_generation { baseline } else { None };
                        this.awaiting_generation = current_generation.unwrap_or(generation);
                    } else {
                        this.pending_text.mark_failed();
                        let previous = this.restored_failed_text.take();
                        this.restored_failed_count = None;
                        let current = this.input.read(cx).value().to_string();
                        if can_restore_failed_text(&current, previous.as_deref()) {
                            this.restored_failed_text = Some(batch_text.clone());
                            this.restored_failed_count = Some(count);
                            restore_failed = Some((batch_text.clone(), previous));
                        }
                    }
                    this.refresh_queue(cx);
                    if !this.turn_busy() {
                        this.drain_queued_text(cx);
                    }
                    (clear_restored, restore_failed)
                });
                match update {
                    Ok((Some(restored), _)) => {
                        let _ = async_window.update_window_entity(&input, |state, window, cx| {
                            if state.value() == restored {
                                state.set_value(String::new(), window, cx);
                            }
                        });
                    }
                    Ok((_, Some((restored, previous)))) => {
                        let _ = async_window.update_window_entity(&input, |state, window, cx| {
                            let current = state.value().to_string();
                            if can_restore_failed_text(&current, previous.as_deref()) {
                                state.set_value(restored, window, cx);
                            }
                        });
                    }
                    _ => {}
                }
            }
            Err(_) => {
                let update = weak.update(app, |this, cx| {
                    this.pending_text.mark_failed();
                    let previous = this.restored_failed_text.take();
                    this.restored_failed_count = None;
                    let current = this.input.read(cx).value().to_string();
                    let restore = if can_restore_failed_text(&current, previous.as_deref()) {
                        this.restored_failed_text = Some(restore_text_on_channel_error.clone());
                        this.restored_failed_count = Some(count);
                        Some((restore_text_on_channel_error.clone(), previous))
                    } else {
                        None
                    };
                    this.refresh_queue(cx);
                    restore
                });
                if let Ok(Some((restored, previous))) = update {
                    let _ = async_window.update_window_entity(&input, |state, window, cx| {
                        let current = state.value().to_string();
                        if can_restore_failed_text(&current, previous.as_deref()) {
                            state.set_value(restored, window, cx);
                        }
                    });
                }
            }
        })
        .detach();
    }

    fn retry_queued_text(&mut self, cx: &mut Context<Self>) {
        self.pending_text.retry();
        self.refresh_queue(cx);
        self.drain_queued_text(cx);
    }

    fn cancel_turn(&mut self, cx: &mut Context<Self>) {
        let bridge = self.bridge.clone();
        let session_id = self.session_id;
        let runtime = self.runtime.clone();
        let (tx, rx) = oneshot::channel();
        runtime.spawn(async move {
            let _ = tx.send(bridge.cancel_turn(session_id).await);
        });
        cx.spawn(async move |weak, app| {
            let result = rx.await.unwrap_or(Err(BridgeError::ServiceUnavailable));
            let _ = weak.update(app, |this, cx| {
                match result {
                    Ok(()) => {
                        this.awaiting_turn = false;
                        this.awaiting_stream_baseline = None;
                        this.queue.cancel_failed = false;
                    }
                    Err(_) => {
                        this.queue.cancel_failed = true;
                        tracing::warn!("Could not cancel the active Discuss turn");
                    }
                }
                this.refresh_queue(cx);
                if !this.turn_busy() {
                    this.drain_queued_text(cx);
                }
            });
        })
        .detach();
    }

    fn bridge_changed(&mut self, cx: &mut Context<Self>) {
        let Ok(snapshot) = self.bridge.snapshot() else {
            return;
        };
        let Some(session) = snapshot
            .sessions
            .iter()
            .find(|session| session.id == self.session_id && !session.is_inspector)
        else {
            return;
        };
        self.utilities = project_utilities(&session.utilities);
        if let Some(inspector) = &self.inspector
            && let Some(subagent) = subagents(&self.utilities).find(|record| record.capture_id == inspector.capture_id)
        {
            inspector
                .view
                .update(cx, |view, cx| view.update_subagent(subagent.clone(), cx));
        }
        if self.awaiting_generation != session.connection_generation {
            self.awaiting_turn = false;
            self.awaiting_stream_baseline = None;
            self.awaiting_generation = session.connection_generation;
        } else if self.awaiting_turn
            && turn_ended_after_dispatch(
                self.awaiting_generation,
                self.awaiting_stream_baseline.as_ref(),
                &session.events,
                session.connection_generation,
                session
                    .epoch_start_offset
                    .saturating_sub(session.truncated_events)
                    .min(session.events.len() as u64) as usize,
            )
        {
            self.awaiting_turn = false;
            self.awaiting_stream_baseline = None;
        }
        self.refresh_queue(cx);
        if !self.turn_busy() {
            self.drain_queued_text(cx);
        }
        cx.notify();
    }

    pub(super) fn update_settings(&mut self, settings: AssistantReadingSettings, cx: &mut Context<Self>) {
        self.settings = settings.clone();
        if let Some(inspector) = &self.inspector {
            inspector
                .view
                .update(cx, |view, cx| view.update_settings(settings, cx));
        }
        cx.notify();
    }

    /// Pause all new sends without discarding the draft or queued messages.
    pub(super) fn set_read_only(&mut self, read_only: bool, cx: &mut Context<Self>) {
        if self.read_only != read_only {
            self.read_only = read_only;
            cx.notify();
        }
    }

    pub(super) fn resume_queued(&mut self, cx: &mut Context<Self>) {
        self.drain_queued_text(cx);
    }

    pub(super) fn inspector_view(&self) -> Option<Entity<InspectorView>> {
        self.inspector
            .as_ref()
            .map(|inspector| inspector.view.clone())
    }

    pub(super) fn navigation_away(&mut self, cx: &mut Context<Self>) {
        self.inspector_generation = self.inspector_generation.wrapping_add(1);
        self.pending_inspector = None;
        self.inspector_error = false;
        self.back_after_disposal = false;
        self.retire_after_disposal = false;
        if let Some(inspector) = &self.inspector {
            self.dispose_inspector(inspector.viewer_session_id, cx);
        }
    }

    pub(super) fn request_back_to_dashboard(&mut self, cx: &mut Context<Self>) {
        self.inspector_generation = self.inspector_generation.wrapping_add(1);
        self.pending_inspector = None;
        self.back_after_disposal = true;
        self.retire_after_disposal = false;
        if let Some(inspector) = &self.inspector {
            self.dispose_inspector(inspector.viewer_session_id, cx);
        } else if !self.inspector_opening {
            self.finish_pending_action(cx);
        }
    }

    pub(super) fn retire_session(&mut self, cx: &mut Context<Self>) {
        self.inspector_generation = self.inspector_generation.wrapping_add(1);
        self.pending_inspector = None;
        self.retire_after_disposal = true;
        self.back_after_disposal = false;
        if let Some(inspector) = &self.inspector {
            self.dispose_inspector(inspector.viewer_session_id, cx);
        } else if !self.inspector_opening {
            self.finish_pending_action(cx);
        }
    }

    fn open_inspector(&mut self, subagent: DiscussSubagentRecord, cx: &mut Context<Self>) {
        if self.retire_after_disposal
            || self.back_after_disposal
            || self.inspector_opening
            || subagent.child_session_id.is_none()
        {
            return;
        }
        if self
            .inspector
            .as_ref()
            .is_some_and(|inspector| inspector.capture_id == subagent.capture_id)
        {
            return;
        }
        self.inspector_generation = self.inspector_generation.wrapping_add(1);
        self.pending_inspector = Some(subagent);
        if let Some(inspector) = &self.inspector {
            self.dispose_inspector(inspector.viewer_session_id, cx);
        } else {
            self.start_pending_inspector(cx);
        }
    }

    fn start_pending_inspector(&mut self, cx: &mut Context<Self>) {
        let Some(subagent) = self.pending_inspector.take() else {
            return;
        };
        let Some(child_session_id) = subagent.child_session_id.clone() else {
            return;
        };
        let parent_session_id = self.session_id;
        let generation = self.inspector_generation;
        self.inspector_opening = true;
        self.inspector_error = false;
        let bridge = self.bridge.clone();
        let runtime = self.runtime.clone();
        let cleanup_bridge = bridge.clone();
        let cleanup_runtime = runtime.clone();
        let failed_request_subagent = subagent.clone();
        let (tx, rx) = oneshot::channel();
        runtime.spawn(async move {
            let _ = tx.send((
                subagent,
                bridge
                    .open_inspector(parent_session_id, child_session_id)
                    .await,
            ));
        });
        cx.spawn(async move |weak, app| {
            let (subagent, result) = rx
                .await
                .unwrap_or((failed_request_subagent, Err(BridgeError::ServiceUnavailable)));
            let mut completion = Some((subagent, result));
            let update = weak.update(app, |this, cx| {
                let Some((subagent, result)) = completion.take() else {
                    return;
                };
                let stale = !inspector_request_is_current(
                    parent_session_id,
                    generation,
                    this.session_id,
                    this.inspector_generation,
                );
                this.inspector_opening = false;
                match result {
                    Ok(binding) if stale => this.dispose_late_binding(binding, subagent, cx),
                    Ok(binding) => this.install_inspector(binding, subagent, cx),
                    Err(_) if stale => this.finish_pending_action(cx),
                    Err(_) => {
                        this.inspector_error = true;
                        this.finish_pending_action(cx);
                        cx.notify();
                    }
                }
            });
            if update.is_err()
                && let Some((_, Ok(binding))) = completion.take()
            {
                retry_inspector_disposal(cleanup_bridge, cleanup_runtime, binding.viewer_session_id);
            }
        })
        .detach();
    }

    fn install_inspector(
        &mut self,
        binding: InspectorBinding,
        subagent: DiscussSubagentRecord,
        cx: &mut Context<Self>,
    ) {
        let viewer_session_id = binding.viewer_session_id;
        let capture_id = subagent.capture_id.clone();
        let parent_session_id = self.session_id;
        let bridge = self.bridge.clone();
        let settings = self.settings.clone();
        let view = cx.new(|cx| InspectorView::new(binding, parent_session_id, subagent, bridge, settings, cx));
        let events = cx.subscribe(&view, |this, _, event: &InspectorViewEvent, cx| match event {
            InspectorViewEvent::Dispose(viewer) => this.dispose_inspector(*viewer, cx),
            InspectorViewEvent::Expand(expansion) => cx.emit(ComposerEvent::Expand(expansion.clone())),
        });
        self.inspector = Some(InspectorSurface {
            viewer_session_id,
            capture_id,
            view,
            _events: events,
            disposing: false,
            disposal_generation: 0,
        });
        self.inspector_error = false;
        self.finish_pending_action(cx);
        cx.notify();
    }

    fn dispose_late_binding(
        &mut self,
        binding: InspectorBinding,
        subagent: DiscussSubagentRecord,
        cx: &mut Context<Self>,
    ) {
        let viewer_session_id = binding.viewer_session_id;
        let bridge = self.bridge.clone();
        let runtime = self.runtime.clone();
        let cleanup_bridge = bridge.clone();
        let cleanup_runtime = runtime.clone();
        let (tx, rx) = oneshot::channel();
        runtime.spawn(async move {
            let _ = tx.send(bridge.dispose_inspector(viewer_session_id).await);
        });
        cx.spawn(async move |weak, app| {
            let result = rx.await.unwrap_or(Err(BridgeError::ServiceUnavailable));
            let mut completion = Some((binding, subagent, result));
            let update = weak.update(app, |this, cx| {
                let Some((binding, subagent, result)) = completion.take() else { return; };
                match result {
                    Ok(()) => {
                        this.inspector_opening = false;
                        this.finish_pending_action(cx);
                    }
                    Err(_) => {
                        this.inspector_opening = false;
                        this.inspector_error = true;
                        this.install_inspector(binding, subagent, cx);
                        if let Some(inspector) = &this.inspector {
                            inspector.view.update(cx, |view, cx| view.disposal_failed(cx));
                        }
                    }
                }
            });
            if update.is_err()
                && let Some((binding, _, Err(_))) = completion.take()
            {
                tracing::warn!(viewer_session_id = %binding.viewer_session_id, "Inspector disposal failed after its composer was released");
                retry_inspector_disposal(cleanup_bridge, cleanup_runtime, binding.viewer_session_id);
            }
        }).detach();
    }

    fn dispose_inspector(&mut self, viewer_session_id: DiscussSessionId, cx: &mut Context<Self>) {
        let Some(inspector) = &mut self.inspector else {
            return;
        };
        if inspector.viewer_session_id != viewer_session_id || inspector.disposing {
            return;
        }
        inspector.disposing = true;
        inspector.disposal_generation = inspector.disposal_generation.wrapping_add(1);
        let generation = inspector.disposal_generation;
        inspector
            .view
            .update(cx, |view, cx| view.disposal_started(cx));
        let bridge = self.bridge.clone();
        let runtime = self.runtime.clone();
        let retry_bridge = bridge.clone();
        let retry_runtime = runtime.clone();
        let (tx, rx) = oneshot::channel();
        runtime.spawn(async move {
            let _ = tx.send(bridge.dispose_inspector(viewer_session_id).await);
        });
        cx.spawn(async move |weak, app| {
            let result = rx.await.unwrap_or(Err(BridgeError::ServiceUnavailable));
            let mut completion = Some(result);
            let update = weak.update(app, |this, cx| {
                let Some(result) = completion.take() else {
                    return;
                };
                let matching = this.inspector.as_ref().is_some_and(|inspector| {
                    inspector.viewer_session_id == viewer_session_id && inspector.disposal_generation == generation
                });
                if !matching {
                    return;
                }
                match result {
                    Ok(()) => {
                        this.inspector = None;
                        this.inspector_error = false;
                        if this.pending_inspector.is_some() {
                            this.start_pending_inspector(cx);
                        } else {
                            this.finish_pending_action(cx);
                        }
                    }
                    Err(_) => {
                        this.inspector_error = true;
                        if let Some(inspector) = &mut this.inspector {
                            inspector.disposing = false;
                            inspector
                                .view
                                .update(cx, |view, cx| view.disposal_failed(cx));
                        }
                    }
                }
                cx.notify();
            });
            if update.is_err()
                && let Some(Err(_)) = completion.take()
            {
                retry_inspector_disposal(retry_bridge, retry_runtime, viewer_session_id);
            }
        })
        .detach();
    }

    fn finish_pending_action(&mut self, cx: &mut Context<Self>) {
        if self.inspector_opening || self.inspector.is_some() {
            return;
        }
        if self.back_after_disposal {
            self.back_after_disposal = false;
            cx.emit(ComposerEvent::BackToDashboard);
        } else if self.retire_after_disposal {
            self.retire_after_disposal = false;
            cx.emit(ComposerEvent::RetireSession(self.session_id));
        }
    }

    fn matching_commands(&self, cx: &Context<Self>) -> Vec<&AdvertisedCommand> {
        let input = self.input.read(cx).value().to_string();
        let query = command_query(&input, &self.command_search_text, self.commands_open);
        filter_commands(&self.commands, &query)
    }

    fn handle_key_down(&mut self, event: &gpui::KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if !self.commands_open && self.slash_query.is_none() {
            return;
        }
        let count = self.matching_commands(cx).len();
        if count == 0 {
            return;
        }
        match event.keystroke.key.as_str() {
            "up" => {
                self.selected_command = self.selected_command.saturating_sub(1);
                cx.stop_propagation();
                cx.notify();
            }
            "down" => {
                self.selected_command = (self.selected_command + 1).min(count - 1);
                cx.stop_propagation();
                cx.notify();
            }
            "escape" if self.commands_open => {
                self.commands_open = false;
                cx.stop_propagation();
                cx.notify();
            }
            _ => {}
        }
    }

    fn render_command_picker(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let commands = self.matching_commands(cx);
        let mut list = div().flex().flex_col().gap_1();
        if self.commands_open {
            list = list.child(
                Input::new(&self.command_search)
                    .aria_label(labels::COMMAND_SEARCH)
                    .w_full(),
            );
        }
        for (index, command) in commands.iter().enumerate() {
            let name = command.name.clone();
            let mut row = div().flex().flex_col().gap_1();
            if let Some(description) = &command.description {
                row = row.child(description.clone());
            }
            if let Some(hint) = &command.input_hint {
                row = row.child(hint.clone());
            }
            let button = Button::new(command_button_id(&name))
                .label(name.clone())
                .when(index == self.selected_command, |button| button.primary())
                .on_click(cx.listener(move |this, _, window, cx| {
                    let mut value = String::from("/");
                    value.push_str(&name);
                    value.push(' ');
                    this.input
                        .update(cx, |state, cx| state.set_value(value, window, cx));
                    this.commands_open = false;
                    cx.notify();
                }));
            list = list.child(div().flex().flex_col().gap_1().child(button).child(row));
        }
        if commands.is_empty() {
            list = list.child(labels::NO_ADVERTISED_COMMANDS);
        }
        list
    }

    fn render_utilities(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut panel = div().flex().flex_col().gap_2();
        if self.todos_open {
            for item in todo_items(&self.utilities) {
                let status = match item.status {
                    DiscussTodoStatus::Pending => labels::TODO_PENDING,
                    DiscussTodoStatus::InProgress => labels::TODO_IN_PROGRESS,
                    DiscussTodoStatus::Completed => labels::TODO_COMPLETED,
                    DiscussTodoStatus::Cancelled => labels::TODO_CANCELLED,
                };
                panel = panel.child(
                    div()
                        .flex()
                        .gap_2()
                        .child(status)
                        .child(item.content.clone()),
                );
            }
        }
        if self.subagents_open {
            for subagent in subagents(&self.utilities) {
                let reported_state = reported_subagent_state(subagent.surface_state);
                let description = subagent
                    .description
                    .as_deref()
                    .or(subagent.fallback_capability.as_deref());
                let mut row = div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(subagent.agent_name.clone())
                    .child(reported_state);
                if let Some(description) = description {
                    row = row.child(description.to_owned());
                }
                let record = subagent.clone();
                let parent = self.parent_session_id;
                panel = panel.child(
                    div().flex().flex_col().gap_1().child(row).child(
                        Button::new(subagent_button_id(&record.capture_id))
                            .label(labels::OPEN_INSPECTOR)
                            .disabled(record.child_session_id.is_none() || parent.is_none())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_inspector(record.clone(), cx);
                            })),
                    ),
                );
            }
        }
        panel
    }
}

impl Render for Composer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let utilities = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                Button::new("chat-commands")
                    .label(labels::COMMANDS)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.commands_open = !this.commands_open;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("chat-subagents")
                    .label(labels::SUBAGENTS)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.subagents_open = !this.subagents_open;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("chat-todos")
                    .label(labels::TODOS)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.todos_open = !this.todos_open;
                        cx.notify();
                    })),
            );
        let input_text = self.input.read(cx).value().to_string();
        let show_commands = self.commands_open || self.slash_query.is_some();
        let footer_actions = self.queue.footer_actions(!input_text.trim().is_empty());
        let mut actions = div().flex().items_center().gap_2();
        if footer_actions.cancel_turn {
            actions = actions.child(
                Button::new("chat-cancel-turn")
                    .label(labels::CANCEL)
                    .on_click(cx.listener(|this, _, _, cx| this.cancel_turn(cx))),
            );
        }
        actions = actions.child(
            Button::new("chat-send")
                .label(labels::SEND)
                .disabled(!footer_actions.send_enabled)
                .on_click(cx.listener(|this, _, window, cx| this.submit_draft(window, cx))),
        );
        if footer_actions.show_queued_status {
            actions = actions.child(labels::QUEUED_MESSAGES);
        }
        if footer_actions.show_dispatch_status {
            actions = actions.child(labels::DISPATCH_PENDING);
        }
        if footer_actions.show_retry {
            actions = actions.child(labels::QUEUED_SEND_FAILED).child(
                Button::new("chat-retry-queued-send")
                    .label(labels::RETRY_QUEUED_MESSAGES)
                    .on_click(cx.listener(|this, _, _, cx| this.retry_queued_text(cx))),
            );
        }
        let footer = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(utilities)
            .child(actions);
        let mut view = div()
            .flex()
            .flex_col()
            .gap_2()
            .on_key_down(cx.listener(Self::handle_key_down))
            .child(
                Input::new(&self.input)
                    .aria_label(labels::MESSAGE_INPUT)
                    .w_full(),
            )
            .child(footer);
        if show_commands {
            view = view.child(self.render_command_picker(cx));
        }
        if self.todos_open || self.subagents_open {
            view = view.child(self.render_utilities(cx));
        }
        if self.inspector_opening {
            view = view.child(labels::SESSION_STARTING);
        }
        if self.inspector_error || self.queue.cancel_failed {
            view = view.child(labels::SESSION_ACTION_FAILED);
        }
        view
    }
}

#[derive(Clone, Debug)]
enum InspectorViewEvent {
    /// Requests one explicit disposal of this reserved viewer session.
    Dispose(DiscussSessionId),
    /// Routes table/image expansion through the existing fullscreen owner.
    Expand(TranscriptExpansion),
}

/// Read-only child transcript bound to Corv's reserved viewer session.
pub(super) struct InspectorView {
    binding: InspectorBinding,
    parent_session_id: DiscussSessionId,
    subagent: DiscussSubagentRecord,
    bridge: DiscussBridge,
    settings: AssistantReadingSettings,
    projection: super::view_model::TranscriptProjection,
    controls: TranscriptControls,
    connection_state: Option<&'static str>,
    pending_decisions: usize,
    snapshot_unavailable: bool,
    close_requested: bool,
    close_failed: bool,
    _bridge_watch: Task<()>,
}

impl EventEmitter<InspectorViewEvent> for InspectorView {}

impl InspectorView {
    /// Owns one observer task; dropping this view stops observation without cancelling its parent.
    fn new(
        binding: InspectorBinding,
        parent_session_id: DiscussSessionId,
        subagent: DiscussSubagentRecord,
        bridge: DiscussBridge,
        settings: AssistantReadingSettings,
        cx: &mut Context<Self>,
    ) -> Self {
        let bridge_watch = bridge.watch_view(cx);
        Self {
            binding,
            parent_session_id,
            subagent,
            bridge,
            settings,
            projection: Default::default(),
            controls: TranscriptControls::default(),
            connection_state: None,
            pending_decisions: 0,
            snapshot_unavailable: false,
            close_requested: false,
            close_failed: false,
            _bridge_watch: bridge_watch,
        }
    }

    /// Applies changed settings from the parent observer, never from `Render`.
    fn update_settings(&mut self, settings: AssistantReadingSettings, cx: &mut Context<Self>) {
        self.settings = settings;
        cx.notify();
    }

    /// Applies provider-reported child state delivered by the parent utility observer.
    fn update_subagent(&mut self, subagent: DiscussSubagentRecord, cx: &mut Context<Self>) {
        self.subagent = subagent;
        cx.notify();
    }

    /// Re-enables explicit close after the parent reports a typed disposal failure.
    fn disposal_failed(&mut self, cx: &mut Context<Self>) {
        self.close_requested = false;
        self.close_failed = true;
        cx.notify();
    }

    /// Marks navigation-driven disposal as pending without emitting a second dispose intent.
    fn disposal_started(&mut self, cx: &mut Context<Self>) {
        self.close_requested = true;
        self.close_failed = false;
        cx.notify();
    }

    fn sync_bridge_snapshot(&mut self) {
        let Ok(snapshot) = self.bridge.snapshot() else {
            self.snapshot_unavailable = true;
            return;
        };
        self.snapshot_unavailable = false;
        if let Some(parent) = snapshot
            .sessions
            .iter()
            .find(|session| session.id == self.parent_session_id)
            && let Some(surface_state) = parent
                .utilities
                .iter()
                .find_map(|event| match event.as_ref() {
                    DiscussStreamEvent::UtilityUpdate { utility, .. } => match &utility.payload {
                        DiscussUtilityPayload::Subagent { subagent }
                            if subagent.capture_id == self.subagent.capture_id =>
                        {
                            Some(subagent.surface_state)
                        }
                        _ => None,
                    },
                    _ => None,
                })
        {
            self.subagent.surface_state = surface_state;
        }
        let Some(viewer) = snapshot
            .sessions
            .iter()
            .find(|session| session.id == self.binding.viewer_session_id && session.is_inspector)
        else {
            self.connection_state = None;
            self.pending_decisions = 0;
            self.projection = Default::default();
            self.controls = TranscriptControls::default();
            return;
        };
        self.connection_state = Some(viewer.phase_label());
        self.pending_decisions = viewer.pending.len();
        let events = viewer.events.iter().cloned().collect::<Vec<_>>();
        self.projection.consume_snapshot(
            viewer.id,
            viewer.connection_generation,
            viewer.truncated_events,
            viewer.epoch_start_offset,
            &events,
        );
        self.controls.retain_projection(self.projection.items());
    }

    fn on_transcript_action(&self, cx: &Context<Self>) -> TranscriptUiHandler {
        let view = cx.weak_entity();
        Arc::new(move |action, app| {
            let _ = view.update(app, |this, cx| match action {
                TranscriptUiAction::Action(action) => {
                    match action {
                        TranscriptAction::ToggleTools(identity) => this.controls.toggle_tools(identity),
                        TranscriptAction::ToggleThoughts(identity) => this.controls.toggle_thoughts(identity),
                        TranscriptAction::ToggleTool(identity) => this.controls.toggle_tool(identity),
                        TranscriptAction::SelectTool(identity) => this.controls.select_tool(identity),
                    }
                    cx.notify();
                }
                TranscriptUiAction::Expand(expansion) => {
                    cx.emit(InspectorViewEvent::Expand(expansion));
                }
                TranscriptUiAction::RetryHistory(_) => {}
            });
        })
    }
}

impl Render for InspectorView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_bridge_snapshot();
        let mut view = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(self.subagent.agent_name.clone())
            .child(reported_subagent_state(self.subagent.surface_state))
            .child(
                Button::new(inspector_close_button_id(self.binding.viewer_session_id))
                    .label(labels::RETURN_TO_CHAT)
                    .disabled(self.close_requested)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_requested = true;
                        this.close_failed = false;
                        cx.emit(InspectorViewEvent::Dispose(this.binding.viewer_session_id));
                    })),
            );
        if self.snapshot_unavailable {
            return view.child(labels::SESSION_ACTION_FAILED);
        }
        if let Some(connection_state) = self.connection_state {
            view = view.child(labels::connection_state(connection_state));
        } else {
            view = view.child(labels::SESSION_STARTING);
        }
        if self.pending_decisions > 0 {
            view = view.child(labels::pending_decisions(self.pending_decisions));
        }
        if self.close_failed {
            view = view.child(labels::SESSION_ACTION_FAILED);
        }
        let handler = self.on_transcript_action(cx);
        let items = self.projection.items();
        view = view.child(render_transcript(items, &self.controls, &handler, &self.settings));
        if let Some(identity) = self.controls.selected_tool()
            && let Some(tool) = self.projection.tool_call(identity)
        {
            view = view.child(render_tool_rail(tool, identity));
        }
        view
    }
}

fn slash_completion_active(value: &str) -> bool {
    slash_completion_query(value).is_some()
}

fn slash_completion_query(value: &str) -> Option<String> {
    let value = value.trim_start();
    (value.starts_with('/') && value.split_whitespace().nth(1).is_none())
        .then(|| value.trim_start_matches('/').to_lowercase())
}

fn command_query(message: &str, search: &str, picker_open: bool) -> String {
    if picker_open {
        search.trim().to_lowercase()
    } else if slash_completion_active(message) {
        message.trim_start().trim_start_matches('/').to_lowercase()
    } else {
        String::new()
    }
}

fn filter_commands<'a>(commands: &'a [AdvertisedCommand], query: &str) -> Vec<&'a AdvertisedCommand> {
    commands
        .iter()
        .filter(|command| {
            query.is_empty()
                || command.name.to_lowercase().contains(query)
                || command
                    .description
                    .as_ref()
                    .is_some_and(|text| text.to_lowercase().contains(query))
                || command
                    .input_hint
                    .as_ref()
                    .is_some_and(|text| text.to_lowercase().contains(query))
        })
        .collect()
}

fn project_utilities(events: &[Arc<DiscussStreamEvent>]) -> Vec<DiscussUtilityPayload> {
    events
        .iter()
        .filter_map(|event| match event.as_ref() {
            DiscussStreamEvent::UtilityUpdate { utility, .. } => Some(utility.payload.clone()),
            _ => None,
        })
        .collect()
}

fn todo_items(utilities: &[DiscussUtilityPayload]) -> impl Iterator<Item = &corv::DiscussTodoItem> {
    utilities
        .iter()
        .filter_map(|payload| match payload {
            DiscussUtilityPayload::TodoSnapshot { snapshot } => Some(snapshot.items.as_slice()),
            DiscussUtilityPayload::Subagent { .. } => None,
        })
        .flatten()
}

fn subagents(utilities: &[DiscussUtilityPayload]) -> impl Iterator<Item = &DiscussSubagentRecord> {
    utilities.iter().filter_map(|payload| match payload {
        DiscussUtilityPayload::Subagent { subagent } => Some(subagent),
        DiscussUtilityPayload::TodoSnapshot { .. } => None,
    })
}

fn command_button_id(name: &str) -> String {
    let mut id = String::from("chat-provider-command:");
    id.push_str(name);
    id
}

fn subagent_button_id(capture_id: &str) -> String {
    let mut id = String::from("chat-subagent:");
    id.push_str(capture_id);
    id
}

fn reported_subagent_state(state: DiscussSubagentSurfaceState) -> &'static str {
    match state {
        DiscussSubagentSurfaceState::Loading => labels::SUBAGENT_LOADING,
        DiscussSubagentSurfaceState::Live => labels::SUBAGENT_LIVE,
        DiscussSubagentSurfaceState::Done => labels::SUBAGENT_DONE,
        DiscussSubagentSurfaceState::Error => labels::SUBAGENT_ERROR,
    }
}

fn inspector_close_button_id(viewer_session_id: DiscussSessionId) -> String {
    let mut id = String::from("chat-inspector-close:");
    id.push_str(&viewer_session_id.to_string());
    id
}

fn inspector_request_is_current(
    requested_session: DiscussSessionId,
    requested_generation: u64,
    current_session: DiscussSessionId,
    current_generation: u64,
) -> bool {
    requested_session == current_session && requested_generation == current_generation
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picker_filters_only_advertised_provider_commands() {
        let commands = [
            AdvertisedCommand {
                name: "format".to_owned(),
                description: Some("Format the selected file".to_owned()),
                input_hint: None,
            },
            AdvertisedCommand {
                name: "review".to_owned(),
                description: Some("Review current changes".to_owned()),
                input_hint: None,
            },
        ];

        assert_eq!(filter_commands(&commands, "format").len(), 1);
        assert_eq!(filter_commands(&commands, "review")[0].name, "review");
        assert!(filter_commands(&commands, "init").is_empty());
    }

    #[test]
    fn slash_completion_requires_a_command_token_prefix() {
        assert!(slash_completion_active("/review"));
        assert!(slash_completion_active("  /rev"));
        assert!(!slash_completion_active("/review scope"));
        assert!(!slash_completion_active("plain text"));
    }

    #[test]
    fn command_query_uses_search_or_slash_completion_context() {
        assert_eq!(command_query("draft", "rev", true), "rev");
        assert_eq!(command_query("/Rev", "", false), "rev");
        assert_eq!(command_query("draft", "", false), "");
    }

    #[test]
    fn late_inspector_binding_is_stale_after_session_or_generation_change() {
        let parent = DiscussSessionId::new();
        let other = DiscussSessionId::new();
        assert!(inspector_request_is_current(parent, 4, parent, 4));
        assert!(!inspector_request_is_current(parent, 4, parent, 5));
        assert!(!inspector_request_is_current(parent, 4, other, 4));
    }

    #[test]
    fn footer_state_keeps_only_cancel_send_and_queue_status_actions() {
        let idle = QueuePresentation::default().footer_actions(true);
        assert_eq!(
            idle,
            FooterActions {
                cancel_turn: false,
                send_enabled: true,
                show_queued_status: false,
                show_dispatch_status: false,
                show_retry: false,
            }
        );

        let busy = QueuePresentation {
            busy: true,
            queued: true,
            ..QueuePresentation::default()
        }
        .footer_actions(true);
        assert!(busy.cancel_turn);
        assert!(busy.send_enabled);
        assert!(busy.show_queued_status);
        assert!(!busy.show_retry);

        let dispatching = QueuePresentation {
            dispatching: true,
            ..QueuePresentation::default()
        }
        .footer_actions(true);
        assert!(dispatching.send_enabled);
        assert!(dispatching.show_dispatch_status);

        let failed = QueuePresentation {
            failed: true,
            queued: true,
            ..QueuePresentation::default()
        }
        .footer_actions(false);
        assert!(!failed.cancel_turn);
        assert!(!failed.send_enabled);
        assert!(failed.show_retry);
    }

    #[test]
    fn dispatch_in_flight_appends_and_success_removes_only_its_batch() {
        let mut queue = PendingTextQueue::default();
        queue.enqueue("first".to_owned());
        let (batch, count) = queue.begin().expect("first batch should start");
        assert_eq!(batch, "first");

        queue.enqueue("second".to_owned());
        assert!(queue.begin().is_none());
        queue.finish(count);
        assert_eq!(queue.messages.len(), 1);
        assert_eq!(queue.messages.front().map(String::as_str), Some("second"));

        let (batch, count) = queue
            .begin()
            .expect("appended text should remain drainable");
        assert_eq!(batch, "second");
        queue.finish(count);
        assert!(queue.messages.is_empty());
    }

    #[test]
    fn acknowledged_turn_requires_a_successful_send_result() {
        let session = DiscussSessionId::new();
        assert!(
            AcknowledgedUserTurn::from_dispatch_result(
                &Err(BridgeError::ServiceUnavailable),
                session,
                2,
                9,
                1,
                "not accepted",
            )
            .is_none()
        );
        let busy = BridgeError::Discuss(DiscussError::Validation {
            message: "user turn received while the prior turn is active".to_owned(),
        });
        assert!(AcknowledgedUserTurn::from_dispatch_result(&Err(busy), session, 2, 9, 1, "queued").is_none());
        let accepted_result: Result<(), BridgeError> = Ok(());
        assert_eq!(
            AcknowledgedUserTurn::from_dispatch_result(&accepted_result, session, 2, 9, 1, "accepted")
                .map(|turn| turn.text),
            Some("accepted".to_owned()),
        );
    }

    #[test]
    fn queued_batch_acknowledges_the_same_joined_text_dispatched_to_its_session() {
        let session = DiscussSessionId::new();
        let mut queue = PendingTextQueue::default();
        queue.enqueue("first".to_owned());
        queue.enqueue("second".to_owned());
        let (batch, count) = queue.begin().expect("queued batch should dispatch");
        assert_eq!(batch, "first\n\nsecond");
        let accepted_result: Result<(), BridgeError> = Ok(());
        let accepted = AcknowledgedUserTurn::from_dispatch_result(&accepted_result, session, 4, 12, 7, &batch)
            .expect("successful batch should be acknowledged");
        assert_eq!(accepted.session, session);
        assert_eq!(accepted.text, batch);
        queue.finish(count);
        assert!(queue.messages.is_empty());
    }

    #[test]
    fn failed_batch_is_preserved_until_retry_succeeds() {
        let mut queue = PendingTextQueue::default();
        queue.enqueue("retry me".to_owned());
        let (batch, _) = queue.begin().expect("batch should start");
        assert_eq!(batch, "retry me");
        queue.mark_failed();

        assert!(queue.failed);
        assert_eq!(queue.messages.front().map(String::as_str), Some("retry me"));
        assert!(queue.begin().is_none());

        queue.retry();
        let (_, count) = queue.begin().expect("retry should restart retained batch");
        queue.finish(count);
        assert!(queue.messages.is_empty());
        assert!(!queue.failed);
    }

    #[test]
    fn busy_rejection_defers_the_same_batch_without_marking_failure() {
        let mut queue = PendingTextQueue::default();
        queue.enqueue("wait for turn".to_owned());
        let (first_attempt, _) = queue.begin().expect("first attempt should start");
        queue.defer_for_busy_turn();

        assert!(!queue.failed);
        let (retry, _) = queue
            .begin()
            .expect("idle pump should retry the retained batch");
        assert_eq!(retry, first_attempt);
    }

    #[test]
    fn dispatch_failure_restores_only_over_an_empty_or_previously_restored_draft() {
        assert!(can_restore_failed_text("", None));
        assert!(can_restore_failed_text("failed text", Some("failed text")));
        assert!(!can_restore_failed_text("new draft", None));
    }

    #[test]
    fn restored_failed_text_is_not_enqueued_twice_while_retry_is_pending() {
        let mut queue = PendingTextQueue::default();
        queue.enqueue("failed batch".to_owned());
        queue.enqueue("later text".to_owned());
        assert!(is_restored_queue_duplicate(
            "failed batch",
            Some("failed batch"),
            Some(1),
            &queue
        ));
        assert!(!is_restored_queue_duplicate(
            "edited batch",
            Some("failed batch"),
            Some(1),
            &queue
        ));
    }
}
