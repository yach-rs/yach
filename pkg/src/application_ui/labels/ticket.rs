pub const DATABASE_FAILED: &str = "Could not open ticket storage.";
pub const QUERY_FAILED: &str = "Could not access ticket records.";
pub const DISPATCH_FAILED: &str = "Could not dispatch the ticket request.";
pub const AUTH_FAILED: &str = "Ticket authentication failed.";
pub const CHANNEL_SEND_FAILED: &str = "Could not send the ticket request.";
pub const CHANNEL_RECEIVE_FAILED: &str = "Could not receive the ticket response.";
pub const STAGE_REQUIRED: &str = "A ticket requires at least one stage.";
pub const PUBLICATION_POSITION_INVALID: &str = "Publication may appear only once, after all stages.";
pub const TITLE_REQUIRED: &str = "A ticket title is required.";
pub const NOT_FOUND: &str = "Ticket not found.";
pub const PROJECT_NOT_FOUND: &str = "Project not found.";
pub const UNKNOWN_SLOT: &str = "The project does not define this ticket slot.";
pub const STORED_DATA_INVALID: &str = "Stored ticket data is invalid.";
pub const SHAPE_FAILED: &str = "Could not write the ticket shape record.";
pub const STAGE_NUMBER_INVALID: &str = "The ticket stage number is invalid.";
pub const STAGE_FROZEN: &str = "Started or finished stages cannot be changed; refresh the ticket and try again.";
pub const REOPEN_INTERACTIVE_REQUIRED: &str = "Reopening requires a new interactive stage.";
pub const REOPEN_GIT_SOURCE: &str =
    "Reopened from the last landed ticket commit; the earlier workspace root was not used.";
pub const REOPEN_PROJECT_HEAD: &str =
    "No landed ticket commit was available; reopened from the project's current commit.";
pub const REOPEN_RECORD_MISSING: &str =
    "The landing record could not be loaded; reopened from its verified Git commit.";
pub const REOPEN_SCHEMA_MISSING: &str =
    "The landing record's canvas schema was not captured; reopened from its verified Git commit.";
pub const REOPEN_SCHEMA_UNKNOWN: &str =
    "The landing record has an unknown schema; reopened from its verified Git commit.";
pub const RECORD_ROOT_UNAVAILABLE: &str =
    "The recorded workspace root is unavailable or does not belong to this project.";
pub const RECORD_OBJECT_UNAVAILABLE: &str = "A recorded Git commit or its root tree is unavailable.";
pub const RECORD_CHAIN_UNAVAILABLE: &str = "The recorded workspace chain does not connect to the previous landing.";

pub fn reopen_dependency(source: &str, dependency: &str) -> String {
    format!("{source} {dependency}")
}
pub const RECORD_SHAPE_UNAVAILABLE: &str =
    "Git only, record not loaded: the ticket shape file is missing or unreadable.";
pub const RECORD_LANDING_MISSING: &str = "Git only, record not loaded: a landing record is missing.";
pub const RECORD_LANDING_UNREADABLE: &str = "Git only, record not loaded: a landing record is unreadable.";
pub const RECORD_OLDER: &str = "Older record: its schema is not understood.";
pub const RECORD_CAPTURE_ABSENT: &str = "The landing did not capture canvas scripts or slot data.";
pub const RECORD_COLUMN_UNSUPPORTED: &str = "This column cannot be displayed with the current Arrow renderer.";
pub const LAUNCH_AMBIGUOUS: &str = "The stage has multiple executions and cannot be recovered safely.";
pub const LAUNCH_BUSY: &str = "The ticket stage is already launching.";
pub const LANDING_REQUIRED: &str = "The previous stage has no available landed work.";
pub const LAUNCH_START_FAILED: &str = "The stage could not be started.";
pub const CONFIG_REQUIRED: &str = "Ticket requires a configuration directory.";
pub const SERVICE_PUBLISH_FAILED: &str = "Ticket service must publish once.";
pub const SESSION_FAILED: &str = "Could not access the ticket session record.";
pub(crate) const SESSION_NOT_FOUND: &str = "The session tracker record was not found";
pub(crate) const INVALID_SESSION_DRIVER: &str = "The session tracker contains an invalid driver";
pub(crate) const PERMISSION_SET_NOT_FOUND: &str = "The permission set was not found";
pub(crate) const PERMISSION_SET_EXISTS: &str = "The permission set already exists";
pub(crate) const FLOW_NOT_FOUND: &str = "The Flow was not found";
pub(crate) const INVALID_FLOW_COMPLETION: &str = "The stored Flow completion record is invalid";
pub(crate) const INVALID_FLOW_PERMISSION_GRANT: &str =
    "The stored Flow permission grant contains an invalid Flow identity";
