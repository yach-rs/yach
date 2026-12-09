//! Ticket-owned chat collection.

use std::path::Path;

use aves::bus::BusRpcContext;
use aves::utils::database::connect_database;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use corv::{
    DiscussChatTurnRecord, DiscussError, DiscussSessionId, DiscussStreamingService, ExportSessionHistoryInput,
    LoadSessionInput, SessionHistoryOutput, SessionLoadOutput, dispatch_load_session,
};
use serde_json::Value;

use crate::ticket::{TicketError, TicketId};
use crate::utils::database::open_local_db;

use super::artifact::{ChatEventKind, ChatEventRow, ChatRow, PrivateArtifact};

const SESSIONS: &str = include_str!("../queries/archive_collect_chats.sql");

/// Capture only sessions owned by this ticket, independently of cancellation state.
pub(super) async fn collect_chats(
    root: &Path,
    context: &BusRpcContext,
    discuss: Option<&dyn DiscussStreamingService>,
    ticket: &TicketId,
    artifact: &mut PrivateArtifact,
) -> Result<(), TicketError> {
    let source = BusChatSource { context, discuss };
    collect_chats_from(root, &source, ticket, artifact).await
}

trait ChatSource {
    fn load(&self, session: DiscussSessionId) -> impl Future<Output = Result<SessionLoadOutput, DiscussError>> + Send;
    fn export(&self, session: DiscussSessionId) -> impl Future<Output = Option<SessionHistoryOutput>> + Send;
}

struct BusChatSource<'a> {
    context: &'a BusRpcContext,
    discuss: Option<&'a dyn DiscussStreamingService>,
}

impl ChatSource for BusChatSource<'_> {
    async fn load(&self, session: DiscussSessionId) -> Result<SessionLoadOutput, DiscussError> {
        dispatch_load_session(
            self.context,
            LoadSessionInput {
                discuss_session_id: session,
                page: None,
            },
        )
        .await
    }

    async fn export(&self, session: DiscussSessionId) -> Option<SessionHistoryOutput> {
        match self.discuss {
            Some(service) => service
                .export_session_history(ExportSessionHistoryInput {
                    discuss_session_id: session,
                })
                .await
                .ok(),
            None => None,
        }
    }
}

async fn collect_chats_from(
    root: &Path,
    source: &(impl ChatSource + Sync),
    ticket: &TicketId,
    artifact: &mut PrivateArtifact,
) -> Result<(), TicketError> {
    let db = open_local_db(root).await?;
    let connection = connect_database(&db).await?;
    let mut rows = connection.query(SESSIONS, (ticket.0.as_str(),)).await?;
    let mut sessions = Vec::new();
    while let Some(row) = rows.next().await? {
        sessions.push((row.get::<String>(0)?, row.get::<i64>(1)? != 0));
    }
    drop(rows);
    for (id, recovery) in sessions {
        let Ok(session_id) = id.parse::<DiscussSessionId>() else {
            continue;
        };
        let loaded = source.load(session_id).await;
        let history = source.export(session_id).await;
        let (session, turns, subagents, replay) = match (loaded, history) {
            (Ok(_saved), Some(history)) => (history.session, history.turns, history.subagents, history.replay_json),
            (Ok(saved), None) => (saved.session, saved.turns, saved.subagents, Vec::new()),
            (Err(_), Some(history)) => (history.session, history.turns, history.subagents, history.replay_json),
            (Err(error), None) => {
                tracing::warn!(%error, %id, "Archived chat could not be loaded");
                continue;
            }
        };
        let Ok(mut metadata) = serde_json::to_value(&session) else {
            continue;
        };
        if let (Some(object), Ok(children)) = (metadata.as_object_mut(), serde_json::to_value(&subagents)) {
            object.insert("subagents".into(), children);
        }
        let messages = if replay.is_empty() {
            turns.into_iter().flat_map(saved_events).collect()
        } else {
            let mut events: Vec<_> = replay
                .into_iter()
                .enumerate()
                .map(|(position, event)| {
                    let content = serde_json::from_str(&event).unwrap_or(Value::String(event));
                    let kind = replay_kind(&content);
                    let attachments = attachments(&content);
                    ChatEventRow {
                        kind,
                        position: position as i64,
                        timestamp: None,
                        content,
                        attachments,
                    }
                })
                .collect();
            events.extend(turns.into_iter().flat_map(saved_events));
            events
        };
        let provider = session.agent_name.clone();
        for child in subagents {
            let Some(child_id) = child.child_session_id.clone() else {
                continue;
            };
            let Ok(child_metadata) = serde_json::to_value(&child) else {
                continue;
            };
            artifact.chats.push(ChatRow {
                id: child_id,
                parent_id: Some(id.clone()),
                recovery: false,
                provider: provider.clone(),
                session_metadata: child_metadata,
                messages: Vec::new(),
            });
        }
        artifact.chats.push(ChatRow {
            id,
            parent_id: None,
            recovery,
            provider,
            session_metadata: metadata,
            messages,
        });
    }
    Ok(())
}

