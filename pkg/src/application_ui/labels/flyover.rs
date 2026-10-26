use super::dashboard as dashboard_labels;

pub(crate) const DOCUMENTS: &str = "Key documents";
pub(crate) const QUICK_STEER: &str = "Quick steer";
pub(crate) const OPEN_CHAT: &str = "Open chat";
pub(crate) const CHAT_UNAVAILABLE: &str = "No real chat session is associated with this fixture.";
pub(crate) const REQUIREMENTS: &str = "Requirements";
pub(crate) const OPEN_REQUIREMENTS: &str = "Open requirements";
pub(crate) const PLAN: &str = "Plan";
pub(crate) const CONTEXT: &str = "Context";
pub(crate) const OPEN_CONTEXT: &str = "Open context";
pub(crate) const UNCREATED: &str = "Not created";
pub(crate) const STATE_DRAFT: &str = "Draft";
pub(crate) const STATE_APPROVED: &str = "Approved";
pub(crate) const STATE_DRAFT_OUTCOME: &str = "Draft outcome";
pub(crate) const AFTER_PLANNING: &str = "After planning";
pub(crate) const AFTER_ENGINEERING: &str = "After engineering";
pub(crate) const CODE_REVIEW: &str = "Code review";
pub(crate) const EXPLORE_REQUIREMENTS_SUMMARY: &str = "Two scope questions";
pub(crate) const EXPLORE_CONTEXT_SUMMARY: &str = "Source research";
pub(crate) const TASK_DAG: &str = "Task DAG";
pub(crate) const REVIEW: &str = "Code review";
pub(crate) const FINDINGS: &str = "Review findings";
pub(crate) const CURRENT_CODE: &str = "Current code";
pub(crate) const EXECUTION_NOTES: &str = "Execution notes";
pub(crate) const LESSONS: &str = "Lessons";
pub(crate) const DOCUMENT_REVIEW: &str = "Document review";
pub(crate) const PLAN_REVIEW: &str = "Plan review";
pub(crate) const STATE_READY_REVIEW: &str = "Ready for review";
pub(crate) const STATE_IN_PROGRESS: &str = "In progress";
pub(crate) const STATE_READY: &str = "Ready";
pub(crate) const REVIEW_CONTEXT: &str =
    "Effective dispositions: 8 approved, 11 declined, 1 refused of 20 raw findings.";
pub(crate) const DOCUMENT_CONTEXT: &str = "The writer owns the lesson task; Quick steer goes to the supervising agent.";
pub(crate) const CLOSE_FLYOVER: &str = "Close ticket flyover";
pub(crate) const DESTINATIONS: &str = "Destinations";
pub(crate) const FIXTURE_IDENTITY_MISSING: &str =
    "Ticket flyover identity must resolve from the shared fixture inventory.";
pub(crate) const SELECTED_FIXTURE_MISSING: &str = "ticket flyover has a selected fixture";
pub(crate) const SUPERVISOR_ACTIVITY: &str = "Supervising agent";
pub(crate) const SUBAGENT_ACTIVITY: &str = "Subagents";
pub(crate) const WORKING: &str = dashboard_labels::WORKING;
pub(crate) const IDLE: &str = dashboard_labels::IDLE;
pub(crate) const WAITING: &str = dashboard_labels::WAITING;
pub(crate) const QUICK_STEER_PLACEHOLDER: &str = "Quick steer";
pub(crate) const STEER_LOCAL_ONLY: &str = "Local draft only · sending unavailable";
pub(crate) const WAITING_FOR_HUMAN: &str = "Waiting for your decision";
pub(crate) const WAITING_ON_DEPENDENCY: &str = "Waiting on a dependency";
pub(crate) const INFORMATIONAL_WAIT: &str = "Informational wait";
pub(crate) const IDLE_NOT_COMPLETE: &str = "Idle does not mean complete or accepted.";
pub(crate) const DISCOVERY_PROGRESS: &str = "Discovery decisions";
pub(crate) const PLAN_FINDINGS_PROGRESS: &str = "Plan-review findings";
pub(crate) const EFFECTIVE_REVIEW_PROGRESS: &str = "Effective review dispositions";
pub(crate) const ILLUSTRATIVE_SCENE: &str = "Illustrative phase snapshot.";
pub(crate) const APPROVED_FIXES_PENDING: &str = "Approved fixes are not implemented or verified.";
pub(crate) const PRIOR_BUILD_EVIDENCE: &str =
    "Prior build: 105 tests passed before these fixes; it does not verify them.";
pub(crate) const DECLINED_NOT_PENDING: &str = "Declined findings are not pending work.";
pub(crate) const NO_REVIEW_DISPOSITIONS: &str = "No effective dispositions are present in this fixture.";
pub(crate) const NO_TASK_COUNTS: &str = "No task-status counts are present in this fixture.";
pub(crate) const SEND_STEER: &str = "Send";
pub(crate) const SUMMARY_DESTINATION: &str = "Summary";
pub(crate) const READER_UNAVAILABLE: &str = "Document reader is unavailable.";
pub(crate) const DEEP_VIEW_UNAVAILABLE: &str = "Detailed view unavailable.";
pub(crate) const EVIDENCE_BOUNDARY: &str = "Fixed fixture values; no live session is associated.";

pub(crate) fn next_step(text: &str) -> String {
    format!("Next: {text}")
}
pub(crate) fn discovery_counts(settled: u8, open: u8, total: u8) -> String {
    format!("{settled} settled · {open} open · {total} topics")
}

pub(crate) fn plan_finding_counts(unresolved: u8, dismissed: u8, total: u8) -> String {
    format!("{unresolved} unresolved · {dismissed} dismissed · {total} findings")
}

pub(crate) fn task_count_legend(delivered: u8, running: u8, waiting: u8) -> String {
    format!("{delivered} delivered · {running} running · {waiting} waiting")
}

pub(crate) fn review_count_legend(approved: u8, declined: u8, refused: u8) -> String {
    format!("{approved} approved · {declined} declined · {refused} refused")
}

pub(crate) fn raw_finding_count(raw: u8) -> String {
    format!("{raw} raw findings")
}

pub(crate) fn original_task_count(delivered: u8, total: u8) -> String {
    format!("{delivered}/{total} original implementation tasks delivered")
}

pub(crate) fn agent_activity(name: &str, role: &str, activity: &str) -> String {
    format!("{name} · {role} · {activity}")
}

pub(crate) fn steer_recipient(name: &str) -> String {
    format!("To {name} / this session")
}

pub(crate) fn waiting_reason(kind: &str, reason: &str) -> String {
    format!("{kind} · {reason}")
}
