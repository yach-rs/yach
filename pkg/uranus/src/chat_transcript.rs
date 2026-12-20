//! Shapes a conversation's events into the turns the Chat screen shows: saved turns as the
//! host returned them, and live turns built up from the Discuss bridge's stream events.

use agent_client_protocol::v1::schema::{
    ContentBlock, EmbeddedResourceResource, SessionNotification, SessionUpdate, ToolCallContent, ToolCallStatus,
    ToolCallUpdate,
};
use corv::{
    AcpAgentMessagePayload, AcpDispatchPayload, DiscussChatTurnRecord, DiscussSessionId, DiscussStreamEvent,
    DiscussUtilityPayload,
};
use hermes::SessionSnapshot;
use serde_json::Value;

use crate::common::wire;

/// Where a turn came from; stable for as long as the turn is shown.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum TurnId {
    Saved { position: i64 },
    Live { epoch: u64, offset: u64 },
    End,
}

impl TurnId {
    /// The identity the row carries in the view and returns in its callbacks.
    pub(crate) fn key(&self) -> String {
        match self {
            Self::Saved { position } => ["p", &position.to_string()].join(":"),
            Self::Live { epoch, offset } => ["l", &epoch.to_string(), &offset.to_string()].join(":"),
            Self::End => String::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    User,
    Assistant,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Streaming,
    Complete,
    Stopped(String),
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    Text(String),
    Thought(String),
    Code(String),
    Tool {
        id: String,
        title: String,
        location: Option<String>,
        detail: Option<String>,
        status: Option<ToolCallStatus>,
        delegation: bool,
    },
    Resource(String),
    Image,
    Audio,
}

/// A consecutive activity run, or one non-activity part at its original position.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Segment<'a> {
    Activity(&'a [Part]),
    Other(&'a Part),
}

pub(crate) fn segments(parts: &[Part], show_subagents: bool) -> Vec<Segment<'_>> {
    let mut segments = Vec::new();
    let mut start = 0;
    let activity = |part: &Part| {
        matches!(part, Part::Thought(_) | Part::Tool { .. })
            && !(show_subagents && matches!(part, Part::Tool { delegation: true, .. }))
    };
    while start < parts.len() {
        if activity(&parts[start]) {
            let mut end = start + 1;
            while end < parts.len() && activity(&parts[end]) {
                end += 1;
            }
            segments.push(Segment::Activity(&parts[start..end]));
            start = end;
        } else {
            segments.push(Segment::Other(&parts[start]));
            start += 1;
        }
    }
    segments
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Turn {
    pub(crate) id: TurnId,
    pub(crate) role: Role,
    pub(crate) status: Status,
    pub(crate) parts: Vec<Part>,
    pub(crate) at_ms: Option<i64>,
}

impl Turn {
    /// The user's message text, without attachment markers.
    pub(crate) fn prompt_text(&self) -> Option<String> {
        if self.role != Role::User {
            return None;
        }
        let text: String = self
            .parts
            .iter()
            .filter_map(|part| match part {
                Part::Text(text) => Some(text.as_str()),
                _ => None,
            })
            .collect();
        (!text.trim().is_empty()).then_some(text)
    }
}

/// One saved turn as the host recorded it.
pub(crate) fn saved_turn(record: &DiscussChatTurnRecord) -> Turn {
    let content: Value = serde_json::from_str(&record.content_json).unwrap_or_default();
    let role = match record.role.as_str() {
        "user" => Role::User,
        "assistant" => Role::Assistant,
        _ => Role::Other,
    };
    let status = match content.get("stopReason").and_then(Value::as_str) {
        None | Some("end_turn") => Status::Complete,
        Some(reason) => Status::Stopped(reason.to_owned()),
    };
    Turn {
        id: TurnId::Saved {
            position: record.position,
        },
        role,
        status,
        parts: saved_parts(&content),
        at_ms: Some(record.created_at),
    }
}

fn saved_parts(content: &Value) -> Vec<Part> {
    if let Some(parts) = content.get("parts").and_then(Value::as_array) {
        let mut live = LiveTurns::default();
        return parts
            .iter()
            .filter_map(|part| match part.get("kind").and_then(Value::as_str) {
                Some("text") => part
                    .get("text")?
                    .as_str()
                    .map(|text| Part::Text(text.to_owned())),
                Some("thought") => part
                    .get("text")?
                    .as_str()
                    .map(|text| Part::Thought(text.to_owned())),
                Some("code") => part
                    .get("source")
                    .or_else(|| part.get("code"))?
                    .as_str()
                    .map(|text| Part::Code(text.to_owned())),
                Some("image") => Some(Part::Image),
                Some("audio") => Some(Part::Audio),
                Some("content") => serde_json::from_value::<ContentBlock>(part.get("block")?.clone())
                    .ok()
                    .and_then(|block| content_part(block, false)),
                Some("tool_call") => {
                    let mut update: ToolCallUpdate = serde_json::from_value(part.get("update")?.clone()).ok()?;
                    if update.fields.title.is_none() {
                        update.fields.title = Some(String::new());
                    }
                    live.tool(update)
                }
                // An unrecognized persisted part is still an ordering boundary.
                _ => Some(Part::Resource(String::new())),
            })
            .collect();
    }
    let mut parts = Vec::new();
    if let Some(text) = content
        .get("text")
        .and_then(Value::as_str)
        .or_else(|| content.as_str())
    {
        parts.push(Part::Text(text.to_owned()));
    }
    if let Some(thought) = content.get("thought").and_then(Value::as_str) {
        parts.push(Part::Thought(thought.to_owned()));
    }
    parts
}

/// The live turns of one conversation, brought up to date event by event.
#[derive(Default)]
pub(crate) struct LiveTurns {
    session: Option<DiscussSessionId>,
    epoch: u64,
    next: u64,
    pub(crate) turns: Vec<Turn>,
    /// The slash commands the provider last advertised: name and description.
    pub(crate) commands: Vec<(String, Option<String>)>,
}

impl LiveTurns {
    /// Shapes the events the bridge holds beyond those already shaped. A new session, a new
    /// connection or a gap in the events starts over.
    pub(crate) fn follow(&mut self, session: &SessionSnapshot) {
        let first = session.truncated_events;
        let end = first + session.events.len() as u64;
        if self.session != Some(session.id)
            || self.epoch != session.connection_generation
            || self.next < first
            || self.next > end
        {
            *self = Self {
                session: Some(session.id),
                epoch: session.connection_generation,
                next: first,
                ..Self::default()
            };
        }
        for offset in self.next..end {
            if let Some(event) = session.events.get((offset - first) as usize) {
                self.event(event, offset);
            }
        }
        self.next = end;
    }

    fn event(&mut self, event: &DiscussStreamEvent, offset: u64) {
        match event {
            DiscussStreamEvent::SessionFailed { error, .. } => {
                if let Some(turn) = self.turns.last_mut()
                    && turn.status == Status::Streaming
                {
                    turn.status = Status::Failed(error.to_string());
                }
            }
            DiscussStreamEvent::UtilityUpdate { utility, .. } => {
                if let DiscussUtilityPayload::Subagent { subagent } = &utility.payload {
                    let delegation = self.turns.iter_mut().rev().find_map(|turn| {
                        turn.parts.iter_mut().find_map(|part| match part {
                            Part::Tool { id, delegation, .. } if *id == subagent.capture_id => Some(delegation),
                            _ => None,
                        })
                    });
                    if let Some(delegation) = delegation {
                        *delegation = true;
                    } else if let Some(turn) = self
                        .turns
                        .last_mut()
                        .filter(|turn| turn.role == Role::Assistant && turn.status == Status::Streaming)
                    {
                        turn.parts.push(Part::Tool {
                            id: subagent.capture_id.clone(),
                            title: subagent.agent_name.clone(),
                            location: None,
                            detail: subagent
                                .description
                                .clone()
                                .or_else(|| subagent.fallback_capability.clone()),
                            status: None,
                            delegation: true,
                        });
                    }
                }
            }
            DiscussStreamEvent::AgentMessage { payload, .. } => match payload {
                AcpAgentMessagePayload::StopReason { stop_reason, .. } => {
                    let streaming = self
                        .turns
                        .iter_mut()
                        .rev()
                        .find(|turn| turn.role == Role::Assistant && turn.status == Status::Streaming);
                    if let Some(turn) = streaming {
                        let reason = wire(serde_json::to_value(stop_reason));
                        turn.status = if reason == "end_turn" {
                            Status::Complete
                        } else {
                            Status::Stopped(reason)
                        };
                    }
                }
                AcpAgentMessagePayload::Dispatch { dispatch, .. } => {
                    if let AcpDispatchPayload::Notification { method, params }
                    | AcpDispatchPayload::Request { method, params } = dispatch
                        && method == "session/update"
                    {
                        self.update(params, offset);
                    }
                }
            },
            _ => {}
        }
    }

    fn update(&mut self, params: &Value, offset: u64) {
        let notification = match serde_json::from_value::<SessionNotification>(params.clone()) {
            Ok(notification) => notification,
            Err(error) => {
                tracing::warn!(%error, "Unable to decode session update");
                return;
            }
        };
        let (role, part) = match notification.update {
            SessionUpdate::UserMessageChunk(chunk) => (Role::User, content_part(chunk.content, false)),
            SessionUpdate::AgentMessageChunk(chunk) => (Role::Assistant, content_part(chunk.content, false)),
            SessionUpdate::AgentThoughtChunk(chunk) => (Role::Assistant, content_part(chunk.content, true)),
            SessionUpdate::ToolCall(call) => (Role::Assistant, self.tool(call.into())),
            SessionUpdate::ToolCallUpdate(call) => (Role::Assistant, self.tool(call)),
            SessionUpdate::AvailableCommandsUpdate(update) => {
                self.commands = update
                    .available_commands
                    .into_iter()
                    .map(|command| (command.name, Some(command.description)))
                    .collect();
                return;
            }
            _ => return,
        };
        let Some(part) = part else { return };
        let append = self
            .turns
            .last()
            .is_some_and(|turn| turn.role == role && turn.status == Status::Streaming);
        if !append {
            if let Some(previous) = self.turns.last_mut()
                && previous.status == Status::Streaming
            {
                previous.status = Status::Complete;
            }
            self.turns.push(Turn {
                id: TurnId::Live {
                    epoch: self.epoch,
                    offset,
                },
                role,
                status: Status::Streaming,
                parts: Vec::new(),
                at_ms: None,
            });
        }
        let Some(turn) = self.turns.last_mut() else { return };
        match (turn.parts.last_mut(), &part) {
            (Some(Part::Text(previous)), Part::Text(text)) | (Some(Part::Thought(previous)), Part::Thought(text)) => {
                previous.push_str(text)
            }
            _ => turn.parts.push(part),
        }
    }

    /// Merges a tool report into the tool it continues, or returns the new tool it starts.
    fn tool(&mut self, update: ToolCallUpdate) -> Option<Part> {
        let id = update.tool_call_id.to_string();
        let fields = update.fields;
        let reported_location = fields
            .locations
            .as_ref()
            .and_then(|locations| locations.first())
            .map(|location| {
                let path = location.path.to_string_lossy();
                location.line.map_or_else(
                    || path.to_string(),
                    |line| [path.as_ref(), ":", &u64::from(line).to_string()].concat(),
                )
            });
        let input_location = || {
            let input = fields.raw_input.as_ref()?;
            ["filePath", "path", "workdir", "cwd"]
                .into_iter()
                .find_map(|key| {
                    input
                        .get(key)
                        .and_then(Value::as_str)
                        .filter(|path| !path.is_empty())
                })
                .map(str::to_owned)
        };
        let held = self
            .turns
            .iter_mut()
            .rev()
            .flat_map(|turn| turn.parts.iter_mut())
            .find(|part| matches!(part, Part::Tool { id: held, .. } if *held == id));
        if let Some(Part::Tool {
            title,
            location,
            detail,
            status,
            ..
        }) = held
        {
            if let Some(new_title) = fields.title {
                *title = new_title;
            }
            if let Some(new_status) = fields.status {
                *status = Some(new_status);
            }
            if let Some(reported) = reported_location.or_else(|| location.is_none().then(input_location).flatten()) {
                *location = Some(reported);
            }
            merge_tool_detail(detail, fields.content, fields.raw_input, fields.raw_output);
            return None;
        }
        let title = fields.title?;
        let location = reported_location.or_else(input_location);
        let mut detail = None;
        merge_tool_detail(&mut detail, fields.content, fields.raw_input, fields.raw_output);
        Some(Part::Tool {
            id,
            title,
            location,
            detail,
            status: fields.status,
            delegation: false,
        })
    }
}

fn content_part(content: ContentBlock, thought: bool) -> Option<Part> {
    match content {
        ContentBlock::Text(text) if thought => Some(Part::Thought(text.text)),
        ContentBlock::Text(text) => Some(Part::Text(text.text)),
        ContentBlock::Image(_) => Some(Part::Image),
        ContentBlock::Audio(_) => Some(Part::Audio),
        ContentBlock::ResourceLink(link) => Some(Part::Resource(link.name)),
        ContentBlock::Resource(resource) => match resource.resource {
            EmbeddedResourceResource::TextResourceContents(text) => Some(Part::Code(text.text)),
            EmbeddedResourceResource::BlobResourceContents(_) => Some(Part::Resource(String::new())),
            _ => None,
        },
        _ => None,
    }
}

/// Keeps a tool's content, input and output as one JSON object across its partial reports.
fn merge_tool_detail(
    detail: &mut Option<String>,
    content: Option<Vec<ToolCallContent>>,
    input: Option<Value>,
    output: Option<Value>,
) {
    if content.is_none() && input.is_none() && output.is_none() {
        return;
    }
    let mut fields = detail
        .as_deref()
        .and_then(|text| serde_json::from_str::<serde_json::Map<String, Value>>(text).ok())
        .unwrap_or_default();
    if let Some(Ok(content)) = content.map(serde_json::to_value) {
        fields.insert("content".to_owned(), content);
    }
    if let Some(input) = input {
        fields.insert("rawInput".to_owned(), input);
    }
    if let Some(output) = output {
        fields.insert("rawOutput".to_owned(), output);
    }
    *detail = Some(Value::Object(fields).to_string());
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn audio_content_is_a_voice_message_boundary() {
        let block: ContentBlock =
            serde_json::from_value(json!({"type":"audio", "data":"YQ==", "mimeType":"audio/wav"})).unwrap();
        assert_eq!(content_part(block, false), Some(Part::Audio));
        let parts = saved_parts(&json!({"parts":[{"kind":"audio"}]}));
        assert_eq!(parts, [Part::Audio]);
        assert!(matches!(
            segments(&parts, false).as_slice(),
            [Segment::Other(Part::Audio)]
        ));
        let mut live = LiveTurns::default();
        update(
            &mut live,
            json!({"sessionUpdate":"user_message_chunk", "content":{"type":"audio", "data":"", "mimeType":"audio/wav"}}),
        );
        assert_eq!(live.turns[0].parts, [Part::Audio]);
    }

    fn update(turns: &mut LiveTurns, update: Value) {
        turns.update(&json!({"sessionId": "session", "update": update}), 0);
    }

    fn tool(turns: &LiveTurns) -> (&str, Value, Option<&ToolCallStatus>) {
        let [turn] = turns.turns.as_slice() else {
            panic!("expected one turn")
        };
        let [
            Part::Tool {
                title,
                detail: Some(detail),
                status,
                ..
            },
        ] = turn.parts.as_slice()
        else {
            panic!("expected one tool with details")
        };
        (
            title,
            serde_json::from_str(detail).expect("detail json"),
            status.as_ref(),
        )
    }

    #[test]
    fn tool_content_and_partial_updates_preserve_details() {
        let mut turns = LiveTurns::default();
        update(
            &mut turns,
            json!({"sessionUpdate":"tool_call", "toolCallId":"tool",
            "title":"Run", "status":"in_progress", "rawInput":{"command":"run"}}),
        );
        update(
            &mut turns,
            json!({"sessionUpdate":"tool_call_update", "toolCallId":"tool",
            "content":[{"type":"content", "content":{"type":"text", "text":"result"}}]}),
        );
        let (title, value, status) = tool(&turns);
        assert_eq!(title, "Run");
        assert_eq!(status, Some(&ToolCallStatus::InProgress));
        assert_eq!(value["content"][0]["content"]["text"], "result");
        assert_eq!(value["rawInput"]["command"], "run");
        assert!(value.get("rawOutput").is_none());
        update(
            &mut turns,
            json!({"sessionUpdate":"tool_call_update", "toolCallId":"tool",
            "status":"completed", "rawOutput":{"ok":true}}),
        );
        let (title, value, status) = tool(&turns);
        assert_eq!(title, "Run");
        assert_eq!(status, Some(&ToolCallStatus::Completed));
        assert_eq!(value["content"][0]["content"]["text"], "result");
        assert_eq!(value["rawInput"]["command"], "run");
        assert_eq!(value["rawOutput"]["ok"], true);
    }

    #[test]
    fn standalone_subagent_is_promoted_by_tool_reports() {
        let mut turns = LiveTurns::default();
        update(
            &mut turns,
            json!({"sessionUpdate":"agent_message_chunk", "content":{"type":"text", "text":"start"}}),
        );
        // This is the row emitted by an unmatched subagent utility event.
        turns.turns[0].parts.push(Part::Tool {
            id: "delegate".into(),
            title: "Agent".into(),
            location: None,
            detail: Some("description".into()),
            status: None,
            delegation: true,
        });
        assert!(matches!(
            &segments(&turns.turns[0].parts, true)[1],
            Segment::Other(Part::Tool { delegation: true, .. })
        ));

        update(
            &mut turns,
            json!({"sessionUpdate":"tool_call", "toolCallId":"delegate", "title":"Delegate",
                "status":"in_progress", "rawInput":{"path":"src/main.rs"}}),
        );
        update(
            &mut turns,
            json!({"sessionUpdate":"tool_call_update", "toolCallId":"delegate",
                "status":"completed", "rawOutput":{"ok":true}}),
        );
        let parts = &turns.turns[0].parts;
        assert_eq!(parts.len(), 2);
        assert!(matches!(&parts[1], Part::Tool {
            id, title, location: Some(location), status: Some(ToolCallStatus::Completed),
            delegation: true, detail: Some(detail),
        } if id == "delegate" && title == "Delegate" && location == "src/main.rs"
            && serde_json::from_str::<Value>(detail).unwrap()["rawOutput"]["ok"] == true));
        assert!(matches!(&segments(parts, false)[1], Segment::Activity(items) if items.len() == 1));
    }

    #[test]
    fn malformed_required_fields_are_rejected() {
        let mut turns = LiveTurns::default();
        for malformed in [
            json!({"sessionUpdate":"agent_message_chunk", "content":{"type":"image"}}),
            json!({"sessionUpdate":"tool_call", "toolCallId":"tool"}),
            json!({"sessionUpdate":"tool_call_update", "title":"missing id"}),
        ] {
            update(&mut turns, malformed);
            assert!(turns.turns.is_empty());
        }
    }

    #[test]
    fn showing_subagents_splits_activity_without_reordering() {
        let tool = |delegation| Part::Tool {
            id: "id".into(),
            title: "tool".into(),
            location: None,
            detail: None,
            status: None,
            delegation,
        };
        let parts = vec![
            Part::Text("before".into()),
            Part::Thought("one".into()),
            tool(false),
            tool(true),
            Part::Thought("two".into()),
            Part::Text("after".into()),
        ];
        assert_eq!(segments(&parts, false).len(), 3);
        let groups = segments(&parts, true);
        assert_eq!(groups.len(), 5);
        assert!(matches!(&groups[0], Segment::Other(Part::Text(_))));
        assert!(matches!(&groups[1], Segment::Activity(items) if items.len() == 2));
        assert!(matches!(
            &groups[2],
            Segment::Other(Part::Tool { delegation: true, .. })
        ));
        assert!(matches!(&groups[3], Segment::Activity(items) if items.len() == 1));
        assert!(matches!(&groups[4], Segment::Other(Part::Text(_))));
    }

    #[test]
    fn saved_parts_keep_activity_between_prose() {
        let parts = saved_parts(&json!({"parts": [
            {"kind": "text", "text": "before"},
            {"kind": "thought", "text": "thinking"},
            {"kind": "tool_call", "update": {"toolCallId": "a", "title": "Read", "status": "completed"}},
            {"kind": "text", "text": "after"}
        ]}));
        assert_eq!(parts.len(), 4);
        assert!(matches!(&parts[0], Part::Text(text) if text == "before"));
        assert!(matches!(&parts[1], Part::Thought(text) if text == "thinking"));
        assert!(matches!(&parts[2], Part::Tool { title, delegation: false, .. } if title == "Read"));
        assert!(matches!(&parts[3], Part::Text(text) if text == "after"));
        assert!(matches!(&segments(&parts, false)[1], Segment::Activity(items) if items.len() == 2));
    }

    #[test]
    fn other_saved_kinds_split_activity_runs() {
        let parts = saved_parts(&json!({"parts": [
            {"kind": "thought", "text": "first"},
            {"kind": "other", "text": "not activity"},
            {"kind": "thought", "text": "second"}
        ]}));
        let groups = segments(&parts, false);
        assert_eq!(groups.len(), 3);
        assert!(matches!(&groups[0], Segment::Activity(items) if items.len() == 1));
        assert!(matches!(&groups[1], Segment::Other(_)));
        assert!(matches!(&groups[2], Segment::Activity(items) if items.len() == 1));
    }
}
