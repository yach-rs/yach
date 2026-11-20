pub(crate) const CONFIG_DIRECTORY_REQUIRED: &str = "Publishing requires a configuration directory";
pub(crate) const SERVICE_PUBLISH_FAILED: &str = "Publishing service could not be published";
pub(crate) const SERVICE_REQUIRED: &str = "Publishing service is unavailable";
pub(crate) const CREDENTIAL_SERVICE_REQUIRED: &str = "Credential service is unavailable";
pub(crate) const PROFILE_NOT_FOUND: &str = "Publishing profile not found";
pub(crate) const PROFILE_NAME_TAKEN: &str = "Publishing profile name is already in use";
pub(crate) const PROVIDER_UNKNOWN: &str = "Publishing provider is unknown";
pub(crate) const YACH_SHARE: &str = "Yach Share";
pub(crate) const GIT_HTTPS_PUSH: &str = "Git HTTPS Push";
pub(crate) const SETTINGS_INVALID: &str = "Publishing settings are invalid";
pub(crate) const ASSIGNMENT_MISSING: &str = "Publishing profile is not assigned to the project";
pub(crate) const GRANT_MISSING: &str = "Publishing credential grant is missing";
pub(crate) const CREDENTIAL_MISSING: &str = "Publishing credential is missing";
pub(crate) const PROVENANCE_DENIED: &str = "Publishing provenance was denied";
pub(crate) const CREDENTIAL_REFUSED: &str = "Publishing credential was refused";
pub(crate) const SERVICE_UNAVAILABLE: &str = "Publishing service is unavailable";
pub(crate) const STORAGE: &str = "Publishing storage failed";
pub(crate) const JSON_FAILED: &str = "Publishing JSON encoding or decoding failed";
pub(crate) const DISPATCH: &str = "Publishing dispatch failed";
pub(crate) const AUTH: &str = "Publishing authentication failed";
pub(crate) const CHANNEL_SEND: &str = "Publishing request could not be sent";
pub(crate) const CHANNEL_RECEIVE: &str = "Publishing response could not be received";
pub(crate) const CREDENTIALS_LOADING: &str = "Loading publishing credentials…";
pub(crate) const CREDENTIALS_LOAD_FAILED: &str = "Could not load publishing credentials, grants, or projects.";
pub(crate) const CREDENTIALS_EMPTY: &str = "No publishing credentials yet.";
pub(crate) const RETRY: &str = "Retry";
pub(crate) const ADD_CREDENTIAL: &str = "Add credential";
pub(crate) const NAME: &str = "Name";
pub(crate) const ORIGIN: &str = "HTTPS origin (scheme://host[:port])";
pub(crate) const USERNAME: &str = "Username";
pub(crate) const TOKEN: &str = "Token";
pub(crate) const SAVE: &str = "Save";
pub(crate) const CANCEL: &str = "Cancel";
pub(crate) const RENAME: &str = "Rename";
pub(crate) const REPLACE: &str = "Replace origin or secret";
pub(crate) const REPLACE_HINT: &str =
    "Leave origin blank to keep it. Supply both username and token to replace the secret.";
pub(crate) const DELETE: &str = "Delete";
pub(crate) const CONFIRM_DELETE: &str = "Delete credential? Its project grants will remain as missing references.";
pub(crate) const CONFIRM: &str = "Confirm delete";
pub(crate) const NAME_REQUIRED: &str = "Enter a name.";
pub(crate) const ORIGIN_INVALID: &str = "Enter a valid HTTPS origin.";
pub(crate) const SECRET_REQUIRED: &str = "Enter both username and token.";
pub(crate) const NOTHING_TO_REPLACE: &str = "Enter a new origin or both username and token.";
pub(crate) const OPERATION_FAILED: &str = "The operation failed. Try again.";
pub(crate) const OPERATION_UNCERTAIN: &str = "The publishing outcome is uncertain.";
pub(crate) const OPERATION_CANCELLED: &str = "Publishing was cancelled; remote changes may have occurred.";
pub(crate) const PUSH_CUSTODY_REFUSED: &str = "Credential custody is unavailable.";
pub(crate) const PUSH_ORIGIN_REFUSED: &str = "Credential origin does not match the destination.";
pub(crate) const PUSH_SOURCE_MISSING: &str = "Source ref is missing or invalid.";
pub(crate) const PUSH_TRANSPORT_FAILED: &str = "Git HTTPS push failed.";
pub(crate) const PUSH_APPLIED: &str = "Ref updated.";
pub(crate) const PUSH_CURRENT: &str = "Ref is already current.";
pub(crate) const PUSH_REJECTED: &str = "Ref update was rejected.";
pub(crate) const GRANTS: &str = "Project grants";
pub(crate) const GRANTS_EMPTY: &str = "No projects have been granted this credential.";
pub(crate) const GRANTS_CHOICES: &str = "Add a project";
pub(crate) const GRANTS_NO_CHOICES: &str = "No ungranted projects are available.";
pub(crate) const GRANT: &str = "Grant";
pub(crate) const REMOVE_GRANT: &str = "Remove grant";
pub(crate) const MISSING_REFERENCE: &str = "Missing credential reference";
pub(crate) const CUSTODY_LOCKED: &str = "Unlock the root to change credentials.";
pub(crate) const CUSTODY_ROOTLESS: &str = "Create a root to change credentials.";
pub(crate) const CUSTODY_PLAINTEXT: &str = "Add a wrapping to the root to change credentials.";
pub(crate) const CUSTODY_PENDING: &str = "Wait for the root change to finish.";
pub(crate) const WORKING: &str = "Saving…";
pub(crate) fn updated_at(timestamp: i64) -> String {
    format!("Updated: {timestamp}")
}
pub(crate) fn missing_reference(id: &str) -> String {
    format!("{MISSING_REFERENCE}: {id}")
}
pub(crate) fn unexpected_response(expected: &str, actual: &str) -> String {
    format!("Publishing expected response {expected}, received {actual}")
}
pub(crate) const PUSH_AUTH_DENIED: &str = "Git HTTPS authentication was denied.";
pub(crate) const INVALID_IDENTIFIER: &str = "A stored publishing identifier is invalid.";
pub(crate) const INVALID_OPERATION_STATUS: &str = "A stored publishing operation status is invalid.";
pub(crate) const OPERATION_RECORD_MISSING: &str = "The existing publishing operation record is missing.";
pub(crate) mod shared_envelope {
    pub(crate) const CONFLICT: &str = "The shared publication intent conflicts with existing state.";
    pub(crate) const INVALID_PHASE: &str = "The shared publication intent phase is invalid.";
}
