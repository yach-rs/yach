use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Instant,
};

use corv::{DiscussSessionId, DiscussStreamEvent, DiscussSubagentRecord, DiscussUtilityPayload};
use gpui::{
    Anchor, AnyView, AsyncWindowContext, Context, Entity, EventEmitter, Focusable as _, IntoElement,
    ParentElement as _, Pixels, Render, ScrollHandle, Subscription, Task, Window, div, prelude::*, px,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Selectable as _,
    input::{Enter, InputEvent, InputState, MoveDown, MoveUp, Textarea, TextareaState},
    popover::Popover,
};
use hades::ticket::{ProjectId, TicketId};
use tokio::runtime::Handle;

use crate::utils::bus_watch::watch_bridge_with;
use hermes::{DiscussBridge, SessionRevision};
use {
    crate::application::shell::services::DomainServices, crate::chat::transcript::TranscriptExpansion,
    crate::components::Button, crate::labels::chat as labels, crate::settings::store::AssistantReadingSettings,
};

use super::{
    turn_metrics::{TimingProbe, TimingResult, TimingStart},
    view_model::{
        AcknowledgedUserTurn, AdvertisedCommand, DispatchProjection, MessagePart, Speaker, TurnIdentity, decode_event,
    },
};

mod attachments;
mod commands;
mod inspector;
mod mention_picker;
mod queue;
mod queue_view;
mod responses;
mod voice;

use attachments::ComposerImage;
use commands::slash_completion_query;
use inspector::InspectorSurface;
pub(super) use inspector::InspectorView;
use mention_picker::{MentionPicker, PickerKey, picker_key};
use queue::QueuePresentation;
pub(in crate::chat) use voice::VoiceAvailability;
use voice::VoiceState;

#[derive(Clone, Debug)]
pub(super) enum ComposerEvent {
    OpenPluginLayers(DiscussSessionId, hermes::plugins::CaptureOutcome),
    PluginCommandFailed(DiscussSessionId, hermes::plugins::CaptureFailure),
    /// Routes child transcript expansion through the page's retained fullscreen owner.
    Expand(TranscriptExpansion),
    /// Removes a parent session after inspector disposal succeeds.
    RetireSession(DiscussSessionId),
    /// Projects the exact acknowledged send batch into its originating session stream.
    Acknowledge(AcknowledgedUserTurn),
    Timing(TimingResult),
    TimingStart(TimingStart),
    TimingDiscard(DiscussSessionId, u64, u64),
    SaveResponse(TurnIdentity, String),
    LoadTicketLink(hades::ticket::TicketId),
    OpenYachLink(hades::utils::ticket_link::YachLink),
    /// The composer crossed the width below which footer controls show icons only.
    Compact(bool),
}

/// Composer width below which every footer control except Send and Cancel shows only its icon.
const COMPACT_BELOW: Pixels = px(640.0);

type RecallReader = Box<dyn Fn(&gpui::App) -> Vec<String>>;

