use std::time::Duration;

use chrono::{DateTime, Local, TimeZone as _, Utc};
use chrono_humanize::HumanTime;
use corv::{DiscussSessionInfo, LaunchLimitation, LaunchLimitationReason, LaunchLimitationSubject};
use hades::utils::agents;

pub(crate) const TITLE: &str = "Chat";
pub(crate) const BUILDS: &str = "Builds";
pub(crate) const BUILD_RUN: &str = "Run";
pub(crate) const BUILD_NO_CONTEXT: &str = "There is no current running phase for a build.";
pub(crate) const BUILD_LOADING: &str = "Loading builds…";
pub(crate) const BUILD_NONE: &str = "No builds are available for this project.";
pub(crate) const BUILD_RUNS: &str = "Runs";
pub(crate) const BUILD_RUNS_NONE: &str = "No runs yet.";
pub(crate) const BUILD_LOAD_FAILED: &str = "Builds or runs could not be loaded.";
pub(crate) const BUILD_START_FAILED: &str = "The build couldn't start.";
pub(crate) const BUILD_RUN_FAILED_READ: &str = "This run couldn't be read.";
pub(crate) const RAIL_RETRY: &str = "Retry";
pub(crate) const RAIL_BACK: &str = "Back";
pub(crate) const BUILD_RUNNING: &str = "Running";
pub(crate) const BUILD_CANCEL: &str = "Cancel";
pub(crate) const BUILD_CANCELLING: &str = "Cancelling…";
pub(crate) const BUILD_CANCEL_FAILED: &str = "The build couldn't be cancelled.";
pub(crate) const BUILD_SUCCEEDED: &str = "Succeeded";
pub(crate) const BUILD_FAILED: &str = "Failed";
pub(crate) const BUILD_STDOUT: &str = "stdout";
pub(crate) const BUILD_STDERR: &str = "stderr";
pub(crate) const BUILD_LOG_EMPTY: &str = "Nothing written.";
pub(crate) const BUILD_LOGS_UNAVAILABLE: &str = "Logs are no longer available.";
pub(crate) const BUILD_LOG_WATCH_FAILED: &str = "Live log monitoring is unavailable.";
pub(crate) const BUILD_OUTPUT_INCOMPLETE: &str = "Output is incomplete.";
pub(crate) const BUILD_TARGETS_FAILED: &str =
    "Build targets could not be loaded; only Default and Local are available.";
pub(crate) const BUILD_TARGET: &str = "Run on";
pub(crate) const BUILD_FALLBACK: &str = "Run locally";
pub(crate) const BUILD_STAGING: &str = "Staging";
pub(crate) const BUILD_EXECUTING: &str = "Executing";
pub(crate) const BUILD_UNCERTAIN: &str = "Waiting on the connection";
pub(crate) fn build_workspace_machine(machine: &str) -> String {
    format!("Workspace on {machine}")
}
pub(crate) fn build_omission(path: &str, reason: &str) -> String {
    format!("Omitted {path}: {reason}")
}
pub(crate) const BUILD_STICK_TO_BOTTOM: &str = "Stick to bottom";
pub(crate) const BUILD_SEPARATOR: &str = " · ";
pub(crate) fn build_exit(code: i32) -> String {
    format!("exit {code}")
}
/// How many steps a build runs, e.g. "1 step".
pub(crate) fn build_steps(count: usize) -> String {
    if count == 1 {
        "1 step".to_owned()
    } else {
        format!("{count} steps")
    }
}
/// When a run started, relative to now, e.g. "2 minutes ago".
pub(crate) fn build_started(started_at_secs: i64) -> String {
    DateTime::from_timestamp(started_at_secs, 0)
        .map(|at| HumanTime::from(at - Utc::now()).to_string())
        .unwrap_or_default()
}
/// How long a finished run took, e.g. "3m 12s".
pub(crate) fn build_duration(seconds: i64) -> String {
    match seconds.max(0) {
        s if s >= 3600 => format!("{}h {}m", s / 3600, s % 3600 / 60),
        s if s >= 60 => format!("{}m {}s", s / 60, s % 60),
        s => format!("{s}s"),
    }
}
/// The machine a run used, shortened to its first eight characters.
pub(crate) fn build_machine(machine_id: &str) -> String {
    let short: String = machine_id.chars().take(8).collect();
    format!("Executor {short}")
}
pub(crate) fn build_failure(failure: hades::ticket::BuildFailure) -> &'static str {
    use hades::ticket::BuildFailure;
    match failure {
        BuildFailure::NonZeroExit => "Non-zero exit",
        BuildFailure::Signaled => "Signaled",
        BuildFailure::TimedOut => "Timed out",
        BuildFailure::Cancelled => "Cancelled",
        BuildFailure::SpawnFailed => "Could not start",
        BuildFailure::RunnerFailed => "Runner failed",
        BuildFailure::UnreachableWorkspace => "Workspace unreachable",
        BuildFailure::InterruptedAtRestart => "Interrupted at restart",
        BuildFailure::PhaseChanged => "Phase changed",
        BuildFailure::LogUnavailable => "Logs unavailable",
        BuildFailure::TargetUnavailable => "Target unavailable",
        BuildFailure::TargetNotAuthorized => "Target not authorized",
        BuildFailure::TransferFailed => "Transfer failed",
        BuildFailure::PreparationFailed => "Preparation failed",
        BuildFailure::OutcomeUnknown => "Outcome unknown",
    }
}
pub(crate) const ACTIVITY_SPINNER_HAS_ID: &str = "activity spinner has an id";
pub(crate) const COMPACTING_CONTEXT: &str = "Compacting context…";

pub(crate) const STATUS_SUBAGENTS: &str = "Subagents working";

pub(crate) fn subagents_working(count: usize) -> String {
    if count == 1 {
        "1 subagent working".to_owned()
    } else {
        format!("{count} subagents working")
    }
}

