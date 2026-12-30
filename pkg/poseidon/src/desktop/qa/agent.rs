//! The Showcase replay agent: an ACP agent that plays scripted turns instead of calling a model.
//!
//! It sits in the provider slot a real harness would occupy. Tool steps call Yach's real MCP
//! servers, which Corv hands to every session, so the records they create are real.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, PoisonError};

use agent_client_protocol::v1::schema::{
    AgentCapabilities, CancelNotification, ContentBlock, ContentChunk, InitializeRequest, InitializeResponse,
    LoadSessionRequest, LoadSessionResponse, McpCapabilities, McpServer, McpServerHttp, NewSessionRequest,
    NewSessionResponse, Plan, PlanEntry, PlanEntryPriority, PlanEntryStatus, PromptRequest, PromptResponse,
    SessionCapabilities, SessionId, SessionNotification, SessionSystemPromptCapabilities, SessionUpdate, StopReason,
    ToolCall, ToolCallStatus, ToolCallUpdate, ToolCallUpdateFields, ToolKind,
};
use agent_client_protocol::{Agent, Stdio};
use hades::utils::error::{QaError, YachError};
use rmcp::ServiceExt;
use rmcp::model::{CallToolRequestParams, CallToolResult};
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use serde::Deserialize;
use serde_json::Value;
use uuid::Uuid;

/// Directory where the agent marks each finished turn, so the QA profile knows when to continue.
pub(super) const DONE_DIR_ENV: &str = "YACH_SHOWCASE_DONE_DIR";

/// Every scripted conversation, embedded so the agent needs no repository path.
const SCRIPTS: [&str; 6] = [
    include_str!("showcase/chores.json"),
    include_str!("showcase/builds.json"),
    include_str!("showcase/tasks.json"),
    include_str!("showcase/receipts.json"),
    include_str!("showcase/research.json"),
    include_str!("showcase/full.json"),
];