/// Retained composer controls over the page's session-owned message input.
pub(super) struct Composer {
    session_id: DiscussSessionId,
    ticket_id: Option<TicketId>,
    project_id: Option<ProjectId>,
    stage_number: Option<u32>,
    read_only: bool,
    agent_admission: Option<Option<u64>>,
    disconnected: bool,
    bridge: DiscussBridge,
    runtime: Handle,
    input: Entity<TextareaState>,
    async_window: AsyncWindowContext,
    command_search: Entity<InputState>,
    commands: Vec<AdvertisedCommand>,
    utilities: Vec<DiscussUtilityPayload>,
    utility_events: Vec<Arc<DiscussStreamEvent>>,
    live_subagents: HashSet<String>,
    parent_session_id: Option<DiscussSessionId>,
    queue: QueuePresentation,
    queue_editor: Option<(u64, Entity<TextareaState>)>,
    restored_failed_text: Option<String>,
    restored_failed_ids: Option<Vec<u64>>,
    capture_pending: bool,
    capture_error: Option<String>,
    voice: VoiceState,
    _voice_blur: Subscription,
    recall_reader: Option<RecallReader>,
    recall: Option<(usize, String)>,
    timing: Option<ActiveTiming>,
    settings: AssistantReadingSettings,
    inspector: Option<InspectorSurface>,
    inspector_generation: u64,
    inspector_opening: bool,
    pending_inspector: Option<DiscussSubagentRecord>,
    inspector_error: bool,
    /// Each opened subagent's own model and effort, by capture identity.
    subagent_models: HashMap<String, String>,
    retire_after_disposal: bool,
    commands_open: bool,
    /// Footer controls show icons only; set from the measured composer width.
    compact: bool,
    /// Page-owned agent and model controls in the footer.
    leading: Vec<AnyView>,
    provider_options_loading: bool,
    selected_command: usize,
    command_scroll: ScrollHandle,
    command_search_text: String,
    slash_query: Option<String>,
    mentions: MentionPicker,
    responses: responses::ResponsesList,
    /// Images attached to the next message.
    attachments: Vec<ComposerImage>,
    removed_image_numbers: Vec<u64>,
    draft_image_number: u64,
    _input_subscription: Subscription,
    _search_subscription: Subscription,
    /// Last processed revision of this composer's session.
    bridge_revision: Option<SessionRevision>,
    /// Corv's activity flag at the last processed revision; a fall to idle ends the turn.
    _bridge_watch: Task<()>,
    _queue_watch: Task<()>,
}

struct ActiveTiming {
    probe: TimingProbe,
    generation: u64,
    next_offset: u64,
    observed: bool,
    terminal: bool,
}

impl EventEmitter<ComposerEvent> for Composer {}

impl Composer {
    /// Returns keyboard focus to the message input.
    pub(super) fn focus_input(&self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = self.input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    }

    /// Draws page-owned controls beside Commands in the footer.
    pub(super) fn set_leading(&mut self, views: Vec<AnyView>) {
        self.leading = views;
    }