pub(crate) const MOMENT_DISMISS: &str = "Dismiss";
pub(crate) const MOMENT_CLOSE_TAB: &str = "Close tab";
pub(crate) const MOMENT_STEP_GATE: &str = "Opening the gate";
pub(crate) const MOMENT_STEP_RETURN: &str = "Returning to branch";
pub(crate) const MOMENT_STEP_PHASE: &str = "Starting the phase";
pub(crate) const MOMENT_STEP_SESSION: &str = "Starting the session";
pub(crate) const MOMENT_LAUNCH_FAILED: &str = "The next phase couldn’t start.";

/// The celebration's title when the approved gate was the ticket's last.
pub(crate) fn moment_done(ticket: &str) -> String {
    format!("{ticket} is done.")
}

/// The celebration's title while an automated phase runs.
pub(crate) fn moment_working(phase: &str) -> String {
    format!("Bill is working on {phase}.")
}

/// The filling yak's title while the next phase starts.
pub(crate) fn moment_getting_ready(phase: &str) -> String {
    format!("Getting {phase} ready")
}

/// The step the yak is on, as the line under the title.
pub(crate) fn moment_step_line(step: &str) -> String {
    format!("{step}…")
}

/// The quiet line under a finished ticket's title.
pub(crate) fn moment_phases(count: usize) -> String {
    if count == 1 {
        "1 phase".to_owned()
    } else {
        format!("{count} phases")
    }
}

pub(crate) fn subagent_status_unknown(name: &str) -> String {
    format!("{name}: status unknown")
}

pub(crate) fn background_work_running(count: usize) -> String {
    format!("Other background work running ({count})")
}

pub(crate) fn reply_live_elapsed(elapsed: Option<Duration>) -> String {
    match elapsed {
        Some(elapsed) => format!("Elapsed {:.1}s", elapsed.as_secs_f64()),
        None => "Elapsed unavailable".to_owned(),
    }
}

pub(crate) fn reply_terminal_metrics(elapsed_ms: Option<i64>, ttft: Option<Duration>, rate: Option<f64>) -> String {
    let elapsed = elapsed_ms
        .map(|ms| format!("{:.1}s", ms as f64 / 1000.0))
        .unwrap_or_else(|| "unavailable".to_owned());
    let ttft = ttft
        .filter(|duration| !duration.is_zero())
        .map(|duration| format!("{:.2}s", duration.as_secs_f64()))
        .unwrap_or_else(|| "unavailable".to_owned());
    let rate = rate
        .map(|rate| format!("{rate:.1} tok/s"))
        .unwrap_or_else(|| "tok/s unavailable".to_owned());
    format!("Elapsed {elapsed} · TTFT {ttft} · {rate}")
}

pub(crate) const WORKSPACE_CHAT: &str = "Chat";
pub(crate) const NEW_SESSION: &str = "Start new session";
pub(crate) const ALL_CONVERSATIONS: &str = "All conversations";
pub(crate) const CLOSE_TAB: &str = "Close tab";
pub(crate) const TABS_FAILED: &str = "Conversation tabs could not be saved or loaded.";
pub(crate) const MESSAGE_INPUT: &str = "Message input";
pub(crate) const MENTION_PICKER: &str = "Choose a message recipient";
pub(crate) const MENTION_SEARCH_HINT: &str = "Type a recipient name";
pub(crate) const MENTION_NO_MATCHES: &str = "No matching recipients";
pub(crate) const MENTION_WORKBOOK_DETAIL: &str = "Whole workbook";
/// Accessible label for a file mention.
pub(crate) fn mention_file_accessible(name: &str) -> String {
    format!("File: {name}")
}

/// Accessible label for a workbook mention.
pub(crate) fn mention_workbook_accessible(name: &str) -> String {
    format!("Workbook: {name}")
}
pub(crate) const PROJECT_SONYA_SENDER: &str = "Project Sonya";
pub(crate) fn ticket_message_sender(agent: &str, ticket: &str) -> String {
    format!("{agent} · {ticket}")
}
pub(crate) const SEND: &str = "Send";
pub(crate) const CANCEL: &str = "Cancel";
pub(crate) const COMMANDS: &str = "Command";
pub(crate) const ATTACH: &str = "Attach";
pub(crate) const AGENT_SEARCH: &str = "Search agents";
pub(crate) const AGENT_NO_MATCHES: &str = "No agents match this search.";
pub(crate) const RESPONSES_LOADING: &str = "Loading responses…";
pub(crate) const RESPONSES_FAILED: &str = "Responses could not be loaded.";
pub(crate) const RESPONSES_UNAVAILABLE: &str = "Responses are unavailable.";
pub(crate) const SAVE_AS_RESPONSE: &str = "Save as response";
pub(crate) const RESPONSE_NAME: &str = "Response name";
pub(crate) const RESPONSE_NAME_BLANK: &str = "Enter a response name.";
pub(crate) const RESPONSE_MESSAGE_BLANK: &str = "This message is empty.";
pub(crate) const RESPONSE_SAVE_FAILED: &str = "The response could not be saved.";
pub(crate) const SAVE_RESPONSE: &str = "Save";
pub(crate) const PANEL_TOOL: &str = "Tool";
pub(crate) const PANEL_CHAT: &str = "Chat";
pub(crate) const META_SEPARATOR: &str = "·";
pub(crate) const TOOL_DETAILS: &str = "Tool details";
pub(crate) const CLOSE_PANEL: &str = "Close";
pub(crate) const OPEN_BLAME_TASK: &str = "Open task";
pub(crate) const SCROLL_TO_TOP: &str = "Scroll to the Top";
pub(crate) const SCROLL_TO_BOTTOM: &str = "Scroll to the Bottom";
pub(crate) const TOOL_ID: &str = "ID";
pub(crate) const PROVIDER_REQUIRED: &str = "Configure a harness in Settings to start a session.";
pub(crate) const COMMAND_SEARCH: &str = "Search commands and responses";
pub(crate) const COMMANDS_NAVIGATE: &str = "to navigate";
pub(crate) const COMMANDS_SELECT: &str = "to select";
pub(crate) const KEY_ENTER: &str = "↵";
pub(crate) const COPY_MARKDOWN: &str = "Copy response as Markdown";
pub(crate) const COPY_CODE: &str = "Copy code";
pub(crate) const SESSION_MENU: &str = "Conversation options";
pub(crate) const RENAME_SESSION: &str = "Rename conversation";
pub(crate) const RESET_SESSION: &str = "Reconnect conversation";
pub(crate) const TURN_STOPPED_WITH_ERROR: &str =
    "This turn stopped with an error. Reset the conversation from its ⋯ menu to continue.";
