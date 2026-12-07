pub(crate) const REVIEW_NOT_FOUND: &str = "The review was not found.";

/// Text of the user finalization notice, followed by the optional review instruction.
pub fn finalized_message(id: crate::reviews::ReviewId, addition: Option<&str>) -> String {
    let mut message = format!("Review {} is finalized by the User", id.0);
    if let Some(addition) = addition.map(str::trim).filter(|text| !text.is_empty()) {
        message.push_str("\n\n");
        message.push_str(addition);
    }
    message
}

#[cfg(test)]
mod tests {
    use crate::reviews::ReviewId;
    use uuid::Uuid;

    use super::finalized_message;

    #[test]
    fn finalization_addition_follows_the_notice_after_one_blank_line() {
        let id = ReviewId(Uuid::nil());
        assert_eq!(
            finalized_message(id, Some("Address the findings.\nRun the checks.")),
            "Review 00000000-0000-0000-0000-000000000000 is finalized by the User\n\nAddress the findings.\nRun the checks."
        );
    }
}
pub(crate) const FINDING_NOT_FOUND: &str = "The finding was not found.";
pub(crate) const REQUEST_EMPTY: &str = "A review request is required.";
pub(crate) const FINDING_FIELD_EMPTY: &str = "All finding fields are required.";
pub(crate) const TASK_UNAVAILABLE: &str = "The task is unavailable.";
pub(crate) const TASK_WRONG_TICKET: &str = "The task belongs to another ticket.";
pub(crate) const WORKBOOK_UNAVAILABLE: &str = "The workbook is unavailable.";
pub(crate) const PARENT_INVALID: &str = "The parent review is invalid.";
pub(crate) const REVIEW_NOT_PENDING: &str = "The review is no longer pending.";
pub(crate) const REVIEW_NOT_FINALIZABLE: &str = "The review cannot be finalized.";
pub(crate) const REASON_REQUIRED: &str = "A reason is required.";
pub(crate) const DECISION_STALE: &str = "The finding has changed. Refresh and try again.";
pub(crate) const NOT_OUTSTANDING: &str = "The finding is not outstanding.";
pub(crate) const NOT_AUTHOR: &str = "Only the author can perform this action.";
pub(crate) const BINDING_MISMATCH: &str = "The session is not authorized for this ticket.";
pub(crate) const SESSION_UNRESOLVED: &str = "The session cannot be resolved to a ticket stage.";
pub(crate) const TICKET_NOT_ACTIVE: &str = "This ticket is not active.";
pub(crate) const TICKET_ARCHIVED: &str = "This ticket is archived.";
pub(crate) const TICKET_NOT_FOUND: &str = "The ticket was not found.";
pub(crate) const STORAGE: &str = "Could not read or write review storage.";
pub(crate) const SERIALIZATION: &str = "Could not process review data.";
pub(crate) const REQUEST: &str = "Could not deliver the reviews request.";
pub(crate) const RESPONSE: &str = "Could not receive the reviews response.";
pub(crate) const TICKET_OPERATION: &str = "The ticket operation failed.";
pub(crate) const TASK_OPERATION: &str = "The task operation failed.";
pub(crate) const PROJECT_OPERATION: &str = "The project operation failed.";
pub(crate) const DOCUMENTS_OPERATION: &str = "The documents operation failed.";
pub const SCHEMA_INVALID: &str = "Use a name for the review schema and a unique name for each finding field.";
pub const SCHEMA_NAME_TAKEN: &str = "A review schema already uses that name.";
pub const SCHEMA_NOT_FOUND: &str = "The review schema could not be found.";
pub const FINDING_SCHEMA_MISMATCH: &str = "The finding does not match the fields in the review schema.";
pub const TASK_SCHEMA_REQUIRED: &str = "A review needs a Task schema before it can propose tasks.";
pub(crate) const INVALID_VERIFICATION: &str = "Select a Fix finding from an earlier finalized review on this ticket.";
pub const FINDING_NOT_AT_ROOT: &str = "Defer the finding through the review tree before adjudicating it at the root.";
pub const INVALID_ADOPTION: &str =
    "Adopt a proposal or finding from a deferred descendant into its pending root review.";
