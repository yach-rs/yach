//! Harness panel display text.

pub(crate) const SESSION_DEFAULTS: &str = "Session defaults";
pub(crate) const SESSION_DEFAULTS_HINT: &str = "Teams and new chats can override these.";
pub(crate) const RESET: &str = "Reset";
pub(crate) const MODEL: &str = "Model";
pub(crate) const REASONING_EFFORT: &str = "Reasoning effort";
pub(crate) const MODE: &str = "Mode";
pub(crate) const START_TO_LOAD: &str = "Start the harness to load its options.";
pub(crate) const YACH_TOOLS: &str = "Yach tools";
pub(crate) const YACH_TOOLS_HINT: &str = "Lets the harness use Yach's own tools.";
pub(crate) const LAUNCH_COMMAND: &str = "Launch command";
pub(crate) const COMMAND: &str = "Command";
pub(crate) const ARGUMENTS: &str = "Arguments";
pub(crate) const ENVIRONMENT: &str = "Environment";
pub(crate) const ADD_VARIABLE: &str = "+ Add variable";
pub(crate) const URL: &str = "URL";
pub(crate) const HEADERS: &str = "Headers";
pub(crate) const IMAGE_FOLDER: &str = "Image folder";
pub(crate) const IMAGE_SAVE_FAILED: &str = "Image folder could not be saved.";
pub(crate) const NOT_SET: &str = "Not set";
pub(crate) const CHOOSE: &str = "Choose…";
pub(crate) const CLEAR: &str = "Clear";
pub(crate) const MANAGED_CONFIG: &str = "Managed configuration";
pub(crate) const MANAGED_LOADING: &str = "Loading managed configuration…";
pub(crate) const MANAGED_UNAVAILABLE: &str = "Managed configuration is unavailable for this harness.";
pub(crate) const MANAGED_LOAD_FAILED: &str = "Managed configuration could not be loaded.";
pub(crate) const MANAGED_SAVE_FAILED: &str = "Managed configuration could not be saved.";
pub(crate) const MANAGED_BUSY: &str = "A managed configuration save is already in progress.";
pub(crate) const CUSTOM_MCP: &str = "Custom MCP servers";
pub(crate) const ADD_SERVER: &str = "+ Add server";
pub(crate) const TRANSPORT: &str = "Transport";
pub(crate) const NAME: &str = "Name";
pub(crate) const ADD: &str = "Add";
pub(crate) const SAVE: &str = "Save";
pub(crate) const CANCEL: &str = "Cancel";
pub(crate) const RETRY: &str = "Retry";
pub(crate) const MCP_LOADING: &str = "Loading servers…";
pub(crate) const MCP_LOAD_FAILED: &str = "Servers could not be loaded.";
pub(crate) const MCP_CREATE_FAILED: &str = "The server could not be created.";
pub(crate) const MCP_ASSIGN_FAILED: &str = "The server was not assigned to this harness.";
pub(crate) const MCP_UNASSIGN_FAILED: &str = "The server could not be unassigned.";
pub(crate) const MCP_STDIO: &str = "stdio";
pub(crate) const MCP_HTTP: &str = "HTTP";
pub(crate) const MCP_ARGUMENT_LINES: &str = "Arguments (one per line)";
pub(crate) const MCP_KEY: &str = "Name";
pub(crate) const MCP_VALUE: &str = "Value";
pub(crate) const MCP_ADD_ROW: &str = "+ Add row";
pub(crate) const MCP_REMOVE_ROW: &str = "Remove";
pub(crate) const MCP_EMPTY: &str = "No saved servers.";

pub(crate) fn launch_summary(command: &str, args: &str, variables: usize) -> String {
    format!("{command} {args} · {variables} variables")
}

pub(crate) fn mcp_summary(n: usize) -> String {
    format!("{n} servers")
}