pub(crate) const REMOVE_SESSION: &str = "Remove conversation";
pub(crate) const PROJECT_FLYOVER: &str = "Project details";
pub(crate) const TICKET_FLYOVER: &str = "Ticket details";
pub(crate) const DEFAULT_SESSION_NAME: &str = "New chat";
pub(crate) const NEW_CHAT: &str = "New Chat";
pub(crate) const NEW_CHAT_CHOOSE: &str = "Choose a team leader or harness";
pub(crate) const NEW_CHAT_SETTINGS: &str = "Session settings";
pub(crate) const NEW_CHAT_CUSTOM_PROVIDER: &str = "Custom Harness";
pub(crate) const NEW_CHAT_PROVIDER: &str = "Choose a harness";
pub(crate) const NEW_CHAT_NAME: &str = "Session name";
pub(crate) const NEW_CHAT_PROJECT: &str = "Choose a project";
pub(crate) const NEW_CHAT_DIRECTORY: &str = "Custom directory…";
pub(crate) const NEW_CHAT_START: &str = "Start chat";
pub(crate) const NEW_CHAT_CANCEL: &str = "Cancel";
pub(crate) const NEW_CHAT_LOADING: &str = "Loading…";
pub(crate) const NEW_CHAT_STARTING: &str = "Starting chat…";
pub(crate) const NEW_CHAT_FAILED: &str = "Could not start the chat.";
pub(crate) const NEW_CHAT_CATALOG_FAILED: &str = "Could not load installed teams.";
pub(crate) const NEW_CHAT_OPTIONS_FAILED: &str = "Could not load harness options.";
pub(crate) const NEW_CHAT_DIRECTORY_FAILED: &str = "Could not open the directory picker.";
pub(crate) const NEW_CHAT_WAIT_FAILED: &str =
    "The ticket was created, but its chat is not ready. Open the ticket to check its status.";
pub(crate) const PROVIDERS_LOADING: &str = "Loading configured harnesses…";
pub(crate) const RETRY_PROVIDERS: &str = "Retry";
pub(crate) const SETTINGS_DISCUSS: &str = "Settings → Discuss";
pub(crate) const CHOOSE_PROVIDER: &str = "Choose a configured harness to start a session.";
pub(crate) const START_TITLE: &str = "Start a conversation";
pub(crate) const ATTACH_IMAGES: &str = "Attach files";
pub(crate) const SESSION_MODE: &str = "Mode";
pub(crate) const VIEW_FULL_SCREEN: &str = "View full screen";
pub(crate) const IMAGE_OUTSIDE_FOLDER: &str = "This image is outside the harness's image folder.";
pub(crate) const REMOVE_ATTACHMENT: &str = "Remove attachment";
pub(crate) const RESUME_TITLE: &str = "Resume a conversation";
pub(crate) const RESUME_HINT: &str = "Pick up where a saved conversation left off.";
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
pub(crate) const QUEUE_SEND_NOW: &str = "Send now";
pub(crate) const QUEUE_EDIT: &str = "Edit";
pub(crate) const QUEUE_DELETE: &str = "Delete";
pub(crate) const QUEUE_SAVE: &str = "Save";
pub(crate) const QUEUE_CANCEL: &str = "Cancel";
pub(crate) const QUEUE_EDITOR: &str = "Edit queued message";
pub(crate) const QUEUED_SEND_FAILED: &str = "Queued text was retained because delivery failed.";
pub(crate) const RETRY_QUEUED_MESSAGES: &str = "Retry queued messages";
pub(crate) const RETURN_TO_CHAT: &str = "Return to current chat";
pub(crate) const SESSION_LIST: &str = "All conversations";
pub(crate) const SESSION_SEARCH: &str = "Search conversations";
pub(crate) const SESSION_NO_MATCHES: &str = "No conversations match this search.";
pub(crate) const SESSIONS_LOADING: &str = "Loading conversations…";
pub(crate) const SESSION_LIST_FAILED: &str = "Conversations could not be loaded.";
pub(crate) const RETRY_SESSIONS: &str = "Retry";
pub(crate) const NO_SAVED_SESSIONS: &str = "No saved conversations.";
pub(crate) const SAVED_HISTORY: &str = "Saved transcript";
pub(crate) const HISTORY_LOADING: &str = "Loading saved transcript…";
pub(crate) const EARLIER_LOADING: &str = "Loading earlier…";
pub(crate) const LOAD_EARLIER: &str = "Load earlier";
pub(crate) const HISTORY_FAILED: &str = "Saved transcript could not be loaded.";
pub(crate) const HISTORY_NOT_LOADED: &str = "Select a saved conversation to load its transcript.";
pub(crate) const NO_SAVED_TURNS: &str = "No saved turns.";
pub(crate) const OPTIONS_LOADING: &str = "Loading harness-advertised options…";
pub(crate) const OPTIONS_FAILED: &str = "Harness options could not be refreshed.";
pub(crate) const REMOVE_SESSION_TITLE: &str = "Remove this conversation?";
pub(crate) const REMOVE_SESSION_DESCRIPTION: &str = "This removes the local conversation record and its saved transcript. It does not send a turn-cancel or session-cancel request.";
pub(crate) const SESSION_ACTION_FAILED: &str = "The conversation change could not be completed.";
pub(crate) const RECONNECT_FAILED: &str = "The saved transcript loaded, but the live session could not reconnect.";
pub(crate) const RETRY_HISTORY: &str = "Retry history load";
pub(crate) const PHASE_READ_ONLY: &str = "Read-only";
pub(crate) const HISTORY_ONLY_SESSION: &str =
    "This saved conversation has no harness session and is available as history only.";
