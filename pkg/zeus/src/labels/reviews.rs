//! Display text for ticket reviews and the Chat reviews rail.

use chrono::{DateTime, Utc};
use chrono_humanize::HumanTime;

pub(crate) const RAIL_TITLE: &str = "Reviews";
pub(crate) const RAIL_BUTTON: &str = "Reviews";
pub(crate) const REVIEWS: &str = "Reviews";
pub(crate) const META_SEPARATOR: &str = " · ";
pub(crate) const NO_PHASE_REVIEWS: &str = "No reviews for this flow.";
pub(crate) const PROPOSED_TASKS: &str = "Proposed tasks";
pub(crate) const RESOLVED: &str = "Resolved";
pub(crate) const VERIFIED: &str = "Verified";
pub(crate) const VERIFIED_BY: &str = "Verified by";
pub(crate) const OPEN_VERIFYING_REVIEW: &str = "Open verifying review";

pub(crate) fn finalized_message(id: hades::reviews::ReviewId, addition: Option<&str>) -> String {
    let mut message = format!("Review {} is finalized by the User", id.0);
    if let Some(addition) = addition.map(str::trim).filter(|text| !text.is_empty()) {
        message.push_str("\n\n");
        message.push_str(addition);
    }
    message
}

#[cfg(test)]
mod tests {
    use hades::reviews::ReviewId;
    use uuid::Uuid;

    use super::{finalized_message, finding_heading, finding_preview};

    #[test]
    fn finding_list_previews_at_most_three_words() {
        assert_eq!(finding_preview(1, "Kraken symbol translation breaks"), "Finding 01: Kraken symbol translation…");
        assert_eq!(finding_preview(12, "Missing request timeout"), "Finding 12: Missing request timeout");
        assert_eq!(finding_heading(1), "Finding 01");
    }

    #[test]
    fn finalization_addition_follows_the_notice_after_one_blank_line() {
        let id = ReviewId(Uuid::nil());
        assert_eq!(
            finalized_message(id, Some("Address the findings.\nRun the checks.")),
            "Review 00000000-0000-0000-0000-000000000000 is finalized by the User\n\nAddress the findings.\nRun the checks."
        );
    }
}

pub(crate) fn finding_location(location: &hades::reviews::ReviewLocation) -> String {
    let path = &location.path;
    match (location.start_line, location.end_line) {
        (Some(start), Some(end)) => format!("{path}:{start}–{end}"),
        (Some(start), None) => format!("{path}:{start}"),
        _ => path.clone(),
    }
}
pub(crate) const NEW_REVIEW: &str = "New review";
pub(crate) const REVIEW_REQUEST: &str = "What should be reviewed?";
pub(crate) const REVIEW_SCHEMA: &str = "Review schema";
pub(crate) const PHASE_DEFAULT_SCHEMA: &str = "Use phase default";
pub(crate) const REVIEW_SCHEMAS_FAILED: &str = "Review schemas could not be loaded.";
pub(crate) const REVIEW_CREATE_FAILED: &str = "The review could not be created.";

pub(crate) const NO_FINDINGS_YET: &str = "No findings yet.";
pub(crate) const FINDINGS: &str = "Findings";
pub(crate) const FINDING: &str = "Finding:";

pub(crate) fn finding_heading(number: usize) -> String {
    format!("Finding {number:02}")
}

pub(crate) fn finding_preview(number: usize, title: &str) -> String {
    let mut words = title.split_whitespace();
    let preview = words.by_ref().take(3).collect::<Vec<_>>().join(" ");
    let suffix = if words.next().is_some() { "…" } else { "" };
    format!("{}: {preview}{suffix}", finding_heading(number))
}

pub(crate) const FIX: &str = "Fix";
pub(crate) const NO_FIX: &str = "No fix";
pub(crate) const REJECT: &str = "Reject";
pub(crate) const MODIFY: &str = "Modify";
pub(crate) const SEND: &str = "Send";
pub(crate) const CANCEL: &str = "Cancel";
pub(crate) const FINALIZE: &str = "Finalize";
pub(crate) const DEFER_TO_PARENT: &str = "Defer to parent";
pub(crate) const DEFERRED_TO_PARENT: &str = "Deferred to parent";
pub(crate) const AWAITING_CHILDREN: &str = "Waiting for child reviews to defer.";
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

/// When a decision was recorded, relative to now, e.g. "2 hours ago"; `millis` is a Unix time in milliseconds.
pub(crate) fn decided_at(millis: i64) -> String {
    DateTime::from_timestamp_millis(millis)
        .map(|at| HumanTime::from(at - Utc::now()).to_string())
        .unwrap_or_default()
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
pub(crate) const COLLAPSE_CHILD_REVIEWS: &str = "Collapse child reviews";
pub(crate) const EXPAND_CHILD_REVIEWS: &str = "Expand child reviews";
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
