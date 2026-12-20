//! Typed consumer-boundary projection of Corv's serialized ACP session stream.
//!
//! Provider JSON is interpreted only here. Rendering receives typed data and
//! must treat every provider-supplied string, path, and image source as data.

use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use agent_client_protocol::v1::schema::{
    AvailableCommandInput, CompactionStatus, ContentBlock, EmbeddedResourceResource, PlanUpdateContent,
    SessionConfigKind, SessionConfigOption, SessionConfigSelectOptions, SessionNotification, SessionUpdate,
    ToolCallContent, ToolCallLocation, ToolCallStatus, ToolCallUpdate, ToolKind,
};
use corv::{
    AcpAgentMessagePayload, AcpDispatchPayload, AcpDispatchResponsePayload, DiscussChatTurnRecord,
    DiscussImageAttachment, DiscussSessionId, DiscussStreamEvent,
};
use regex::Regex;
use serde_json::Value;

use super::turn_metrics::{TimingResult, TimingStart, TurnUsage, UsageStore};
use crate::components::markdown::code_block_markdown;
use crate::labels::chat as labels;

const TRANSCRIPT_LIMIT: usize = 256;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum MessagePart {
    Markdown(String),
    Code {
        language: Option<String>,
        source: String,
    },
    Table {
        headers: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    Image {
        mime_type: Option<String>,
        data: Option<String>,
        uri: Option<String>,
    },
    Audio {
        mime_type: Option<String>,
    },
    ResourceLink {
        name: String,
        uri: String,
    },
    Uninterpreted(StructuredPayload),
    Thought(String),
    Plan(Vec<PlanEntry>),
    ToolCall(Box<ToolCall>),
}

/// One part of a turn, shared between copies of the transcript: copying a turn copies pointers,
/// and an untouched part compares equal by pointer without reading its content.
#[derive(Clone, Debug)]
pub(crate) struct SharedPart(Arc<MessagePart>);

impl std::ops::Deref for SharedPart {
    type Target = MessagePart;

    fn deref(&self) -> &MessagePart {
        &self.0
    }
}

impl From<MessagePart> for SharedPart {
    fn from(part: MessagePart) -> Self {
        Self(Arc::new(part))
    }
}

impl PartialEq for SharedPart {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.0 == other.0
    }
}

impl PartialEq<MessagePart> for SharedPart {
    fn eq(&self, other: &MessagePart) -> bool {
        *self.0 == *other
    }
}

/// A stored part that streamed updates can be merged into.
trait PartSlot: From<MessagePart> {
    fn part(&self) -> &MessagePart;
    fn part_mut(&mut self) -> &mut MessagePart;
}

impl PartSlot for MessagePart {
    fn part(&self) -> &MessagePart {
        self
    }

    fn part_mut(&mut self) -> &mut MessagePart {
        self
    }
}

impl PartSlot for SharedPart {
    fn part(&self) -> &MessagePart {
        &self.0
    }

