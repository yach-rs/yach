pub(crate) const LOADING: &str = "Loading providers…";
pub(crate) const LOAD_FAILED: &str = "Provider settings could not be loaded.";
pub(crate) const PROVIDERS_TAB: &str = "Providers";
pub(crate) const PROVIDERS: &str = "Installed providers";
pub(crate) const NEW_PROVIDERS: &str = "New providers";
pub(crate) const ADD_FROM_CATALOG: &str = "Add from catalog";
pub(crate) const SELECT_PROVIDER: &str = "Select provider";
pub(crate) const CUSTOM_PROVIDER: &str = "Custom";
pub(crate) const CATALOG_UNAVAILABLE: &str = "Catalog entries are unavailable. You can still add a custom provider.";
pub(crate) const CATALOG_NOT_LAUNCHABLE: &str =
    "This provider or its package runner must be installed before Yach can launch it.";
pub(crate) const NO_PROVIDERS: &str = "No providers are installed.";
pub(crate) const REMOVE: &str = "Remove";
pub(crate) const CANCEL: &str = "Cancel";
pub(crate) const CONFIRM_REMOVE: &str = "Remove this provider?";
pub(crate) const PENDING: &str = "Saving…";
pub(crate) const STATUS: &str = "Runtime status";
pub(crate) const FAILURE: &str = "Latest runtime failure";
pub(crate) const PROVIDER_LIST_FAILED: &str = "Provider list could not be loaded.";
pub(crate) const REMOVAL_WARNINGS: &str = "Provider removed, but cleanup needs attention:";
pub(crate) const RUNNING: &str = "Running";
pub(crate) const STARTING: &str = "Starting";
pub(crate) const RESTARTING: &str = "Restarting";
pub(crate) const STOPPED: &str = "Stopped";
pub(crate) const START: &str = "Start";
pub(crate) const STOP: &str = "Stop";
pub(crate) const STOP_PROVIDER: &str = "Stop provider";
pub(crate) const CONFIRM_STOP: &str = "Stop this provider? Active turns will be interrupted.";
pub(crate) const PROVIDER_LIFECYCLE_FAILED: &str = "Provider runtime could not be changed.";
pub(crate) const REMOVE_PROVIDER: &str = "Remove provider";
pub(crate) const LOAD_RETRY: &str = "Retry loading settings";
pub(crate) const LIST_RETRY: &str = "Retry loading providers";
pub(crate) const REMOVE_RETRY: &str = "Retry removal";
pub(crate) const PROVIDER_REMOVE_FAILED: &str = "Provider could not be removed.";
pub(crate) const PROVIDER_EDIT: &str = "Provider definition";
pub(crate) const SERVER_NAME: &str = "Server name";
pub(crate) const COMMAND: &str = "Launch command";
pub(crate) const ARGUMENTS: &str = "Arguments (JSON string array)";
pub(crate) const ARGUMENTS_LINES: &str = "Arguments, one per line";
pub(crate) const ENVIRONMENT_ROWS: &str = "Environment";
pub(crate) const ENV_NAME: &str = "Variable name";
pub(crate) const ENV_VALUE: &str = "Variable value";
pub(crate) const ADD_ENV: &str = "Add environment variable";
pub(crate) const PROVIDER_ENV_NAME_REQUIRED: &str = "Enter a name for the environment variable.";
pub(crate) const PROVIDER_COMMAND_REQUIRED: &str = "Enter a launch command.";
pub(crate) const ENVIRONMENT: &str = "Environment (JSON array)";
pub(crate) const URL: &str = "Connection URL";
pub(crate) const HEADERS: &str = "Connection headers (JSON array)";
pub(crate) const TOOLS_ACCESS: &str = "Enable Yach MCP tools";
pub(crate) const PROVIDER_IMAGE_DIR: &str = "Image folder (chat shows images saved here as thumbnails)";
pub(crate) const DEFAULT_SESSION_CONFIG: &str = "Default session configuration (JSON value)";
pub(crate) const WORKSPACE_COPY_SOURCES: &str =
    "Workspace-copy sources (JSON string array or null for provider defaults)";
pub(crate) const DEFAULT_CONFIG_INVALID: &str = "Enter a valid JSON value for the default session configuration.";
pub(crate) const SOURCES_INVALID: &str = "Enter a JSON array of relative paths, or null to use provider defaults.";
pub(crate) const PROVIDER_DEFINITION_INVALID: &str = "The complete provider definition is invalid.";
pub(crate) const PROVIDER_SAVE_FAILED: &str = "Provider definition could not be saved.";
pub(crate) const PROVIDER_CONFIRMATION_FAILED: &str = "The save succeeded, but the refreshed provider definition could not be confirmed. Refresh before trying another save.";
pub(crate) const SAVE_PROVIDER: &str = "Save provider definition";
pub(crate) const EDIT_PROVIDER: &str = "Edit definition";
pub(crate) const CLOSE_PROVIDER: &str = "Close";
pub(crate) const ADD_PROVIDER: &str = "Add provider";
pub(crate) const PROVIDER_IDENTIFIER: &str = "Provider identifier (stable key)";
pub(crate) const PROVIDER_IDENTIFIER_REQUIRED: &str = "Enter a provider identifier.";
pub(crate) const PROVIDER_FIELD_INVALID: &str = "Enter valid JSON for the provider field.";
pub(crate) const SERVER_ID: &str = "ACP server identifier";
pub(crate) const PROVIDER_REFRESH_RETRY: &str = "Refresh provider state";

pub(crate) fn cleanup_warning(provider: &str, message: &str) -> String {
    format!("{provider}: {message}")
}

pub(crate) fn provider_status(status: &str) -> String {
    format!("{}: {status}", STATUS)
}

pub(crate) fn provider_failure(message: &str) -> String {
    format!("{}: {message}", FAILURE)
}

pub(crate) fn provider_control_id(provider: &str, action: &str) -> String {
    format!("discuss-provider-{provider}-{action}")
}
