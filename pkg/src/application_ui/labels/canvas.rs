//! User-facing text for the pure canvas contract and its refusals.

pub(crate) const EMPTY_TEXT: &str = "Canvas text must not be empty.";
pub(crate) const EMPTY_LABEL: &str = "Canvas labels must not be empty.";
pub(crate) const COMMAND_FIELDS_REQUIRED: &str = "Command buttons need a label and command identity.";
pub(crate) const EMPTY_SCOPE_ID: &str = "A scoped command needs a non-empty project or ticket id.";
pub(crate) const EMPTY_CONTAINER: &str = "Canvas rows and columns must contain blocks.";
pub(crate) const TABLE_COLUMNS_REQUIRED: &str = "Table rows must match the declared columns.";
pub(crate) const ROOT_INVALID: &str = "The script must return a canvas root.";
pub(crate) const CHILDREN_INVALID: &str = "Canvas children must be an array of blocks.";
pub(crate) const BLOCK_INVALID: &str = "A canvas block must be an object.";
pub(crate) const BLOCK_FIELD_INVALID: &str = "A canvas block has a missing or invalid field.";
pub(crate) const STATUS_INVALID: &str = "Canvas status must be passed, failed, running, or waiting.";
pub(crate) const UNKNOWN_BLOCK: &str = "The script returned an unknown canvas block.";
pub(crate) const LIVE_SESSION_UNAVAILABLE: &str = "A live session is unavailable in this canvas context.";
pub(crate) const FUTURE_VERSION: &str = "The canvas script set targets an unknown future version.";
pub(crate) const INVALID_VERSION: &str = "The canvas script set has an invalid version.";
pub(crate) const EVALUATION_PANICKED: &str = "Canvas evaluation stopped after a script panic.";
pub(crate) const COMMAND_SCOPE_INVALID: &str = "A command uses an unknown scope.";
pub(crate) const SCRIPT_TOO_LARGE: &str = "The canvas script exceeds the supported source size.";
pub(crate) const SCRIPT_REQUIRED: &str = "A page or supplied flyover script must not be empty.";
pub(crate) const GLOBAL_CHECK_CONTEXT: &str = "global: declared built-in defaults";
pub(crate) const PROJECT_CHECK_CONTEXT: &str = "project: declared slot defaults; absent slots omitted";
pub(crate) const PROJECT_CHECK_UNAVAILABLE: &str = "Project canvas validation is not available yet.";
pub(crate) const VERSION_CHECK_CONTEXT: &str = "canvas version";
pub(crate) const TICKET_PROJECT_MISMATCH: &str = "The ticket does not belong to the selected project.";
pub(crate) const NO_LAYOUT: &str = "No layout is set up yet.";
pub(crate) const ASK_SONYA: &str = "Ask Sonya";
pub(crate) const PROJECT_FLYOVER_SURFACE: &str = "project flyover";
pub(crate) const PROJECT_PAGE_SURFACE: &str = "project page";
pub(crate) fn request_layout(tab: &str, surface: &str) -> String {
    format!("Please set up the {tab} layout for this {surface}.")
}
pub(crate) const UNKNOWN_COMMAND: &str = "This command is not registered.";
pub(crate) const UNAVAILABLE_COMMAND: &str = "This command is unavailable here.";
pub(crate) const SESSION_UNAVAILABLE: &str = "The live session view is unavailable.";
pub(crate) const HARNESS_DRIVING: &str = "The harness is controlling this session. The composer is read-only.";
pub(crate) const BRING_BACK_TO_YACH: &str = "Bring back to Yach";
pub(crate) const OPEN_IN_YACH: &str = "Open in Yach";
pub(crate) const SESSION_ACTION_FAILED: &str = "Could not bring the session back to Yach.";
pub(crate) const SESSION_REFRESH_FAILED: &str =
    "Session details could not be refreshed. Controls remain unavailable until the next successful update.";
pub(crate) const SESSION_UPDATES_INCOMPLETE: &str = "Some session updates were missed. Refreshing session details.";
pub(crate) const SESSION_RETRY: &str = "Retry session details";
pub(crate) const SESSION_UPDATES_CLOSED: &str = "Session updates are unavailable. Controls are disabled.";
pub(crate) const SCRIPT_ERROR: &str = "Canvas script error";
pub(crate) const SCRIPT: &str = "Script";
pub(crate) const LINE: &str = "Line";
pub(crate) const COLUMN: &str = "Column";
pub(crate) const REASON: &str = "Reason";
pub(crate) const POSITION_UNKNOWN: &str = "Not available";
pub(crate) const PASSED: &str = "Passed";
pub(crate) const FAILED: &str = "Failed";
pub(crate) const RUNNING: &str = "Running";
pub(crate) const WAITING: &str = "Waiting";
pub(crate) const RECORD_AVAILABLE: &str = "Record available";
pub(crate) const RECORD_UNAVAILABLE: &str = "Record unavailable";

pub(crate) fn position(value: Option<usize>) -> String {
    value.map_or_else(|| POSITION_UNKNOWN.to_owned(), |number| number.to_string())
}
pub(crate) fn unknown_function(name: &str) -> String {
    format!("Canvas script calls an unregistered function '{name}'.")
}

pub(crate) fn slot_validation_failed(slot: &str, reason: &str) -> String {
    format!("Ticket field '{slot}' did not match its project schema: {reason}")
}

pub(crate) fn check_refusal(script: &str, context: &str, reason: &impl std::fmt::Display) -> String {
    format!("Canvas script '{script}' was refused for representative context '{context}': {reason}")
}

pub(crate) fn ticket_check_context(ticket_id: &str) -> String {
    format!("ticket {ticket_id}: actual persisted slot values")
}

pub(crate) fn canvas_failure(reason: &impl std::fmt::Display) -> String {
    format!("Canvas script could not be evaluated: {reason}")
}
