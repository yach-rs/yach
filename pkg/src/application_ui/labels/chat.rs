use corv::{
    Effect, LaunchLimitation, LaunchLimitationReason, LaunchLimitationSubject, LaunchPermissionOutcome, Operation,
};

pub(crate) const TITLE: &str = "Chat";
pub(crate) const WORKSPACE_CHAT: &str = "Chat";
pub(crate) const NEW_SESSION: &str = "Start new session";
pub(crate) const MESSAGE_INPUT: &str = "Message input";
pub(crate) const SEND: &str = "Send";
pub(crate) const CANCEL: &str = "Cancel";
pub(crate) const COMMANDS: &str = "Commands";
pub(crate) const SUBAGENTS: &str = "Subagents";
pub(crate) const TODOS: &str = "Todos";
pub(crate) const TOOL_DETAILS: &str = "Tool details";
pub(crate) const PROVIDER_REQUIRED: &str = "Configure a provider in Settings to start a session.";
pub(crate) const COMMAND_SEARCH: &str = "Search advertised commands";
pub(crate) const COPY_MARKDOWN: &str = "Copy response as Markdown";
pub(crate) const SESSION_MENU: &str = "Conversation options";
pub(crate) const RENAME_SESSION: &str = "Rename conversation";
pub(crate) const REMOVE_SESSION: &str = "Remove conversation";
pub(crate) const BACK_TO_DASHBOARD: &str = "Back to dashboard";
pub(crate) const DEFAULT_SESSION_NAME: &str = "New chat";
pub(crate) const PROVIDERS_LOADING: &str = "Loading configured providers…";
pub(crate) const RETRY_PROVIDERS: &str = "Retry";
pub(crate) const SETTINGS_DISCUSS: &str = "Settings → Discuss";
pub(crate) const CHOOSE_PROVIDER: &str = "Choose a configured provider to start a session.";
pub(crate) const CONNECTION_STATE: &str = "Connection";
pub(crate) const SESSION_STARTING: &str = "Starting";
pub(crate) const SESSION_READY: &str = "Ready";
pub(crate) const SESSION_FAILED: &str = "Failed";
pub(crate) const SESSION_CANCELLED: &str = "Cancelled";
pub(crate) const SESSION_DISPOSED: &str = "Disposed";
pub(crate) const SESSION_STOPPED: &str = "Stopped";
pub(crate) const PROVIDER_RUNNING: &str = "Running";
pub(crate) const PROVIDER_STARTING: &str = "Starting";
pub(crate) const PROVIDER_RESTARTING: &str = "Restarting";
pub(crate) const PROVIDER_STOPPED: &str = "Stopped";
pub(crate) const QUEUED_MESSAGES: &str = "Queued messages will be sent after the active turn finishes.";
pub(crate) const QUEUED_SEND_FAILED: &str = "Queued text was retained because delivery failed.";
pub(crate) const RETRY_QUEUED_MESSAGES: &str = "Retry queued messages";
pub(crate) const RETURN_TO_CHAT: &str = "Return to current chat";
pub(crate) const SESSION_LIST: &str = "Recent conversations";
pub(crate) const SESSIONS_LOADING: &str = "Loading conversations…";
pub(crate) const COMPOSER_UNAVAILABLE: &str = "The composer is not ready.";
pub(crate) const SESSION_LIST_FAILED: &str = "Conversations could not be loaded.";
pub(crate) const RETRY_SESSIONS: &str = "Retry";
pub(crate) const NO_SAVED_SESSIONS: &str = "No saved conversations.";
pub(crate) const SAVED_HISTORY: &str = "Saved transcript";
pub(crate) const HISTORY_LOADING: &str = "Loading saved transcript…";
pub(crate) const HISTORY_FAILED: &str = "Saved transcript could not be loaded.";
pub(crate) const HISTORY_NOT_LOADED: &str = "Select a saved conversation to load its transcript.";
pub(crate) const NO_SAVED_TURNS: &str = "No saved turns.";
pub(crate) const SAVED_HISTORY_LIMIT: &str = "Showing the latest ten saved turns; earlier history may not be included.";
pub(crate) const OPTIONS_LOADING: &str = "Loading provider-advertised options…";
pub(crate) const OPTIONS_FAILED: &str = "Provider options could not be refreshed.";
pub(crate) const REMOVE_SESSION_TITLE: &str = "Remove this conversation?";
pub(crate) const REMOVE_SESSION_DESCRIPTION: &str = "This removes the local conversation record and its saved transcript. It does not send a turn-cancel or session-cancel request.";
pub(crate) const SAVE_RENAME: &str = "Save name";
pub(crate) const CANCEL_RENAME: &str = "Cancel rename";
pub(crate) const SESSION_ACTION_FAILED: &str = "The conversation change could not be completed.";
pub(crate) const RECONNECT_FAILED: &str = "The saved transcript loaded, but the live session could not reconnect.";
pub(crate) const RETRY_HISTORY: &str = "Retry history load";
pub(crate) const HISTORY_ONLY_SESSION: &str =
    "This saved conversation has no provider session and is available as history only.";
