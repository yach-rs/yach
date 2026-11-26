//! Display text for ticket reviews and the Chat reviews rail.

pub(crate) const TAB_TITLE: &str = "Reviews";
pub(crate) const RAIL_TITLE: &str = "Reviews";
pub(crate) const RAIL_BUTTON: &str = "Reviews";
pub(crate) const SELECTOR_HEADING: &str = "Review selector";
pub(crate) const SELECT_REVIEW_HINT: &str = "Select a review to see its findings and context.";
pub(crate) const NO_REVIEWS: &str = "No reviews on this ticket.";
pub(crate) const NO_FINDINGS_YET: &str = "No findings yet.";
pub(crate) const NO_FINDINGS: &str = "No findings";
pub(crate) const FINDINGS: &str = "Findings";
pub(crate) const FINDING_EVIDENCE: &str = "Finding evidence";
pub(crate) const REVIEW_CONTEXT: &str = "Review context";

pub(crate) const FIX: &str = "Fix";
pub(crate) const NO_FIX: &str = "No fix";
pub(crate) const REJECT: &str = "Reject";
pub(crate) const MODIFY: &str = "Modify";
pub(crate) const SEND: &str = "Send";
pub(crate) const CANCEL: &str = "Cancel";
pub(crate) const FINALIZE: &str = "Finalize";
pub(crate) const MODIFY_REASON_PLACEHOLDER: &str = "Explain what should change";
pub(crate) const MODIFY_REASON_REQUIRED: &str = "Reason for Modify (required)";

pub(crate) const PENDING: &str = "Pending";
pub(crate) const PASS: &str = "Pass";
pub(crate) const FAIL: &str = "Fail";
pub(crate) const UNDECIDED: &str = "Undecided";
pub(crate) const OUTSTANDING: &str = "Outstanding";
pub(crate) const REJECTED: &str = "Rejected";

pub(crate) fn decided_summary(decided: usize, total: usize) -> String {
    format!("{decided} of {total} decided")
}

pub(crate) fn outstanding_summary(count: usize) -> String {
    format!("{count} outstanding")
}

pub(crate) fn finalized_result(result: &str) -> String {
    format!("Finalized · {result}")
}

pub(crate) fn finalized_no_findings(result: &str) -> String {
    format!("Finalized · {result} — No findings")
}

pub(crate) const EXPECTED: &str = "Expected";
pub(crate) const ACTUAL: &str = "Actual";
pub(crate) const IMPACT: &str = "Impact";
pub(crate) const RISK: &str = "Risk";
pub(crate) const EVIDENCE: &str = "Evidence";
pub(crate) const DECISION_HISTORY: &str = "Decision history";
pub(crate) const USER: &str = "You";

pub(crate) fn agent(provider: &str, name: &str) -> String {
    format!("{provider} · {name}")
}

pub(crate) fn decision_line(kind: &str, actor: &str, time: &str, reason: Option<&str>) -> String {
    match reason {
        Some(reason) => format!("{kind} · {actor} · {time} — {reason}"),
        None => format!("{kind} · {actor} · {time}"),
    }
}

pub(crate) const FULL_REQUEST: &str = "Full request";
pub(crate) const TASKS: &str = "Tasks";
pub(crate) const WORKBOOKS: &str = "Workbooks";
pub(crate) const CHILD_REVIEWS: &str = "Child reviews";
pub(crate) const SOURCE_REVIEWS: &str = "Source reviews";
pub(crate) const GLOBAL_WORKBOOK: &str = "Global";
pub(crate) const PROJECT_WORKBOOK: &str = "Project";
pub(crate) const TICKET_WORKBOOK: &str = "Ticket";
pub(crate) const TASK_UNAVAILABLE: &str = "Task unavailable";
pub(crate) const WORKBOOK_UNAVAILABLE: &str = "Workbook unavailable";
pub(crate) const REMEDIATION_TASK: &str = "Remediation task";
pub(crate) const ARCHIVED_READ_ONLY: &str = "This ticket is archived. Reviews are read-only.";

pub(crate) const DECISION_FAILED: &str = "Could not record the decision.";
pub(crate) const FINALIZE_FAILED: &str = "Could not finalize the review.";
pub(crate) const LOAD_FAILED: &str = "Could not load reviews.";
