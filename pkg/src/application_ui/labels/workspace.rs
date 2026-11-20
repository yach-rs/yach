pub(crate) const INTENT_NOT_FOUND: &str = "The workspace intent was not found";
pub(crate) const TASK_NOT_OWNED: &str = "This project task is not owned by this machine";
pub(crate) const WORKSPACE_IO_FAILED: &str = "A workspace filesystem operation failed";
pub(crate) const SCOPE_ESCAPES_PROJECT: &str = "The workspace scope must stay within the project";
pub(crate) const PROJECT_INVALID_DIRECTORY: &str = "The handed-over project root is not a directory";
pub(crate) const ROOT_RECORD_INVALID: &str = "The recorded workspace root is invalid";
pub(crate) const ROOT_SCOPE_WIDER: &str = "A replay scope must be equal to or narrower than its recorded root scope";
pub(crate) const ROOT_RECORD_NOT_FOUND: &str = "The requested workspace root record does not exist";
pub(crate) const ROOT_GIT_COMMIT_KEY_INVALID: &str = "The recorded Git commit cannot be used as a jj parent";
pub(crate) const JJ_FAILED: &str = "The execution-local jj workspace could not be initialized";
pub(crate) const GIT_LINK_FAILED: &str = "The execution Git worktree could not be prepared or removed";
pub(crate) const JJ_IO_FAILED: &str = "The execution workspace path could not be accessed";
pub(crate) const PROJECT_NOT_GIT: &str = "The handed-over project must be a Git repository";
pub(crate) const WORKING_COPY_COMMIT_MISSING: &str = "The execution workspace has no working-copy commit";
pub(crate) const HANDED_OVER_PATH_INVALID: &str = "The handed-over project path is not valid UTF-8";
pub(crate) const AGENT_IDENTITY_INCOMPLETE: &str = "The workspace agent identity record is incomplete";
pub(crate) const INVALID_ARCHIVED_ID: &str = "The archived jj identity is invalid";
pub(crate) const JOB_RECORD_FAILED: &str = "The landed job record could not be written or removed";
pub(crate) const JOB_RECORD_EXECUTION_MISMATCH: &str =
    "The job record and root assembly execution identities do not match";
pub(crate) const DELEGATED_DISPOSITION_CONFLICT: &str =
    "The delegated disposition conflicts with the executor's signed effect";
pub(crate) const JOB_RECORD_INCOMPLETE_MARKER: &str = "The job record has an incomplete landing marker";
pub(crate) const JOB_RECORD_NONTERMINAL: &str = "A job record requires a terminal flow outcome";
pub(crate) const JOB_RECORD_WORKER_FAILED: &str = "The job record writer worker failed";
pub(crate) const JOB_RECORD_PATH_INVALID: &str = "The job record location cannot be represented in the local index";
pub(crate) const COMMIT_BACK_EMPTY: &str = "Commit-back requires at least one execution";
pub(crate) const COMMIT_BACK_DUPLICATE: &str = "Commit-back execution identities must be unique";
pub(crate) fn commit_back_released(execution_id: &str) -> String {
    format!("Execution {execution_id} has been released by workspace retention")
}
pub(crate) const COMMIT_BACK_PROJECT: &str = "The handed-over project directory could not be accessed";
pub(crate) const COMMIT_BACK_PROJECT_INVALID: &str = "The handed-over project path is not a directory";
pub(crate) const COMMIT_BACK_PROJECT_MISMATCH: &str = "The archived workspace belongs to a different project directory";
pub(crate) const COMMIT_BACK_RECORD_INVALID: &str = "The durable job record is invalid or unsupported";
pub(crate) const COMMIT_BACK_IDENTITY_MISMATCH: &str =
    "The archived landing identity differs from its durable job record";
pub(crate) fn commit_back_conflict(execution_id: &str) -> String {
    format!("Execution {execution_id} has unresolved conflicts after ordered rebasing")
}
pub(crate) const COMMIT_BACK_REF_INVALID: &str =
    "The commit-back bookmark must use the yach/ namespace and a valid local name";
pub(crate) const COMMIT_BACK_NO_WORK: &str = "This execution has no landed work to commit back";
pub(crate) const COMMIT_BACK_REF_OCCUPIED: &str = "The stage ref already points to different work";
pub(crate) const FINISHED_EVIDENCE_MISSING: &str = "A replayed execution has no recorded finished evidence";
pub(crate) const EXECUTION_OWNER_INVALID: &str = "The workspace execution owner record is incomplete or unknown";
pub(crate) const LANDING_HANDOFF_UNAVAILABLE: &str = "Project has not accepted the execution landing decision";
pub(crate) const LANDING_INCOMPLETE: &str =
    "The execution landing is not recorded, so its workspace cannot be released";
pub(crate) const FINISHED_EVIDENCE_MISMATCH: &str = "A replayed finished callback does not match its recorded evidence";
pub(crate) const LANDING_DECISION_FROZEN: &str = "The landing decision is already fixed and differs from this request";
pub(crate) const LANDING_NOT_BEGUN: &str = "The execution has no landing record yet";
pub(crate) const RETENTION_CLOCK_INVALID: &str = "The system clock is unavailable for discarded-record retention";
pub(crate) const RETENTION_DEADLINE_OVERFLOW: &str = "The discarded-record retention deadline is out of range";
pub(crate) const RETENTION_SETTINGS_UNAVAILABLE: &str = "The discarded-record retention setting could not be read";
pub(crate) const PUBLISH_PREPARED_INVALID: &str = "The prepared record publication data is unreadable or corrupt";
pub(crate) const PUBLISH_PREPARED_MISMATCH: &str = "The prepared record publication data does not match this execution";
pub(crate) const PUBLISH_MACHINE_FAILED: &str = "The Machine domain could not encrypt or import the record";
pub(crate) const JOB_RECORD_DESCRIPTOR_INVALID: &str = "The record publication descriptor is unreadable or corrupt";
pub(crate) const JOB_RECORD_DESCRIPTOR_MISMATCH: &str =
    "The record publication descriptor does not match this execution or format version";
pub(crate) const RECORD_EXPIRED: &str = "The discarded record's retention period has ended";
pub(crate) const RECORD_UNAVAILABLE: &str = "The encrypted record could not be fetched from the Machine domain";
pub(crate) const RECORD_DECRYPT_FAILED: &str = "The encrypted record could not be decrypted on this machine";
pub(crate) const RECORD_RECIPIENT_DENIED: &str = "The record recipient is not authorized on this machine";
pub(crate) const RECORD_RECIPIENT_FAILED: &str = "The record recipient could not be issued";
pub(crate) const RESULT_NOT_ACKNOWLEDGED: &str = "The delegated result has not yet been received by its controller.";