    fn part_mut(&mut self) -> &mut MessagePart {
        Arc::make_mut(&mut self.0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PlanEntry {
    pub content: String,
    pub priority: Option<String>,
    pub status: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ToolCall {
    pub id: Option<String>,
    pub title: Option<String>,
    pub kind: Option<ToolKind>,
    pub status: Option<ToolCallStatus>,
    pub locations: Vec<ToolCallLocation>,
    pub input: Option<StructuredPayload>,
    pub output: Option<StructuredPayload>,
    pub content: Vec<ToolCallContent>,
    locations_present: bool,
    content_present: bool,
}

impl ToolCall {
    /// Whether this tool call launched the subagent in `record`: the provider keys the record by this
    /// call's ID, or the call reports the record's child session.
    pub(crate) fn launched(&self, record: &corv::DiscussSubagentRecord) -> bool {
        self.id.as_deref() == Some(record.capture_id.as_str())
            || record
                .child_session_id
                .as_deref()
                .is_some_and(|child| self.reported_session() == Some(child))
    }

    /// A string field of the call's input, such as the delegated `agent` or its `description`.
    pub(crate) fn input_text(&self, keys: &[&str]) -> Option<&str> {
        let input = &self.input.as_ref()?.0;
        keys.iter()
            .find_map(|key| input.get(*key).and_then(Value::as_str))
            .filter(|text| !text.is_empty())
    }

    /// The child session this call reports in its output metadata, result or input.
    fn reported_session(&self) -> Option<&str> {
        fn session(value: &Value) -> Option<&str> {
            ["sessionID", "sessionId"]
                .iter()
                .find_map(|key| value.get(*key).and_then(Value::as_str))
                .filter(|id| !id.is_empty())
        }
        let output = self.output.as_ref().map(|payload| &payload.0);
        output
            .and_then(|value| value.get("metadata"))
            .and_then(session)
            .or_else(|| {
                output
                    .and_then(|value| value.get("result"))
                    .and_then(session)
            })
            .or_else(|| output.and_then(session))
            .or_else(|| self.input.as_ref().and_then(|payload| session(&payload.0)))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct StructuredPayload(Value);

impl StructuredPayload {
    fn new(value: Value) -> Self {
        Self(value)
    }
    fn is_null(&self) -> bool {
        self.0.is_null()
    }

    pub(crate) fn pretty_json(&self) -> Option<String> {
        serde_json::to_string_pretty(&self.0).ok()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AdvertisedCommand {
    pub name: String,
    pub description: Option<String>,
    pub input_hint: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum TranscriptItem {
    Turn(Turn),
    Boundary(BoundaryReason),
    Metadata(DispatchProjection),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Turn {
    pub identity: TurnIdentity,
    pub speaker: Speaker,
    pub persisted_role: Option<String>,
    pub author: Option<String>,
    pub parts: Vec<SharedPart>,
    pub lifecycle: TurnLifecycle,
    pub has_hidden_structured_content: bool,
    pub unreadable: bool,
    /// Unix ms the turn was persisted or first seen live.
    pub at_ms: Option<i64>,
    /// Unix ms a stop reason arrived for the turn.
    pub ended_at_ms: Option<i64>,
}

/// The same prose selection serves both transcript controls and speech playback.
pub(super) fn speakable_utterances(turn: &Turn) -> Option<Vec<String>> {
    if turn.speaker != Speaker::Assistant || turn.lifecycle != TurnLifecycle::Complete {
        return None;
    }
    let parts: Vec<&str> = turn
        .parts
        .iter()
        .filter_map(|part| match &**part {
            MessagePart::Markdown(text) => Some(text.as_str()),
            _ => None,
        })
        .collect();
    let utterances = hermes::utterances(&parts);
    (!utterances.is_empty()).then_some(utterances)
}

/// Provider problem kinds counted for the session instead of shown in the transcript.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProblemKind {
    UnreadUpdate,
    Unparsed,
}

/// One counted provider problem, grouped by kind and method.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SessionProblem {
    pub kind: ProblemKind,
    pub method: String,
    pub count: u32,
    pub last_at_ms: i64,
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AcknowledgedUserTurn {
    pub(super) session: DiscussSessionId,
    pub(super) generation: u64,
    pub(super) event_offset: u64,
    pub(super) dispatch_id: u64,
    pub(super) text: String,
    pub(super) raw_text: Option<String>,
    /// Images sent with the turn, shown with it as thumbnails.
    pub(super) images: Vec<DiscussImageAttachment>,
    pub(super) audio_types: Vec<String>,
}

impl AcknowledgedUserTurn {
    pub(super) fn from_dispatch_result<E>(
        result: &Result<(), E>,
        session: DiscussSessionId,
        generation: u64,
        event_offset: u64,
        dispatch_id: u64,
        text: &str,
    ) -> Option<Self> {
        result.as_ref().ok()?;
        Some(Self {
            session,
            generation,
            event_offset,
            dispatch_id,
            text: text.to_owned(),
            raw_text: None,
            images: Vec::new(),
            audio_types: Vec::new(),
        })
    }

    pub(super) fn from_voice(
        session: DiscussSessionId,
        generation: u64,
        event_offset: u64,
        dispatch_id: u64,
        mime_type: String,
    ) -> Self {
        Self {
            session,
            generation,
            event_offset,
            dispatch_id,
            text: String::new(),
            raw_text: None,
            images: Vec::new(),
            audio_types: vec![mime_type],
        }
    }

    /// The same turn carrying the images that were sent with it.
    pub(super) fn with_images(mut self, images: Vec<DiscussImageAttachment>) -> Self {
        self.images = images;
        self
    }

    pub(super) fn with_raw_text(mut self, raw_text: String) -> Self {
        self.raw_text = (raw_text != self.text).then_some(raw_text);
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum TurnIdentity {
    Live {
        session: DiscussSessionId,
        generation: u64,
        offset: u64,
    },
    Persisted {
        session: DiscussSessionId,
        position: i64,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ToolIdentity {
    pub turn: TurnIdentity,
    pub part_index: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Speaker {
    User,
    Assistant,
    Metadata,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TurnLifecycle {
    Streaming,
    Complete,
    Stopped(String),
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum BoundaryReason {
    PersistedLiveOverlapUnknown,
    HistoryTruncated { skipped_events: u64 },
    Reconnected { generation: u64 },
    ProjectionLimit { dropped_items: usize },
    ProviderChanged { provider: String },
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum DispatchProjection {
    Parts {
        speaker: Speaker,
        parts: Vec<MessagePart>,
    },
    ConfigOptions(Vec<ConfigOption>),
    Commands(Vec<AdvertisedCommand>),
    SessionTitle(Option<String>),
    CurrentMode(String),
    PlanUpdate {
        id: String,
        part: MessagePart,
    },
    PlanRemoved(String),
    Notice {
        title: String,
        description: Option<String>,
    },
    Compaction {
        id: String,
        running: bool,
        summary: Option<Vec<MessagePart>>,
        error: Option<Option<String>>,
    },
    CompactionChunk {
        id: String,
        part: MessagePart,
    },
    Response(StructuredPayload),
    ResponseError(String),
    Unknown {
        method: String,
    },
    Malformed {
        method: String,
    },
    StopReason(String),
    /// ACP `usage_update`: tokens currently in context out of the window size.
    Usage(ContextUsage),
    /// A subagent lifecycle or inter-session message; Corv's subagent records carry it to the UI.
    SubagentActivity,
}

/// How full the session's context window is, from the provider's latest `usage_update`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ContextUsage {
    pub used: u64,
    pub size: u64,
}

impl ContextUsage {
    /// Share of the window in use, 0–100.
    pub(crate) fn percent(self) -> f32 {
        if self.size == 0 {
            return 0.0;
        }
        (self.used as f64 / self.size as f64 * 100.0).clamp(0.0, 100.0) as f32
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ConfigOption {
    pub id: String,
    pub name: String,
    pub category: String,
    pub value: String,
    pub options: Vec<ConfigValue>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ConfigValue {
    pub value: String,
    pub label: String,
}

/// Decode one actual Corv stream event; non-message events are deliberately omitted.
pub(crate) fn decode_event(event: &DiscussStreamEvent) -> Option<DispatchProjection> {
    let DiscussStreamEvent::AgentMessage { payload, .. } = event else {
        return None;
    };
    Some(match payload {
        AcpAgentMessagePayload::StopReason { stop_reason, .. } => {
            DispatchProjection::StopReason(serde_json::to_value(stop_reason).ok()?.as_str()?.to_owned())
        }
        AcpAgentMessagePayload::Dispatch { dispatch, .. } => decode_dispatch(dispatch),
    })
}

fn decode_dispatch(dispatch: &AcpDispatchPayload) -> DispatchProjection {
    match dispatch {
        AcpDispatchPayload::Request { method, params } | AcpDispatchPayload::Notification { method, params } => {
            decode_method(method, params)
        }
        AcpDispatchPayload::Response { result } => match result {
            AcpDispatchResponsePayload::Ok { value } => {
                DispatchProjection::Response(StructuredPayload::new(value.clone()))
            }
            AcpDispatchResponsePayload::Error { message } => DispatchProjection::ResponseError(message.clone()),
        },
    }
}

/// Provider notifications that report subagents outside `session/update` (OpenCode, Grok Build).
const SUBAGENT_METHODS: [&str; 2] = ["opencode/session/child_update", "x.ai/session_notification"];
const KNOWN_SESSION_UPDATES: &[&str] = &[
    "user_message_chunk",
    "agent_message_chunk",
    "agent_thought_chunk",
    "tool_call",
    "tool_call_update",
    "plan",
    "plan_update",
    "plan_removed",
    "available_commands_update",
    "current_mode_update",
    "config_option_update",
    "session_info_update",
    "usage_update",
    "notice",
    "compaction_update",
    "compaction_summary_chunk",
    "prompt_suggestions_update",
    "cursor_update",
    "subagent_update",
    "session_message",
    "session_message_chunk",
];

fn decode_method(method: &str, params: &Value) -> DispatchProjection {
    let Some(params) = params.as_object() else {
        return DispatchProjection::Malformed {
            method: method.to_owned(),
        };
    };
    match method {
        "session/update" => {
            let raw = Value::Object(params.clone());
            match serde_json::from_value::<SessionNotification>(raw) {
                Ok(notification) => match notification.update {
                    SessionUpdate::UserMessageChunk(chunk) => typed_chunk(chunk.content, Speaker::User, false),
                    SessionUpdate::AgentMessageChunk(chunk) => typed_chunk(chunk.content, Speaker::Assistant, false),
                    SessionUpdate::AgentThoughtChunk(chunk) => typed_chunk(chunk.content, Speaker::Assistant, true),
                    SessionUpdate::ToolCall(call) => tool_projection(call.into()),
                    SessionUpdate::ToolCallUpdate(call) => tool_projection(call),
                    SessionUpdate::Plan(plan) => DispatchProjection::Parts {
                        speaker: Speaker::Metadata,
                        parts: vec![MessagePart::Plan(
                            plan.entries
                                .into_iter()
                                .map(|entry| PlanEntry {
                                    content: entry.content,
                                    priority: wire_string(&entry.priority),
                                    status: wire_string(&entry.status),
                                })
                                .collect(),
                        )],
                    },
                    SessionUpdate::PlanUpdate(update) => match update.plan {
                        PlanUpdateContent::Items(plan) => DispatchProjection::PlanUpdate {
                            id: plan.plan_id.to_string(),
                            part: MessagePart::Plan(plan.entries.into_iter().map(plan_entry).collect()),
                        },
                        PlanUpdateContent::Markdown(plan) => DispatchProjection::PlanUpdate {
                            id: plan.plan_id.to_string(),
                            part: MessagePart::Markdown(plan.content),
                        },
                        _ => malformed_update(),
                    },
                    SessionUpdate::PlanRemoved(update) => DispatchProjection::PlanRemoved(update.plan_id.to_string()),
                    SessionUpdate::Notice(notice) => DispatchProjection::Notice {
                        title: notice.title,
                        description: notice.description,
                    },
                    SessionUpdate::CurrentModeUpdate(update) => {
                        DispatchProjection::CurrentMode(update.current_mode_id.to_string())
                    }
                    SessionUpdate::CompactionUpdate(update) => DispatchProjection::Compaction {
                        id: update.compaction_id.to_string(),
                        running: matches!(update.status, CompactionStatus::InProgress),
                        summary: update.summary.as_opt_ref().map(|value| {
                            value
                                .map(|blocks| {
                                    blocks
                                        .iter()
                                        .cloned()
                                        .map(|block| content_part(block, false))
                                        .collect()
                                })
                                .unwrap_or_default()
                        }),
                        error: update.error.as_opt_ref().map(|value| value.cloned()),
                    },
                    SessionUpdate::CompactionSummaryChunk(update) => DispatchProjection::CompactionChunk {
                        id: update.compaction_id.to_string(),
                        part: content_part(update.content, false),
                    },
                    SessionUpdate::AvailableCommandsUpdate(update) => DispatchProjection::Commands(
                        update
                            .available_commands
                            .into_iter()
                            .map(|command| AdvertisedCommand {
                                name: command.name,
                                description: Some(command.description),
                                input_hint: match command.input {
                                    Some(AvailableCommandInput::Unstructured(input)) => Some(input.hint),
                                    _ => None,
                                },
                            })
                            .collect(),
                    ),
                    SessionUpdate::ConfigOptionUpdate(update) => DispatchProjection::ConfigOptions(
                        update
                            .config_options
                            .into_iter()
                            .filter_map(config_option)
                            .collect(),
                    ),
                    SessionUpdate::SessionInfoUpdate(update) => DispatchProjection::SessionTitle(update.title.take()),
                    SessionUpdate::UsageUpdate(usage) => DispatchProjection::Usage(ContextUsage {
                        used: usage.used,
                        size: usage.size,
                    }),
                    SessionUpdate::SubagentUpdate(_)
                    | SessionUpdate::SessionMessage(_)
                    | SessionUpdate::SessionMessageChunk(_) => DispatchProjection::SubagentActivity,
                    _ => DispatchProjection::Unknown {
                        method: params
                            .get("update")
                            .and_then(|update| update.get("sessionUpdate"))
                            .and_then(Value::as_str)
                            .unwrap_or("session/update")
                            .to_owned(),
                    },
                },
                Err(_) => params
                    .get("update")
                    .and_then(|update| update.get("sessionUpdate"))
                    .and_then(Value::as_str)
                    .filter(|kind| !KNOWN_SESSION_UPDATES.contains(kind))
                    .map(|kind| DispatchProjection::Unknown {
                        method: kind.to_owned(),
                    })
                    .unwrap_or_else(malformed_update),
            }
        }
        _ if SUBAGENT_METHODS.contains(&method.trim_start_matches('_')) => DispatchProjection::SubagentActivity,
        _ => DispatchProjection::Unknown {
            method: method.to_owned(),
        },
    }
}

fn wire_string(value: &impl serde::Serialize) -> Option<String> {
    serde_json::to_value(value)
        .ok()?
        .as_str()
        .map(str::to_owned)
}

fn plan_entry(entry: agent_client_protocol::v1::schema::PlanEntry) -> PlanEntry {
    PlanEntry {
        content: entry.content,
        priority: wire_string(&entry.priority),
        status: wire_string(&entry.status),
    }
}

fn config_option(option: SessionConfigOption) -> Option<ConfigOption> {
    let SessionConfigKind::Select(select) = option.kind else {
        return None;
    };
    let values = match select.options {
        SessionConfigSelectOptions::Ungrouped(values) => values,
        SessionConfigSelectOptions::Grouped(groups) => groups.into_iter().flat_map(|group| group.options).collect(),
        _ => Vec::new(),
    };
    Some(ConfigOption {
        id: option.id.to_string(),
        name: option.name,
        category: option
            .category
            .as_ref()
            .and_then(wire_string)
            .unwrap_or_default(),
        value: select.current_value.to_string(),
        options: values
            .into_iter()
            .map(|value| ConfigValue {
                value: value.value.to_string(),
                label: value.name,
            })
            .collect(),
    })
}

fn tool_projection(update: ToolCallUpdate) -> DispatchProjection {
    DispatchProjection::Parts {
        speaker: Speaker::Assistant,
        parts: vec![MessagePart::ToolCall(Box::new(tool_from_update(update)))],
    }
}

fn tool_from_update(update: ToolCallUpdate) -> ToolCall {
    let fields = update.fields;
    ToolCall {
        id: Some(update.tool_call_id.to_string()),
        title: fields.title,
        kind: fields.kind,
        status: fields.status,
        locations_present: fields.locations.is_some(),
        locations: fields.locations.unwrap_or_default(),
        input: fields.raw_input.map(StructuredPayload::new),
        output: fields.raw_output.map(StructuredPayload::new),
        content_present: fields.content.is_some(),
        content: fields.content.unwrap_or_default(),
    }
}

fn typed_chunk(content: ContentBlock, speaker: Speaker, thought: bool) -> DispatchProjection {
    DispatchProjection::Parts {
        speaker,
        parts: vec![content_part(content, thought)],
    }
}

fn content_part(content: ContentBlock, thought: bool) -> MessagePart {
    match content {
        ContentBlock::Text(text) if thought => MessagePart::Thought(text.text),
        ContentBlock::Text(text) => MessagePart::Markdown(text.text),
        ContentBlock::Image(image) => MessagePart::Image {
            mime_type: Some(image.mime_type),
            data: Some(image.data),
            uri: image.uri,
        },
        ContentBlock::Audio(audio) => MessagePart::Audio {
            mime_type: Some(audio.mime_type),
        },
        ContentBlock::ResourceLink(link) => MessagePart::ResourceLink {
            name: link.name,
            uri: link.uri,
        },
        ContentBlock::Resource(resource) => match resource.resource {
            EmbeddedResourceResource::TextResourceContents(text) => MessagePart::Code {
                language: None,
                source: text.text,
            },
            EmbeddedResourceResource::BlobResourceContents(blob) => MessagePart::ResourceLink {
                name: String::new(),
                uri: blob.uri,
            },
            _ => MessagePart::Uninterpreted(StructuredPayload::new(Value::Null)),
        },
        other => MessagePart::Uninterpreted(StructuredPayload::new(
            serde_json::to_value(other).unwrap_or(Value::Null),
        )),
    }
}

fn malformed_update() -> DispatchProjection {
    DispatchProjection::Malformed {
        method: "session/update".to_owned(),
    }
}

/// Retains live events by their actual snapshot offset; identical payloads are not deduplicated.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct TranscriptProjection {
    session: Option<DiscussSessionId>,
    generation: Option<u64>,
    next_offset: u64,
    items: VecDeque<TranscriptItem>,
    persisted: HashMap<(DiscussSessionId, i64), Turn>,
    has_live: bool,
    pending_echoes: VecDeque<(u64, u64, String)>,
    problems: Vec<SessionProblem>,
    context: Option<ContextUsage>,
    current_mode: Option<String>,
    usage: UsageStore,
    timings: Vec<TimingResult>,
    starts: Vec<TimingStart>,
    dispatch_users: HashMap<(u64, u64), TurnIdentity>,
    raw_user_turns: VecDeque<(TurnIdentity, String)>,
    /// Everything shown before the latest provider change, ending with its divider.
    earlier: VecDeque<TranscriptItem>,
}

impl TranscriptProjection {
    /// Keep what is shown as earlier messages under a provider-change divider; the fresh provider
    /// session's history follows it.
    pub(crate) fn mark_provider_changed(&mut self, provider: String) {
        let mut earlier = std::mem::take(&mut self.items);
        earlier.push_back(TranscriptItem::Boundary(BoundaryReason::ProviderChanged { provider }));
        trim_items(&mut earlier);
        self.items = earlier.clone();
        self.earlier = earlier;
        if let Some(session) = self.session {
            self.persisted.retain(|(owner, _), _| *owner != session);
        }
        self.generation = None;
        self.next_offset = 0;
        self.has_live = false;
        self.pending_echoes.clear();
        self.problems.clear();
        self.current_mode = None;
        self.starts.clear();
        self.dispatch_users.clear();
    }

    pub(super) fn record_start(&mut self, start: TimingStart) {
        if self.session == Some(start.session) && self.generation == Some(start.generation) {
            self.starts.push(start);
        }
    }

    pub(super) fn discard_start(&mut self, generation: u64, dispatch_id: u64) {
        self.starts
            .retain(|start| start.generation != generation || start.dispatch_id != dispatch_id);
    }

    pub(crate) fn turn_start(&self, identity: &TurnIdentity) -> Option<Instant> {
        let TurnIdentity::Live {
            session, generation, ..
        } = identity
        else {
            return None;
        };
        let index = self
            .items
            .iter()
            .position(|item| matches!(item, TranscriptItem::Turn(turn) if turn.identity == *identity))?;
        let previous = self
            .items
            .iter()
            .take(index)
            .rev()
            .find_map(|item| match item {
                TranscriptItem::Turn(turn) if turn.speaker == Speaker::User => Some(&turn.identity),
                _ => None,
            })?;
        self.starts
            .iter()
            .find(|start| {
                start.session == *session
                    && start.generation == *generation
                    && self
                        .dispatch_users
                        .get(&(start.generation, start.dispatch_id))
                        == Some(previous)
            })
            .map(|start| start.start)
    }

    /// Record the composer's immutable result; no live timing observation occurs here.
    pub(super) fn record_timing(&mut self, timing: TimingResult) {
        if !self.timings.iter().any(|entry| {
            entry.session == timing.session
                && entry.generation == timing.generation
                && entry.dispatch_id == timing.dispatch_id
        }) {
            self.timings.push(timing);
        }
    }

    pub(crate) fn turn_usage(&self, identity: &TurnIdentity) -> Option<&TurnUsage> {
        self.usage.for_identity(identity)
    }

    pub(crate) fn turn_ttft(&self, identity: &TurnIdentity) -> Option<Duration> {
        let TurnIdentity::Live {
            session,
            generation,
            offset,
        } = identity
        else {
            return None;
        };
        let index = self
            .items
            .iter()
            .position(|item| matches!(item, TranscriptItem::Turn(turn) if turn.identity == *identity))?;
        let previous = self
            .items
            .iter()
            .take(index)
            .rev()
            .find_map(|item| match item {
                TranscriptItem::Turn(turn) if turn.speaker == Speaker::User => Some(&turn.identity),
                _ => None,
            })?;
        self.timings
            .iter()
            .find(|timing| {
                timing.session == *session
                    && timing.generation == *generation
                    && timing.event_offset <= *offset
                    && self
                        .dispatch_users
                        .get(&(timing.generation, timing.dispatch_id))
                        == Some(previous)
            })
            .map(|timing| timing.ttft)
    }
    /// The reply's Markdown for the Copy button, built only when it is pressed.
    pub(crate) fn turn_markdown(&self, identity: &TurnIdentity) -> Option<String> {
        self.items.iter().find_map(|item| match item {
            TranscriptItem::Turn(turn) if turn.identity == *identity => Some(assistant_markdown(turn)),
            _ => None,
        })
    }

    pub(crate) fn turn_utterances(&self, identity: &TurnIdentity) -> Option<Vec<String>> {
        if turn_session(identity) != self.session? {
            return None;
        }
        if let TurnIdentity::Live { generation, .. } = identity
            && Some(*generation) != self.generation
        {
            return None;
        }
        self.items.iter().find_map(|item| match item {
            TranscriptItem::Turn(turn) if turn.identity == *identity => speakable_utterances(turn),
            _ => None,
        })
    }

    pub(crate) fn latest_speakable_turn(&self) -> Option<TurnIdentity> {
        self.items.iter().rev().find_map(|item| match item {
            TranscriptItem::Turn(turn) if self.turn_utterances(&turn.identity).is_some() => Some(turn.identity.clone()),
            _ => None,
        })
    }

    pub(crate) fn items(&self) -> &VecDeque<TranscriptItem> {
        &self.items
    }

    /// The user's recent drafts, newest first, without dispatch-only text on live sends.
    pub(super) fn recall_history(&self) -> Vec<String> {
        self.items
            .iter()
            .rev()
            .filter_map(|item| {
                let TranscriptItem::Turn(turn) = item else { return None };
                if turn.speaker != Speaker::User {
                    return None;
                }
                self.raw_user_turns
                    .iter()
                    .rev()
                    .find(|(id, _)| id == &turn.identity)
                    .map(|(_, raw)| raw.clone())
                    .or_else(|| turn_plain_text(turn))
                    .filter(|text| !text.is_empty())
            })
            .collect()
    }

    /// The latest context-window usage the provider reported for this session.
    pub(crate) fn context_usage(&self) -> Option<ContextUsage> {
        self.context
    }

    /// Latest mode reported by the provider for this session.
    pub(crate) fn current_mode(&self) -> Option<&str> {
        self.current_mode.as_deref()
    }

    pub(crate) fn problems(&self) -> &[SessionProblem] {
        &self.problems
    }

    fn record_problem(&mut self, kind: ProblemKind, method: String) {
        let at = now_ms();
        if let Some(problem) = self
            .problems
            .iter_mut()
            .find(|problem| problem.kind == kind && problem.method == method)
        {
            problem.count = problem.count.saturating_add(1);
            problem.last_at_ms = at;
        } else {
            self.problems.push(SessionProblem {
                kind,
                method,
                count: 1,
                last_at_ms: at,
            });
        }
    }

    /// Plain text of the user turn closest before `identity`, for resending after a failure.
    pub(crate) fn user_text_before(&self, identity: &TurnIdentity) -> Option<String> {
        let index = self
            .items
            .iter()
            .position(|item| matches!(item, TranscriptItem::Turn(turn) if turn.identity == *identity))?;
        self.items
            .iter()
            .take(index)
            .rev()
            .find_map(|item| match item {
                TranscriptItem::Turn(turn) if turn.speaker == Speaker::User => turn_plain_text(turn),
                _ => None,
            })
    }

    /// The identity of the tool call that launched this subagent.
    pub(crate) fn tool_identity(&self, record: &corv::DiscussSubagentRecord) -> Option<ToolIdentity> {
        self.items.iter().find_map(|item| {
            let TranscriptItem::Turn(turn) = item else {
                return None;
            };
            turn.parts
                .iter()
                .enumerate()
                .find_map(|(part_index, part)| match &**part {
                    MessagePart::ToolCall(tool) if tool.launched(record) => Some(ToolIdentity {
                        turn: turn.identity.clone(),
                        part_index,
                    }),
                    _ => None,
                })
        })
    }

    pub(crate) fn tool_call(&self, identity: &ToolIdentity) -> Option<&ToolCall> {
        self.items.iter().find_map(|item| {
            let TranscriptItem::Turn(turn) = item else {
                return None;
            };
            if turn.identity != identity.turn {
                return None;
            }
            match turn.parts.get(identity.part_index).map(|part| &**part) {
                Some(MessagePart::ToolCall(tool)) => Some(tool.as_ref()),
                _ => None,
            }
        })
    }

    /// Adds only a successfully acknowledged send, anchored to its dispatch epoch and cursor.
    pub(super) fn acknowledge_outgoing(&mut self, acknowledged: AcknowledgedUserTurn) {
        self.select_session(acknowledged.session);
        if self.generation != Some(acknowledged.generation) {
            return;
        }
        let existing_echo = self.items.iter().any(|item| {
            matches!(item, TranscriptItem::Turn(turn)
                if turn.speaker == Speaker::User
                    && turn.identity == (TurnIdentity::Live {
                        session: acknowledged.session,
                        generation: acknowledged.generation,
                        offset: acknowledged.event_offset,
                    })
                    && (turn_plain_text(turn).as_deref() == Some(acknowledged.text.as_str())
                        || (acknowledged.text.is_empty() && !acknowledged.audio_types.is_empty()
                            && turn.parts.iter().filter_map(|part| match &**part {
                                MessagePart::Audio { mime_type: Some(mime_type) } => Some(mime_type),
                                _ => None,
                            }).eq(acknowledged.audio_types.iter()))))
        });
        if let Some(raw_text) = acknowledged.raw_text {
            self.raw_user_turns.push_back((
                TurnIdentity::Live {
                    session: acknowledged.session,
                    generation: acknowledged.generation,
                    offset: if existing_echo {
                        acknowledged.event_offset
                    } else {
                        u64::MAX.saturating_sub(acknowledged.dispatch_id)
                    },
                },
                raw_text,
            ));
            if self.raw_user_turns.len() > TRANSCRIPT_LIMIT {
                self.raw_user_turns.pop_front();
            }
        }
        if existing_echo {
            self.dispatch_users.insert(
                (acknowledged.generation, acknowledged.dispatch_id),
                TurnIdentity::Live {
                    session: acknowledged.session,
                    generation: acknowledged.generation,
                    offset: acknowledged.event_offset,
                },
            );
            return;
        }
        self.dispatch_users.insert(
            (acknowledged.generation, acknowledged.dispatch_id),
            TurnIdentity::Live {
                session: acknowledged.session,
                generation: acknowledged.generation,
                offset: u64::MAX.saturating_sub(acknowledged.dispatch_id),
            },
        );
        if !self.has_live && !self.persisted.is_empty() {
            self.push(TranscriptItem::Boundary(BoundaryReason::PersistedLiveOverlapUnknown));
        }
        self.has_live = true;
        if self.next_offset <= acknowledged.event_offset {
            self.pending_echoes.push_back((
                acknowledged.generation,
                acknowledged.event_offset,
                acknowledged.text.clone(),
            ));
            while self.pending_echoes.len() > TRANSCRIPT_LIMIT {
                let _ = self.pending_echoes.pop_front();
            }
        }
        let acknowledged_turn = TranscriptItem::Turn(Turn {
            identity: TurnIdentity::Live {
                session: acknowledged.session,
                generation: acknowledged.generation,
                offset: u64::MAX.saturating_sub(acknowledged.dispatch_id),
            },
            speaker: Speaker::User,
            persisted_role: None,
            author: None,
            parts: Some(acknowledged.text)
                .filter(|text| !text.is_empty())
                .map(MessagePart::Markdown)
                .into_iter()
                .chain(
                    acknowledged
                        .images
                        .into_iter()
                        .map(|image| MessagePart::Image {
                            mime_type: Some(image.mime_type),
                            data: Some(image.data),
                            uri: None,
                        }),
                )
                .chain(
                    acknowledged
                        .audio_types
                        .into_iter()
                        .map(|mime_type| MessagePart::Audio {
                            mime_type: Some(mime_type),
                        }),
                )
                .map(SharedPart::from)
                .collect(),
            lifecycle: TurnLifecycle::Complete,
            has_hidden_structured_content: false,
            unreadable: false,
            at_ms: Some(now_ms()),
            ended_at_ms: None,
        });
        let insertion = self.items.iter().position(|item| {
            matches!(item, TranscriptItem::Turn(Turn {
                identity: TurnIdentity::Live { generation, offset, .. },
                ..
            }) if *generation == acknowledged.generation
                && *offset >= acknowledged.event_offset
                && *offset < self.next_offset)
        });
        if let Some(index) = insertion {
            self.items.insert(index, acknowledged_turn);
            trim_items(&mut self.items);
        } else {
            self.push(acknowledged_turn);
        }
    }

    /// Consume a snapshot suffix using the explicit bridge epoch and event offset.
    pub(crate) fn consume_snapshot<'a>(
        &mut self,
        session: DiscussSessionId,
        generation: u64,
        offset: u64,
        epoch_start_offset: u64,
        events: impl IntoIterator<Item = &'a Arc<DiscussStreamEvent>>,
    ) {
        self.select_session(session);
        if self.generation != Some(generation) {
            self.starts.clear();
            let after_provider_change = matches!(
                self.items.back(),
                Some(TranscriptItem::Boundary(BoundaryReason::ProviderChanged { .. }))
            );
            if (self.generation.is_some() || epoch_start_offset > 0) && !after_provider_change {
                self.push(TranscriptItem::Boundary(BoundaryReason::Reconnected { generation }));
            }
            self.next_offset = epoch_start_offset;
            self.generation = Some(generation);
            self.has_live = false;
        }
        let consumed = usize::try_from(self.next_offset.saturating_sub(offset)).unwrap_or(usize::MAX);
        for (index, event) in events.into_iter().enumerate().skip(consumed) {
            let event_offset = offset.saturating_add(index as u64);
            if event_offset > self.next_offset {
                self.push(TranscriptItem::Boundary(BoundaryReason::HistoryTruncated {
                    skipped_events: event_offset - self.next_offset,
                }));
            }
            self.project_event(session, generation, event_offset, event);
            self.next_offset = event_offset.saturating_add(1);
        }
    }

    /// Replace persisted turns by their authoritative `(session, position)` keys.
    /// Records are decoded before they get here, off the window's thread.
    pub(crate) fn apply_persisted(&mut self, session: DiscussSessionId, turns: Vec<PersistedTurn>) {
        self.select_session(session);
        for persisted in turns {
            let PersistedTurn { position, turn, usage } = persisted;
            if turn_session(&turn.identity) != session {
                continue;
            }
            self.bind_persisted_usage(session, usage.as_ref(), &turn.identity);
            self.persisted.insert((session, position), turn);
        }
        self.trim_persisted();
        self.rebuild_items();
    }

    /// Adds an earlier page of saved history above what is shown. A record already held in part
    /// gains the page's entries in front of its own. Returns each such turn with how far its
    /// existing parts moved, so remembered tool rows can follow them.
    pub(crate) fn prepend_persisted(
        &mut self,
        session: DiscussSessionId,
        turns: Vec<PersistedTurn>,
    ) -> Vec<(TurnIdentity, usize)> {
        self.select_session(session);
        let mut moved = Vec::new();
        for persisted in turns {
            let PersistedTurn {
                position,
                mut turn,
                usage,
            } = persisted;
            if turn_session(&turn.identity) != session {
                continue;
            }
            self.bind_persisted_usage(session, usage.as_ref(), &turn.identity);
            let Some(held) = self.persisted.get_mut(&(session, position)) else {
                self.persisted.insert((session, position), turn);
                continue;
            };
            let held_len = held.parts.len();
            let mut later = held.parts.iter();
            // Text cut by the page boundary is one piece of Markdown again.
            let joined = match (
                turn.parts.last_mut().map(PartSlot::part_mut),
                held.parts.first().map(PartSlot::part),
            ) {
                (Some(MessagePart::Markdown(before)), Some(MessagePart::Markdown(after)))
                | (Some(MessagePart::Thought(before)), Some(MessagePart::Thought(after))) => {
                    before.push_str(after);
                    true
                }
                _ => false,
            };
            if joined {
                later.next();
            }
            turn.parts.extend(later.cloned());
            moved.push((turn.identity.clone(), turn.parts.len() - held_len));
            held.parts = turn.parts;
        }
        self.trim_persisted();
        self.rebuild_items();
        moved
    }

    fn bind_persisted_usage(
        &mut self,
        session: DiscussSessionId,
        usage: Option<&corv::DiscussTurnUsage>,
        identity: &TurnIdentity,
    ) {
        if let Some(usage) = usage {
            self.usage.record(session, usage);
            self.usage
                .bind(session, usage.turn_ordinal, identity.clone());
        }
    }

    fn trim_persisted(&mut self) {
        while self.persisted.len() > TRANSCRIPT_LIMIT {
            let oldest = self
                .persisted
                .iter()
                .min_by_key(|((_, position), _)| *position)
                .map(|(key, _)| *key);
            if let Some(oldest) = oldest {
                self.persisted.remove(&oldest);
            } else {
                break;
            }
        }
    }

    /// The lowest saved position shown; above zero means Corv no longer holds the chat's start.
    pub(crate) fn oldest_persisted_position(&self) -> Option<i64> {
        self.persisted.keys().map(|(_, position)| *position).min()
    }

    fn project_event(&mut self, session: DiscussSessionId, generation: u64, offset: u64, event: &DiscussStreamEvent) {
        // A failed worker ends its turn without a stop reason; say why instead of spinning on.
        if let DiscussStreamEvent::SessionFailed {
            discuss_session_id,
            error,
            ..
        } = event
            && *discuss_session_id == session
        {
            self.push(TranscriptItem::Metadata(DispatchProjection::Notice {
                title: labels::TURN_STOPPED_WITH_ERROR.to_owned(),
                description: Some(error.to_string()),
            }));
            return;
        }
        if !matches!(event, DiscussStreamEvent::AgentMessage { discuss_session_id, .. } if *discuss_session_id == session)
        {
            return;
        }
        // The composer already draws this turn from the same acceptance, with its images.
        if hermes::is_accepted_turn(event) {
            return;
        }
        let Some(decoded) = decode_event(event) else {
            return;
        };
        let (turn_usage, author) = match event {
            DiscussStreamEvent::AgentMessage {
                turn_usage,
                turn_author,
                ..
            } => (turn_usage.as_ref(), turn_author.as_deref()),
            _ => (None, None),
        };
        if let Some(usage) = turn_usage {
            self.usage.record(session, usage);
        }
        if !self.has_live && !self.persisted.is_empty() {
            self.push(TranscriptItem::Boundary(BoundaryReason::PersistedLiveOverlapUnknown));
        }
        self.has_live = true;
        match decoded {
            DispatchProjection::Parts { speaker, parts } => {
                if speaker == Speaker::Metadata {
                    self.items.retain(|item| !matches!(item, TranscriptItem::Metadata(DispatchProjection::Parts { speaker: Speaker::Metadata, parts }) if parts.iter().any(|part| matches!(part, MessagePart::Plan(_)))));
                    self.push(TranscriptItem::Metadata(DispatchProjection::Parts { speaker, parts }));
                    return;
                }
                if speaker == Speaker::User
                    && let Some(text) = parts_plain_text(&parts)
                    && let Some(index) =
                        self.pending_echoes
                            .iter()
                            .position(|(expected_generation, expected_offset, expected_text)| {
                                *expected_generation == generation
                                    && *expected_offset == offset
                                    && *expected_text == text
                            })
                {
                    let _ = self.pending_echoes.remove(index);
                    self.has_live = true;
                    return;
                }
                if speaker == Speaker::User && parts.iter().any(|part| matches!(part, MessagePart::Audio { .. }))
                    && let Some(index) = self.pending_echoes.iter().position(|(epoch, cursor, text)|
                        *epoch == generation && *cursor == offset && text.is_empty())
                {
                    let _ = self.pending_echoes.remove(index);
                    return;
                }
                self.append_turn_parts(session, generation, offset, speaker, parts, author);
            }
            DispatchProjection::StopReason(reason) => {
                let lifecycle = turn_lifecycle_for_stop(&reason);
                let last_assistant = self.items.iter_mut().rev().find_map(|item| match item {
                    TranscriptItem::Turn(turn) if turn.speaker == Speaker::Assistant
                        && matches!(&turn.identity, TurnIdentity::Live { session: owner, generation: epoch, .. } if *owner == session && *epoch == generation) => Some(turn),
                    _ => None,
                });
                if let Some(turn) = last_assistant {
                    if turn.author.is_none() {
                        turn.author = author.map(str::to_owned);
                    }
                    turn.lifecycle = lifecycle;
                    turn.ended_at_ms = Some(now_ms());
                } else {
                    self.push(TranscriptItem::Turn(Turn {
                        identity: TurnIdentity::Live {
                            session,
                            generation,
                            offset,
                        },
                        speaker: Speaker::Assistant,
                        persisted_role: None,
                        author: author.map(str::to_owned),
                        parts: Vec::new(),
                        lifecycle,
                        has_hidden_structured_content: false,
                        unreadable: false,
                        at_ms: Some(now_ms()),
                        ended_at_ms: Some(now_ms()),
                    }));
                }
                if let Some(turn) = self.items.iter_mut().rev().find_map(|item| match item {
                    TranscriptItem::Turn(turn) if turn.speaker == Speaker::User
                        && turn.lifecycle == TurnLifecycle::Streaming
                        && matches!(&turn.identity, TurnIdentity::Live { session: owner, generation: epoch, .. } if *owner == session && *epoch == generation) => Some(turn),
                    _ => None,
                }) {
                    turn.lifecycle = TurnLifecycle::Complete;
                }
                if let Some(usage) = turn_usage
                    && let Some(identity) = self.items.iter().rev().find_map(|item| match item {
                        TranscriptItem::Turn(turn) if turn.speaker == Speaker::Assistant && matches!(&turn.identity, TurnIdentity::Live { session: owner, generation: epoch, .. } if *owner == session && *epoch == generation) => Some(turn.identity.clone()),
                        _ => None,
                    })
                {
                    self.usage.bind(session, usage.turn_ordinal, identity);
                }
            }
            DispatchProjection::Usage(usage) => self.context = Some(usage),
            DispatchProjection::CurrentMode(mode) => self.current_mode = Some(mode),
            DispatchProjection::PlanUpdate { id, part } => {
                if let Some(TranscriptItem::Metadata(DispatchProjection::PlanUpdate { part: current, .. })) = self.items.iter_mut().find(|item| matches!(item, TranscriptItem::Metadata(DispatchProjection::PlanUpdate { id: existing, .. }) if *existing == id)) {
                    *current = part;
                } else {
                    self.push(TranscriptItem::Metadata(DispatchProjection::PlanUpdate { id, part }));
                }
            }
            DispatchProjection::PlanRemoved(id) => self.items.retain(|item| !matches!(item, TranscriptItem::Metadata(DispatchProjection::PlanUpdate { id: existing, .. }) if *existing == id)),
            DispatchProjection::Compaction { id, running, summary, error } => {
                if let Some(TranscriptItem::Metadata(DispatchProjection::Compaction { running: active, summary: stored, error: stored_error, .. })) = self.items.iter_mut().find(|item| matches!(item, TranscriptItem::Metadata(DispatchProjection::Compaction { id: existing, .. }) if *existing == id)) {
                    *active = running;
                    if summary.is_some() { *stored = summary; }
                    if error.is_some() { *stored_error = error; }
                } else {
                    self.push(TranscriptItem::Metadata(DispatchProjection::Compaction { id, running, summary, error }));
                }
            }
            DispatchProjection::CompactionChunk { id, part } => {
                if let Some(TranscriptItem::Metadata(DispatchProjection::Compaction { summary, .. })) = self.items.iter_mut().find(|item| matches!(item, TranscriptItem::Metadata(DispatchProjection::Compaction { id: existing, .. }) if *existing == id)) {
                    append_part(summary.get_or_insert_with(Vec::new), part);
                } else {
                    self.push(TranscriptItem::Metadata(DispatchProjection::Compaction { id, running: true, summary: Some(vec![part]), error: None }));
                }
            }
            notice @ DispatchProjection::Notice { .. } => self.push(TranscriptItem::Metadata(notice)),
            DispatchProjection::Unknown { method } => self.record_problem(ProblemKind::UnreadUpdate, method),
            DispatchProjection::Malformed { method } => self.record_problem(ProblemKind::Unparsed, method),
            DispatchProjection::ConfigOptions(_)
            | DispatchProjection::SessionTitle(_)
            | DispatchProjection::Response(_)
            | DispatchProjection::SubagentActivity => {}
            projection @ (DispatchProjection::Commands(_) | DispatchProjection::ResponseError(_)) => {
                self.push(TranscriptItem::Metadata(projection));
            }
        }
    }

    fn append_turn_parts(
        &mut self,
        session: DiscussSessionId,
        generation: u64,
        offset: u64,
        speaker: Speaker,
        parts: Vec<MessagePart>,
        author: Option<&str>,
    ) {
        // Only the newest turn may continue: once another speaker's turn follows a still-streaming turn (a
        // message sent while background work kept the agent's turn open), new text starts below it.
        let live = |turn: &Turn| matches!(&turn.identity, TurnIdentity::Live { session: owner, generation: epoch, .. } if *owner == session && *epoch == generation);
        let turn = self.items.iter_mut().rev().find_map(|item| match item {
            TranscriptItem::Turn(turn) => Some(turn),
            _ => None,
        });
        let continues = turn
            .as_ref()
            .is_some_and(|turn| turn.speaker == speaker && turn.lifecycle == TurnLifecycle::Streaming && live(turn));
        if let Some(turn) = turn.filter(|_| continues) {
            if turn.speaker == Speaker::Assistant && turn.author.is_none() {
                turn.author = author.map(str::to_owned);
            }
            for part in parts {
                append_part(&mut turn.parts, part);
            }
        } else {
            // An earlier turn of this speaker left streaming above the new one ends where it stopped.
            for item in &mut self.items {
                if let TranscriptItem::Turn(turn) = item
                    && turn.speaker == speaker
                    && turn.lifecycle == TurnLifecycle::Streaming
                    && live(turn)
                {
                    turn.lifecycle = TurnLifecycle::Complete;
                }
            }
            self.push(TranscriptItem::Turn(Turn {
                identity: TurnIdentity::Live {
                    session,
                    generation,
                    offset,
                },
                speaker,
                persisted_role: None,
                author: (speaker == Speaker::Assistant)
                    .then_some(author)
                    .flatten()
                    .map(str::to_owned),
                parts: parts.into_iter().map(SharedPart::from).collect(),
                lifecycle: TurnLifecycle::Streaming,
                has_hidden_structured_content: false,
                unreadable: false,
                at_ms: Some(now_ms()),
                ended_at_ms: None,
            }));
        }
    }

    fn push(&mut self, item: TranscriptItem) {
        self.items.push_back(item);
        trim_items(&mut self.items);
    }

    fn rebuild_items(&mut self) {
        let Some(session) = self.session else {
            return;
        };
        let dropped_before = match self.items.front() {
            Some(TranscriptItem::Boundary(BoundaryReason::ProjectionLimit { dropped_items })) => *dropped_items,
            _ => 0,
        };
        let mut persisted: Vec<_> = self
            .persisted
            .iter()
            .filter_map(|(key, turn)| (key.0 == session).then_some((key, turn)))
            .collect();
        persisted.sort_by_key(|((_, position), _)| *position);
        let has_persisted = !persisted.is_empty();
        let mut rebuilt: VecDeque<_> = self
            .earlier
            .iter()
            .cloned()
            .chain(
                persisted
                    .into_iter()
                    .map(|(_, turn)| TranscriptItem::Turn(turn.clone())),
            )
            .collect();
        let live_start = self
            .items
            .iter()
            .rposition(|item| matches!(item, TranscriptItem::Boundary(BoundaryReason::ProviderChanged { .. })))
            .map_or(0, |index| index + 1);
        if dropped_before > 0 && self.earlier.is_empty() {
            rebuilt.push_front(TranscriptItem::Boundary(BoundaryReason::ProjectionLimit {
                dropped_items: dropped_before,
            }));
        }
        if self.has_live {
            if has_persisted {
                rebuilt.push_back(TranscriptItem::Boundary(BoundaryReason::PersistedLiveOverlapUnknown));
            }
            rebuilt.extend(
                self.items
                    .iter()
                    .skip(live_start)
                    .filter(|item| {
                        matches!(
                            item,
                            TranscriptItem::Turn(Turn {
                                identity: TurnIdentity::Live { .. },
                                ..
                            }) | TranscriptItem::Boundary(
                                BoundaryReason::Reconnected { .. } | BoundaryReason::HistoryTruncated { .. }
                            ) | TranscriptItem::Metadata(_)
                        )
                    })
                    .cloned(),
            );
        }
        trim_items(&mut rebuilt);
        self.items = rebuilt;
    }

    fn select_session(&mut self, session: DiscussSessionId) {
        if self.session != Some(session) {
            self.session = Some(session);
            self.generation = None;
            self.next_offset = 0;
            self.has_live = false;
            self.items.clear();
            self.earlier.clear();
            self.pending_echoes.clear();
            self.problems.clear();
            self.context = None;
            self.current_mode = None;
            self.usage = UsageStore::default();
            self.timings.clear();
            self.starts.clear();
            self.dispatch_users.clear();
        }
    }
}

fn parts_plain_text<P: PartSlot>(parts: &[P]) -> Option<String> {
    let mut text = String::new();
    for part in parts {
        let MessagePart::Markdown(chunk) = part.part() else {
            return None;
        };
        text.push_str(chunk);
    }
    Some(text)
}

pub(crate) fn turn_plain_text(turn: &Turn) -> Option<String> {
    parts_plain_text(&turn.parts)
}

fn trim_items(items: &mut VecDeque<TranscriptItem>) {
    if items.len() <= TRANSCRIPT_LIMIT {
        return;
    }
    let mut dropped_items = match items.front() {
        Some(TranscriptItem::Boundary(BoundaryReason::ProjectionLimit { dropped_items })) => *dropped_items,
        _ => 0,
    };
    if dropped_items > 0 {
        items.pop_front();
    }
    while items.len() > TRANSCRIPT_LIMIT - 1 {
        items.pop_front();
        dropped_items += 1;
    }
    items.push_front(TranscriptItem::Boundary(BoundaryReason::ProjectionLimit {
        dropped_items,
    }));
}

fn turn_lifecycle_for_stop(reason: &str) -> TurnLifecycle {
    match reason {
        "cancelled" => TurnLifecycle::Stopped(reason.to_owned()),
        "refusal" => TurnLifecycle::Failed(reason.to_owned()),
        _ => TurnLifecycle::Complete,
    }
}

fn append_part<P: PartSlot>(parts: &mut Vec<P>, update: MessagePart) {
    match update {
        MessagePart::Markdown(text) if matches!(parts.last().map(PartSlot::part), Some(MessagePart::Markdown(_))) => {
            if let Some(MessagePart::Markdown(current)) = parts.last_mut().map(PartSlot::part_mut) {
                current.push_str(&text);
            }
        }
        MessagePart::Thought(text) if matches!(parts.last().map(PartSlot::part), Some(MessagePart::Thought(_))) => {
            if let Some(MessagePart::Thought(current)) = parts.last_mut().map(PartSlot::part_mut) {
                current.push_str(&text);
            }
        }
        MessagePart::ToolCall(update) => {
            let update = *update;
            let existing = parts.iter_mut().find(|part| {
                matches!(part.part(), MessagePart::ToolCall(existing) if existing.id.is_some() && existing.id == update.id)
            });
            match existing.map(PartSlot::part_mut) {
                Some(MessagePart::ToolCall(existing)) => merge_tool_call(existing.as_mut(), update),
                _ => parts.push(MessagePart::ToolCall(Box::new(update)).into()),
            }
        }
        other => parts.push(other.into()),
    }
}

fn merge_tool_call(existing: &mut ToolCall, update: ToolCall) {
    if update.title.is_some() {
        existing.title = update.title;
    }
    if update.kind.is_some() {
        existing.kind = update.kind;
    }
    if update.status.is_some() {
        existing.status = update.status;
    }
    if update.input.as_ref().is_some_and(|value| !value.is_null()) {
        existing.input = update.input;
    }
    if update.output.as_ref().is_some_and(|value| !value.is_null()) {
        existing.output = update.output;
    }
    if update.locations_present {
        existing.locations = update.locations;
    }
    if update.content_present {
        existing.content = update.content;
    }
}

/// One saved record decoded for the transcript.
pub(crate) struct PersistedTurn {
    position: i64,
    turn: Turn,
    usage: Option<corv::DiscussTurnUsage>,
}

/// Decodes saved records; safe to run off the window's thread, where large records would stall it.
pub(crate) fn decode_persisted(records: &[DiscussChatTurnRecord]) -> Vec<PersistedTurn> {
    records.iter().map(persisted_turn).collect()
}

fn turn_session(identity: &TurnIdentity) -> DiscussSessionId {
    match identity {
        TurnIdentity::Persisted { session, .. } | TurnIdentity::Live { session, .. } => *session,
    }
}

fn persisted_turn(record: &DiscussChatTurnRecord) -> PersistedTurn {
    let speaker = match record.role.as_str() {
        "user" => Speaker::User,
        "assistant" => Speaker::Assistant,
        _ => Speaker::Metadata,
    };
    let decoded = serde_json::from_str::<Value>(&record.content_json).ok();
    let lifecycle = decoded
        .as_ref()
        .and_then(|value| value.get("stopReason"))
        .and_then(Value::as_str)
        .map(turn_lifecycle_for_stop)
        .unwrap_or(TurnLifecycle::Complete);
    let (parts, hidden) = if let Some(value) = &decoded {
        let parts = match record.role.as_str() {
            "permission" => payload_field(value, "toolCall")
                .and_then(|tool_call| {
                    tool_call
                        .get("title")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                })
                .or_else(|| {
                    value
                        .get("reason")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                })
                .map(|text| vec![MessagePart::Markdown(text)])
                .unwrap_or_default(),
            "elicitation" => value
                .get("message")
                .and_then(Value::as_str)
                .map(|text| vec![MessagePart::Markdown(text.to_owned())])
                .unwrap_or_default(),
            _ => parse_persisted_parts(value),
        };
        let hidden = (record.role == "permission" && value.get("toolCall").is_some())
            || (record.role == "elicitation" && value.get("answer").is_some_and(|answer| !answer.is_null()));
        (parts, hidden)
    } else {
        (
            vec![MessagePart::Uninterpreted(StructuredPayload::new(Value::String(
                record.content_json.clone(),
            )))],
            false,
        )
    };
    let usage = (record.role == "assistant")
        .then(|| decoded.as_ref()?.get("usage").cloned())
        .flatten()
        .and_then(|value| serde_json::from_value::<corv::DiscussTurnUsage>(value).ok());
    let turn = Turn {
        identity: TurnIdentity::Persisted {
            session: record.discuss_session_id,
            position: record.position,
        },
        speaker,
        persisted_role: Some(record.role.clone()),
        author: decoded
            .as_ref()
            .and_then(|value| value.get("author"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        parts: parts.into_iter().map(SharedPart::from).collect(),
        lifecycle,
        has_hidden_structured_content: hidden,
        unreadable: decoded.is_none(),
        at_ms: Some(record.created_at),
        ended_at_ms: None,
    };
    PersistedTurn {
        position: record.position,
        turn,
        usage,
    }
}

fn payload_field<'a>(value: &'a Value, field: &str) -> Option<&'a serde_json::Map<String, Value>> {
    value.get(field).and_then(Value::as_object)
}

fn parse_table(value: &Value) -> Option<(Vec<String>, Vec<Vec<String>>)> {
    let object = value.as_object()?;
    let headers: Vec<String> = object
        .get("headers")?
        .as_array()?
        .iter()
        .map(Value::as_str)
        .collect::<Option<Vec<_>>>()?
        .into_iter()
        .map(str::to_owned)
        .collect();
    let rows: Vec<Vec<String>> = object
        .get("rows")?
        .as_array()?
        .iter()
        .map(|row| {
            row.as_array()?
                .iter()
                .map(Value::as_str)
                .collect::<Option<Vec<_>>>()
        })
        .collect::<Option<Vec<_>>>()?
        .into_iter()
        .map(|row| row.into_iter().map(str::to_owned).collect())
        .collect();
    Some((headers, rows))
}

/// Removes the `§N§` section markers some harnesses prefix to reply text, so a following heading still renders.
pub(crate) fn strip_section_markers(text: &str) -> Cow<'_, str> {
    static MARKER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"§\d+§[ \t]*").expect("section marker pattern is valid"));
    MARKER.replace_all(text, "")
}

/// Plain response text follows Hades' `turn.text` contract and excludes thoughts/tools.
pub(crate) fn assistant_markdown(turn: &Turn) -> String {
    if turn.speaker != Speaker::Assistant {
        return String::new();
    }
    let mut markdown = String::new();
    for part in &turn.parts {
        match &**part {
            MessagePart::Markdown(text) => markdown.push_str(&strip_section_markers(text)),
            MessagePart::Code { language, source } => {
                markdown.push_str(&code_block_markdown(language.as_deref(), source))
            }
            MessagePart::Table { headers, rows } => markdown.push_str(&table_markdown(headers, rows)),
            MessagePart::Image {
                mime_type: Some(mime),
                data: Some(data),
                ..
            } => {
                if let Some(source) = image_data_url(mime, data) {
                    markdown.push_str("![](");
                    markdown.push_str(&source);
                    markdown.push(')');
                }
            }
            MessagePart::Image { uri: Some(uri), .. } => {
                markdown.push_str("![](");
                markdown.push_str(uri);
                markdown.push(')');
            }
            _ => {}
        }
    }
    markdown
}

/// Largest image data URI the chat shows: a 20 MB image once base64-encoded.
pub(crate) const MAX_IMAGE_DATA_URI_LENGTH: usize = 28 * 1024 * 1024;

pub(crate) fn image_data_url(mime_type: &str, data: &str) -> Option<String> {
    if !matches!(mime_type, "image/png" | "image/jpeg" | "image/gif" | "image/webp")
        || data.is_empty()
        || data.len() > MAX_IMAGE_DATA_URI_LENGTH
        || !data
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'='))
    {
        return None;
    }
    let mut url = String::from("data:");
    url.push_str(mime_type);
    url.push_str(";base64,");
    url.push_str(data);
    is_safe_image_source(&url).then_some(url)
}

pub(crate) fn is_safe_image_source(source: &str) -> bool {
    if source.len() > MAX_IMAGE_DATA_URI_LENGTH {
        return false;
    }
    let Some((metadata, data)) = source
        .strip_prefix("data:")
        .and_then(|value| value.split_once(','))
    else {
        return false;
    };
    let Some((mime, encoding)) = metadata.split_once(';') else {
        return false;
    };
    matches!(mime, "image/png" | "image/jpeg" | "image/gif" | "image/webp")
        && encoding == "base64"
        && !data.is_empty()
        && data
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'='))
}

/// Keep arbitrary provider JSON formatting inside the decoder boundary.
pub(crate) fn pretty_json(value: &StructuredPayload) -> Option<String> {
    value.pretty_json()
}

/// Serialize a typed Markdown table to GFM without parsing provider JSON in a view.
pub(crate) fn table_markdown(headers: &[String], rows: &[Vec<String>]) -> String {
    fn row(cells: &[String], output: &mut String) {
        output.push('|');
        for cell in cells {
            output.push(' ');
            output.push_str(&cell.replace('|', "\\|").replace('\n', " "));
            output.push_str(" |\n");
        }
    }
    let mut markdown = String::new();
    row(headers, &mut markdown);
    markdown.push('|');
    for _ in headers {
        markdown.push_str(" --- |");
    }
    markdown.push('\n');
    for values in rows {
        row(values, &mut markdown);
    }
    markdown
}

fn parse_persisted_parts(value: &Value) -> Vec<MessagePart> {
    let Some(parts) = value.get("parts").and_then(Value::as_array) else {
        let mut projected = Vec::new();
        if let Some(text) = value
            .get("text")
            .and_then(Value::as_str)
            .or_else(|| value.as_str())
        {
            projected.push(MessagePart::Markdown(text.to_owned()));
        }
        if let Some(thought) = value.get("thought").and_then(Value::as_str) {
            projected.push(MessagePart::Thought(thought.to_owned()));
        }
        return projected;
    };
    let mut projected = Vec::new();
    for part in parts.iter().filter_map(|part| {
        let part = part.as_object()?;
        let Some(kind) = part.get("kind").and_then(Value::as_str) else {
            return Some(MessagePart::Uninterpreted(StructuredPayload::new(Value::Object(
                part.clone(),
            ))));
        };
        match kind {
            "content" => {
                let block = part
                    .get("block")
                    .and_then(|block| serde_json::from_value::<ContentBlock>(block.clone()).ok());
                Some(
                    block
                        .map(|block| content_part(block, false))
                        .unwrap_or_else(|| {
                            MessagePart::Uninterpreted(StructuredPayload::new(Value::Object(part.clone())))
                        }),
                )
            }
            "text" => part
                .get("text")
                .and_then(Value::as_str)
                .map(|text| MessagePart::Markdown(text.to_owned())),
            "thought" => part
                .get("text")
                .and_then(Value::as_str)
                .map(|text| MessagePart::Thought(text.to_owned())),
            "code" => part
                .get("source")
                .or_else(|| part.get("code"))
                .and_then(Value::as_str)
                .map(|source| MessagePart::Code {
                    language: part
                        .get("language")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    source: source.to_owned(),
                }),
            "image" => Some(MessagePart::Image {
                mime_type: part
                    .get("mimeType")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                data: part.get("data").and_then(Value::as_str).map(str::to_owned),
                uri: part.get("uri").and_then(Value::as_str).map(str::to_owned),
            }),
            "table" => part
                .get("data")
                .and_then(parse_table)
                .map(|(headers, rows)| MessagePart::Table { headers, rows })
                .or_else(|| {
                    part.get("data")
                        .cloned()
                        .map(StructuredPayload::new)
                        .map(MessagePart::Uninterpreted)
                }),
            "plan" => part
                .get("entries")
                .and_then(Value::as_array)
                .map(|entries| {
                    MessagePart::Plan(
                        entries
                            .iter()
                            .filter_map(|entry| {
                                let entry = entry.as_object()?;
                                Some(PlanEntry {
                                    content: entry.get("content")?.as_str()?.to_owned(),
                                    priority: entry
                                        .get("priority")
                                        .and_then(Value::as_str)
                                        .map(str::to_owned),
                                    status: entry
                                        .get("status")
                                        .and_then(Value::as_str)
                                        .map(str::to_owned),
                                })
                            })
                            .collect(),
                    )
                }),
            "tool_call" => part
                .get("update")
                .and_then(|update| serde_json::from_value::<ToolCallUpdate>(update.clone()).ok())
                .map(|tool| MessagePart::ToolCall(Box::new(tool_from_update(tool)))),
            _ => Some(MessagePart::Uninterpreted(StructuredPayload::new(Value::Object(
                part.clone(),
            )))),
        }
    }) {
        append_part(&mut projected, part);
    }
    projected
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_plans_replace_and_remove_by_id() {
        let session = DiscussSessionId::new();
        let updates = [
            serde_json::json!({"sessionUpdate":"plan_update","plan":{"type":"items","planId":"a","entries":[{"content":"first","priority":"high","status":"pending"}]}}),
            serde_json::json!({"sessionUpdate":"plan_update","plan":{"type":"markdown","planId":"b","content":"other"}}),
            serde_json::json!({"sessionUpdate":"plan_update","plan":{"type":"items","planId":"a","entries":[{"content":"second","priority":"low","status":"completed"}]}}),
            serde_json::json!({"sessionUpdate":"plan_removed","planId":"b"}),
        ].map(|update| event(session, "session/update", update));
        let mut projection = TranscriptProjection::default();
        projection.consume_snapshot(session, 1, 0, 0, &updates);
        assert_eq!(projection.items().len(), 1);
        assert!(
            matches!(projection.items().front(), Some(TranscriptItem::Metadata(DispatchProjection::PlanUpdate { id, part: MessagePart::Plan(entries) })) if id == "a" && entries[0].content == "second" && entries[0].status.as_deref() == Some("completed"))
        );
    }

    #[test]
    fn notice_and_mode_do_not_create_problems() {
        let session = DiscussSessionId::new();
        let updates = [
            serde_json::json!({"sessionUpdate":"notice","severity":"info","title":"Heads up","description":"Details"}),
            serde_json::json!({"sessionUpdate":"current_mode_update","currentModeId":"review"}),
        ]
        .map(|update| event(session, "session/update", update));
        let mut projection = TranscriptProjection::default();
        projection.consume_snapshot(session, 1, 0, 0, &updates);
        assert_eq!(projection.current_mode(), Some("review"));
        assert!(projection.problems().is_empty());
        assert!(
            matches!(projection.items().front(), Some(TranscriptItem::Metadata(DispatchProjection::Notice { title, .. })) if title == "Heads up")
        );
    }

    #[test]
    fn compaction_accumulates_summary_until_completion() {
        let session = DiscussSessionId::new();
        let updates = [
            serde_json::json!({"sessionUpdate":"compaction_update","compactionId":"c","status":"in_progress"}),
            serde_json::json!({"sessionUpdate":"compaction_summary_chunk","compactionId":"c","content":{"type":"text","text":"one "}}),
            serde_json::json!({"sessionUpdate":"compaction_summary_chunk","compactionId":"c","content":{"type":"text","text":"two"}}),
            serde_json::json!({"sessionUpdate":"compaction_update","compactionId":"c","status":"completed"}),
        ].map(|update| event(session, "session/update", update));
        let mut projection = TranscriptProjection::default();
        projection.consume_snapshot(session, 1, 0, 0, &updates[..1]);
        assert!(matches!(
            projection.items().front(),
            Some(TranscriptItem::Metadata(DispatchProjection::Compaction {
                running: true,
                ..
            }))
        ));
        projection.consume_snapshot(session, 1, 0, 0, &updates);
        assert!(
            matches!(projection.items().front(), Some(TranscriptItem::Metadata(DispatchProjection::Compaction { running: false, summary: Some(parts), .. })) if parts == &[MessagePart::Markdown("one two".to_owned())])
        );
    }

    #[test]
    fn live_and_persisted_resources_use_the_same_projection() {
        let session = DiscussSessionId::new();
        let blocks = [
            serde_json::json!({"type":"resource_link","name":"guide","uri":"https://example.org"}),
            serde_json::json!({"type":"resource","resource":{"uri":"file:///a","text":"contents"}}),
            serde_json::json!({"type":"resource","resource":{"uri":"file:///b","blob":"YQ=="}}),
        ];
        let events = blocks.clone().map(|block| {
            event(
                session,
                "session/update",
                serde_json::json!({"sessionUpdate":"agent_message_chunk","content":block}),
            )
        });
        let mut projection = TranscriptProjection::default();
        projection.consume_snapshot(session, 1, 0, 0, &events);
        let saved: Vec<Value> = blocks
            .into_iter()
            .map(|block| serde_json::json!({"kind":"content","block":block}))
            .collect();
        let persisted = parse_persisted_parts(&serde_json::json!({"parts":saved}));
        assert_eq!(
            persisted,
            vec![
                MessagePart::ResourceLink {
                    name: "guide".into(),
                    uri: "https://example.org".into()
                },
                MessagePart::Code {
                    language: None,
                    source: "contents".into()
                },
                MessagePart::ResourceLink {
                    name: String::new(),
                    uri: "file:///b".into()
                }
            ]
        );
        assert!(matches!(projection.items().front(), Some(TranscriptItem::Turn(turn)) if turn.parts == persisted));
    }
    #[test]
    fn section_markers_are_removed_so_headings_render() {
        assert_eq!(
            strip_section_markers("§20§ ## Directory listing"),
            "## Directory listing"
        );
        assert_eq!(strip_section_markers("§5§ Hello!"), "Hello!");
        assert_eq!(strip_section_markers("keeps § alone and §x§"), "keeps § alone and §x§");
    }

    fn dispatch_event(session: DiscussSessionId, dispatch: AcpDispatchPayload) -> std::sync::Arc<DiscussStreamEvent> {
        std::sync::Arc::new(DiscussStreamEvent::AgentMessage {
            discuss_session_id: session,
            acp_session_id: "provider-session".into(),
            turn_usage: None,
            turn_author: None,
            payload: AcpAgentMessagePayload::Dispatch {
                session_id: "provider-session".to_owned(),
                dispatch,
            },
        })
    }

    fn event_with_params(session: DiscussSessionId, method: &str, params: Value) -> std::sync::Arc<DiscussStreamEvent> {
        dispatch_event(
            session,
            AcpDispatchPayload::Notification {
                method: method.to_owned(),
                params,
            },
        )
    }

    fn event(session: DiscussSessionId, method: &str, update: Value) -> std::sync::Arc<DiscussStreamEvent> {
        event_with_params(
            session,
            method,
            serde_json::json!({"sessionId":"provider-session","update":update}),
        )
    }

    #[test]
    fn snapshot_keeps_identical_chunks_and_event_order() {
        let session = DiscussSessionId::new();
        let first = event(
            session,
            "session/update",
            serde_json::json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"same"}}),
        );
        let second = event(
            session,
            "session/update",
            serde_json::json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"same"}}),
        );
        let mut projection = TranscriptProjection::default();
        projection.consume_snapshot(session, 0, 0, 0, &[first, second]);
        let texts: Vec<_> = projection
            .items()
            .iter()
            .filter_map(|item| match item {
                TranscriptItem::Turn(turn) => turn.parts.first().and_then(|part| match &**part {
                    MessagePart::Markdown(text) => Some(text.as_str()),
                    _ => None,
                }),
                _ => None,
            })
            .collect();
        assert_eq!(texts, ["samesame"]);
    }

    #[test]
    fn acknowledged_send_is_visible_without_a_provider_echo() {
        let session = DiscussSessionId::new();
        let mut projection = TranscriptProjection::default();
        projection.consume_snapshot(session, 3, 0, 0, &[]);
        projection.acknowledge_outgoing(AcknowledgedUserTurn {
            raw_text: None,
            session,
            generation: 3,
            event_offset: 0,
            dispatch_id: 1,
            text: "sent prompt".to_owned(),
            images: Vec::new(),
            audio_types: Vec::new(),
        });

        assert!(matches!(
            projection.items().front(),
            Some(TranscriptItem::Turn(Turn {
                speaker: Speaker::User,
                parts,
                lifecycle: TurnLifecycle::Complete,
                ..
            })) if parts == &[MessagePart::Markdown("sent prompt".to_owned())]
        ));
    }

    #[test]
    fn voice_acknowledgement_and_audio_chunk_keep_only_mime_type() {
        let session = DiscussSessionId::new();
        let mut projection = TranscriptProjection::default();
        projection.consume_snapshot(session, 3, 0, 0, &[]);
        let turn = AcknowledgedUserTurn::from_voice(session, 3, 0, 1, "audio/wav".into());
        assert!(turn.text.is_empty() && turn.raw_text.is_none() && turn.images.is_empty());
        projection.acknowledge_outgoing(turn);
        assert!(matches!(projection.items().front(), Some(TranscriptItem::Turn(turn))
            if turn.parts == [MessagePart::Audio { mime_type: Some("audio/wav".into()) }]));
        let audio = event(
            session,
            "session/update",
            serde_json::json!({"sessionUpdate":"user_message_chunk","content":{"type":"audio","mimeType":"audio/wav","data":"secret"}}),
        );
        assert!(
            matches!(decode_event(&audio), Some(DispatchProjection::Parts { parts, .. })
            if parts == [MessagePart::Audio { mime_type: Some("audio/wav".into()) }])
        );
    }

    #[test]
    fn speech_requires_a_current_completed_prose_reply() {
        let session = DiscussSessionId::new();
        let mut projection = TranscriptProjection::default();
        projection.consume_snapshot(session, 3, 0, 0, &[]);
        let identity = TurnIdentity::Live {
            session,
            generation: 3,
            offset: 1,
        };
        let mut turn = Turn {
            identity: identity.clone(),
            speaker: Speaker::Assistant,
            persisted_role: None,
            author: None,
            parts: vec![
                MessagePart::Markdown("Hello `secret`.".into()).into(),
                MessagePart::Thought("hidden".into()).into(),
            ],
            lifecycle: TurnLifecycle::Streaming,
            has_hidden_structured_content: false,
            unreadable: false,
            at_ms: None,
            ended_at_ms: None,
        };
        for lifecycle in [
            TurnLifecycle::Streaming,
            TurnLifecycle::Failed("error".into()),
            TurnLifecycle::Stopped("cancelled".into()),
        ] {
            turn.lifecycle = lifecycle;
            projection.items = VecDeque::from([TranscriptItem::Turn(turn.clone())]);
            assert!(projection.turn_utterances(&identity).is_none());
            assert!(projection.latest_speakable_turn().is_none());
        }
        turn.lifecycle = TurnLifecycle::Complete;
        projection.items = VecDeque::from([TranscriptItem::Turn(turn.clone())]);
        assert_eq!(projection.turn_utterances(&identity), Some(vec!["Hello .".into()]));
        assert_eq!(projection.latest_speakable_turn(), Some(identity.clone()));
        projection.generation = Some(4);
        assert!(projection.turn_utterances(&identity).is_none());
        projection.generation = Some(3);
        turn.parts = vec![MessagePart::Markdown("`code`\n\n```\ncode\n```".into()).into()];
        projection.items = VecDeque::from([TranscriptItem::Turn(turn)]);
        assert!(projection.turn_utterances(&identity).is_none());
    }

    #[test]
    fn acknowledgement_keeps_prompt_before_a_fast_assistant_response() {
        let session = DiscussSessionId::new();
        let response = event(
            session,
            "session/update",
            serde_json::json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"reply"}}),
        );
        let mut projection = TranscriptProjection::default();
        projection.consume_snapshot(session, 3, 0, 0, &[response]);
        projection.acknowledge_outgoing(AcknowledgedUserTurn {
            raw_text: None,
            session,
            generation: 3,
            event_offset: 0,
            dispatch_id: 1,
            text: "prompt".to_owned(),
            images: Vec::new(),
            audio_types: Vec::new(),
        });

        assert!(matches!(
            projection
                .items()
                .iter()
                .filter_map(|item| match item {
                    TranscriptItem::Turn(turn) => Some(turn.speaker),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .as_slice(),
            [Speaker::User, Speaker::Assistant]
        ));
    }

    #[test]
    fn successive_identical_acknowledgements_remain_distinct_turns() {
        let session = DiscussSessionId::new();
        let mut projection = TranscriptProjection::default();
        projection.consume_snapshot(session, 3, 0, 0, &[]);
        for (dispatch_id, event_offset) in [(1, 0), (2, 1)] {
            projection.acknowledge_outgoing(AcknowledgedUserTurn {
                raw_text: None,
                session,
                generation: 3,
                event_offset,
                dispatch_id,
                text: "same prompt".to_owned(),
                images: Vec::new(),
                audio_types: Vec::new(),
            });
        }
        assert_eq!(
            projection
                .items()
                .iter()
                .filter(|item| matches!(
                    item,
                    TranscriptItem::Turn(Turn {
                        speaker: Speaker::User,
                        ..
                    })
                ))
                .count(),
            2,
        );
    }

    #[test]
    fn provider_echo_at_dispatch_cursor_is_reconciled_without_duplicate_turn() {
        let session = DiscussSessionId::new();
        let mut projection = TranscriptProjection::default();
        projection.consume_snapshot(session, 3, 0, 0, &[]);
        projection.acknowledge_outgoing(AcknowledgedUserTurn {
            raw_text: None,
            session,
            generation: 3,
            event_offset: 0,
            dispatch_id: 1,
            text: "echoed prompt".to_owned(),
            images: Vec::new(),
            audio_types: Vec::new(),
        });
        let echo = event(
            session,
            "session/update",
            serde_json::json!({"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"echoed prompt"}}),
        );
        projection.consume_snapshot(session, 3, 0, 0, &[echo]);

        assert_eq!(
            projection
                .items()
                .iter()
                .filter(|item| matches!(
                    item,
                    TranscriptItem::Turn(Turn {
                        speaker: Speaker::User,
                        ..
                    })
                ))
                .count(),
            1,
        );
    }

    #[test]
    fn identical_user_chunk_outside_dispatch_cursor_is_not_globally_deduplicated() {
        let session = DiscussSessionId::new();
        let mut projection = TranscriptProjection::default();
        projection.consume_snapshot(session, 3, 0, 0, &[]);
        projection.acknowledge_outgoing(AcknowledgedUserTurn {
            raw_text: None,
            session,
            generation: 3,
            event_offset: 0,
            dispatch_id: 1,
            text: "same".to_owned(),
            images: Vec::new(),
            audio_types: Vec::new(),
        });
        let unrelated = event(
            session,
            "session/update",
            serde_json::json!({"sessionUpdate":"user_message_chunk","content":{"type":"text","text":"same"}}),
        );
        projection.consume_snapshot(session, 3, 1, 0, &[unrelated]);

        assert_eq!(
            projection
                .items()
                .iter()
                .filter(|item| matches!(
                    item,
                    TranscriptItem::Turn(Turn {
                        speaker: Speaker::User,
                        ..
                    })
                ))
                .count(),
            2,
        );
    }

    #[test]
    fn saved_transcript_keeps_each_turns_recorded_author() {
        let session = DiscussSessionId::new();
        let records = [(1, "Designer"), (2, "Fixer")].map(|(position, author)| DiscussChatTurnRecord {
            discuss_session_id: session,
            position,
            role: "assistant".to_owned(),
            acp_session_id: None,
            content_json: serde_json::json!({"text":"reply", "author":author}).to_string(),
            created_at: 0,
        });
        let mut projection = TranscriptProjection::default();
        projection.apply_persisted(session, decode_persisted(&records));
        let authors: Vec<_> = projection
            .items()
            .iter()
            .filter_map(|item| match item {
                TranscriptItem::Turn(turn) => turn.author.as_deref(),
                _ => None,
            })
            .collect();
        assert_eq!(authors, ["Designer", "Fixer"]);
    }

    #[test]
    fn acknowledgement_preserves_existing_history_and_rejects_another_generation() {
        let session = DiscussSessionId::new();
        let record = DiscussChatTurnRecord {
            discuss_session_id: session,
            position: 3,
            role: "assistant".to_owned(),
            acp_session_id: None,
            content_json: r#"{"text":"existing history"}"#.to_owned(),
            created_at: 0,
        };
        let mut projection = TranscriptProjection::default();
        projection.apply_persisted(session, decode_persisted(std::slice::from_ref(&record)));
        projection.consume_snapshot(session, 5, 0, 0, &[]);
        projection.acknowledge_outgoing(AcknowledgedUserTurn {
            raw_text: None,
            session,
            generation: 4,
            event_offset: 0,
            dispatch_id: 1,
            text: "stale send".to_owned(),
            images: Vec::new(),
            audio_types: Vec::new(),
        });
        projection.acknowledge_outgoing(AcknowledgedUserTurn {
            raw_text: None,
            session,
            generation: 5,
            event_offset: 0,
            dispatch_id: 2,
            text: "current send".to_owned(),
            images: Vec::new(),
            audio_types: Vec::new(),
        });
        projection.apply_persisted(session, decode_persisted(&[record]));

        assert!(projection.items().iter().any(|item| matches!(
            item,
            TranscriptItem::Turn(Turn {
                identity: TurnIdentity::Persisted { position: 3, .. },
                ..
            })
        )));
        assert!(projection.items().iter().any(|item| matches!(
            item,
            TranscriptItem::Turn(Turn { speaker: Speaker::User, parts, .. })
                if parts == &[MessagePart::Markdown("current send".to_owned())]
        )));
        assert!(!projection.items().iter().any(|item| matches!(
            item,
            TranscriptItem::Turn(Turn { speaker: Speaker::User, parts, .. })
                if parts == &[MessagePart::Markdown("stale send".to_owned())]
        )));
    }

    #[test]
    fn repeated_snapshot_offset_consumes_only_new_events() {
        let session = DiscussSessionId::new();
        let first = event(
            session,
            "session/update",
            serde_json::json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"first"}}),
        );
        let second = event(
            session,
            "session/update",
            serde_json::json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"second"}}),
        );
        let mut projection = TranscriptProjection::default();
        projection.consume_snapshot(session, 3, 0, 0, std::slice::from_ref(&first));
        projection.consume_snapshot(session, 3, 0, 0, &[first, second]);
        let count = projection
            .items()
            .iter()
            .filter(|item| {
                matches!(
                    item,
                    TranscriptItem::Turn(Turn {
                        identity: TurnIdentity::Live { .. },
                        ..
                    })
                )
            })
            .count();
        assert_eq!(count, 1);
        let third = event(
            session,
            "session/update",
            serde_json::json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"third"}}),
        );
        projection.consume_snapshot(session, 3, 3, 0, &[third]);
        assert!(projection.items().iter().any(|item| matches!(
            item,
            TranscriptItem::Boundary(BoundaryReason::HistoryTruncated { skipped_events: 1 })
        )));
        assert!(
            matches!(&projection.items()[0], TranscriptItem::Turn(Turn { parts, .. }) if parts == &[MessagePart::Markdown("firstsecondthird".to_owned())])
        );
        projection.consume_snapshot(session, 4, 0, 0, &[]);
        assert!(projection.items().iter().any(|item| matches!(
            item,
            TranscriptItem::Boundary(BoundaryReason::Reconnected { generation: 4 })
        )));
    }

    #[test]
    fn reconnect_skips_old_retained_events_at_the_epoch_start_offset() {
        let session = DiscussSessionId::new();
        let old = event(
            session,
            "session/update",
            serde_json::json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"old"}}),
        );
        let another_old = event(
            session,
            "session/update",
            serde_json::json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"again"}}),
        );
        let new = event(
            session,
            "session/update",
            serde_json::json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"new"}}),
        );
        let mut projection = TranscriptProjection::default();
        projection.consume_snapshot(session, 0, 0, 0, &[old.clone(), another_old.clone()]);
        projection.consume_snapshot(session, 1, 0, 2, &[old, another_old, new]);
        let texts: Vec<_> = projection
            .items()
            .iter()
            .filter_map(|item| match item {
                TranscriptItem::Turn(turn) => turn.parts.iter().find_map(|part| match &**part {
                    MessagePart::Markdown(text) => Some(text.as_str()),
                    _ => None,
                }),
                _ => None,
            })
            .collect();
        assert_eq!(texts, ["oldagain", "new"]);
        assert!(projection.items().iter().any(|item| matches!(
            item,
            TranscriptItem::Boundary(BoundaryReason::Reconnected { generation: 1 })
        )));
    }

    #[test]
    fn persisted_refresh_replaces_by_identity_and_reconnect_marks_boundary() {
        let session = DiscussSessionId::new();
        let record = DiscussChatTurnRecord {
            discuss_session_id: session,
            position: 4,
            role: "assistant".to_owned(),
            acp_session_id: None,
            content_json: r#"{"text":"old"}"#.to_owned(),
            created_at: 0,
        };
        let mut projection = TranscriptProjection::default();
        projection.apply_persisted(session, decode_persisted(std::slice::from_ref(&record)));
        let replacement = DiscussChatTurnRecord {
            content_json: r#"{"text":"new"}"#.to_owned(),
            ..record
        };
        projection.apply_persisted(session, decode_persisted(&[replacement]));
        assert_eq!(projection.items().len(), 1);
        assert!(
            matches!(&projection.items()[0], TranscriptItem::Turn(Turn { parts, .. }) if parts == &[MessagePart::Markdown("new".to_owned())])
        );
        let live = event(
            session,
            "session/update",
            serde_json::json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"live"}}),
        );
        projection.consume_snapshot(session, 0, 0, 0, &[live]);
        let refreshed = DiscussChatTurnRecord {
            position: 4,
            role: "assistant".to_owned(),
            discuss_session_id: session,
            acp_session_id: None,
            content_json: r#"{"text":"refreshed"}"#.to_owned(),
            created_at: 1,
        };
        projection.apply_persisted(session, decode_persisted(&[refreshed]));
        assert!(projection.items().iter().any(|item| matches!(item, TranscriptItem::Turn(Turn { identity: TurnIdentity::Persisted { position: 4, .. }, parts, .. }) if parts == &[MessagePart::Markdown("refreshed".to_owned())])));
        assert!(projection.items().iter().any(|item| matches!(item, TranscriptItem::Turn(Turn { identity: TurnIdentity::Live { .. }, parts, .. }) if parts == &[MessagePart::Markdown("live".to_owned())])));
        assert_eq!(
            projection
                .items()
                .iter()
                .filter(|item| matches!(
                    item,
                    TranscriptItem::Boundary(BoundaryReason::PersistedLiveOverlapUnknown)
                ))
                .count(),
            1
        );
        projection.consume_snapshot(session, 0, 0, 0, &[]);
        projection.consume_snapshot(session, 1, 0, 0, &[]);
        assert!(projection.items().iter().any(|item| matches!(
            item,
            TranscriptItem::Boundary(BoundaryReason::Reconnected { generation: 1 })
        )));
    }

    #[test]
    fn ignored_other_session_events_do_not_hide_the_persisted_live_boundary() {
        let session = DiscussSessionId::new();
        let record = DiscussChatTurnRecord {
            discuss_session_id: session,
            position: 1,
            role: "assistant".to_owned(),
            acp_session_id: None,
            content_json: r#"{"text":"saved"}"#.to_owned(),
            created_at: 0,
        };
        let ignored = event(
            DiscussSessionId::new(),
            "session/update",
            serde_json::json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"wrong session"}}),
        );
        let live = event(
            session,
            "session/update",
            serde_json::json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"live"}}),
        );
        let mut projection = TranscriptProjection::default();
        projection.apply_persisted(session, decode_persisted(&[record]));
        projection.consume_snapshot(session, 0, 0, 0, &[ignored, live]);

        assert!(projection.items().iter().any(|item| matches!(
            item,
            TranscriptItem::Boundary(BoundaryReason::PersistedLiveOverlapUnknown)
        )));
        assert!(!projection.items().iter().any(|item| matches!(item, TranscriptItem::Turn(Turn { parts, .. }) if parts.iter().any(|part| matches!(&**part, MessagePart::Markdown(text) if text.contains("wrong session"))))));
    }

    #[test]
    fn unknown_dispatch_is_retained_honestly() {
        let event = event(DiscussSessionId::new(), "future/method", serde_json::json!({}));
        assert_eq!(
            decode_event(&event),
            Some(DispatchProjection::Unknown {
                method: "future/method".to_owned()
            })
        );
    }

    #[test]
    fn bounded_projection_reports_dropped_items_without_exceeding_its_limit() {
        let session = DiscussSessionId::new();
        let mut projection = TranscriptProjection::default();
        for position in 0..TRANSCRIPT_LIMIT + 2 {
            projection.push(TranscriptItem::Turn(Turn {
                identity: TurnIdentity::Persisted {
                    session,
                    position: position as i64,
                },
                speaker: Speaker::Assistant,
                persisted_role: Some("assistant".to_owned()),
                author: None,
                parts: vec![MessagePart::Markdown(position.to_string()).into()],
                lifecycle: TurnLifecycle::Complete,
                has_hidden_structured_content: false,
                unreadable: false,
                at_ms: None,
                ended_at_ms: None,
            }));
        }
        assert_eq!(projection.items.len(), TRANSCRIPT_LIMIT);
        assert!(matches!(
            projection.items.front(),
            Some(TranscriptItem::Boundary(BoundaryReason::ProjectionLimit {
                dropped_items: 3
            }))
        ));
    }

    #[test]
    fn request_notification_response_and_malformed_shapes_remain_distinct() {
        let session = DiscussSessionId::new();
        let request = dispatch_event(
            session,
            AcpDispatchPayload::Request {
                method: "session/update".to_owned(),
                params: serde_json::json!({"sessionId":"provider-session","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"request"}}}),
            },
        );
        assert!(matches!(
            decode_event(&request),
            Some(DispatchProjection::Parts {
                speaker: Speaker::Assistant,
                ..
            })
        ));
        let response = dispatch_event(
            session,
            AcpDispatchPayload::Response {
                result: AcpDispatchResponsePayload::Ok {
                    value: serde_json::json!({"accepted":true}),
                },
            },
        );
        assert_eq!(
            decode_event(&response),
            Some(DispatchProjection::Response(StructuredPayload::new(
                serde_json::json!({"accepted":true})
            )))
        );
        let malformed = event_with_params(session, "session/update", serde_json::json!({"update":null}));
        assert!(
            matches!(decode_event(&malformed), Some(DispatchProjection::Malformed { method }) if method == "session/update")
        );
    }

    #[test]
    fn image_code_and_table_payloads_project_to_typed_parts() {
        let session = DiscussSessionId::new();
        let image = event(
            session,
            "session/update",
            serde_json::json!({
                "sessionUpdate":"agent_message_chunk", "content":{"type":"image","mimeType":"image/png","data":"aGVsbG8="}
            }),
        );
        assert!(
            matches!(decode_event(&image), Some(DispatchProjection::Parts { parts, .. }) if matches!(&parts[0], MessagePart::Image { mime_type: Some(mime), data: Some(data), .. } if mime == "image/png" && data == "aGVsbG8="))
        );
        let code = parse_persisted_parts(
            &serde_json::json!({"parts":[{"kind":"code","language":"rust","code":"fn main() {}"}]}),
        );
        assert!(
            matches!(&code[0], MessagePart::Code { language: Some(language), source } if language == "rust" && source == "fn main() {}")
        );
        let table = parse_persisted_parts(
            &serde_json::json!({"parts":[{"kind":"table","data":{"headers":["Name"],"rows":[["Yach"]]}}]}),
        );
        assert!(
            matches!(&table[0], MessagePart::Table { headers, rows } if headers == &["Name"] && rows == &[vec!["Yach".to_owned()]])
        );
    }

    #[test]
    fn assistant_copy_preserves_markdown_code_and_tables_but_excludes_thoughts_and_tools() {
        let turn = Turn {
            identity: TurnIdentity::Persisted {
                session: DiscussSessionId::new(),
                position: 1,
            },
            speaker: Speaker::Assistant,
            persisted_role: Some("assistant".to_owned()),
            author: None,
            parts: vec![
                MessagePart::Markdown("Answer".to_owned()),
                MessagePart::Thought("private thought".to_owned()),
                MessagePart::Code {
                    language: Some("rust".to_owned()),
                    source: "let x = 1;".to_owned(),
                },
                MessagePart::Table {
                    headers: vec!["Name".to_owned()],
                    rows: vec![vec!["Yach".to_owned()]],
                },
                MessagePart::ToolCall(Box::new(ToolCall {
                    id: Some("call".to_owned()),
                    title: None,
                    kind: None,
                    status: None,
                    locations: Vec::new(),
                    input: None,
                    output: None,
                    content: Vec::new(),
                    locations_present: false,
                    content_present: false,
                })),
            ]
            .into_iter()
            .map(SharedPart::from)
            .collect(),
            lifecycle: TurnLifecycle::Complete,
            has_hidden_structured_content: false,
            unreadable: false,
            at_ms: None,
            ended_at_ms: None,
        };
        let markdown = assistant_markdown(&turn);
        assert!(markdown.starts_with("Answer"));
        assert!(markdown.contains("```rust\nlet x = 1;\n```"));
        assert!(markdown.contains("| Name |"));
        assert!(!markdown.contains("private thought"));
        assert!(!markdown.contains("call"));
    }

    #[test]
    fn advertised_commands_and_config_are_decoded_from_acp_notification() {
        let session = DiscussSessionId::new();
        let commands = event_with_params(
            session,
            "session/update",
            serde_json::json!({"sessionId":"provider-session","update":{"sessionUpdate":"available_commands_update","availableCommands":[{"name":"review","description":"Provider copy","input":{"hint":"scope"}}]}}),
        );
        assert!(
            matches!(decode_event(&commands), Some(DispatchProjection::Commands(commands)) if commands[0].name == "review" && commands[0].description.as_deref() == Some("Provider copy") && commands[0].input_hint.as_deref() == Some("scope"))
        );
        let config = event_with_params(
            session,
            "session/update",
            serde_json::json!({"sessionId":"provider-session","update":{"sessionUpdate":"config_option_update","configOptions":[{"id":"model","name":"Model","category":"model","type":"select","currentValue":"a","options":[{"value":"a","name":"A"}]}]}}),
        );
        assert!(
            matches!(decode_event(&config), Some(DispatchProjection::ConfigOptions(options)) if options[0].value == "a" && options[0].id == "model" && options[0].category == "model" && options[0].options[0].label == "A")
        );
        let malformed = event_with_params(
            session,
            "session/update",
            serde_json::json!({"availableCommands":[{"name":7}]}),
        );
        assert!(matches!(
            decode_event(&malformed),
            Some(DispatchProjection::Malformed { .. })
        ));
    }

    #[test]
    fn unknown_update_kind_is_distinct_from_invalid_known_payload() {
        let session = DiscussSessionId::new();
        let unknown = event(
            session,
            "session/update",
            serde_json::json!({"sessionUpdate":"future_update"}),
        );
        assert!(
            matches!(decode_event(&unknown), Some(DispatchProjection::Unknown { method }) if method == "future_update")
        );
        let malformed = event(
            session,
            "session/update",
            serde_json::json!({"sessionUpdate":"agent_message_chunk","content":{"type":"future_content"}}),
        );
        assert!(matches!(
            decode_event(&malformed),
            Some(DispatchProjection::Malformed { .. })
        ));
    }

    #[test]
    fn typed_tool_updates_replace_present_empty_collections() {
        let mut call = tool_from_update(
            serde_json::from_value(serde_json::json!({
                "toolCallId":"one", "locations":[{"path":"file"}],
                "content":[{"type":"content","content":{"type":"text","text":"old"}}]
            }))
            .unwrap(),
        );
        let update = tool_from_update(
            serde_json::from_value(serde_json::json!({
                "toolCallId":"one", "locations":[], "content":[]
            }))
            .unwrap(),
        );
        merge_tool_call(&mut call, update);
        assert!(call.locations.is_empty());
        assert!(call.content.is_empty());
    }

    #[test]
    fn persisted_acp_tool_call_is_decoded_as_an_update() {
        let parts = parse_persisted_parts(&serde_json::json!({"parts":[{"kind":"tool_call","update":{
            "toolCallId":"call", "title":"Read", "kind":"read", "status":"completed"
        }}]}));
        assert!(matches!(&parts[0], MessagePart::ToolCall(call)
            if call.id.as_deref() == Some("call") && call.kind == Some(ToolKind::Read)
                && call.status == Some(ToolCallStatus::Completed)));
    }

    #[test]
    fn tool_call_updates_merge_by_provider_tool_identity_without_opening_locations() {
        let session = DiscussSessionId::new();
        let opened = event(
            session,
            "session/update",
            serde_json::json!({
                "sessionUpdate":"tool_call", "toolCallId":"read-1", "title":"Read source", "kind":"read",
                "status":"in_progress", "rawInput":{"path":"src/main.rs"}
            }),
        );
        let finished = event(
            session,
            "session/update",
            serde_json::json!({
                "sessionUpdate":"tool_call_update", "toolCallId":"read-1", "status":"completed",
                "rawOutput":{"text":"source"}, "locations":[{"path":"src/main.rs","line":7}],
                "content":[{"type":"content","content":{"type":"text","text":"source"}}]
            }),
        );
        let mut projection = TranscriptProjection::default();
        projection.consume_snapshot(session, 0, 0, 0, &[opened, finished]);
        let Some(TranscriptItem::Turn(turn)) = projection.items().front() else {
            panic!("tool turn missing");
        };
        let [part] = turn.parts.as_slice() else {
            panic!("tool call was not upserted");
        };
        let MessagePart::ToolCall(tool) = &**part else {
            panic!("tool call was not upserted");
        };
        assert_eq!(tool.id.as_deref(), Some("read-1"));
        assert_eq!(tool.status, Some(ToolCallStatus::Completed));
        assert_eq!(
            tool.input,
            Some(StructuredPayload::new(serde_json::json!({"path":"src/main.rs"})))
        );
        assert_eq!(
            tool.output,
            Some(StructuredPayload::new(serde_json::json!({"text":"source"})))
        );
        assert_eq!(tool.locations[0].path, std::path::Path::new("src/main.rs"));
        assert!(
            matches!(&tool.content[0], ToolCallContent::Content(content) if matches!(&content.content, ContentBlock::Text(text) if text.text == "source"))
        );
    }

    #[test]
    fn stop_reason_completes_the_active_assistant_turn() {
        let session = DiscussSessionId::new();
        let chunk = event(
            session,
            "session/update",
            serde_json::json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"reply"}}),
        );
        let stop = std::sync::Arc::new(DiscussStreamEvent::AgentMessage {
            discuss_session_id: session,
            acp_session_id: "provider-session".into(),
            turn_usage: None,
            turn_author: None,
            payload: serde_json::from_value(
                serde_json::json!({"kind":"stopReason","sessionId":"provider-session","stopReason":"end_turn"}),
            )
            .unwrap(),
        });
        let mut projection = TranscriptProjection::default();
        projection.consume_snapshot(session, 0, 0, 0, &[chunk, stop]);
        assert!(matches!(
            &projection.items()[0],
            TranscriptItem::Turn(Turn {
                lifecycle: TurnLifecycle::Complete,
                ..
            })
        ));
    }

    #[test]
    fn reply_after_a_message_sent_during_an_open_turn_appears_below_it() {
        let session = DiscussSessionId::new();
        let chunk = |kind: &str, text: &str| {
            event(
                session,
                "session/update",
                serde_json::json!({"sessionUpdate":kind,"content":{"type":"text","text":text}}),
            )
        };
        let mut projection = TranscriptProjection::default();
        projection.consume_snapshot(
            session,
            0,
            0,
            0,
            &[
                chunk("agent_message_chunk", "working"),
                chunk("user_message_chunk", "steer"),
                chunk("agent_message_chunk", "reply"),
            ],
        );
        let turns: Vec<_> = projection
            .items()
            .iter()
            .filter_map(|item| match item {
                TranscriptItem::Turn(turn) => Some((turn.speaker, turn_plain_text(turn), turn.lifecycle.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(
            turns,
            [
                (Speaker::Assistant, Some("working".to_owned()), TurnLifecycle::Complete),
                (Speaker::User, Some("steer".to_owned()), TurnLifecycle::Streaming),
                (Speaker::Assistant, Some("reply".to_owned()), TurnLifecycle::Streaming),
            ]
        );
    }

    #[test]
    fn provider_notices_are_counted_not_shown_in_the_transcript() {
        let session = DiscussSessionId::new();
        let unknown = || event(session, "future_update", serde_json::json!({}));
        let mut projection = TranscriptProjection::default();
        projection.consume_snapshot(session, 0, 0, 0, &[unknown(), unknown()]);
        assert!(projection.items().is_empty());
        assert_eq!(projection.problems().len(), 1);
        assert_eq!(projection.problems()[0].kind, ProblemKind::UnreadUpdate);
        assert_eq!(projection.problems()[0].count, 2);
        projection.select_session(DiscussSessionId::new());
        assert!(projection.problems().is_empty());
    }

    #[test]
    fn usage_updates_report_context_fill_without_a_problem() {
        let session = DiscussSessionId::new();
        let usage = |used: u64| {
            event(
                session,
                "session/update",
                serde_json::json!({"sessionUpdate":"usage_update","used":used,"size":200_000,"cost":{"amount":0.04,"currency":"USD"}}),
            )
        };
        let mut projection = TranscriptProjection::default();
        projection.consume_snapshot(session, 0, 0, 0, &[usage(20_000), usage(50_000)]);
        let context = projection.context_usage().expect("usage is read");
        assert_eq!(
            context,
            ContextUsage {
                used: 50_000,
                size: 200_000
            }
        );
        assert_eq!(context.percent(), 25.0);
        assert!(projection.problems().is_empty());
        assert!(projection.items().is_empty());
    }

    #[test]
    fn response_errors_stay_in_the_transcript() {
        let session = DiscussSessionId::new();
        let error = dispatch_event(
            session,
            AcpDispatchPayload::Response {
                result: AcpDispatchResponsePayload::Error {
                    message: "rate limited".to_owned(),
                },
            },
        );
        let mut projection = TranscriptProjection::default();
        projection.consume_snapshot(session, 0, 0, 0, &[error]);
        assert!(matches!(
            projection.items().front(),
            Some(TranscriptItem::Metadata(DispatchProjection::ResponseError(_)))
        ));
    }

    #[test]
    fn live_turns_keep_their_first_seen_time_and_stops_record_arrival() {
        let session = DiscussSessionId::new();
        let chunk = event(
            session,
            "session/update",
            serde_json::json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"reply"}}),
        );
        let stop = std::sync::Arc::new(DiscussStreamEvent::AgentMessage {
            discuss_session_id: session,
            acp_session_id: "provider-session".into(),
            turn_usage: None,
            turn_author: None,
            payload: serde_json::from_value(
                serde_json::json!({"kind":"stopReason","sessionId":"provider-session","stopReason":"cancelled"}),
            )
            .unwrap(),
        });
        let mut projection = TranscriptProjection::default();
        projection.consume_snapshot(session, 0, 0, 0, &[chunk, stop]);
        let TranscriptItem::Turn(turn) = &projection.items()[0] else {
            panic!("expected a turn");
        };
        assert!(turn.at_ms.is_some());
        assert!(turn.ended_at_ms.is_some());
        assert!(matches!(turn.lifecycle, TurnLifecycle::Stopped(_)));
    }
}