pub(crate) const UNREADABLE_SAVED_TURN: &str = "Saved turn content could not be interpreted.";
pub(crate) const STRUCTURED_TURN_CONTENT: &str =
    "This saved turn contains structured content not displayed in this view.";
pub(crate) const SAVED_PERMISSION: &str = "Saved permission request (not actionable).";
pub(crate) const SAVED_ELICITATION: &str = "Saved elicitation (not actionable).";
pub(crate) const PROVIDER_RUNTIME_FAILURE: &str = "Harness runtime failure";
pub(crate) const PERMISSION_REQUEST: &str = "Permission request";
pub(crate) const REQUEST_SUBMIT: &str = "Submit";
pub(crate) const REQUEST_DECLINE: &str = "Decline";
pub(crate) const REQUEST_CANCEL: &str = "Cancel request";
pub(crate) const QUESTION_NEXT: &str = "Next";
pub(crate) const QUESTION_BACK: &str = "Back";
pub(crate) const QUESTION_OTHER: &str = "Something else…";
pub(crate) const REQUEST_NO_PERMISSION_OPTIONS: &str = "The harness supplied no permission choices.";
pub(crate) const REQUEST_TOOL_DETAILS: &str = "Requested tool: ";
pub(crate) const REQUEST_SUBMITTING: &str = "Sending response…";
pub(crate) const REQUEST_ACTION_FAILED: &str = "The response was not acknowledged. This request is still pending.";
pub(crate) const REQUEST_UNSUPPORTED_FORM: &str =
    "This request uses a form shape this version cannot safely present. Cancel it or leave it pending.";
pub(crate) const REQUEST_UNSUPPORTED_FIELD: &str = "This field cannot be safely represented by the available controls.";
pub(crate) const REQUEST_REQUIRED_VALUE: &str = "A value is required.";
pub(crate) const REQUEST_INVALID_NUMBER: &str = "Enter a valid number.";
pub(crate) const REQUEST_INVALID_INTEGER: &str = "Enter a valid integer.";
pub(crate) const REQUEST_REQUIRED_MARKER: &str = "Required";
pub(crate) const REQUEST_FIELD_PATTERN: &str = "Pattern: ";
pub(crate) const REQUEST_FIELD_MINIMUM: &str = "Minimum: ";
pub(crate) const REQUEST_FIELD_MAXIMUM: &str = "Maximum: ";
pub(crate) const REQUEST_VALUE_OUT_OF_RANGE: &str = "Value is outside the requested range.";
pub(crate) const IMAGE_ALT: &str = "Image";
/// Identify an attached image by its stable number.
pub(crate) fn image_number(number: u64) -> String {
    format!("Image {number}")
}
pub(crate) const IMAGE_DECODE_OUTPUT_LIMIT: &str = "Decoded image exceeds the supported size.";
pub(crate) const INVALID_IMAGE_DATA: &str = "Image data is invalid or unavailable.";
pub(crate) const DISPATCH_PENDING: &str = "Sending message…";
pub(crate) const NO_PICKER_MATCHES: &str = "No commands or responses match this search.";
pub(crate) const CLOSE_FULLSCREEN: &str = "Close full-screen view";
pub(crate) const DIAGRAM_ZOOM_OUT: &str = "Zoom out";
pub(crate) const DIAGRAM_ZOOM_IN: &str = "Zoom in";
pub(crate) const DIAGRAM_FIT: &str = "Fit / reset";
pub(crate) const DIAGRAM_ZOOM_OUT_HINT: &str = "Zoom out (−)";
pub(crate) const DIAGRAM_ZOOM_IN_HINT: &str = "Zoom in (+)";
pub(crate) const DIAGRAM_FIT_HINT: &str = "Fit diagram and reset pan (0)";
pub(crate) const DIAGRAM_PAN_HINT: &str =
    "Drag or scroll to pan; arrow keys pan, + and − zoom, 0 resets. Nodes are fixed in this raster view.";

/// Zoom relative to the viewer's fit-to-window scale.
pub(crate) fn diagram_zoom(zoom: f32) -> String {
    format!("{:.0}% of fit", zoom * 100.0)
}
pub(crate) const UNAVAILABLE_IMAGE: &str = "This image source is unsupported or unavailable.";
pub(crate) const IMAGE_LOADING: &str = "Loading image…";
pub(crate) const TURN_WORKING: &str = "Working";
pub(crate) const TURN_COMPLETED: &str = "Completed";
pub(crate) const TURN_FAILED: &str = "Failed";
pub(crate) const RETRY_MESSAGE: &str = "Retry this message";
pub(crate) const DEFAULT_AGENT_NAME: &str = "Assistant";
pub(crate) const DETAILS_BUTTON: &str = "Details";
pub(crate) const TOOL_STATUS_PENDING: &str = "Pending";
pub(crate) const TOOL_STATUS_RUNNING: &str = "Running";
pub(crate) const TOOL_STATUS_COMPLETED: &str = "Completed";
pub(crate) const TOOL_STATUS_FAILED: &str = "Failed";
pub(crate) const SESSION_ERRORS: &str = "Session errors";
pub(crate) const SESSION_PROBLEMS: &str = "Session problems";
pub(crate) const DETAIL_PROBLEMS: &str = "Problems";
pub(crate) const PROBLEMS_HARMLESS: &str = "Your conversation isn't affected.";
pub(crate) const PROBLEM_UNREAD_UPDATE: &str = "Harness sent updates Yach doesn't read";
pub(crate) const PROBLEM_UNPARSED: &str = "Harness sent a message Yach couldn't parse";
pub(crate) const DRAFT_KEPT: &str = "Your draft is kept.";
pub(crate) const REFUSAL_REPLY: &str = "The model declined to answer this message.";
pub(crate) const HIDE_SUBAGENTS: &str = "Hide subagents";
pub(crate) const SHOW_SUBAGENTS: &str = "Show subagents";
pub(crate) const EXPAND_THOUGHT: &str = "Show full thought";
pub(crate) const COLLAPSE_THOUGHT: &str = "Hide full thought";