fn saved_events(turn: DiscussChatTurnRecord) -> Vec<ChatEventRow> {
    let content: Value = serde_json::from_str(&turn.content_json).unwrap_or(Value::String(turn.content_json));
    if turn.role == "elicitation" && content.get("status").is_some() {
        let event_content = serde_json::json!({"role": turn.role, "turn": content});
        return [ChatEventKind::Question, ChatEventKind::ElicitationAnswer]
            .into_iter()
            .map(|kind| ChatEventRow {
                kind,
                position: turn.position,
                timestamp: Some(turn.created_at),
                attachments: attachments(&event_content),
                content: event_content.clone(),
            })
            .collect();
    }
    let kind = match turn.role.as_str() {
        "permission" => ChatEventKind::Permission,
        "elicitation" if content.get("answer").is_some_and(|value| !value.is_null()) => {
            ChatEventKind::ElicitationAnswer
        }
        "elicitation" => ChatEventKind::Question,
        "notification" => ChatEventKind::ToolActivity,
        _ => ChatEventKind::Message,
    };
    let mut events = Vec::new();
    if let Some(parts) = content.get("parts").and_then(Value::as_array) {
        for part in parts {
            let part_kind = if part.get("kind").and_then(Value::as_str) == Some("tool_call") {
                ChatEventKind::ToolActivity
            } else {
                kind.clone()
            };
            let event_content = serde_json::json!({"role": turn.role, "part": part});
            events.push(ChatEventRow {
                kind: part_kind,
                position: turn.position,
                timestamp: Some(turn.created_at),
                attachments: attachments(part),
                content: event_content,
            });
        }
    }
    if events.is_empty() {
        let event_content = serde_json::json!({"role": turn.role, "turn": content});
        events.push(ChatEventRow {
            kind,
            position: turn.position,
            timestamp: Some(turn.created_at),
            attachments: attachments(&event_content),
            content: event_content,
        });
    }
    events
}

fn replay_kind(content: &Value) -> ChatEventKind {
    match content.get("kind").and_then(Value::as_str) {
        Some("permissionRequested") => ChatEventKind::Permission,
        Some("elicitationRequested") => ChatEventKind::Question,
        Some("utilityUpdate") => ChatEventKind::ToolActivity,
        Some("agentMessage")
            if matches!(
                content
                    .pointer("/payload/dispatch/params/update/sessionUpdate")
                    .and_then(Value::as_str),
                Some("tool_call" | "tool_call_update")
            ) =>
        {
            ChatEventKind::ToolActivity
        }
        _ => ChatEventKind::Message,
    }
}