pub(crate) const UNREADABLE_SAVED_TURN: &str = "Saved turn content could not be interpreted.";
pub(crate) const STRUCTURED_TURN_CONTENT: &str =
    "This saved turn contains structured content not displayed in this view.";
pub(crate) const SAVED_PERMISSION: &str = "Saved permission request (not actionable).";
pub(crate) const SAVED_ELICITATION: &str = "Saved elicitation (not actionable).";
pub(crate) const PROVIDER_RUNTIME_FAILURE: &str = "Provider runtime failure";
pub(crate) const PERMISSION_REQUEST: &str = "Permission request";
pub(crate) const ELICITATION_REQUEST: &str = "Input requested";
pub(crate) const REQUEST_PENDING: &str = "Waiting for your decision.";
pub(crate) const REQUEST_SUBMIT: &str = "Submit response";
pub(crate) const REQUEST_DECLINE: &str = "Decline request";
pub(crate) const REQUEST_CANCEL: &str = "Cancel request";
pub(crate) const REQUEST_NO_PERMISSION_OPTIONS: &str = "The provider supplied no permission choices.";
pub(crate) const REQUEST_TOOL_DETAILS: &str = "Requested tool: ";
pub(crate) const REQUEST_SELECT_OPTION: &str = "Choose an option";
pub(crate) const REQUEST_SUBMITTING: &str = "Sending response…";
pub(crate) const REQUEST_ACTION_FAILED: &str = "The response was not acknowledged. This request is still pending.";
pub(crate) const REQUEST_UNSUPPORTED_FORM: &str =
    "This request uses a form shape this version cannot safely present. Cancel it or leave it pending.";
