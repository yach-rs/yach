//! Typed consumer-boundary projection of Corv's serialized ACP session stream.
//!
//! Provider JSON is interpreted only here. Rendering receives typed data and
//! must treat every provider-supplied string, path, and image source as data.

use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, LazyLock};

use corv::{
    AcpAgentMessagePayload, AcpDispatchPayload, AcpDispatchResponsePayload, DiscussChatTurnRecord,
    DiscussImageAttachment, DiscussSessionId, DiscussStreamEvent,
};
use regex::Regex;
use serde_json::Value;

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
    Uninterpreted(StructuredPayload),
    Thought(String),
    Plan(Vec<PlanEntry>),
    ToolCall(Box<ToolCall>),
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
    pub kind: Option<String>,
    pub status: Option<String>,
    pub locations: Vec<ToolLocation>,
    pub input: Option<StructuredPayload>,
    pub output: Option<StructuredPayload>,
    pub content: Vec<ToolContent>,
    pub errors: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ToolLocation {
    pub path: String,
    pub line: Option<u64>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ToolContent {
    Text(String),
    Diff {
        path: Option<String>,
        old_text: Option<String>,
        new_text: Option<String>,
    },
    TerminalReference(String),
    Uninterpreted(StructuredPayload),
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
    pub parts: Vec<MessagePart>,
    pub lifecycle: TurnLifecycle,
    pub has_hidden_structured_content: bool,
    pub unreadable: bool,
    /// Unix ms the turn was persisted or first seen live.
    pub at_ms: Option<i64>,
    /// Unix ms a stop reason arrived for the turn.
    pub ended_at_ms: Option<i64>,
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
    /// Images sent with the turn, shown with it as thumbnails.
    pub(super) images: Vec<DiscussImageAttachment>,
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
            images: Vec::new(),
        })
    }

    /// The same turn carrying the images that were sent with it.
    pub(super) fn with_images(mut self, images: Vec<DiscussImageAttachment>) -> Self {
        self.images = images;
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

pub(super) fn turn_ended_after_dispatch(
    awaiting_generation: u64,
    baseline: Option<&Arc<DiscussStreamEvent>>,
    events: &VecDeque<Arc<DiscussStreamEvent>>,
    generation: u64,
    epoch_start: usize,
) -> bool {
    if generation != awaiting_generation {
        return false;
    }
    let epoch_start = epoch_start.min(events.len());
    let start = baseline
        .and_then(|baseline| events.iter().position(|event| Arc::ptr_eq(event, baseline)))
        .filter(|index| *index >= epoch_start)
        .map_or(epoch_start, |index| index + 1);
    events
        .iter()
        .skip(start)
        .rev()
        .find_map(|event| match event.as_ref() {
            DiscussStreamEvent::SessionFailed { .. }
            | DiscussStreamEvent::AgentMessage {
                payload: AcpAgentMessagePayload::StopReason { .. },
                ..
            } => Some(true),
            DiscussStreamEvent::AgentMessage { .. } => Some(false),
            _ => None,
        })
        == Some(true)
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

fn decode_method(method: &str, params: &Value) -> DispatchProjection {
    let Some(params) = params.as_object() else {
        return DispatchProjection::Malformed {
            method: method.to_owned(),
        };
    };
    match method {
        "session/update" => match params.get("update") {
            Some(update) => decode_session_update(Some(update)),
            None => decode_reshaped_metadata(params),
        },
        _ => DispatchProjection::Unknown {
            method: method.to_owned(),
        },
    }
}

fn decode_reshaped_metadata(params: &serde_json::Map<String, Value>) -> DispatchProjection {
    if params.contains_key("availableCommands") {
        return parse_commands(params)
            .map(DispatchProjection::Commands)
            .unwrap_or_else(|| DispatchProjection::Malformed {
                method: "session/update".to_owned(),
            });
    }
    if params.contains_key("options") || params.contains_key("selected") {
        return parse_config_options(params)
            .map(DispatchProjection::ConfigOptions)
            .unwrap_or_else(|| DispatchProjection::Malformed {
                method: "session/update".to_owned(),
            });
    }
    if params.contains_key("title") {
        return DispatchProjection::SessionTitle(
            params
                .get("title")
                .and_then(Value::as_str)
                .map(str::to_owned),
        );
    }
    DispatchProjection::Malformed {
        method: "session/update".to_owned(),
    }
}

fn decode_session_update(update: Option<&Value>) -> DispatchProjection {
    let Some(update) = update.and_then(Value::as_object) else {
        return DispatchProjection::Malformed {
            method: "session/update".to_owned(),
        };
    };
    let Some(kind) = update.get("sessionUpdate").and_then(Value::as_str) else {
        return DispatchProjection::Malformed {
            method: "session/update".to_owned(),
        };
    };
    match kind {
        "user_message_chunk" => text_chunk(update, Speaker::User),
        "agent_message_chunk" => text_chunk(update, Speaker::Assistant),
        "agent_thought_chunk" => match update
            .get("content")
            .and_then(Value::as_object)
            .and_then(|v| v.get("text"))
            .and_then(Value::as_str)
        {
            Some(text) => DispatchProjection::Parts {
                speaker: Speaker::Assistant,
                parts: vec![MessagePart::Thought(text.to_owned())],
            },
            None => malformed_update(),
        },
        "tool_call" | "tool_call_update" => parse_tool_call(update)
            .map(|call| DispatchProjection::Parts {
                speaker: Speaker::Assistant,
                parts: vec![MessagePart::ToolCall(Box::new(call))],
            })
            .unwrap_or_else(malformed_update),
        "plan" => parse_plan(update)
            .map(|plan| DispatchProjection::Parts {
                speaker: Speaker::Metadata,
                parts: vec![MessagePart::Plan(plan)],
            })
            .unwrap_or_else(malformed_update),
        "available_commands_update" => parse_commands(update)
            .map(DispatchProjection::Commands)
            .unwrap_or_else(malformed_update),
        "config_option_update" => parse_config_options(update)
            .map(DispatchProjection::ConfigOptions)
            .unwrap_or_else(malformed_update),
        "usage_update" => match (
            update.get("used").and_then(Value::as_u64),
            update.get("size").and_then(Value::as_u64),
        ) {
            (Some(used), Some(size)) => DispatchProjection::Usage(ContextUsage { used, size }),
            _ => malformed_update(),
        },
        "session_info_update" => DispatchProjection::SessionTitle(
            update
                .get("title")
                .and_then(Value::as_str)
                .map(str::to_owned),
        ),
        _ => DispatchProjection::Unknown {
            method: kind.to_owned(),
        },
    }
}

fn text_chunk(update: &serde_json::Map<String, Value>, speaker: Speaker) -> DispatchProjection {
    let Some(content) = update.get("content").and_then(Value::as_object) else {
        return malformed_update();
    };
    let parts = match content.get("type").and_then(Value::as_str) {
        Some("text") => content
            .get("text")
            .and_then(Value::as_str)
            .map(|text| vec![MessagePart::Markdown(text.to_owned())]),
        Some("image") => Some(vec![MessagePart::Image {
            mime_type: string_field(content, "mimeType"),
            data: string_field(content, "data"),
            uri: string_field(content, "uri"),
        }]),
        Some("code") => content.get("code").and_then(Value::as_str).map(|source| {
            vec![MessagePart::Code {
                language: string_field(content, "language"),
                source: source.to_owned(),
            }]
        }),
        Some("table") => content
            .get("data")
            .and_then(parse_table)
            .map(|(headers, rows)| vec![MessagePart::Table { headers, rows }])
            .or_else(|| {
                content
                    .get("data")
                    .cloned()
                    .map(StructuredPayload::new)
                    .map(MessagePart::Uninterpreted)
                    .map(|part| vec![part])
            }),
        _ => Some(vec![MessagePart::Uninterpreted(StructuredPayload::new(Value::Object(
            content.clone(),
        )))]),
    };
    parts
        .map(|parts| DispatchProjection::Parts { speaker, parts })
        .unwrap_or_else(malformed_update)
}

fn malformed_update() -> DispatchProjection {
    DispatchProjection::Malformed {
        method: "session/update".to_owned(),
    }
}

fn parse_plan(update: &serde_json::Map<String, Value>) -> Option<Vec<PlanEntry>> {
    update
        .get("entries")?
        .as_array()?
        .iter()
        .map(|entry| {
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
        .collect()
}

fn parse_tool_call(update: &serde_json::Map<String, Value>) -> Option<ToolCall> {
    let id = string_field(update, "toolCallId").or_else(|| string_field(update, "tool_call_id"))?;
    let locations = match update.get("locations") {
        None => Vec::new(),
        Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                let item = item.as_object()?;
                let line = match item.get("line") {
                    None => None,
                    Some(value) => Some(value.as_u64()?),
                };
                Some(ToolLocation {
                    path: item.get("path")?.as_str()?.to_owned(),
                    line,
                })
            })
            .collect::<Option<Vec<_>>>()?,
        Some(_) => return None,
    };
    Some(ToolCall {
        id: Some(id),
        title: string_field(update, "title"),
        kind: string_field(update, "kind"),
        status: string_field(update, "status"),
        locations,
        input: update
            .get("rawInput")
            .cloned()
            .or_else(|| update.get("input").cloned())
            .map(StructuredPayload::new),
        output: update
            .get("rawOutput")
            .cloned()
            .or_else(|| update.get("output").cloned())
            .map(StructuredPayload::new),
        content: parse_tool_content(update.get("content"))?,
        errors: parse_tool_errors(update)?,
    })
}

fn parse_tool_errors(update: &serde_json::Map<String, Value>) -> Option<Vec<String>> {
    let mut errors = match update.get("error") {
        None => Vec::new(),
        Some(Value::Null) => Vec::new(),
        Some(Value::String(error)) => vec![error.clone()],
        Some(_) => return None,
    };
    if let Some(messages) = update.get("errors")
        && !messages.is_null()
    {
        errors.extend(
            messages
                .as_array()?
                .iter()
                .map(|message| Some(message.as_str()?.to_owned()))
                .collect::<Option<Vec<_>>>()?,
        );
    }
    Some(errors)
}

fn parse_tool_content(value: Option<&Value>) -> Option<Vec<ToolContent>> {
    let Some(value) = value else {
        return Some(Vec::new());
    };
    if value.is_null() {
        return Some(Vec::new());
    }
    Some(
        value
            .as_array()?
            .iter()
            .map(|entry| {
                let Some(entry) = entry.as_object() else {
                    return ToolContent::Uninterpreted(StructuredPayload::new(entry.clone()));
                };
                match entry.get("type").and_then(Value::as_str) {
                    Some("diff") => ToolContent::Diff {
                        path: string_field(entry, "path"),
                        old_text: string_field(entry, "oldText").or_else(|| string_field(entry, "old_text")),
                        new_text: string_field(entry, "newText").or_else(|| string_field(entry, "new_text")),
                    },
                    Some("terminal") => ToolContent::TerminalReference(
                        string_field(entry, "terminalId")
                            .or_else(|| string_field(entry, "terminal_id"))
                            .unwrap_or_default(),
                    ),
                    Some("content") => match entry.get("content") {
                        Some(Value::String(text)) => ToolContent::Text(text.clone()),
                        Some(Value::Object(content)) => content
                            .get("text")
                            .and_then(Value::as_str)
                            .map(|text| ToolContent::Text(text.to_owned()))
                            .unwrap_or_else(|| {
                                ToolContent::Uninterpreted(StructuredPayload::new(Value::Object(content.clone())))
                            }),
                        _ => ToolContent::Uninterpreted(StructuredPayload::new(Value::Object(entry.clone()))),
                    },
                    _ => entry
                        .get("text")
                        .and_then(Value::as_str)
                        .map(|text| ToolContent::Text(text.to_owned()))
                        .unwrap_or_else(|| {
                            ToolContent::Uninterpreted(StructuredPayload::new(Value::Object(entry.clone())))
                        }),
                }
            })
            .collect(),
    )
}

fn parse_commands(update: &serde_json::Map<String, Value>) -> Option<Vec<AdvertisedCommand>> {
    update
        .get("availableCommands")?
        .as_array()?
        .iter()
        .map(|value| {
            let command = value.as_object()?;
            Some(AdvertisedCommand {
                name: command.get("name")?.as_str()?.to_owned(),
                description: string_field(command, "description"),
                input_hint: string_field(command, "inputHint").or_else(|| {
                    command
                        .get("input")
                        .and_then(Value::as_object)
                        .and_then(|input| string_field(input, "hint"))
                }),
            })
        })
        .collect()
}

fn parse_config_options(update: &serde_json::Map<String, Value>) -> Option<Vec<ConfigOption>> {
    let selected = update.get("selected").and_then(Value::as_object);
    update
        .get("options")
        .or_else(|| update.get("configOptions"))?
        .as_array()?
        .iter()
        .map(|value| {
            let option = value.as_object()?;
            let id = option.get("id")?.as_str()?.to_owned();
            let options = match option.get("options") {
                None => Vec::new(),
                Some(Value::Array(values)) => values
                    .iter()
                    .map(|value| {
                        let value = value.as_object()?;
                        Some(ConfigValue {
                            value: value.get("value")?.as_str()?.to_owned(),
                            label: value
                                .get("name")
                                .or_else(|| value.get("label"))?
                                .as_str()?
                                .to_owned(),
                        })
                    })
                    .collect::<Option<Vec<_>>>()?,
                Some(_) => return None,
            };
            Some(ConfigOption {
                value: selected
                    .and_then(|values| values.get(&id))
                    .and_then(Value::as_str)
                    .or_else(|| option.get("currentValue").and_then(Value::as_str))
                    .unwrap_or_default()
                    .to_owned(),
                id,
                name: option.get("name")?.as_str()?.to_owned(),
                category: string_field(option, "category").unwrap_or_default(),
                options,
            })
        })
        .collect()
}

fn string_field(object: &serde_json::Map<String, Value>, field: &str) -> Option<String> {
    object.get(field).and_then(Value::as_str).map(str::to_owned)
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
}

impl TranscriptProjection {
    pub(crate) fn items(&self) -> &VecDeque<TranscriptItem> {
        &self.items
    }

    /// The latest context-window usage the provider reported for this session.
    pub(crate) fn context_usage(&self) -> Option<ContextUsage> {
        self.context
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

    pub(crate) fn tool_call(&self, identity: &ToolIdentity) -> Option<&ToolCall> {
        self.items.iter().find_map(|item| {
            let TranscriptItem::Turn(turn) = item else {
                return None;
            };
            if turn.identity != identity.turn {
                return None;
            }
            match turn.parts.get(identity.part_index) {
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
                    && turn_plain_text(turn).as_deref() == Some(acknowledged.text.as_str()))
        });
        if existing_echo {
            return;
        }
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
    pub(crate) fn consume_snapshot(
        &mut self,
        session: DiscussSessionId,
        generation: u64,
        offset: u64,
        epoch_start_offset: u64,
        events: &[std::sync::Arc<DiscussStreamEvent>],
    ) {
        self.select_session(session);
        if self.generation != Some(generation) {
            if self.generation.is_some() || epoch_start_offset > 0 {
                self.push(TranscriptItem::Boundary(BoundaryReason::Reconnected { generation }));
            }
            self.next_offset = epoch_start_offset;
            self.generation = Some(generation);
            self.has_live = false;
        }
        for (index, event) in events.iter().enumerate() {
            let event_offset = offset.saturating_add(index as u64);
            if event_offset < self.next_offset {
                continue;
            }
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
    pub(crate) fn refresh_persisted(&mut self, session: DiscussSessionId, records: &[DiscussChatTurnRecord]) {
        self.select_session(session);
        for record in records {
            if record.discuss_session_id != session {
                continue;
            }
            let key = (record.discuss_session_id, record.position);
            self.persisted.insert(key, persisted_turn(record));
        }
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
        self.rebuild_items();
    }

    fn project_event(&mut self, session: DiscussSessionId, generation: u64, offset: u64, event: &DiscussStreamEvent) {
        if !matches!(event, DiscussStreamEvent::AgentMessage { discuss_session_id, .. } if *discuss_session_id == session)
        {
            return;
        }
        let Some(decoded) = decode_event(event) else {
            return;
        };
        if !self.has_live && !self.persisted.is_empty() {
            self.push(TranscriptItem::Boundary(BoundaryReason::PersistedLiveOverlapUnknown));
        }
        self.has_live = true;
        match decoded {
            DispatchProjection::Parts { speaker, parts } => {
                if speaker == Speaker::Metadata {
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
                self.append_turn_parts(session, generation, offset, speaker, parts);
            }
            DispatchProjection::StopReason(reason) => {
                let lifecycle = turn_lifecycle_for_stop(&reason);
                let last_assistant = self.items.iter_mut().rev().find_map(|item| match item {
                    TranscriptItem::Turn(turn) if turn.speaker == Speaker::Assistant
                        && matches!(&turn.identity, TurnIdentity::Live { session: owner, generation: epoch, .. } if *owner == session && *epoch == generation) => Some(turn),
                    _ => None,
                });
                if let Some(turn) = last_assistant {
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
            }
            DispatchProjection::Usage(usage) => self.context = Some(usage),
            DispatchProjection::Unknown { method } => self.record_problem(ProblemKind::UnreadUpdate, method),
            DispatchProjection::Malformed { method } => self.record_problem(ProblemKind::Unparsed, method),
            DispatchProjection::ConfigOptions(_)
            | DispatchProjection::SessionTitle(_)
            | DispatchProjection::Response(_) => {}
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
    ) {
        let turn = self.items.iter_mut().rev().find_map(|item| match item {
            TranscriptItem::Turn(turn) if turn.speaker == speaker && turn.lifecycle == TurnLifecycle::Streaming
                && matches!(&turn.identity, TurnIdentity::Live { session: owner, generation: epoch, .. } if *owner == session && *epoch == generation) => Some(turn),
            _ => None,
        });
        if let Some(turn) = turn {
            for part in parts {
                append_part(&mut turn.parts, part);
            }
        } else {
            self.push(TranscriptItem::Turn(Turn {
                identity: TurnIdentity::Live {
                    session,
                    generation,
                    offset,
                },
                speaker,
                persisted_role: None,
                parts,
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
        let mut rebuilt: VecDeque<_> = persisted
            .into_iter()
            .map(|(_, turn)| TranscriptItem::Turn(turn.clone()))
            .collect();
        if dropped_before > 0 {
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
            self.pending_echoes.clear();
            self.problems.clear();
            self.context = None;
        }
    }
}

fn parts_plain_text(parts: &[MessagePart]) -> Option<String> {
    let mut text = String::new();
    for part in parts {
        let MessagePart::Markdown(chunk) = part else {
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

fn append_part(parts: &mut Vec<MessagePart>, update: MessagePart) {
    match update {
        MessagePart::Markdown(text) if matches!(parts.last(), Some(MessagePart::Markdown(_))) => {
            if let Some(MessagePart::Markdown(current)) = parts.last_mut() {
                current.push_str(&text);
            }
        }
        MessagePart::Thought(text) if matches!(parts.last(), Some(MessagePart::Thought(_))) => {
            if let Some(MessagePart::Thought(current)) = parts.last_mut() {
                current.push_str(&text);
            }
        }
        MessagePart::ToolCall(update) => {
            let update = *update;
            let existing = parts.iter_mut().find_map(|part| match part {
                MessagePart::ToolCall(existing) if existing.id.is_some() && existing.id == update.id => Some(existing),
                _ => None,
            });
            if let Some(existing) = existing {
                merge_tool_call(existing.as_mut(), update);
            } else {
                parts.push(MessagePart::ToolCall(Box::new(update)));
            }
        }
        other => parts.push(other),
    }
}

fn merge_tool_call(existing: &mut ToolCall, update: ToolCall) {
    if update.title.as_ref().is_some_and(|title| !title.is_empty()) {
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
    if !update.locations.is_empty() {
        existing.locations = update.locations;
    }
    if !update.content.is_empty() {
        existing.content = update.content;
    }
    if !update.errors.is_empty() {
        existing.errors = update.errors;
    }
}

fn persisted_turn(record: &DiscussChatTurnRecord) -> Turn {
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
                .and_then(|tool_call| string_field(tool_call, "title"))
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
    Turn {
        identity: TurnIdentity::Persisted {
            session: record.discuss_session_id,
            position: record.position,
        },
        speaker,
        persisted_role: Some(record.role.clone()),
        parts,
        lifecycle,
        has_hidden_structured_content: hidden,
        unreadable: decoded.is_none(),
        at_ms: Some(record.created_at),
        ended_at_ms: None,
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
        match part {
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

pub(crate) fn code_block_markdown(language: Option<&str>, source: &str) -> String {
    let backticks = longest_run(source, '`');
    let tildes = longest_run(source, '~');
    let marker = if backticks <= tildes { '`' } else { '~' };
    let longest = if marker == '`' { backticks } else { tildes };
    let fence_len = longest.saturating_add(1).max(3);
    let fence = std::iter::repeat_n(marker, fence_len).collect::<String>();
    let mut markdown = fence.clone();
    if let Some(language) = language {
        markdown.extend(
            language
                .chars()
                .filter(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '+')),
        );
    }
    markdown.push('\n');
    markdown.push_str(source);
    markdown.push('\n');
    markdown.push_str(&fence);
    markdown
}

fn longest_run(source: &str, marker: char) -> usize {
    source
        .split(|character| character != marker)
        .map(str::len)
        .max()
        .unwrap_or_default()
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
                    language: string_field(part, "language"),
                    source: source.to_owned(),
                }),
            "image" => Some(MessagePart::Image {
                mime_type: string_field(part, "mimeType"),
                data: string_field(part, "data"),
                uri: string_field(part, "uri"),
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
                                    priority: string_field(entry, "priority"),
                                    status: string_field(entry, "status"),
                                })
                            })
                            .collect(),
                    )
                }),
            "tool_call" => part
                .get("update")
                .and_then(Value::as_object)
                .and_then(parse_tool_call)
                .map(|tool| MessagePart::ToolCall(Box::new(tool))),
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
                TranscriptItem::Turn(turn) => turn.parts.first().and_then(|part| match part {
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
            session,
            generation: 3,
            event_offset: 0,
            dispatch_id: 1,
            text: "sent prompt".to_owned(),
            images: Vec::new(),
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
            session,
            generation: 3,
            event_offset: 0,
            dispatch_id: 1,
            text: "prompt".to_owned(),
            images: Vec::new(),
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
                session,
                generation: 3,
                event_offset,
                dispatch_id,
                text: "same prompt".to_owned(),
                images: Vec::new(),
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
            session,
            generation: 3,
            event_offset: 0,
            dispatch_id: 1,
            text: "echoed prompt".to_owned(),
            images: Vec::new(),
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
            session,
            generation: 3,
            event_offset: 0,
            dispatch_id: 1,
            text: "same".to_owned(),
            images: Vec::new(),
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
        projection.refresh_persisted(session, std::slice::from_ref(&record));
        projection.consume_snapshot(session, 5, 0, 0, &[]);
        projection.acknowledge_outgoing(AcknowledgedUserTurn {
            session,
            generation: 4,
            event_offset: 0,
            dispatch_id: 1,
            text: "stale send".to_owned(),
            images: Vec::new(),
        });
        projection.acknowledge_outgoing(AcknowledgedUserTurn {
            session,
            generation: 5,
            event_offset: 0,
            dispatch_id: 2,
            text: "current send".to_owned(),
            images: Vec::new(),
        });
        projection.refresh_persisted(session, &[record]);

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
                TranscriptItem::Turn(turn) => turn.parts.iter().find_map(|part| match part {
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
        projection.refresh_persisted(session, std::slice::from_ref(&record));
        let replacement = DiscussChatTurnRecord {
            content_json: r#"{"text":"new"}"#.to_owned(),
            ..record
        };
        projection.refresh_persisted(session, &[replacement]);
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
        projection.refresh_persisted(session, &[refreshed]);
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
        projection.refresh_persisted(session, &[record]);
        projection.consume_snapshot(session, 0, 0, 0, &[ignored, live]);

        assert!(projection.items().iter().any(|item| matches!(
            item,
            TranscriptItem::Boundary(BoundaryReason::PersistedLiveOverlapUnknown)
        )));
        assert!(!projection.items().iter().any(|item| matches!(item, TranscriptItem::Turn(Turn { parts, .. }) if parts.iter().any(|part| matches!(part, MessagePart::Markdown(text) if text.contains("wrong session"))))));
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
                parts: vec![MessagePart::Markdown(position.to_string())],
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
                params: serde_json::json!({"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"request"}}}),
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
        let code = event(
            session,
            "session/update",
            serde_json::json!({
                "sessionUpdate":"agent_message_chunk", "content":{"type":"code","language":"rust","code":"fn main() {}"}
            }),
        );
        assert!(
            matches!(decode_event(&code), Some(DispatchProjection::Parts { parts, .. }) if matches!(&parts[0], MessagePart::Code { language: Some(language), source } if language == "rust" && source == "fn main() {}"))
        );
        let table = event(
            session,
            "session/update",
            serde_json::json!({
                "sessionUpdate":"agent_message_chunk", "content":{"type":"table","data":{"headers":["Name"],"rows":[["Yach"]]}}
            }),
        );
        assert!(
            matches!(decode_event(&table), Some(DispatchProjection::Parts { parts, .. }) if matches!(&parts[0], MessagePart::Table { headers, rows } if headers == &["Name"] && rows == &[vec!["Yach".to_owned()]]))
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
                    errors: Vec::new(),
                })),
            ],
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
    fn advertised_commands_and_config_are_decoded_from_corv_metadata_shape() {
        let session = DiscussSessionId::new();
        let commands = event_with_params(
            session,
            "session/update",
            serde_json::json!({"sessionId":"provider-session","availableCommands":[{"name":"review","description":"Provider copy","inputHint":"scope"}]}),
        );
        assert!(
            matches!(decode_event(&commands), Some(DispatchProjection::Commands(commands)) if commands[0].name == "review")
        );
        let config = event_with_params(
            session,
            "session/update",
            serde_json::json!({"sessionId":"provider-session","options":[{"id":"model","name":"Model","category":"model","currentValue":"a","options":[{"value":"a","name":"A"}]}],"selected":{"model":"a"}}),
        );
        assert!(
            matches!(decode_event(&config), Some(DispatchProjection::ConfigOptions(options)) if options[0].value == "a")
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
        let [MessagePart::ToolCall(tool)] = turn.parts.as_slice() else {
            panic!("tool call was not upserted");
        };
        assert_eq!(tool.id.as_deref(), Some("read-1"));
        assert_eq!(tool.status.as_deref(), Some("completed"));
        assert_eq!(
            tool.input,
            Some(StructuredPayload::new(serde_json::json!({"path":"src/main.rs"})))
        );
        assert_eq!(
            tool.output,
            Some(StructuredPayload::new(serde_json::json!({"text":"source"})))
        );
        assert_eq!(tool.locations[0].path, "src/main.rs");
        assert!(matches!(&tool.content[0], ToolContent::Text(text) if text == "source"));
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
