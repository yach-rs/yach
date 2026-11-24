pub(crate) const LOADING: &str = "Loading Discuss settings…";
pub(crate) const LOAD_FAILED: &str = "Discuss settings could not be loaded.";
pub(crate) const WORKSPACE: &str = "Agents workspace";
pub(crate) const PROVIDERS: &str = "Installed providers";
pub(crate) const NO_PROVIDERS: &str = "No providers are installed.";
pub(crate) const REMOVE: &str = "Remove";
pub(crate) const CANCEL: &str = "Cancel";
pub(crate) const CONFIRM_REMOVE: &str = "Remove this provider?";
pub(crate) const RETRY: &str = "Retry";
pub(crate) const PENDING: &str = "Saving…";
pub(crate) const STATUS: &str = "Runtime status";
pub(crate) const FAILURE: &str = "Latest runtime failure";
pub(crate) const PROVIDER_LIST_FAILED: &str = "Provider list could not be loaded.";
pub(crate) const REMOVAL_WARNINGS: &str = "Provider removed, but cleanup needs attention:";
pub(crate) const PREFERENCES_NOT_LIVE: &str = "Saved preference; restart may be required to apply it.";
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
pub(crate) const DISCUSS_SAVED: &str = "Saved; runtime application is not confirmed.";
pub(crate) const PREFERENCES_GROUP: &str = "Preferences";
pub(crate) const PROVIDER_REMOVE_FAILED: &str = "Provider could not be removed.";
pub(crate) const INVALID_SETTING: &str = "Enter a valid value.";
pub(crate) const PROVIDER_EDIT: &str = "Provider definition";
pub(crate) const SERVER_NAME: &str = "Server name";
pub(crate) const COMMAND: &str = "Launch command";
pub(crate) const ARGUMENTS: &str = "Arguments (JSON string array)";
pub(crate) const ENVIRONMENT: &str = "Environment (JSON array)";
pub(crate) const URL: &str = "Connection URL";
pub(crate) const HEADERS: &str = "Connection headers (JSON array)";
pub(crate) const TOOLS_ACCESS: &str = "Application-tool access (true or false)";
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

pub(crate) fn field_retry_id(field: &str) -> String {
    format!("discuss-setting-{field}-retry")
}