/// A single-line preview containing at most four words of a thought.
pub(crate) fn thought_preview(text: &str) -> String {
    let mut words = text.trim_start().trim_start_matches('#').split_whitespace();
    let mut preview = words.by_ref().take(4).collect::<Vec<_>>().join(" ");
    if preview.is_empty() {
        return "Thought".to_owned();
    }
    if words.next().is_some() {
        preview.push('…');
    }
    preview
}
/// Summarize the thoughts, tool calls and subagents in an activity group.
pub(crate) fn activity_summary(thoughts: usize, tools: usize, subagents: usize) -> String {
    let thought = match thoughts {
        0 => None,
        1 => Some("1 thought".to_owned()),
        count => Some(format!("{count} thoughts")),
    };
    let tool = match tools {
        0 => None,
        1 => Some("1 tool".to_owned()),
        count => Some(format!("{count} tools")),
    };
    let subagent = match subagents {
        0 => None,
        1 => Some("1 subagent".to_owned()),
        count => Some(format!("{count} subagents")),
    };
    [thought, tool, subagent]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
}
pub(crate) const UNKNOWN_TOOL_TITLE: &str = "Tool call";
/// Longest delegation description shown on a subagent row before it is cut with an ellipsis.
const SUBAGENT_ROW_DESCRIPTION_LIMIT: usize = 120;

/// A subagent row's title: the agent, then what it was asked to do, e.g. "CodeBuilder · Run make zedy".
pub(crate) fn subagent_row_title(agent: &str, description: Option<&str>) -> String {
    match description.map(str::trim).filter(|text| !text.is_empty()) {
        Some(text) if text.chars().count() > SUBAGENT_ROW_DESCRIPTION_LIMIT => {
            let cut: String = text.chars().take(SUBAGENT_ROW_DESCRIPTION_LIMIT).collect();
            format!("{agent} · {}…", cut.trim_end())
        }
        Some(text) => format!("{agent} · {text}"),
        None => agent.to_owned(),
    }
}
pub(crate) const UNKNOWN_TOOL_STATUS: &str = "Status unavailable";
pub(crate) const COLLAPSE_TOOL: &str = "Collapse tool details";
pub(crate) const EXPAND_TOOL: &str = "Expand tool details";
pub(crate) const EXPAND_TABLE: &str = "Expand table";
pub(crate) const PERSISTED_LIVE_BOUNDARY: &str = "Reconnected · some messages may repeat";
pub(crate) const HISTORY_BOUNDARY: &str = "Earlier messages aren't shown here";
pub(crate) const RECONNECTED_BOUNDARY: &str = "Reconnected";
pub(crate) const PROJECTION_LIMIT: &str = "Earlier messages aren't shown here";
pub(crate) const PROVIDER: &str = "Harness";
pub(crate) const PROVIDER_SEARCH: &str = "Switch harnesses";
pub(crate) const PROVIDER_UNAVAILABLE: &str = "Harness can't be changed right now";

/// The divider after a conversation moved to another provider.
pub(crate) fn provider_changed(provider: &str) -> String {
    format!("Harness changed to {provider}")
}
pub(crate) const TOOL_INPUT: &str = "Input";
pub(crate) const TOOL_OUTPUT: &str = "Output";
pub(crate) const TOOL_LOCATION: &str = "Reported location";
pub(crate) const TOOL_CONTENT: &str = "Content";
pub(crate) const TOOL_CONTENT_UNAVAILABLE: &str = "Tool content is unavailable for display.";
pub(crate) const DIFF_OLD: &str = "Previous content";
pub(crate) const DIFF_NEW: &str = "Updated content";
pub(crate) const TERMINAL_REFERENCE: &str = "Terminal reference";
pub(crate) const READING_SETTINGS: &str = "Reading settings";
pub(crate) const READING_DISPLAY: &str = "Display";
pub(crate) const READING_TOOL_CALLS: &str = "Tool calls";
pub(crate) const READING_SUBAGENTS: &str = "Subagents";
pub(crate) const READING_THINKING: &str = "Thinking";
pub(crate) const READING_DISPLAY_DEFAULT: &str = "Default";
pub(crate) const READING_DISPLAY_ALWAYS_SHOW: &str = "Always show";
pub(crate) const READING_DISPLAY_ALWAYS_HIDE: &str = "Always hide";
pub(crate) const READING_SCOPE: &str =
    "Content width and line breaks apply to the whole conversation. Other settings apply to assistant replies.";