    pub(super) fn set_provider_options_loading(&mut self, loading: bool, cx: &mut Context<Self>) {
        if self.provider_options_loading != loading {
            self.provider_options_loading = loading;
            cx.notify();
        }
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
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(labels::MESSAGE_INPUT)
                .auto_grow(1, 7)
                .submit_on_enter(true)
        });
        let command_search = cx.new(|cx| InputState::new(window, cx).placeholder(labels::COMMAND_SEARCH));
        let async_window = window.to_async(cx);
        let initial = bridge.session_snapshot(session_id).ok().flatten();
        let utilities = initial
            .as_ref()
            .map(|session| project_utilities(&session.utilities))
            .unwrap_or_default();
        let live_subagents = subagents(&utilities)
            .map(|record| record.capture_id.clone())
            .collect();
        let utility_events = initial
            .as_ref()
            .map(|session| session.utilities.clone())
            .unwrap_or_default();
        let search_subscription = cx.subscribe_in(&command_search, window, |this, state, event, window, cx| {
            this.handle_command_search_event(state, event, window, cx);
        });
        let input_subscription = cx.subscribe_in(&input, window, |this, state, event, window, cx| {
            this.handle_message_input_event(state, event, window, cx);
        });
        let input_focus = input.read(cx).focus_handle(cx);
        let voice_blur = cx.on_blur(&input_focus, window, |this, _, cx| {
            this.voice_blurred(cx);
        });
        let mentions = MentionPicker::new(&input, cx);
        let bridge_watch = watch_bridge_with(&bridge, cx, |this, cx| this.bridge_changed(cx));
        let mut queue_events = bridge.subscribe_queue();
        let queue = QueuePresentation::read(&bridge, session_id);
        let queue_watch = cx.spawn(async move |weak, cx| {
            loop {
                match queue_events.recv().await {
                    Ok((id, event)) if id == session_id => {
                        if weak
                            .update(cx, |view, cx| view.queue_event(event, cx))
                            .is_err()
                        {
                            break;
                        }
                    }
                    Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        });
        Self {
            session_id,
            ticket_id: None,
            project_id: None,
            stage_number: None,
            read_only: false,
            agent_admission: None,
            disconnected: false,
            bridge,
            runtime,
            input,
            async_window,
            command_search,
            commands,
            utilities,
            utility_events,
            live_subagents,
            parent_session_id: Some(session_id),
            settings,
            queue,
            queue_editor: None,
            restored_failed_text: None,
            restored_failed_ids: None,
            capture_pending: false,
            capture_error: None,
            voice: VoiceState::default(),
            _voice_blur: voice_blur,
            recall_reader: None,
            recall: None,
            timing: None,
            inspector: None,
            inspector_generation: 0,
            inspector_opening: false,
            pending_inspector: None,
            inspector_error: false,
            subagent_models: HashMap::new(),
            retire_after_disposal: false,
            commands_open: false,
            compact: false,
            leading: Vec::new(),
            provider_options_loading: false,
            selected_command: 0,
            command_scroll: ScrollHandle::new(),
            command_search_text: String::new(),
            slash_query: None,
            mentions,
            responses: responses::ResponsesList::default(),
            attachments: Vec::new(),
            removed_image_numbers: Vec::new(),
            draft_image_number: 0,
            _input_subscription: input_subscription,
            _search_subscription: search_subscription,
            bridge_revision: None,
            _bridge_watch: bridge_watch,
            _queue_watch: queue_watch,
        }
    }

    /// Supplies the store to the composer's pickers.
    pub(in crate::chat) fn set_domains(&mut self, domains: Option<DomainServices>, cx: &mut Context<Self>) {
        self.mentions.domains = domains.clone();
        let store = domains.map(|domains| domains.store);
        self.set_mention_store(store.clone());
        self.set_response_store(store, cx);
    }

    /// Updates the context belonging to this composer's conversation.
    pub(super) fn set_response_context(
        &mut self,
        ticket_id: Option<TicketId>,
        project_id: Option<ProjectId>,
        stage_number: Option<u32>,
        cx: &mut Context<Self>,
    ) {
        let changed = self.ticket_id != ticket_id || self.project_id != project_id || self.stage_number != stage_number;
        self.ticket_id = ticket_id;
        self.project_id = project_id;
        self.stage_number = stage_number;
        if changed {
            self.reset_mention_open(cx);
        }
    }

    pub(super) fn set_recall_reader(&mut self, reader: impl Fn(&gpui::App) -> Vec<String> + 'static) {
        self.recall_reader = Some(Box::new(reader));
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
            self.select_command_row(0);
            cx.notify();
        }
    }

    fn handle_message_input_event(
        &mut self,
        state: &Entity<TextareaState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Change => {
                let value = state.read(cx).value().to_string();
                if self
                    .recall
                    .as_ref()
                    .is_some_and(|(_, expected)| *expected != value)
                {
                    self.recall = None;
                }
                if self
                    .restored_failed_text
                    .as_deref()
                    .is_some_and(|restored| restored != value)
                {
                    self.restored_failed_text = None;
                }
                let query = slash_completion_query(&value);
                if query != self.slash_query {
                    if self.slash_query.is_none() && !self.commands_open {
                        self.refresh_responses(cx);
                    }
                    self.slash_query = query;
                    self.select_command_row(0);
                }
                cx.notify();
            }
            InputEvent::PressEnter { shift: true, .. } => {}
            InputEvent::PressEnter { .. } => {
                if self.read_only {
                    return;
                }
                if !self.commands_open && state.read(cx).value().starts_with(char::is_whitespace) {
                    self.submit_draft(window, cx);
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

    /// Merge persisted captures without replacing records already observed live.
    pub(super) fn merge_retained_subagents(&mut self, records: Vec<DiscussSubagentRecord>, cx: &mut Context<Self>) {
        for record in records {
            if !self.live_subagents.contains(&record.capture_id) {
                upsert_subagent(&mut self.utilities, record);
            }
        }
        self.refresh_inspector_subagent(cx);
        cx.notify();
    }

    fn refresh_inspector_subagent(&self, cx: &mut Context<Self>) {
        if let Some(inspector) = &self.inspector
            && let Some(subagent) = subagents(&self.utilities).find(|record| record.capture_id == inspector.capture_id)
        {
            inspector
                .view
                .update(cx, |view, cx| view.update_subagent(subagent.clone(), cx));
        }
    }

    fn bridge_changed(&mut self, cx: &mut Context<Self>) {
        self.refresh_queue(cx);
        // Another session's chunk leaves this one unchanged; skip copying it.
        let revision = self.bridge.session_revision(self.session_id).ok().flatten();
        if revision.is_none() || revision == self.bridge_revision {
            return;
        }
        self.bridge_revision = revision;
        let Some(session) = self
            .bridge
            .session_snapshot(self.session_id)
            .ok()
            .flatten()
            .filter(|session| !session.is_inspector)
        else {
            return;
        };
        if let Some(timing) = self.timing.as_mut() {
            if timing.generation != session.connection_generation {
                self.timing = None;
            } else {
                let start = timing.next_offset.saturating_sub(session.truncated_events) as usize;
                let mut result = None;
                for event in session.events.iter().skip(start) {
                    match event.as_ref() {
                        DiscussStreamEvent::SessionFailed { .. }
                        | DiscussStreamEvent::AgentMessage {
                            payload: corv::AcpAgentMessagePayload::StopReason { .. },
                            ..
                        } => {
                            timing.terminal = true;
                            break;
                        }
                        _ => {
                            if matches!(decode_event(event), Some(DispatchProjection::Parts { speaker: Speaker::Assistant, parts }) if parts.iter().any(|part| matches!(part, MessagePart::Markdown(text) | MessagePart::Thought(text) if !text.is_empty())))
                                && timing.probe.start_slot().get().is_some()
                            {
                                timing.observed = true;
                                result = timing.probe.observe(Instant::now());
                                break;
                            }
                        }
                    }
                }
                timing.next_offset = session
                    .truncated_events
                    .saturating_add(session.events.len() as u64);
                if let Some(result) = result {
                    self.timing = None;
                    cx.emit(ComposerEvent::Timing(result));
                } else if timing.terminal && !timing.observed {
                    self.timing = None;
                }
            }
        }
        // Bridge snapshots share immutable utility events; replacement changes their identity.
        let utilities_changed = self.utility_events.len() != session.utilities.len()
            || !self
                .utility_events
                .iter()
                .zip(&session.utilities)
                .all(|(old, new)| Arc::ptr_eq(old, new));
        if utilities_changed {
            self.utility_events.clone_from(&session.utilities);
            self.utilities
                .retain(|utility| matches!(utility, DiscussUtilityPayload::Subagent { .. }));
            for utility in project_utilities(&session.utilities) {
                match utility {
                    DiscussUtilityPayload::Subagent { subagent } => {
                        self.live_subagents.insert(subagent.capture_id.clone());
                        upsert_subagent(&mut self.utilities, subagent);
                    }
                    other => self.utilities.push(other),
                }
            }
            self.refresh_inspector_subagent(cx);
        }
        if utilities_changed {
            cx.notify();
        }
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
            if read_only {
                self.cancel_voice(cx);
            }
            self.reset_mention_open(cx);
            cx.notify();
        }
    }

    /// Hold an existing conversation until its agent is reconciled for this connection.
    pub(super) fn hold_agent_admission(&mut self) {
        self.discard_stale_voice();
        let _ = self.bridge.hold_agent_admission(self.session_id);
        self.agent_admission = Some(None);
    }

    pub(super) fn admit_agent_generation(&mut self, generation: u64, cx: &mut Context<Self>) {
        if self.agent_admission != Some(Some(generation)) {
            self.cancel_voice(cx);
        }
        if self
            .bridge
            .set_agent_admission(self.session_id, Some(generation))
            .is_err()
        {
            return;
        }
        self.agent_admission = Some(Some(generation));
        cx.notify();
    }

    fn agent_admitted(&self) -> bool {
        let generation = match self.agent_admission {
            Some(None) => return false,
            Some(Some(generation)) => generation,
            None => match self
                .bridge
                .read_session(self.session_id, |session| session.connection_generation)
                .ok()
                .flatten()
            {
                Some(generation) => generation,
                None => return false,
            },
        };
        self.bridge
            .turn_admitted(self.session_id, Some(generation))
            .unwrap_or(false)
    }

    /// Marks the connection lost or restored; the draft is kept and sending pauses meanwhile.
    pub(super) fn set_connection_available(&mut self, available: bool, cx: &mut Context<Self>) {
        if self.disconnected == available {
            self.disconnected = !available;
            if !available {
                self.cancel_voice(cx);
            }
            cx.notify();
        }
    }

    pub(super) fn resume_queued(&mut self, cx: &mut Context<Self>) {
        self.refresh_queue(cx);
    }

    /// Every subagent this session has reported, live or retained.
    pub(super) fn subagent_records(&self) -> Vec<DiscussSubagentRecord> {
        subagents(&self.utilities).cloned().collect()
    }

    /// Opens the read-only view of the subagent with this provider capture identity, when it has a session.
    pub(super) fn open_subagent(&mut self, capture_id: &str, cx: &mut Context<Self>) {
        if self.parent_session_id.is_none() {
            return;
        }
        let record = subagents(&self.utilities)
            .find(|record| record.capture_id == capture_id)
            .cloned();
        if let Some(record) = record {
            self.open_inspector(record, cx);
        }
    }

    /// The open subagent view and the capture identity it shows; one being closed is already gone.
    pub(super) fn inspector_view(&self) -> Option<(Entity<InspectorView>, String)> {
        self.inspector
            .as_ref()
            .filter(|inspector| !inspector.disposing)
            .map(|inspector| (inspector.view.clone(), inspector.capture_id.clone()))
    }

    /// The subagent's model and effort, once its session has been opened.
    pub(super) fn subagent_model(&self, capture_id: &str) -> Option<String> {
        self.subagent_models.get(capture_id).cloned()
    }

    pub(super) fn navigation_away(&mut self, cx: &mut Context<Self>) {
        self.cancel_voice(cx);
        self.dismiss_mentions(cx);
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

    fn handle_key_down(&mut self, event: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        match event.keystroke.key.as_str() {
            "escape" if self.voice.is_active() => {
                self.cancel_voice_explicitly(cx);
                cx.stop_propagation();
            }
            "enter" => self.choose_mention_on_enter(window, cx),
            "escape" if picker_key(self.mention_is_open(cx), "escape") == PickerKey::Dismiss => {
                self.dismiss_mentions(cx);
                cx.stop_propagation();
                cx.notify();
            }
            _ => {}
        }
    }

    fn choose_mention_on_enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if picker_key(self.mention_is_open(cx), "enter") == PickerKey::Choose {
            cx.stop_propagation();
            self.choose_mention(window, cx);
        } else {
            cx.propagate();
        }
    }

    /// Handle the textarea's arrow actions before they move the caret.
    fn move_vertical(&mut self, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.mention_is_open(cx) || self.commands_open || self.slash_query.is_some() {
            self.move_command_selection(down, cx);
        } else {
            self.recall_history(down, window, cx);
        }
    }

    fn recall_history(&mut self, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.input.read(cx).value().to_string();
        let history = self
            .recall_reader
            .as_ref()
            .map(|reader| reader(cx))
            .unwrap_or_default();
        let Some((index, text)) = recall_step(self.recall.as_ref(), &current, &history, down) else {
            return;
        };
        self.recall = index.map(|index| (index, text.clone()));
        self.input
            .update(cx, |input, cx| input.set_value(text, window, cx));
        // Programmatic input changes do not emit Change; refresh picker state explicitly.
        let input = self.input.clone();
        self.handle_message_input_event(&input, &InputEvent::Change, window, cx);
        cx.stop_propagation();
    }

    fn move_command_selection(&mut self, down: bool, cx: &mut Context<Self>) {
        if self.mention_is_open(cx) {
            self.move_mention_selection(down, cx);
            return;
        }
        if !self.commands_open && self.slash_query.is_none() {
            return;
        }
        let count = self.picker_row_count(cx);
        if count == 0 {
            return;
        }
        let selected = self.selected_command.min(count - 1);
        let next = if down {
            (selected + 1).min(count - 1)
        } else {
            selected.saturating_sub(1)
        };
        self.select_command_row(next);
        cx.stop_propagation();
        cx.notify();
    }

    fn select_command_row(&mut self, index: usize) {
        self.selected_command = index;
        self.command_scroll.scroll_to_item(index);
    }
}

fn recall_step(
    recall: Option<&(usize, String)>,
    current: &str,
    history: &[String],
    down: bool,
) -> Option<(Option<usize>, String)> {
    let index = match recall {
        Some((index, expected)) if expected == current => *index,
        None if current.is_empty() && !down => return history.first().cloned().map(|text| (Some(0), text)),
        _ => return None,
    };
    if down && index == 0 {
        return Some((None, String::new()));
    }
    let next = if down { index - 1 } else { index.saturating_add(1) };
    history.get(next).cloned().map(|text| (Some(next), text))
}

impl Render for Composer {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let show_commands = self.commands_open || self.slash_query.is_some();
        let composer = cx.weak_entity();
        let on_close = cx.weak_entity();
        let focus = if self.commands_open {
            self.command_search.read(cx).focus_handle(cx)
        } else {
            self.input.read(cx).focus_handle(cx)
        };
        let utilities = div().flex().items_center();
        let utilities = if self.provider_options_loading {
            utilities.min_w_0().child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(cx.theme().muted_foreground)
                    .child(labels::OPTIONS_LOADING),
            )
        } else {
            utilities.children(self.leading.clone())
        };
        let command_picker = Popover::new("chat-commands-menu")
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
                    .map(|button| {
                        if self.compact {
                            button
                                .icon(IconName::ChevronRight)
                                .tooltip(labels::COMMANDS)
                        } else {
                            button.label(labels::COMMANDS)
                        }
                    })
                    .accessibility_label(labels::COMMANDS)
                    .selected(show_commands)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.commands_open = !this.commands_open;
                        this.reset_mention_open(cx);
                        if this.commands_open {
                            this.select_command_row(0);
                            this.refresh_responses(cx);
                        }
                        cx.notify();
                    })),
            )
            .content(move |_, _, cx| {
                composer
                    .update(cx, |this, cx| this.render_command_picker(cx))
                    .unwrap_or_else(|_| div().into_any_element())
            });
        let input_text = self.input.read(cx).value().to_string();
        let footer_actions = self
            .queue
            .footer_actions(!input_text.trim().is_empty() || !self.attachments.is_empty());
        // Dispatch status sits in the footer just before Attach.
        let muted = cx.theme().muted_foreground;
        let status = |text: &'static str| div().text_size(px(12.0)).text_color(muted).child(text);
        let mut actions = div().flex().items_center().gap_2();
        if footer_actions.show_dispatch_status {
            actions = actions.child(status(labels::DISPATCH_PENDING));
        }
        if self.disconnected {
            actions = actions.child(status(labels::DRAFT_KEPT));
        }
        if self.inspector_opening {
            actions = actions.child(status(labels::SESSION_STARTING));
        }
        if self.inspector_error || self.queue.cancel_failed {
            actions = actions.child(status(labels::SESSION_ACTION_FAILED));
        }
        if let Some(error) = &self.capture_error {
            actions = actions.child(div().text_color(cx.theme().danger).child(error.clone()));
        }
        if footer_actions.show_retry {
            actions = actions.child(status(labels::QUEUED_SEND_FAILED)).child(
                Button::new("chat-retry-queued-send")
                    .label(labels::RETRY_QUEUED_MESSAGES)
                    .on_click(cx.listener(|this, _, _, cx| this.retry_queued_text(cx))),
            );
        }
        actions = actions
            .child(self.render_attach_button(cx))
            .child(command_picker);
        actions = actions.children(self.render_voice(cx));
        actions = actions.child(
            Button::new("chat-send")
                .label(labels::SEND)
                .disabled(
                    !footer_actions.send_enabled
                        || self.capture_pending
                        || self.disconnected
                        || (self.queue.failed && self.restored_failed_ids.is_none()),
                )
                .on_click(cx.listener(|this, _, window, cx| this.submit_draft(window, cx))),
        );
        if footer_actions.cancel_turn {
            actions = actions.child(
                Button::new("chat-cancel-turn")
                    .label(labels::CANCEL)
                    .on_click(cx.listener(|this, _, _, cx| this.cancel_turn(cx))),
            );
        }
        let footer = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(utilities)
            .child(actions);
        let weak = cx.weak_entity();
        let measure = gpui::canvas(
            move |bounds, _, cx| {
                let compact = bounds.size.width > px(0.0) && bounds.size.width < COMPACT_BELOW;
                cx.defer(move |cx| {
                    let _ = weak.update(cx, |this, cx| {
                        if this.compact != compact {
                            this.compact = compact;
                            cx.emit(ComposerEvent::Compact(compact));
                            cx.notify();
                        }
                    });
                });
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .w_full()
        .h_0();
        div()
            .relative()
            .flex()
            .flex_col()
            .gap_2()
            .child(measure)
            .child(self.render_queue(cx))
            .children(self.render_attachments(cx))
            .children(self.render_voice_detail(cx))
            .child(
                div()
                    .relative()
                    .capture_action(cx.listener(Self::paste_images))
                    .capture_action(cx.listener(|this, _: &MoveUp, window, cx| this.move_vertical(false, window, cx)))
                    .capture_action(cx.listener(|this, _: &MoveDown, window, cx| this.move_vertical(true, window, cx)))
                    .capture_action(cx.listener(|this, action: &Enter, window, cx| {
                        if action.shift {
                            cx.propagate();
                        } else {
                            this.choose_mention_on_enter(window, cx);
                        }
                    }))
                    .capture_key_down(cx.listener(Self::handle_key_down))
                    .rounded(cx.theme().radius)
                    .border_1()
                    .border_color(cx.theme().input)
                    .child(
                        Textarea::new(&self.input)
                            .aria_label(labels::MESSAGE_INPUT)
                            .bordered(false)
                            .w_full(),
                    )
                    .children(self.render_mention_popover(cx)),
            )
            .child(footer)
    }
}

