pub(crate) const PROJECT_ROOT_UNAVAILABLE: &str = "The selected directory cannot be accessed";
pub(crate) const PROJECT_ROOT_INVALID: &str = "The selected directory is not a valid folder";
pub(crate) const PROJECT_NOT_GIT_REPOSITORY: &str = "The selected directory is not a Git repository";
pub(crate) const PROJECT_NAME_REQUIRED: &str = "Project name cannot be empty";
pub(crate) const PROJECT_NOT_FOUND: &str = "Project not found";
pub(crate) const PROJECT_CLOCK_UNAVAILABLE: &str = "The system clock is unavailable";
pub(crate) const PROJECT_CHANNEL_SEND_FAILED: &str = "Project request could not be sent";
pub(crate) const PROJECT_CHANNEL_RECEIVE_FAILED: &str = "Project response could not be received";
pub(crate) const PROJECT_DATABASE_FAILED: &str = "Project data could not be accessed";
pub(crate) const PROJECT_QUERY_FAILED: &str = "Project storage could not be accessed";
pub(crate) const PROJECT_DISPATCH_CONTEXT_INVALID: &str = "Project request could not be initialized";
pub(crate) const PROJECT_AUTHENTICATION_FAILED: &str = "Project request could not be authenticated";
pub(crate) const PROJECT_SCHEMA_INVALID: &str = "Invalid slot schema";
pub(crate) const PROJECT_SLOT_VALUE_INVALID: &str = "Invalid slot value";
pub(crate) const PROJECT_STORED_JSON_INVALID: &str = "Stored project schema is invalid JSON";
pub(crate) const PROJECT_SLOT_NAME_REQUIRED: &str = "Slot name cannot be empty";
pub(crate) const PROJECT_PERMISSION_SET_REQUIRED: &str = "Permission set identity and name cannot be empty";
pub(crate) const PROJECT_PERMISSION_SET_NOT_FOUND: &str = "Project permission set not found";
pub(crate) const PROJECT_CONFIG_DIRECTORY_REQUIRED: &str = "Config directory must be supplied";
pub(crate) const PROJECT_WORKSPACE_SETTINGS_REQUIRED: &str = "Project workspace settings must be supplied";
pub(crate) const PROJECT_SERVICE_PUBLISH_FAILED: &str = "Project sudo service must publish once";

pub(crate) fn invalid_schema(keyword: &str, error: &impl std::fmt::Display) -> String {
    format!("{PROJECT_SCHEMA_INVALID}: {keyword}: {error}")
}

pub(crate) fn invalid_slot_value(keyword: &str, error: &impl std::fmt::Display) -> String {
    format!("{PROJECT_SLOT_VALUE_INVALID}: {keyword}: {error}")
}

pub(crate) fn project_unexpected_response(expected: &str, actual: &str) -> String {
    format!("Expected {expected}, received {actual}")
}
pub const PROJECT_TICKET_SERVICE_UNAVAILABLE: &str = "Ticket service is unavailable.";
pub(crate) const PROJECT_SLOT_NOT_FOUND: &str = "The project does not define this slot.";
/// A task requires a valid five-field cron schedule.
pub const PROJECT_TASK_CRON_INVALID: &str = "Invalid task schedule; enter a five-field cron expression.";
pub(crate) const PROJECT_CACHE_INVALID: &str = "The cache mapping is invalid.";
pub(crate) const PROJECT_CACHE_DESTINATION_INVALID: &str =
    "The cache destination is outside the workspace or reserved.";
pub(crate) const PROJECT_CACHE_SOURCE_CHANGED: &str = "The authorized cache source has changed or is unavailable.";
/// Name of the application-owned chief-of-staff project.
pub const SONYA_PROJECT_NAME: &str = "Sonya";