pub(crate) const REQUEST_UNSUPPORTED_FIELD: &str = "This field cannot be safely represented by the available controls.";
pub(crate) const REQUEST_REQUIRED_VALUE: &str = "A value is required.";
pub(crate) const REQUEST_INVALID_NUMBER: &str = "Enter a valid number.";
pub(crate) const REQUEST_INVALID_INTEGER: &str = "Enter a valid integer.";
pub(crate) const REQUEST_TEXT_FIELD: &str = "Text";
pub(crate) const REQUEST_NUMBER_FIELD: &str = "Number";
pub(crate) const REQUEST_INTEGER_FIELD: &str = "Integer";
pub(crate) const REQUEST_BOOLEAN_FIELD: &str = "Boolean";
pub(crate) const REQUEST_ARRAY_FIELD: &str = "Multiple selection";
pub(crate) const REQUEST_REQUIRED_MARKER: &str = "Required";
pub(crate) const REQUEST_FIELD_PATTERN: &str = "Pattern: ";
pub(crate) const REQUEST_FIELD_MINIMUM: &str = "Minimum: ";
pub(crate) const REQUEST_FIELD_MAXIMUM: &str = "Maximum: ";
pub(crate) const REQUEST_VALUE_OUT_OF_RANGE: &str = "Value is outside the requested range.";
pub(crate) const IMAGE_ALT: &str = "Image";
pub(crate) const IMAGE_DECODE_OUTPUT_LIMIT: &str = "Decoded image exceeds the supported size.";
pub(crate) const INVALID_IMAGE_DATA: &str = "Image data is invalid or unavailable.";
pub(crate) const TODO_PENDING: &str = "Pending";
pub(crate) const TODO_IN_PROGRESS: &str = "In progress";
pub(crate) const TODO_COMPLETED: &str = "Completed";
pub(crate) const TODO_CANCELLED: &str = "Cancelled";
pub(crate) const SUBAGENT_LOADING: &str = "Loading";
pub(crate) const SUBAGENT_LIVE: &str = "Live";
pub(crate) const SUBAGENT_DONE: &str = "Done";
pub(crate) const SUBAGENT_ERROR: &str = "Error";
pub(crate) const OPEN_INSPECTOR: &str = "Inspect";
pub(crate) const DISPATCH_PENDING: &str = "Sending message…";
pub(crate) const NO_ADVERTISED_COMMANDS: &str = "No advertised commands match this search.";
pub(crate) const CLOSE_FULLSCREEN: &str = "Close full-screen view";
pub(crate) const UNAVAILABLE_IMAGE: &str = "This image source is unsupported or unavailable.";
pub(crate) const IMAGE_LOADING: &str = "Loading image…";
pub(crate) const TURN_STREAMING: &str = "Streaming";
pub(crate) const TURN_COMPLETE: &str = "Complete";
pub(crate) const TURN_STOPPED: &str = "Stopped";
pub(crate) const TURN_FAILED: &str = "Failed";
pub(crate) const HIDE_TOOL_CALLS: &str = "Hide tool calls";
pub(crate) const SHOW_TOOL_CALLS: &str = "Show tool calls";
pub(crate) const HIDE_THINKING: &str = "Hide thinking";
pub(crate) const SHOW_THINKING: &str = "Show thinking";
pub(crate) const UNKNOWN_TOOL_TITLE: &str = "Tool call";
pub(crate) const UNKNOWN_TOOL_STATUS: &str = "Status unavailable";
pub(crate) const COLLAPSE_TOOL: &str = "Collapse tool details";
pub(crate) const EXPAND_TOOL: &str = "Expand tool details";
pub(crate) const EXPAND_TABLE: &str = "Expand table";
pub(crate) const PERSISTED_LIVE_BOUNDARY: &str = "Saved and live transcript overlap is unknown.";
pub(crate) const HISTORY_BOUNDARY: &str = "Some earlier live events are not retained.";
pub(crate) const RECONNECTED_BOUNDARY: &str = "The live connection restarted; retained events are not replayed.";
pub(crate) const PROJECTION_LIMIT: &str = "Older transcript items are omitted from this view.";
pub(crate) const UNKNOWN_DISPATCH: &str = "Unsupported ACP dispatch method:";
pub(crate) const MALFORMED_DISPATCH: &str = "Malformed ACP dispatch for method:";
pub(crate) const RESPONSE_FAILED: &str = "ACP response failed:";
pub(crate) const RESPONSE_RECEIVED: &str = "ACP response received";
pub(crate) const OPTIONS_UPDATED: &str = "Provider options updated";
pub(crate) const SESSION_UPDATED: &str = "Session information updated";
pub(crate) const TOOL_INPUT: &str = "Input";
pub(crate) const TOOL_OUTPUT: &str = "Output";
pub(crate) const TOOL_LOCATION: &str = "Reported location";
pub(crate) const TOOL_CONTENT: &str = "Content";
pub(crate) const TOOL_CONTENT_UNAVAILABLE: &str = "Tool content is unavailable for display.";
pub(crate) const DIFF_OLD: &str = "Previous content";
pub(crate) const DIFF_NEW: &str = "Updated content";
pub(crate) const TERMINAL_REFERENCE: &str = "Terminal reference";
pub(crate) const TOOL_ERRORS: &str = "Reported errors";
pub(crate) const READING_SETTINGS: &str = "Assistant reading preferences";
pub(crate) const READING_ASSISTANT_ONLY: &str = "These preferences affect assistant content only.";
pub(crate) const READING_TYPOGRAPHY: &str = "Typography";
pub(crate) const READING_COLORIZATION: &str = "Code colorization";
pub(crate) const READING_COLOR: &str = "Color";
pub(crate) const READING_MONO: &str = "Mono";
pub(crate) const READING_TEXT_SCALE: &str = "Text scale";
pub(crate) const READING_TABLE_SCALE: &str = "Table text scale";
pub(crate) const READING_HEADER_SCALE: &str = "Header scale";
pub(crate) const READING_CONTENT_WIDTH: &str = "Content width";
pub(crate) const READING_LINE_HEIGHT: &str = "Line height";
pub(crate) const READING_ALIGNMENT: &str = "Alignment";
pub(crate) const READING_ALIGNMENT_LEFT: &str = "Left";
pub(crate) const READING_ALIGNMENT_JUSTIFIED: &str = "Justified";
pub(crate) const READING_LINE_BREAKS: &str = "Line breaks";
pub(crate) const READING_LINE_BREAKS_STANDARD: &str = "Standard";
pub(crate) const READING_LINE_BREAKS_PRESERVE: &str = "Preserve";
pub(crate) const READING_INVALID_SCALE: &str = "Enter a valid scale.";
pub(crate) const READING_SAVE_PENDING: &str = "Saving assistant reading preferences…";
pub(crate) const READING_SAVED: &str = "Assistant reading preferences saved.";
pub(crate) const READING_SAVE_FAILED: &str = "Assistant reading preferences could not be saved.";
pub(crate) const READING_RETRY: &str = "Retry";
pub(crate) const DASHBOARD: &str = "Dashboard";
pub(crate) const STATUS_WORKING: &str = "Working";
pub(crate) const STATUS_IDLE: &str = "Idle";
pub(crate) const STATUS_CONNECTING: &str = "Connecting";
pub(crate) const STATUS_DECISION: &str = "Needs your decision";
pub(crate) const STATUS_DISCONNECTED: &str = "Disconnected";
pub(crate) const RECONNECT: &str = "Reconnect";
pub(crate) const MODEL: &str = "Model";
pub(crate) const SESSION_DETAILS: &str = "Session details";
pub(crate) const DETAIL_CONNECTION: &str = "Connection";
pub(crate) const DETAIL_TOOLS: &str = "Yach tools";
pub(crate) const DETAIL_HARNESS: &str = "Harness";
pub(crate) const DETAIL_SESSION: &str = "Session";
pub(crate) const TOOLS_OFF: &str = "Off";
pub(crate) const TOOLS_NATIVE: &str = "Connected";
pub(crate) const TOOLS_FALLBACK: &str = "Connected (HTTP relay)";
pub(crate) const TOOLS_BROKEN: &str = "Unavailable";
pub(crate) const TOOLS_BROKEN_NOTE: &str = "Yach tools unavailable. This session can't reach Yach's tools.";
pub(crate) const LAUNCH_LIMITATIONS_ACCESSIBLE: &str = "Launch setting limitations";