fn project_utilities(events: &[Arc<DiscussStreamEvent>]) -> Vec<DiscussUtilityPayload> {
    events
        .iter()
        .filter_map(|event| match event.as_ref() {
            DiscussStreamEvent::UtilityUpdate { utility, .. }
                if matches!(&utility.payload, DiscussUtilityPayload::Subagent { .. }) =>
            {
                Some(utility.payload.clone())
            }
            _ => None,
        })
        .collect()
}

fn subagents(utilities: &[DiscussUtilityPayload]) -> impl Iterator<Item = &DiscussSubagentRecord> {
    utilities.iter().filter_map(|payload| match payload {
        DiscussUtilityPayload::Subagent { subagent } => Some(subagent),
        DiscussUtilityPayload::TodoSnapshot { .. } | DiscussUtilityPayload::BackgroundWork { .. } => None,
    })
}

fn upsert_subagent(utilities: &mut Vec<DiscussUtilityPayload>, record: DiscussSubagentRecord) {
    if let Some(existing) = utilities.iter_mut().find(|utility| {
        matches!(utility, DiscussUtilityPayload::Subagent { subagent } if subagent.capture_id == record.capture_id)
    }) {
        *existing = DiscussUtilityPayload::Subagent { subagent: record };
    } else {
        utilities.push(DiscussUtilityPayload::Subagent { subagent: record });
    }
}