pub(crate) const CLOCK_UNAVAILABLE: &str = "The system clock is unavailable";
pub(crate) const SESSION_DIRECTORY_ENCODING: &str = "The session directory cannot be represented as UTF-8";
pub(crate) const HARNESS_DRIVEN_SEND_SKIPPED: &str = "Yach skipped sending because this session is tracked as harness-driven. This is best-effort routing, not exclusive control.";
pub const INTERACTIVE_KIND_INVALID: &str = "The interactive node kind is invalid.";
pub const INTERACTIVE_PROVIDER_REQUIRED: &str = "An interactive session needs a provider.";
pub const INTERACTIVE_STAGE_REQUIRED: &str = "The interactive session needs a stage identity.";
pub const INTERACTIVE_DECLINED: &str = "The interactive stage was declined.";
pub const INTERACTIVE_CANCELLED: &str = "The interactive stage was cancelled.";
pub const INTERACTIVE_FAILURE_RECORDING_UNAVAILABLE: &str =
    "A session failure could not be recorded; interactive stage status is uncertain.";
pub(crate) const PERMISSION_READ_ONLY: &str = "Read only";
pub(crate) const PERMISSION_BUILD: &str = "Build";
pub(crate) const PERMISSION_FORGE_WRITE: &str = "Forge write";
pub(crate) const PERMISSION_REGISTRY_PUBLISH: &str = "Registry publish";
pub(crate) const PERMISSION_DESTRUCTIVE_GIT: &str = "Destructive Git";
pub(crate) const WORKSPACE_FLOW_NAME: &str = "Workspace agent run";
pub(crate) const AGENT_NODE_KIND_VALID: &str = "AgentNode is a valid static node kind";
#[cfg(test)]
pub(crate) const AGENT_NODE_CONFIG_JSON_COMPATIBLE: &str = "AgentNodeConfig contains only JSON-compatible fields";

pub fn unexpected_response(expected: &str, actual: &str) -> String {
    format!("Expected ticket response {expected}, received {actual}.")
}
/// Approval is unavailable until the exact child execution is terminal.
pub const WORK_NOT_FINISHED: &str = "The work isn't finished yet.";
pub const FACT_FAILURE: &str = "The ticket needs attention because work or landing failed.";
pub const FACT_CLOSED: &str = "The ticket is closed.";
pub const FACT_SETTLING: &str = "The declined work is settling.";
pub const FACT_APPROVAL: &str = "The completed work is waiting for your approval.";
pub const FACT_WORKING: &str = "The flow is working.";
pub const FACT_WAITING: &str = "The ticket is waiting for work.";
pub const GATE_APPROVED: &str = "The work was approved.";
pub const GATE_OVERRIDDEN: &str = "The gate was overridden.";
pub const GATE_DECLINED: &str = "The work was declined.";
pub const FACT_REF_OCCUPIED: &str = "The ticket ref already belongs to other work.";
pub const FACT_REF_MISMATCH: &str = "The ticket ref does not match the landed work.";
pub const FACT_COMMIT_FAILED: &str = "The landed work could not be committed back.";
