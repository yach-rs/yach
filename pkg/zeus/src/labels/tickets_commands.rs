/// Returns from the current Ticket to its owning Project.
pub(crate) const BACK_TO_PROJECT: &str = "Back to project";
pub(crate) const APPROVE: &str = "Approve";
pub(crate) const DECLINE: &str = "Vote no";
pub(crate) const OVERRIDE: &str = "Override gate";
pub(crate) const WORK_NOT_FINISHED: &str = "The work isn't finished yet.";
pub(crate) const UNAVAILABLE: &str = "Gate controls are unavailable for this ticket.";
pub(crate) const LOAD_FAILED: &str = "Couldn't load the current gate. Try again.";
pub(crate) const DECISION_FAILED: &str = "Couldn't record the gate decision. Try again.";
pub(crate) const MOVE_TO: &str = "Move to…";
pub(crate) const DECLINE_EXPLANATION: &str =
    "Record your no vote. Review can continue, and you may change your vote or override the gate.";
pub(crate) const RETRY_REVIEW: &str = "Retry review";
pub(crate) const REQUEST_MESSAGING: &str = "Request messaging approval";
pub(crate) const OPEN_RECONCILIATION: &str = "Open reconciliation";
pub(crate) const REVIEW_INPUT_REQUIRED: &str = "Select a reviewer or provide the messaging request details.";
pub(crate) const RECONCILIATION_UNAVAILABLE: &str = "The ticket's Sonya conversation is unavailable.";
pub(crate) use super::ticket::{
    ARCHIVE_CONFIRM_BODY, ARCHIVE_CONFIRM_TITLE, ARCHIVE_FAILED, ARCHIVE_TICKET, CANCEL_CONFIRM_BODY,
    CANCEL_CONFIRM_TITLE, CANCEL_FAILED, CANCEL_KEEP, CANCEL_TICKET, REOPEN_FAILED, REOPEN_NO_PROVIDER, REOPEN_TICKET,
};

pub(crate) const CANCEL: &str = "Cancel";