/// Extract embedded ACP image and binary resource content, without dereferencing links.
fn attachments(content: &Value) -> Vec<Vec<u8>> {
    fn visit(value: &Value, output: &mut Vec<Vec<u8>>) {
        match value {
            Value::Array(values) => {
                for value in values {
                    visit(value, output);
                }
            }
            Value::Object(object) => {
                let kind = object
                    .get("type")
                    .or_else(|| object.get("kind"))
                    .and_then(Value::as_str);
                if matches!(kind, Some("image" | "audio" | "blob")) {
                    if let Some(encoded) = object
                        .get("data")
                        .or_else(|| object.get("blob"))
                        .and_then(Value::as_str)
                        && let Ok(bytes) = STANDARD.decode(encoded)
                    {
                        output.push(bytes);
                    }
                } else if let Some(encoded) = object.get("blob").and_then(Value::as_str)
                    && let Ok(bytes) = STANDARD.decode(encoded)
                {
                    output.push(bytes);
                }
                for value in object.values() {
                    visit(value, output);
                }
            }
            _ => {}
        }
    }
    let mut result = Vec::new();
    visit(content, &mut result);
    result
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::{attachments, replay_kind, saved_events};
    use crate::ticket::archive_artifact::artifact::ChatEventKind;
    use corv::{DiscussChatTurnRecord, DiscussError, DiscussSessionId, SessionHistoryOutput, SessionLoadOutput};
    use serde_json::json;

    struct HistoryService {
        load: Mutex<Option<SessionLoadOutput>>,
        history: Mutex<Option<SessionHistoryOutput>>,
    }

    impl super::ChatSource for HistoryService {
        async fn load(&self, _: DiscussSessionId) -> Result<SessionLoadOutput, DiscussError> {
            self.load
                .lock()
                .unwrap()
                .take()
                .ok_or(DiscussError::ChannelSend)
        }
        async fn export(&self, _: DiscussSessionId) -> Option<SessionHistoryOutput> {
            self.history.lock().unwrap().take()
        }
    }

    #[tokio::test]
    async fn collector_handles_load_and_export_independently_and_excludes_other_tickets() {
        use crate::ticket::{
            TicketId,
            archive_artifact::artifact::{PrivateArtifact, TicketRow},
        };
        use aves::utils::database::connect_database;
        use corv::{DiscussSessionInfo, DiscussSubagentRecord, DiscussSubagentSurfaceState};

        let dir = tempfile::tempdir().unwrap();
        crate::utils::migrations::apply_all_migrations(dir.path())
            .await
            .unwrap();
        let db = crate::utils::database::open_local_db(dir.path())
            .await
            .unwrap();
        let connection = connect_database(&db).await.unwrap();
        let session = DiscussSessionId::new();
        let other = DiscussSessionId::new();
        for (ticket, id) in [("ticket-1", session), ("ticket-2", other)] {
            connection.execute("INSERT INTO tickets (id, project_id, title, state, current_stage, shape_path) VALUES (?1, 'project-1', 'ticket', '\"active\"', 1, '')", (ticket,)).await.unwrap();
            connection.execute("INSERT INTO sonya_scope_sessions (scope_kind, ticket_id, provider, session_id, created_at, updated_at) VALUES ('ticket', ?1, 'agent', ?2, 0, 0)", (ticket, id.to_string())).await.unwrap();
            connection
                .execute("INSERT INTO ticket_archives (ticket_id) VALUES (?1)", (ticket,))
                .await
                .unwrap();
            connection
                .execute(
                    "INSERT INTO ticket_archive_sessions (ticket_id, session_id) VALUES (?1, ?2)",
                    (ticket, id.to_string()),
                )
                .await
                .unwrap();
        }
        let info = DiscussSessionInfo {
            launch_limitations: vec![],
            active_turn: false,
            is_task_session: false,
            team_leader_id: None,
            discuss_session_id: session,
            session_name: "chat".into(),
            agent_name: "agent".into(),
            acp_session_id: None,
            display_title: None,
            last_user_prompt: None,
            latest_todo_snapshot_json: None,
            latest_config_options_json: None,
            available_commands_json: None,
            first_prompt_at: None,
            last_interaction_at: None,
        };
        let child = DiscussSubagentRecord {
            capture_id: "capture".into(),
            child_session_id: Some("child".into()),
            agent_name: "agent".into(),
            description: None,
            fallback_capability: None,
            surface_state: DiscussSubagentSurfaceState::Live,
            last_updated_at: 0,
        };
        let saved = DiscussChatTurnRecord {
            discuss_session_id: session,
            position: 1,
            role: "user".into(),
            acp_session_id: None,
            content_json: json!({"text":"saved"}).to_string(),
            created_at: 1,
        };
        let answer = DiscussChatTurnRecord {
            discuss_session_id: session,
            position: 2,
            role: "elicitation".into(),
            acp_session_id: None,
            content_json: json!({"message":"Proceed?", "answer":null, "status":"cancelled"}).to_string(),
            created_at: 2,
        };
        for (load_ok, export_ok, replay_ok) in [
            (true, true, true),
            (true, false, false),
            (false, true, true),
            (false, false, false),
            (true, true, false),
        ] {
            let load = SessionLoadOutput {
                session: info.clone(),
                turns: vec![saved.clone()],
                subagents: vec![child.clone()],
                earlier: None,
            };
            let history = SessionHistoryOutput {
                session: info.clone(),
                turns: if replay_ok {
                    vec![answer.clone()]
                } else {
                    vec![saved.clone(), answer.clone()]
                },
                subagents: vec![child.clone()],
                replay_json: if replay_ok {
                    vec![json!({"kind":"agentMessage"}).to_string()]
                } else {
                    vec![]
                },
            };
            let service = HistoryService {
                load: Mutex::new(load_ok.then_some(load)),
                history: Mutex::new(export_ok.then_some(history)),
            };
            let mut artifact = PrivateArtifact {
                ticket: TicketRow {
                    id: "ticket-1".into(),
                    project_id: "project-1".into(),
                    title: "ticket".into(),
                    final_state: "active".into(),
                    current_stage: 1,
                },
                fields: vec![],
                shapes: vec![],
                reopen_history: vec![],
                provenance: vec![],
                receipts: vec![],
                tasks: vec![],
                stage_plans: vec![],
                reviews: vec![],
                builds: vec![],
                documents: vec![],
                gallery: vec![],
                chats: vec![],
                patches: vec![],
                accepted_tree: None,
            };
            super::collect_chats_from(dir.path(), &service, &TicketId("ticket-1".into()), &mut artifact)
                .await
                .unwrap();
            if !load_ok && !export_ok {
                assert!(artifact.chats.is_empty());
                continue;
            }
            assert_eq!(artifact.chats.len(), 2);
            assert!(
                artifact
                    .chats
                    .iter()
                    .all(|chat| chat.id != other.to_string())
            );
            assert!(
                artifact
                    .chats
                    .iter()
                    .any(|chat| chat.id == "child" && chat.parent_id.as_deref() == Some(session.to_string().as_str()))
            );
            let parent = artifact
                .chats
                .iter()
                .find(|chat| chat.id == session.to_string())
                .unwrap();
            if export_ok {
                assert_eq!(parent.messages.len(), 3);
                assert!(matches!(parent.messages[0].kind, ChatEventKind::Message));
                assert!(
                    parent
                        .messages
                        .iter()
                        .any(|event| matches!(event.kind, ChatEventKind::ElicitationAnswer))
                );
            } else {
                assert_eq!(parent.messages.len(), 1);
                assert!(parent.messages[0].content.to_string().contains("saved"));
            }
        }
    }

    #[test]
    fn classifies_replay_tools_and_extracts_embedded_content() {
        let event = json!({"kind":"agentMessage", "payload":{"dispatch":{"params":{"update":{"sessionUpdate":"tool_call", "content":{"type":"image", "data":"AQI="}}}}}});
        assert!(matches!(replay_kind(&event), ChatEventKind::ToolActivity));
        assert_eq!(attachments(&event), vec![vec![1, 2]]);
        assert!(matches!(
            replay_kind(&json!({"kind":"elicitationRequested"})),
            ChatEventKind::Question
        ));
    }

    #[test]
    fn saved_parts_keep_tools_and_images() {
        let turn = DiscussChatTurnRecord {
            discuss_session_id: DiscussSessionId::new(),
            position: 2,
            role: "assistant".into(),
            acp_session_id: None,
            content_json: json!({"parts":[{"kind":"image", "data":"AQI="},{"kind":"tool_call", "update":{}}]})
                .to_string(),
            created_at: 3,
        };
        let events = saved_events(turn);
        assert_eq!(events[0].attachments, vec![vec![1, 2]]);
        assert!(matches!(events[1].kind, ChatEventKind::ToolActivity));
    }

    #[test]
    fn terminal_elicitation_keeps_question_and_declined_answer() {
        let turn = DiscussChatTurnRecord {
            discuss_session_id: DiscussSessionId::new(),
            position: 2,
            role: "elicitation".into(),
            acp_session_id: None,
            content_json: json!({"message":"Proceed?", "answer":null, "status":"declined"}).to_string(),
            created_at: 3,
        };
        let events = saved_events(turn);
        assert_eq!(events.len(), 2);
        assert!(matches!(events[0].kind, ChatEventKind::Question));
        assert!(matches!(events[1].kind, ChatEventKind::ElicitationAnswer));
    }
}
