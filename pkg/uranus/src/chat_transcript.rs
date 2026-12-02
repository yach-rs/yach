//! Shapes a conversation's events into the turns the Chat screen shows: saved turns as the
//! host returned them, and live turns built up from the Discuss bridge's stream events.

use agent_client_protocol::v1::schema::{
    ContentBlock, EmbeddedResourceResource, SessionNotification, SessionUpdate, ToolCallContent, ToolCallUpdate,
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
}

impl TurnId {
    /// The identity the row carries in the view and returns in its callbacks.
    pub(crate) fn key(&self) -> String {
        match self {
            Self::Saved { position } => ["p", &position.to_string()].join(":"),
            Self::Live { epoch, offset } => ["l", &epoch.to_string(), &offset.to_string()].join(":"),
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
        detail: Option<String>,
    },
    Resource(String),
    Image,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Turn {
    pub(crate) id: TurnId,
    pub(crate) role: Role,
    pub(crate) status: Status,
    pub(crate) parts: Vec<Part>,
    /// The agent's own words, unformatted; what Save keeps.
    pub(crate) response: String,
    pub(crate) at_ms: Option<i64>,
}

impl Turn {
    /// Whether the turn is a finished agent reply with words to save.
    pub(crate) fn saveable(&self) -> bool {
        self.role == Role::Assistant && self.status == Status::Complete && !self.response.trim().is_empty()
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
    let text = saved_text(&content);
    Turn {
        id: TurnId::Saved {
            position: record.position,
        },
        role,
        status,
        response: if role == Role::Assistant {
            text.clone()
        } else {
            String::new()
        },
        parts: if text.is_empty() {
            Vec::new()
        } else {
            vec![Part::Text(text)]
        },
        at_ms: Some(record.created_at),
    }
}

fn saved_text(content: &Value) -> String {
    if let Some(parts) = content.get("parts").and_then(Value::as_array) {
        return parts
            .iter()
            .filter_map(|part| match part.get("kind").and_then(Value::as_str) {
                Some("text") => part.get("text").and_then(Value::as_str),
                Some("content") => part
                    .get("block")
                    .filter(|block| block.get("type").and_then(Value::as_str) == Some("text"))
                    .and_then(|block| block.get("text"))
                    .and_then(Value::as_str),
                _ => None,
            })
            .collect();
    }
    content
        .get("text")
        .and_then(Value::as_str)
        .or_else(|| content.as_str())
        .unwrap_or_default()
        .to_owned()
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
                if let DiscussUtilityPayload::Subagent { subagent } = &utility.payload
                    && let Some(turn) = self.turns.last_mut()
                {
                    let part = Part::Tool {
                        id: subagent.capture_id.clone(),
                        title: subagent.agent_name.clone(),
                        detail: subagent
                            .description
                            .clone()
                            .or_else(|| subagent.fallback_capability.clone()),
                    };
                    let held = turn
                        .parts
                        .iter_mut()
                        .find(|held| matches!(held, Part::Tool { id, .. } if *id == subagent.capture_id));
                    match held {
                        Some(held) => *held = part,
                        None => turn.parts.push(part),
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
                response: String::new(),
                at_ms: None,
            });
        }
        let Some(turn) = self.turns.last_mut() else { return };
        if turn.role == Role::Assistant
            && let Part::Text(text) = &part
        {
            turn.response.push_str(text);
        }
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
        let held = self
            .turns
            .iter_mut()
            .rev()
            .flat_map(|turn| turn.parts.iter_mut())
            .find(|part| matches!(part, Part::Tool { id: held, .. } if *held == id));
        if let Some(Part::Tool { title, detail, .. }) = held {
            if let Some(new_title) = fields.title {
                *title = new_title;
            }
            merge_tool_detail(detail, fields.content, fields.raw_input, fields.raw_output);
            return None;
        }
        let title = fields.title?;
        let mut detail = None;
        merge_tool_detail(&mut detail, fields.content, fields.raw_input, fields.raw_output);
        Some(Part::Tool { id, title, detail })
    }
}

fn content_part(content: ContentBlock, thought: bool) -> Option<Part> {
    match content {
        ContentBlock::Text(text) if thought => Some(Part::Thought(text.text)),
        ContentBlock::Text(text) => Some(Part::Text(text.text)),
        ContentBlock::Image(_) => Some(Part::Image),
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

    fn update(turns: &mut LiveTurns, update: Value) {
        turns.update(&json!({"sessionId": "session", "update": update}), 0);
    }

    fn tool(turns: &LiveTurns) -> (&str, Value) {
        let [turn] = turns.turns.as_slice() else {
            panic!("expected one turn")
        };
        let [
            Part::Tool {
                title,
                detail: Some(detail),
                ..
            },
        ] = turn.parts.as_slice()
        else {
            panic!("expected one tool with details")
        };
        (title, serde_json::from_str(detail).expect("detail json"))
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
        let (title, value) = tool(&turns);
        assert_eq!(title, "Run");
        assert_eq!(value["content"][0]["content"]["text"], "result");
        assert_eq!(value["rawInput"]["command"], "run");
        assert!(value.get("rawOutput").is_none());
        update(
            &mut turns,
            json!({"sessionUpdate":"tool_call_update", "toolCallId":"tool",
            "status":"completed", "rawOutput":{"ok":true}}),
        );
        let (title, value) = tool(&turns);
        assert_eq!(title, "Run");
        assert_eq!(value["content"][0]["content"]["text"], "result");
        assert_eq!(value["rawInput"]["command"], "run");
        assert_eq!(value["rawOutput"]["ok"], true);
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
}