#[cfg(test)]
mod tests {
    use super::commands::{command_query, filter_commands, slash_completion_active};
    use super::inspector::inspector_request_is_current;
    use corv::DiscussError;

    use super::queue::{FooterActions, can_restore_failed_text};
    use super::*;
    use hermes::BridgeError;

    #[test]
    fn recall_traverses_and_restores_blank_without_overwriting_authored_text() {
        let history = vec!["new".to_owned(), "old".to_owned()];
        assert_eq!(recall_step(None, "", &history, false), Some((Some(0), "new".into())));
        let newest = (0, "new".to_owned());
        assert_eq!(
            recall_step(Some(&newest), "new", &history, false),
            Some((Some(1), "old".into()))
        );
        let oldest = (1, "old".to_owned());
        assert_eq!(recall_step(Some(&oldest), "old", &history, false), None);
        assert_eq!(
            recall_step(Some(&oldest), "old", &history, true),
            Some((Some(0), "new".into()))
        );
        assert_eq!(
            recall_step(Some(&newest), "new", &history, true),
            Some((None, String::new()))
        );
        assert_eq!(recall_step(None, "authored", &history, false), None);
        assert_eq!(recall_step(Some(&newest), "edited", &history, true), None);
        assert_eq!(recall_step(None, "", &history, true), None);
    }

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
    fn slash_command_prefix_ranks_ahead_of_a_description_match() {
        let commands = [
            AdvertisedCommand {
                name: "02-plan".to_owned(),
                description: Some("Run after 01-explore".to_owned()),
                input_hint: None,
            },
            AdvertisedCommand {
                name: "01-explore".to_owned(),
                description: None,
                input_hint: None,
            },
        ];
        let query = command_query("/01", "", false);
        let matches = filter_commands(&commands, &query);
        assert_eq!(
            matches
                .iter()
                .map(|command| command.name.as_str())
                .collect::<Vec<_>>(),
            ["01-explore", "02-plan"]
        );
    }