/// Explain what could not be applied exactly when this session launched.
pub(crate) fn launch_limitations(limitations: &[LaunchLimitation]) -> String {
    let mut lines = vec!["Some launch settings could not be applied as requested:".to_owned()];
    lines.extend(limitations.iter().map(launch_limitation));
    lines.push("These describe launch settings only, not an ongoing guarantee after manual mode changes or a security boundary.".to_owned());
    lines.join("\n")
}

fn launch_limitation(limitation: &LaunchLimitation) -> String {
    let reason = match limitation.reason {
        LaunchLimitationReason::UnsupportedNativeControl => "unsupported native control",
        LaunchLimitationReason::ModeCoupling => "permissions coupled by native mode",
        LaunchLimitationReason::InheritedUnverifiedConfiguration => "inherited configuration not verified",
        LaunchLimitationReason::UnavailableAdvertisedOption => "required option not advertised",
        LaunchLimitationReason::UnsupportedTransport => "unsupported transport",
        LaunchLimitationReason::UnsupportedPluginReference => "unsupported plugin reference",
    };
    match &limitation.subject {
        LaunchLimitationSubject::Permission {
            operation,
            requested,
            actual,
        } => {
            let operation = match operation {
                Operation::Read => "Read",
                Operation::Write => "Write",
                Operation::Execute => "Execute",
            };
            let actual = match actual {
                LaunchPermissionOutcome::Effect(effect) => format!("applied {}", permission_effect(*effect)),
                LaunchPermissionOutcome::Mode(mode) => format!("native mode `{mode}` applied"),
                LaunchPermissionOutcome::Inherited => "inherited settings apply (unverified)".to_owned(),
            };
            format!(
                "{operation}: requested {}, {actual} ({reason})",
                permission_effect(*requested)
            )
        }
        LaunchLimitationSubject::ConfigurationIsolation => {
            format!("Configuration isolation: not applied ({reason})")
        }
        LaunchLimitationSubject::McpServer { name } => format!("MCP server `{name}`: skipped ({reason})"),
        LaunchLimitationSubject::PluginReference { index } => {
            format!("Plugin reference at request index {index}: skipped ({reason})")
        }
    }
}

