use std::sync::Arc;

use corv::{
    DiscussSessionId, DiscussStreamEvent, DiscussSubagentRecord, DiscussSubagentSurfaceState, DiscussTodoStatus,
    DiscussUtilityPayload,
};
use gpui::{
    Anchor, AnyView, AsyncWindowContext, Context, Entity, EventEmitter, Focusable as _, IntoElement,
    ParentElement as _, Render, Subscription, Task, Window, div, prelude::*,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _,
    input::{Input, InputEvent, InputState},
    popover::Popover,
};
use tokio::runtime::Handle;

use crate::{
    application_runtime::AssistantReadingSettings,
    application_ui::{components::Button, labels::chat as labels},
    bridges::DiscussBridge,
    chat_ui::transcript::TranscriptExpansion,
};

use super::view_model::{AcknowledgedUserTurn, AdvertisedCommand, turn_ended_after_dispatch};

mod attachments;
mod commands;
mod inspector;
mod queue;
mod workshop;

use attachments::ComposerImage;
use commands::slash_completion_query;
use inspector::InspectorSurface;
pub(super) use inspector::InspectorView;
use queue::{PendingTextQueue, QueuePresentation};

#[derive(Clone, Debug)]
pub(super) enum ComposerEvent {
    /// Routes child transcript expansion through the page's retained fullscreen owner.
    Expand(TranscriptExpansion),
    /// Removes a parent session after inspector disposal succeeds.
    RetireSession(DiscussSessionId),
    /// Projects the exact acknowledged send batch into its originating session stream.
    Acknowledge(AcknowledgedUserTurn),
}

/// Retained composer controls over the page's session-owned message input.
pub(super) struct Composer {
    session_id: DiscussSessionId,
    read_only: bool,
    disconnected: bool,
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
    commands_open: bool,
    /// Page-owned control drawn first in the footer (the model menu).
    leading: Option<AnyView>,
    subagents_open: bool,
    todos_open: bool,
    selected_command: usize,
    command_search_text: String,
    slash_query: Option<String>,
    workshop: workshop::WorkshopActions,
    /// Images attached to the next message.
    attachments: Vec<ComposerImage>,
    /// Images submitted with queued text, sent with the next dispatched batch.
    queued_images: Vec<ComposerImage>,
    _input_subscription: Subscription,
    _search_subscription: Subscription,
    _bridge_watch: Task<()>,
}

impl EventEmitter<ComposerEvent> for Composer {}

impl Composer {
    /// Draws `view` at the start of the footer, before Commands.
    pub(super) fn set_leading(&mut self, view: AnyView) {
        self.leading = Some(view);
    }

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
            disconnected: false,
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
            commands_open: false,
            leading: None,
            subagents_open: false,
            todos_open: false,
            selected_command: 0,
            command_search_text: String::new(),
            slash_query: None,
            workshop: workshop::WorkshopActions::default(),
            attachments: Vec::new(),
            queued_images: Vec::new(),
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

    /// Marks the connection lost or restored; the draft is kept and sending pauses meanwhile.
    pub(super) fn set_connection_available(&mut self, available: bool, cx: &mut Context<Self>) {
        if self.disconnected == available {
            self.disconnected = !available;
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
        self.retire_after_disposal = false;
        if let Some(inspector) = &self.inspector {
            self.dispose_inspector(inspector.viewer_session_id, cx);
        }
    }

    pub(super) fn retire_session(&mut self, cx: &mut Context<Self>) {
        self.inspector_generation = self.inspector_generation.wrapping_add(1);
        self.pending_inspector = None;
        self.retire_after_disposal = true;
        if let Some(inspector) = &self.inspector {
            self.dispose_inspector(inspector.viewer_session_id, cx);
        } else if !self.inspector_opening {
            self.finish_pending_action(cx);
        }
    }

    fn handle_key_down(&mut self, event: &gpui::KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if !self.commands_open && self.slash_query.is_none() {
            return;
        }
        let count = self.matching_commands(cx).len() + self.workshop_matching_actions().len();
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let show_commands = self.commands_open || self.slash_query.is_some();
        let composer = cx.weak_entity();
        let on_close = cx.weak_entity();
        let focus = if self.commands_open {
            self.command_search.read(cx).focus_handle(cx)
        } else {
            self.input.read(cx).focus_handle(cx)
        };
        let mut utilities = div()
            .flex()
            .items_center()
            .gap_2()
            .children(self.leading.clone())
            .child(
                Popover::new("chat-commands-menu")
                    .anchor(Anchor::BottomLeft)
                    .open(show_commands)
                    .track_focus(&focus)
                    .on_open_change(move |open, _, cx| {
                        if !*open {
                            let _ = on_close.update(cx, |this, cx| {
                                this.commands_open = false;
                                this.slash_query = None;
                                cx.notify();
                            });
                        }
                    })
                    .trigger(
                        Button::new("chat-commands")
                            .label(labels::COMMANDS)
                            .selected(show_commands)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.commands_open = !this.commands_open;
                                cx.notify();
                            })),
                    )
                    .content(move |_, _, cx| {
                        composer
                            .update(cx, |this, cx| this.render_command_picker(cx))
                            .unwrap_or_else(|_| div().into_any_element())
                    }),
            );
        if subagents(&self.utilities).next().is_some() {
            utilities = utilities.child(
                Button::new("chat-subagents")
                    .label(labels::SUBAGENTS)
                    .selected(self.subagents_open)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.subagents_open = !this.subagents_open;
                        cx.notify();
                    })),
            );
        }
        if todo_items(&self.utilities).next().is_some() {
            utilities = utilities.child(
                Button::new("chat-todos")
                    .label(labels::TODOS)
                    .selected(self.todos_open)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.todos_open = !this.todos_open;
                        cx.notify();
                    })),
            );
        }
        let input_text = self.input.read(cx).value().to_string();
        let footer_actions = self
            .queue
            .footer_actions(!input_text.trim().is_empty() || !self.attachments.is_empty());
        let mut actions = div().flex().items_center().gap_2();
        if footer_actions.cancel_turn {
            actions = actions.child(
                Button::new("chat-cancel-turn")
                    .label(labels::CANCEL)
                    .on_click(cx.listener(|this, _, _, cx| this.cancel_turn(cx))),
            );
        }
        actions = actions.child(self.render_attach_button(cx));
        actions = actions.child(
            Button::new("chat-send")
                .label(labels::SEND)
                .disabled(!footer_actions.send_enabled || self.disconnected)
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
            .capture_action(cx.listener(Self::paste_images))
            .children(self.render_attachments(cx))
            .child(
                Input::new(&self.input)
                    .focus_bordered(false)
                    .aria_label(labels::MESSAGE_INPUT)
                    .w_full(),
            )
            .child(footer);
        if self.workshop.open.is_some() {
            view = view.child(self.render_workshop_actions(window, cx));
        }
        if self.disconnected {
            view = view.child(
                div()
                    .text_size(gpui::px(12.0))
                    .text_color(cx.theme().muted_foreground)
                    .child(labels::DRAFT_KEPT),
            );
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

#[cfg(test)]
mod tests {
    use super::commands::{command_query, filter_commands, slash_completion_active};
    use super::inspector::inspector_request_is_current;
    use corv::DiscussError;

    use super::queue::{FooterActions, can_restore_failed_text, is_restored_queue_duplicate};
    use super::*;
    use crate::bridges::BridgeError;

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