pub(crate) const READING_TYPOGRAPHY: &str = "Typography";
pub(crate) const READING_COLORIZATION: &str = "Colorization";
pub(crate) const READING_COLOR: &str = "Color";
pub(crate) const READING_MONO: &str = "Mono";
pub(crate) const READING_TEXT_SCALE: &str = "Text size";
pub(crate) const READING_TABLE_SCALE: &str = "Table text";
pub(crate) const READING_HEADER_SCALE: &str = "Header text";
pub(crate) const READING_CONTENT_WIDTH: &str = "Content width";
pub(crate) const READING_LINE_HEIGHT: &str = "Line height";
pub(crate) const READING_ALIGNMENT: &str = "Text alignment";
pub(crate) const READING_ALIGNMENT_LEFT: &str = "Left";
pub(crate) const READING_ALIGNMENT_JUSTIFIED: &str = "Justified";
pub(crate) const READING_LINE_BREAKS: &str = "Line breaks";
pub(crate) const READING_LINE_BREAKS_STANDARD: &str = "Standard";
pub(crate) const READING_LINE_BREAKS_PRESERVE: &str = "Preserve";
pub(crate) const READING_SAVE_PENDING: &str = "Saving assistant reading preferences…";
pub(crate) const READING_SAVED: &str = "Assistant reading preferences saved.";
pub(crate) const READING_SAVE_FAILED: &str = "Assistant reading preferences could not be saved.";
pub(crate) const READING_RETRY: &str = "Retry";
pub(crate) const STATUS_WORKING: &str = "Working";
pub(crate) const STATUS_BUILDING: &str = "Build running";
pub(crate) const STATUS_IDLE: &str = "Idle";
pub(crate) const STATUS_CONNECTING: &str = "Connecting";
pub(crate) const STATUS_DECISION: &str = "Needs your decision";
pub(crate) const STATUS_DISCONNECTED: &str = "Disconnected";
pub(crate) const RECONNECT: &str = "Reconnect";
pub(crate) const TAKE_BACK: &str = "Take back";
pub(crate) const TAKE_BACK_FAILED: &str = "Could not take the session back from the harness.";
pub(crate) const ATTACHING: &str = "Attaching to the session…";
pub(crate) const MODEL: &str = "Model";
pub(crate) const AGENT: &str = "Agent";
pub(crate) const AGENT_UNAVAILABLE: &str = "This harness does not offer agent selection.";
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
            let operation = match operation.as_str() {
                "read" => "Read",
                "write" => "Write",
                "execute" => "Execute",
                other => other,
            };
            let actual = match actual {
                corv::LegacyPermissionOutcome::Applied(effect) => format!("applied {}", permission_effect(effect)),
                corv::LegacyPermissionOutcome::Mode(mode) => format!("native mode `{mode}` applied"),
                corv::LegacyPermissionOutcome::Inherited => "inherited settings apply (unverified)".to_owned(),
            };
            format!(
                "{operation}: requested {}, {actual} ({reason})",
                permission_effect(requested)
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

fn permission_effect(effect: &str) -> &str {
    match effect {
        "allow" => "Allow",
        "ask" => "Ask",
        "deny" => "Deny",
        other => other,
    }
}

pub(crate) fn model_button(model: Option<&str>, effort: Option<&str>) -> String {
    match (model, effort) {
        (Some(model), Some(effort)) => format!("{model} · {effort}"),
        (Some(model), None) => model.to_owned(),
        (None, Some(effort)) => effort.to_owned(),
        (None, None) => MODEL.to_owned(),
    }
}

pub(crate) fn queued_count(count: usize) -> String {
    format!("Queued · {count}")
}

pub(crate) const YACH_TOOLS_CONNECTED: &str = "Yach's tools are connected to this session natively (ACP).";
pub(crate) const YACH_TOOLS_RELAY: &str = "Yach's tools are connected to this session through the HTTP relay.";
pub(crate) const YACH_TOOLS_MISSING: &str = "Yach's tools should be connected to this session, but they aren't.";
pub(crate) const YACH_TOOLS_OFF: &str = "Yach's tools are turned off for this session.";
pub(crate) const YACH_TOOLS_NOT_LIVE: &str = "Yach's tools connect when this session does.";

/// Context-window fill, e.g. "53k of 200k tokens in context".
pub(crate) fn context_usage(used: u64, size: u64) -> String {
    format!("{}k of {}k tokens in context", used / 1000, size / 1000)
}

pub(crate) fn allowance_values(used: f64, pace: f64) -> String {
    format!("{used:.0}% used / {pace:.0}% pace")
}

pub(crate) fn allowance_reset(reset_ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(reset_ms)
        .map(|at| format!("Resets {}", chrono_humanize::HumanTime::from(at - chrono::Utc::now())))
        .unwrap_or_default()
}

pub(crate) fn allowance_detail(name: &str, used: f64, pace: f64, reset_ms: i64) -> String {
    format!(
        "{name}: {}, {}",
        allowance_values(used, pace),
        allowance_reset(reset_ms)
    )
}

/// Where a saved session belongs, e.g. "yach · Just do it".
pub(crate) fn session_link(project: &str, ticket: &str) -> String {
    format!("{project} · {ticket}")
}

pub(crate) fn session_link_id(session_id: impl std::fmt::Display) -> String {
    format!("chat-session-link:{session_id}")
}

pub(crate) fn session_remove_id(session_id: impl std::fmt::Display) -> String {
    format!("chat-session-remove:{session_id}")
}

pub(crate) fn session_button_id(session_id: impl std::fmt::Display) -> String {
    format!("chat-session:{session_id}")
}

pub(crate) fn session_status_id(session_id: impl std::fmt::Display) -> String {
    format!("chat-session-status:{session_id}")
}

pub(crate) fn session_relative_time(at_ms: i64) -> String {
    let seconds = (Local::now().timestamp_millis().saturating_sub(at_ms) / 1000).max(0);
    match seconds {
        0..=59 => "Just now".to_owned(),
        60..=3599 => format!("{}m ago", seconds / 60),
        3600..=86399 => format!("{}h ago", seconds / 3600),
        _ => format!("{}d ago", seconds / 86400),
    }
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

/// Position among a form's questions, e.g. `1 of 2`.
pub(crate) fn question_progress(current: usize, total: usize) -> String {
    format!("{current} of {total}")
}

/// Keyboard legend for a question with `choices` numbered choices.
pub(crate) fn question_keys_hint(choices: usize) -> String {
    if choices > 1 {
        format!("1–{choices} to choose · Enter to continue")
    } else {
        "1 to choose · Enter to continue".to_owned()
    }
}

pub(crate) fn request_action_failed(error: &str) -> String {
    format!("{REQUEST_ACTION_FAILED} {error}")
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

pub(crate) fn provider_runtime_failure(provider: &str, message: &str) -> String {
    format!("{PROVIDER_RUNTIME_FAILURE}: {provider}: {message}")
}

pub(crate) fn tool_line(line: u64) -> String {
    format!("Line {line}")
}

/// Tool row argument: the first reported path, with its line when known.
pub(crate) fn tool_argument(path: &str, line: Option<u64>) -> String {
    match line {
        Some(line) => format!("{path}:{line}"),
        None => path.to_owned(),
    }
}

/// A provider command as typed in the composer, e.g. `/init`.
pub(crate) fn slash_command(name: &str) -> String {
    format!("/{name}")
}

pub(crate) fn tool_reported_id(id: &str) -> String {
    format!("Harness-reported tool ID: {id}")
}

/// A scale value as a whole percentage, e.g. `100%`.
pub(crate) fn percent(value_percent: f32) -> String {
    format!("{}%", value_percent.round() as i32)
}

pub(crate) fn agent_label(id: &str, provider_label: &str) -> String {
    let fallback = if provider_label.is_empty() {
        DEFAULT_AGENT_NAME
    } else {
        provider_label
    };
    agents::library()
        .agents_for()
        .find(|agent| agent.id.as_ref() == id)
        .map_or(fallback, |agent| agent.name)
        .to_owned()
}

/// Display name of the session's agent, resolved from its team leader, then its agent key.
pub(crate) fn agent_display_name(session: &DiscussSessionInfo) -> String {
    let id = session
        .team_leader_id
        .as_deref()
        .filter(|leader| !leader.is_empty())
        .unwrap_or(&session.agent_name);
    agent_label(id, id)
}

fn turn_time_at(at_ms: i64, now: DateTime<Local>) -> String {
    let Some(at) = Local.timestamp_millis_opt(at_ms).single() else {
        return String::new();
    };
    if at.date_naive() == now.date_naive() {
        at.format("%-I:%M %p").to_string()
    } else {
        at.format("%b %-d, %-I:%M %p").to_string()
    }
}

/// Local time of a turn: clock time today, date and time otherwise.
pub(crate) fn turn_time(at_ms: i64) -> String {
    turn_time_at(at_ms, Local::now())
}

pub(crate) fn turn_failure(reason: &str) -> String {
    if reason == "refusal" {
        REFUSAL_REPLY.to_owned()
    } else {
        format!("This reply failed: {reason}")
    }
}

pub(crate) fn response_error(message: &str) -> String {
    format!("The harness returned an error: {message}")
}

/// Muted record under a stopped turn.
pub(crate) fn turn_stopped(reason: &str, ended_at_ms: Option<i64>) -> String {
    let time = ended_at_ms.map(turn_time).filter(|time| !time.is_empty());
    let head = if reason == "cancelled" {
        "Stopped by you".to_owned()
    } else {
        format!("Stopped · {reason}")
    };
    match time {
        Some(time) => format!("{head} · {time}"),
        None => head,
    }
}

fn problem_seen_at(count: u32, last_at_ms: i64, now: DateTime<Local>) -> String {
    let time = turn_time_at(last_at_ms, now);
    if count > 1 {
        format!("×{count} · last {time}")
    } else {
        format!("×1 · {time}")
    }
}

pub(crate) fn problem_seen(count: u32, last_at_ms: i64) -> String {
    problem_seen_at(count, last_at_ms, Local::now())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thought_preview_limits_the_summary_to_four_words() {
        assert_eq!(
            thought_preview("### Requesting actual logs\nfrom desktop"),
            "Requesting actual logs from…"
        );
        assert_eq!(thought_preview("Requesting actual logs"), "Requesting actual logs");
    }

    #[test]
    fn activity_summary_omits_zero_counts_and_pluralizes() {
        assert_eq!(activity_summary(2, 5, 0), "2 thoughts · 5 tools");
        assert_eq!(activity_summary(0, 5, 0), "5 tools");
        assert_eq!(activity_summary(1, 0, 0), "1 thought");
        assert_eq!(activity_summary(1, 1, 0), "1 thought · 1 tool");
        assert_eq!(activity_summary(0, 0, 0), "");
        assert_eq!(activity_summary(4, 8, 1), "4 thoughts · 8 tools · 1 subagent");
        assert_eq!(activity_summary(0, 0, 2), "2 subagents");
    }

    fn at(day: u32, hour: u32, minute: u32) -> DateTime<Local> {
        Local
            .with_ymd_and_hms(2026, 11, day, hour, minute, 0)
            .single()
            .expect("unambiguous local time")
    }

    #[test]
    fn agent_label_uses_catalog_names_for_built_ins() {
        assert_eq!(agent_label("chief-of-staff", "chief-of-staff"), "Sonya");
        assert_eq!(agent_label("phase-researcher", "phase-researcher"), "Vera");
        assert_eq!(agent_label("context-researcher", "context-researcher"), "Clara");
        assert_eq!(agent_label("machines-researcher", "machines-researcher"), "Mira");
    }

    #[test]
    fn agent_label_preserves_provider_labels_for_other_modes() {
        assert_eq!(agent_label("custom", "phase-researcher"), "phase-researcher");
        assert_eq!(agent_label("", ""), "Assistant");
    }

    #[test]
    fn turn_time_shows_the_date_only_for_other_days() {
        let now = at(17, 12, 0);
        let today = at(17, 10, 2).timestamp_millis();
        let earlier = at(16, 10, 2).timestamp_millis();
        assert_eq!(turn_time_at(today, now), "10:02 AM");
        assert_eq!(turn_time_at(earlier, now), "Nov 16, 10:02 AM");
    }

    #[test]
    fn problem_seen_distinguishes_single_and_repeated_problems() {
        let now = at(17, 12, 0);
        let stamp = at(17, 10, 8).timestamp_millis();
        assert_eq!(problem_seen_at(1, stamp, now), "\u{d7}1 \u{b7} 10:08 AM");
        assert_eq!(problem_seen_at(3, stamp, now), "\u{d7}3 \u{b7} last 10:08 AM");
    }

    #[test]
    fn turn_failure_names_refusals_and_other_reasons() {
        assert_eq!(turn_failure("refusal"), REFUSAL_REPLY);
        assert_eq!(turn_failure("rate limit"), "This reply failed: rate limit");
    }

    #[test]
    fn stopped_record_names_who_stopped_the_turn() {
        assert_eq!(turn_stopped("cancelled", None), "Stopped by you");
        assert_eq!(turn_stopped("max_tokens", None), "Stopped \u{b7} max_tokens");
    }
}
/// Display a session phase at the presentation boundary.
pub(crate) fn session_phase(phase: hermes::SessionPhase) -> &'static str {
    match phase {
        hermes::SessionPhase::Starting => SESSION_STARTING,
        hermes::SessionPhase::Ready => SESSION_READY,
        hermes::SessionPhase::Failed => SESSION_FAILED,
        hermes::SessionPhase::Cancelled => SESSION_CANCELLED,
        hermes::SessionPhase::Disposed => SESSION_DISPOSED,
        hermes::SessionPhase::Stopped => SESSION_STOPPED,
    }
}

/// Word a retained Discuss warning at the presentation boundary.
pub(crate) fn session_issue(issue: &hermes::SessionIssue) -> String {
    use hermes::SessionIssue;
    match issue {
        SessionIssue::UtilityEvicted => "Older utility state was evicted from this view".into(),
        SessionIssue::HistoryEvicted => {
            "Older session history was evicted; reload its persisted transcript before relying on completeness".into()
        }
        SessionIssue::UnansweredSessionCapacity => {
            "Session capacity reached while all retained sessions have unanswered requests".into()
        }
        SessionIssue::PendingCapacity => {
            "Pending-request capacity exceeded; cancelling this session rather than losing a user decision".into()
        }
        SessionIssue::ProviderCapacity => "Harness-state capacity exceeded".into(),
        SessionIssue::StreamClosed => "Discuss event stream closed".into(),
        SessionIssue::MissedBroadcasts(count) => {
            format!("Missed {count} lifecycle broadcasts; session status may be incomplete")
        }
        SessionIssue::FailureRelayUnavailable => {
            "Session failure could not be recorded; ticket status may be incomplete".into()
        }
        SessionIssue::ProviderWarning(warning) => warning.clone(),
    }
}
pub(crate) const LINK_OPEN_TICKET: &str = "Open ticket";
pub(crate) const LINK_OPEN_CHAT: &str = "Open in Chat";
pub(crate) const LINK_OPEN_ROOM: &str = "Open room";
pub(crate) const LINK_UNAVAILABLE: &str = "This ticket is unavailable.";
pub(crate) const LINK_NO_SESSION: &str = "This ticket has no live conversation.";
pub(crate) const LINK_WORKSHOP: &str = "Workshop room";
pub(crate) const LINK_TICKET: &str = "Ticket";
pub(crate) const LINK_ROOM_STAGES: &str = "Phases";
pub(crate) const LINK_ROOM_TASKS: &str = "Tasks";
pub(crate) const LINK_ROOM_BUILD: &str = "Build";
pub(crate) const LINK_ROOM_CONTEXT: &str = "Context";
pub(crate) const LINK_ROOM_TERRAIN: &str = "Terrain";
pub(crate) const LINK_ROOM_LOCKED: &str = "This room opens when you approve your first ticket.";

pub(crate) const VOICE_MIC_TOOLTIP: &str = "Record a voice message";
pub(crate) const VOICE_MODE_DIRECT: &str = "Voice message";
pub(crate) const VOICE_MODE_DICTATION: &str = "Dictate";
pub(crate) const VOICE_MODE_SELECT: &str = "Voice mode";
pub(crate) const VOICE_HOLD_DIRECT: &str = "Hold to record. Release sends the audio to the agent.";
pub(crate) const VOICE_HOLD_DICTATION: &str =
    "Hold to dictate. Release inserts the text into your draft; nothing is sent.";
pub(crate) const VOICE_VENDOR_NOTE: &str = "Your system's speech service may process dictated audio.";
pub(crate) const VOICE_REQUESTING: &str = "Waiting for microphone permission. Hold again once allowed.";
pub(crate) const VOICE_RECORDING: &str = "Recording";
pub(crate) const VOICE_FINISHING: &str = "Finishing…";
pub(crate) const VOICE_CANCEL: &str = "Cancel recording";
pub(crate) const VOICE_PERMISSION_DENIED: &str = "Microphone or speech permission was denied.";
pub(crate) const VOICE_UNAVAILABLE: &str = "Voice input isn't available here.";
pub(crate) const VOICE_FAILED: &str = "The recording couldn't be completed.";
pub(crate) const VOICE_LIMIT_REACHED: &str = "The recording reached its limit and was discarded.";
pub(crate) const VOICE_SEND_FAILED: &str = "The voice message couldn't be sent.";
pub(crate) const VOICE_MESSAGE: &str = VOICE_MODE_DIRECT;
pub(crate) const VOICE_COMMAND_RECORD: &str = "Record voice message";
pub(crate) const READ_ALOUD: &str = "Read aloud";
pub(crate) const READ_ALOUD_STOP: &str = "Stop reading";
pub(crate) const READ_ALOUD_COMMAND: &str = "Read last reply aloud";
pub(crate) const READ_ALOUD_FAILED: &str = "The reply couldn't be read aloud.";
pub(crate) const READ_ALOUD_UNAVAILABLE: &str = "Read aloud isn't available on this device.";
pub(crate) const VOICE_REFUSED_FORMAT: &str = "The recording isn't in a supported format.";
pub(crate) const VOICE_REFUSED_SIZE: &str = "The recording is too large to send.";
pub(crate) const VOICE_REFUSED_NOT_READY: &str = "The agent isn't ready for voice messages.";
pub(crate) const VOICE_REFUSED_UNAVAILABLE: &str = "This agent doesn't accept voice messages.";
pub(crate) const VOICE_STALE: &str = "The conversation changed, so the recording was discarded.";

/// Name the destination before a voice message is sent.
pub(crate) fn voice_destination(agent: &str) -> String {
    format!("Release to send to {agent}")
}

/// Show the recording's elapsed time and limit as minutes and seconds.
pub(crate) fn voice_elapsed(elapsed_seconds: u64, limit_seconds: u64) -> String {
    format!(
        "{}:{:02} of {}:{:02}",
        elapsed_seconds / 60,
        elapsed_seconds % 60,
        limit_seconds / 60,
        limit_seconds % 60
    )
}
