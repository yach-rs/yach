pub(crate) const STICKY_NOTE_BLANK: &str = "Enter a note.";
pub(crate) const SONYA_SCOPE_REQUIRED: &str = "Only the application Sonya session may do this.";
pub(crate) const CUE_STATE_INVALID: &str = "The handoff cue is not in the required state.";
pub(crate) const FIRST_TOUCH_COMPLETED: &str = "Completed your first setup";
pub(crate) const STICKY_NOTE_NOT_FOUND: &str = "The note no longer exists.";
pub(crate) const PERMISSION_SET_NOT_FOUND: &str = "The permission set was not found";
pub(crate) const PERMISSION_SET_ASSIGNED: &str = "Remove this set from every team and agent before deleting it";
pub(crate) const PERMISSION_STALE: &str = "The permission set changed since it was read";
pub(crate) const PERMISSION_HARNESS_IMMUTABLE: &str = "A permission set's harness cannot be changed";
pub(crate) const PERMISSION_HARNESS_MISMATCH: &str = "The permission set belongs to a different harness";
pub(crate) const PERMISSION_ASSIGNMENT_NOT_FOUND: &str = "The permission assignment was not found";
pub(crate) const PERMISSION_REORDER_SCOPE_MISMATCH: &str = "Reorder all assignments for one target and harness";
pub(crate) const PERMISSION_VERSION_NOT_IN_LINEAGE: &str = "The revision does not belong to this permission set";
pub(crate) const PERMISSION_VERSION_NOT_NEWER: &str = "Choose a newer permission revision";
pub(crate) const PERMISSION_MISSING_REVISION: &str = "An approved permission revision is missing";

pub(crate) fn permission_project_root_unavailable(member: &str, project: &str) -> String {
    format!("Project root unavailable for member {member} and project {project}")
}