/// One scripted turn, chosen when a prompt contains `prompt`.
#[derive(Deserialize)]
struct Turn {
    prompt: String,
    steps: Vec<Step>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", tag = "type")]
enum Step {
    Thought {
        text: String,
    },
    Message {
        text: String,
    },
    /// Plan entries as `[content, status]`, status one of pending, in_progress, completed.
    Plan {
        entries: Vec<(String, PlanEntryStatus)>,
    },
    /// Calls an MCP tool; `{{name}}` in string arguments is replaced by an earlier binding.
    Tool {
        title: String,
        kind: ToolKind,
        tool: String,
        #[serde(default)]
        arguments: BTreeMap<String, Value>,
        /// Binding name to a path into the tool result, for later steps; see [`select`].
        #[serde(default)]
        bind: BTreeMap<String, String>,
    },
}

#[derive(Default)]
struct SessionState {
    servers: Vec<McpServerHttp>,
    bindings: BTreeMap<String, String>,
}

type Sessions = Arc<Mutex<HashMap<SessionId, SessionState>>>;

/// Serves ACP over stdio until the client disconnects.
pub(super) fn run() -> Result<(), YachError> {
    let turns: Vec<Turn> = SCRIPTS
        .iter()
        .map(|script| serde_json::from_str::<Vec<Turn>>(script))
        .collect::<Result<Vec<_>, _>>()
        .map_err(QaError::from)?
        .into_iter()
        .flatten()
        .collect();
    let turns = Arc::new(turns);
    let sessions: Sessions = Arc::default();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime
        .block_on(serve(turns, sessions))
        .map_err(|error| QaError::Session(error.to_string()).into())
}

async fn serve(turns: Arc<Vec<Turn>>, sessions: Sessions) -> agent_client_protocol::Result<()> {
    let (new_sessions, load_sessions, prompt_sessions) = (sessions.clone(), sessions.clone(), sessions);
    Agent
        .v1()
        .name("showcase")
        .on_receive_request(
            async move |initialize: InitializeRequest, responder, _cx| {
                responder.respond(
                    InitializeResponse::new(initialize.protocol_version).agent_capabilities(
                        AgentCapabilities::new()
                            .load_session(true)
                            .mcp_capabilities(McpCapabilities::new().http(true))
                            // Team sessions deliver their leader's instructions as a system prompt.
                            .session_capabilities(
                                SessionCapabilities::new().system_prompt(SessionSystemPromptCapabilities::new()),
                            ),
                    ),
                )
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |request: NewSessionRequest, responder, _cx| {
                let id = SessionId::new(Uuid::new_v4().to_string());
                lock(&new_sessions).insert(
                    id.clone(),
                    SessionState {
                        servers: http_servers(request.mcp_servers),
                        ..SessionState::default()
                    },
                );
                responder.respond(NewSessionResponse::new(id))
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            // Corv keeps its own transcript, so a load only refreshes the session's MCP servers when supplied.
            async move |request: LoadSessionRequest, responder, _cx| {
                let servers = http_servers(request.mcp_servers);
                let mut sessions = lock(&load_sessions);
                let entry = sessions.entry(request.session_id).or_default();
                if !servers.is_empty() {
                    entry.servers = servers;
                }
                responder.respond(LoadSessionResponse::new())
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |request: PromptRequest, responder, cx| {
                let text = prompt_text(&request.prompt);
                let session = request.session_id.clone();
                let send =
                    |update: SessionUpdate| cx.send_notification(SessionNotification::new(session.clone(), update));
                match turns.iter().find(|turn| text.contains(&turn.prompt)) {
                    Some(turn) => {
                        for (index, step) in turn.steps.iter().enumerate() {
                            play(step, index, &session, &prompt_sessions, &send).await?;
                        }
                        if let Some(directory) = std::env::var_os(DONE_DIR_ENV) {
                            let directory = std::path::PathBuf::from(directory);
                            let marked = std::fs::create_dir_all(&directory)
                                .and_then(|()| std::fs::write(directory.join(marker(&turn.prompt)), b""));
                            if let Err(error) = marked {
                                tracing::warn!(%error, "Showcase turn marker was not written");
                            }
                        }
                    }
                    None => send(SessionUpdate::AgentMessageChunk(chunk(
                        "This showcase agent has no scripted reply for that prompt.",
                    )))?,
                }
                responder.respond(PromptResponse::new(StopReason::EndTurn))
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_notification(
            async |_: CancelNotification, _cx| Ok(()),
            agent_client_protocol::on_receive_notification!(),
        )
        .connect_to(Stdio::new())
        .await
}

/// The file name marking that the turn for `prompt` has finished.
pub(super) fn marker(prompt: &str) -> String {
    blake3::hash(prompt.as_bytes()).to_hex()[..16].to_owned()
}

/// Plays one step, sending its updates through `send`.
async fn play(
    step: &Step,
    index: usize,
    session: &SessionId,
    sessions: &Sessions,
    send: &impl Fn(SessionUpdate) -> agent_client_protocol::Result<()>,
) -> agent_client_protocol::Result<()> {
    match step {
        Step::Thought { text } => send(SessionUpdate::AgentThoughtChunk(chunk(text))),
        Step::Message { text } => send(SessionUpdate::AgentMessageChunk(chunk(text))),
        Step::Plan { entries } => send(SessionUpdate::Plan(Plan::new(
            entries
                .iter()
                .map(|(content, status)| PlanEntry::new(content.clone(), PlanEntryPriority::Medium, status.clone()))
                .collect(),
        ))),
        Step::Tool {
            title,
            kind,
            tool,
            arguments,
            bind,
        } => {
            let call_id = format!("showcase-{}-{index}", Uuid::new_v4());
            let (servers, bindings) = {
                let sessions = lock(sessions);
                let state = sessions.get(session);
                (
                    state.map(|state| state.servers.clone()).unwrap_or_default(),
                    state
                        .map(|state| state.bindings.clone())
                        .unwrap_or_default(),
                )
            };
            let arguments: serde_json::Map<String, Value> = arguments
                .iter()
                .map(|(key, value)| (key.clone(), substitute(value, &bindings)))
                .collect();
            send(SessionUpdate::ToolCall(
                ToolCall::new(call_id.clone(), title.clone())
                    .kind(*kind)
                    .status(ToolCallStatus::InProgress)
                    .raw_input(Value::Object(arguments.clone())),
            ))?;
            let (status, output) = match call_tool(&servers, tool, arguments).await {
                Ok(output) => (ToolCallStatus::Completed, output),
                Err(message) => (ToolCallStatus::Failed, Value::String(message)),
            };
            if let Some(state) = lock(sessions).get_mut(session) {
                for (name, pointer) in bind {
                    if let Some(value) = select(&output, pointer) {
                        let text = value
                            .as_str()
                            .map_or_else(|| value.to_string(), str::to_owned);
                        state.bindings.insert(name.clone(), text);
                    }
                }
            }
            send(SessionUpdate::ToolCallUpdate(ToolCallUpdate::new(
                call_id,
                ToolCallUpdateFields::new()
                    .status(status)
                    .content(vec![pretty(&output).into()])
                    .raw_output(output),
            )))
        }
    }
}

/// Calls `tool` on whichever session MCP server lists it; returns its structured or JSON text result.
async fn call_tool(
    servers: &[McpServerHttp],
    tool: &str,
    arguments: serde_json::Map<String, Value>,
) -> Result<Value, String> {
    for server in servers {
        let mut config = StreamableHttpClientTransportConfig::with_uri(server.url.clone());
        let mut headers = HashMap::new();
        for header in &server.headers {
            if header.name.eq_ignore_ascii_case("authorization") {
                let token = header
                    .value
                    .strip_prefix("Bearer ")
                    .unwrap_or(&header.value);
                config = config.auth_header(token.to_owned());
            } else if let (Ok(name), Ok(value)) = (header.name.parse(), header.value.parse()) {
                headers.insert(name, value);
            }
        }
        let client = ()
            .serve(StreamableHttpClientTransport::from_config(
                config.custom_headers(headers),
            ))
            .await
            .map_err(|error| error.to_string())?;
        let listed = client
            .list_all_tools()
            .await
            .map_err(|error| error.to_string())?;
        if !listed.iter().any(|candidate| candidate.name == tool) {
            let _ = client.cancel().await;
            continue;
        }
        let result = client
            .call_tool(CallToolRequestParams::new(tool.to_owned()).with_arguments(arguments))
            .await
            .map_err(|error| error.to_string());
        let _ = client.cancel().await;
        return result.and_then(result_value);
    }
    let names: Vec<&str> = servers.iter().map(|server| server.name.as_str()).collect();
    Err(format!("no session MCP server offers {tool}; servers: {names:?}"))
}

/// The tool's structured or JSON text result; an error result is a failed call.
fn result_value(result: CallToolResult) -> Result<Value, String> {
    let failed = result.is_error == Some(true);
    let value = result_json(result);
    if failed || value.get("error").is_some() {
        return Err(pretty(&value));
    }
    Ok(value)
}

fn result_json(result: CallToolResult) -> Value {
    if let Some(structured) = result.structured_content {
        return structured;
    }
    let text: String = result
        .content
        .iter()
        .filter_map(|block| block.as_text().map(|text| text.text.as_str()))
        .collect();
    serde_json::from_str(&text).unwrap_or(Value::String(text))
}

/// Follows a `/`-separated path; `name[key=value]` picks the element of array `name` whose `key` equals `value`.
fn select<'a>(root: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('/')
        .filter(|segment| !segment.is_empty())
        .try_fold(root, |value, segment| match segment.split_once('[') {
            Some((name, filter)) => {
                let (key, wanted) = filter.strip_suffix(']')?.split_once('=')?;
                value.get(name)?.as_array()?.iter().find(|item| {
                    item.get(key).is_some_and(|field| {
                        field
                            .as_str()
                            .map_or_else(|| field.to_string() == wanted, |text| text == wanted)
                    })
                })
            }
            None => match value {
                Value::Array(items) => items.get(segment.parse::<usize>().ok()?),
                _ => value.get(segment),
            },
        })
}

fn substitute(value: &Value, bindings: &BTreeMap<String, String>) -> Value {
    match value {
        Value::String(text) => Value::String(bindings.iter().fold(text.clone(), |text, (name, bound)| {
            text.replace(&format!("{{{{{name}}}}}"), bound)
        })),
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| substitute(item, bindings))
                .collect(),
        ),
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(key, item)| (key.clone(), substitute(item, bindings)))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn http_servers(servers: Vec<McpServer>) -> Vec<McpServerHttp> {
    servers
        .into_iter()
        .filter_map(|server| match server {
            McpServer::Http(http) => Some(http),
            _ => None,
        })
        .collect()
}

fn prompt_text(blocks: &[ContentBlock]) -> String {
    blocks
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text(text) => Some(text.text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn chunk(text: &str) -> ContentChunk {
    ContentChunk::new(ContentBlock::from(text.to_owned()))
}

fn pretty(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_default(),
    }
}

fn lock(sessions: &Sessions) -> std::sync::MutexGuard<'_, HashMap<SessionId, SessionState>> {
    sessions.lock().unwrap_or_else(PoisonError::into_inner)
}