fn permission_effect(effect: Effect) -> &'static str {
    match effect {
        Effect::Allow => "Allow",
        Effect::Ask => "Ask",
        Effect::Deny => "Deny",
    }
}

pub(crate) fn model_button(value: &str) -> String {
    format!("{MODEL} · {value}")
}

pub(crate) fn session_button_id(session_id: impl std::fmt::Display) -> String {
    format!("chat-session:{session_id}")
}

pub(crate) fn config_select_id(option_id: &str) -> String {
    format!("chat-config:{option_id}")
}

pub(crate) fn request_control_id(
    session_id: impl std::fmt::Display,
    request_id: impl std::fmt::Display,
    kind: &str,
    control: &str,
    field_index: Option<usize>,
    option_index: Option<usize>,
) -> String {
    format!("chat-request:{session_id}:{request_id}:{kind}:{control}:{field_index:?}:{option_index:?}")
}

pub(crate) fn request_field_pattern(value: &str) -> String {
    format!("{REQUEST_FIELD_PATTERN}{value}")
}

pub(crate) fn request_field_minimum(value: f64) -> String {
    format!("{REQUEST_FIELD_MINIMUM}{value}")
}

pub(crate) fn request_field_maximum(value: f64) -> String {
    format!("{REQUEST_FIELD_MAXIMUM}{value}")
}

pub(crate) fn request_tool_details(title: Option<&str>, name: Option<&str>) -> Option<String> {
    match (
        title.filter(|value| !value.is_empty()),
        name.filter(|value| !value.is_empty()),
    ) {
        (Some(title), Some(name)) => Some(format!("{REQUEST_TOOL_DETAILS}{title} ({name})")),
        (Some(title), None) => Some(format!("{REQUEST_TOOL_DETAILS}{title}")),
        (None, Some(name)) => Some(format!("{REQUEST_TOOL_DETAILS}{name}")),
        (None, None) => None,
    }
}

pub(crate) fn connection_state(status: &'static str) -> String {
    format!("{}: {status}", CONNECTION_STATE)
}

pub(crate) fn pending_decisions(count: usize) -> String {
    format!("Pending decisions: {count}")
}

pub(crate) fn saved_turn_role(role: &str) -> &'static str {
    match role {
        "user" => "You",
        "assistant" => "Assistant",
        "permission" => SAVED_PERMISSION,
        "elicitation" => SAVED_ELICITATION,
        "notification" => "Notification",
        "system" => "System",
        _ => "Saved conversation event",
    }
}

pub(crate) fn saved_turn_position(position: i64) -> String {
    format!("Turn {position}")
}

pub(crate) fn provider_runtime_failure(provider: &str, message: &str) -> String {
    format!("{PROVIDER_RUNTIME_FAILURE}: {provider}: {message}")
}

pub(crate) fn tool_line(line: u64) -> String {
    format!("Line {line}")
}

pub(crate) fn tool_reported_id(id: &str) -> String {
    format!("Provider-reported tool ID: {id}")
}

pub(crate) fn skipped_event_count(count: u64) -> String {
    format!("{count} live events are missing from the retained transcript.")
}

pub(crate) fn projection_items_dropped(count: usize) -> String {
    format!("{count} older transcript items are omitted from this view.")
}