    #[test]
    fn slash_completion_requires_a_command_token_prefix() {
        assert!(slash_completion_active("/review"));
        assert!(slash_completion_active("  /rev"));
        assert!(!slash_completion_active("/review scope"));
        assert!(!slash_completion_active("/review "));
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
        let mut queue = hermes::PendingTurnQueue::default();
        queue.enqueue("first".to_owned(), Vec::new());
        let (batch, count) = queue.begin().expect("first batch should start");
        assert_eq!(batch, "first");

        queue.enqueue("second".to_owned(), Vec::new());
        assert!(queue.begin().is_none());
        queue.finish();
        assert_eq!(count, 1);
        assert_eq!(queue.pending_rows(), vec![(2, "second".to_owned(), false)]);

        let (batch, count) = queue
            .begin()
            .expect("appended text should remain drainable");
        assert_eq!(batch, "second");
        assert_eq!(count, 1);
        queue.finish();
        assert!(queue.is_empty());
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
        let mut queue = hermes::PendingTurnQueue::default();
        queue.enqueue("first".to_owned(), Vec::new());
        queue.enqueue("second".to_owned(), Vec::new());
        let (batch, count) = queue.begin().expect("queued batch should dispatch");
        assert_eq!(batch, "first\n\nsecond");
        let accepted_result: Result<(), BridgeError> = Ok(());
        let accepted = AcknowledgedUserTurn::from_dispatch_result(&accepted_result, session, 4, 12, 7, &batch)
            .expect("successful batch should be acknowledged");
        assert_eq!(accepted.session, session);
        assert_eq!(accepted.text, batch);
        assert_eq!(count, 2);
        queue.finish();
        assert!(queue.is_empty());
    }

    #[test]
    fn failed_batch_is_preserved_until_retry_succeeds() {
        let mut queue = hermes::PendingTurnQueue::default();
        queue.enqueue("retry me".to_owned(), Vec::new());
        let (batch, _) = queue.begin().expect("batch should start");
        assert_eq!(batch, "retry me");
        queue.mark_failed();

        assert!(queue.failed());
        assert_eq!(queue.pending_rows(), vec![(1, "retry me".to_owned(), true)]);
        assert!(queue.begin().is_none());

        queue.retry();
        let (_, count) = queue.begin().expect("retry should restart retained batch");
        assert_eq!(count, 1);
        queue.finish();
        assert!(queue.is_empty());
        assert!(!queue.failed());
    }

    #[test]
    fn busy_rejection_defers_the_same_batch_without_marking_failure() {
        let mut queue = hermes::PendingTurnQueue::default();
        queue.enqueue("wait for turn".to_owned(), Vec::new());
        let (first_attempt, _) = queue.begin().expect("first attempt should start");
        queue.defer_for_busy_turn();

        assert!(!queue.failed());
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
}
