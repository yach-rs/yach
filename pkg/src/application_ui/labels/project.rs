pub(crate) const PROJECT_ROOT_UNAVAILABLE: &str = "The selected directory cannot be accessed";
pub(crate) const MACHINE_REMOVED: &str = "This machine has been removed";
pub(crate) const MACHINE_USER_MISSING: &str = "The shared user identity is not available";
pub(crate) const MACHINE_UNBINDING_FAILED: &str = "The machine removal could not be applied";
pub(crate) const ROTATION_PAYLOAD_CONFLICT: &str = "A different certificate rotation is already queued for this peer";
pub(crate) const PROJECT_ROOT_INVALID: &str = "The selected directory is not a valid folder";
pub(crate) const PROJECT_NOTHING_TO_CHECK_OUT: &str = "No landed stage is available to check out.";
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
pub(crate) const DELEGATION_START_UNKNOWN: &str = "Delegated execution start outcome is unknown";
pub(crate) const DELEGATION_REMOTE_UNAVAILABLE: &str = "Delegation transport or authentication is unavailable";
pub(crate) const DELEGATION_REMOTE_FAILED: &str = "The remote delegation operation failed";
pub(crate) const DELEGATION_REMOTE_REJECTED: &str = "The remote delegation operation was rejected";
pub(crate) const DELEGATION_REMOTE_DOMAIN: &str = "The remote project rejected the delegation operation";
pub(crate) const DELEGATION_WIRE_INVALID: &str = "The delegation operation could not be encoded or decoded";
pub(crate) const DELEGATION_DEFINITION_INVALID: &str = "The delegated flow definition is invalid or unsupported";
pub(crate) const DELEGATION_MANIFEST_REJECTED: &str = "The delegated flow was rejected by the receiver";
pub(crate) const DELEGATION_UNSAFE_INPUT: &str = "The delegated flow contains unsafe paths or configuration";
pub(crate) const DELEGATION_PROVIDER_UNAVAILABLE: &str = "A delegated flow provider is unavailable";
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
pub(crate) const PROJECT_TASK_ACTIVE: &str = "The task is running and cannot be moved.";
pub(crate) const PROJECT_TASK_STALE_GENERATION: &str = "The task placement generation is stale.";
pub(crate) const PROJECT_CACHE_INVALID: &str = "The cache mapping is invalid.";
pub(crate) const PROJECT_CACHE_DESTINATION_INVALID: &str =
    "The cache destination is outside the workspace or reserved.";
pub(crate) const PROJECT_CACHE_SOURCE_CHANGED: &str = "The authorized cache source has changed or is unavailable.";
/// Name of the application-owned chief-of-staff project.
pub const SONYA_PROJECT_NAME: &str = "Sonya";
/// The selected repository does not contain the recorded project base in its HEAD history.
pub const PROJECT_ROOT_DIVERGENT: &str = "The selected repository does not descend from this project's known base.";
pub(crate) const PAIRING_FAILED: &str =
    "Pairing identity exchange failed. Check that both machines have confirmed trust and try again.";
pub(crate) const PUBLICATION_INTENT_MISSING: &str = "Publication workspace intent is missing";
pub(crate) const PUBLICATION_OWNER_MISMATCH: &str = "Workspace is not owned by a publication";
pub(crate) const PUBLICATION_PROJECT_MISMATCH: &str = "Publication project does not match";
pub(crate) const PUBLICATION_BINDING_MISSING: &str = "Publication project has no local repository binding";
pub(crate) const PUBLICATION_MOUNT_MISMATCH: &str = "Publication execution root does not match";
pub(crate) const PUBLICATION_ROOT_MISMATCH: &str = "Publication repository binding has changed";
pub(crate) const PUBLICATION_ROOT_MISSING: &str = "Publication execution root is missing";
