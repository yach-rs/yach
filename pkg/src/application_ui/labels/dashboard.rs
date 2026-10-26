pub(crate) const TITLE: &str = "Delivery pathways";
pub(crate) const SUBTITLE: &str = "Parallel deliveries across all projects.";
pub(crate) const FIXED_DATA_NOTE: &str = "Nine fixed illustrative deliveries.";
pub(crate) const WORKSPACE_DELIVERY: &str = "Delivery";
pub(crate) const NAVIGATOR: &str = "Projects";
pub(crate) const CLOSE_NAVIGATOR: &str = "Close project navigator";
pub(crate) const ALL_PROJECTS: &str = "All projects";
pub(crate) const START_SESSION: &str = "Start new session";
pub(crate) const REORDER_DELIVERY: &str = "Reorder delivery; focus by Tab or click, then use Up or Down to move.";
pub(crate) const PROGRESS: &str = "Overall work";
pub(crate) const WEIGHTED_WORK_VALUE: &str = "58%";
pub(crate) const WEIGHTED_WORK_NOTE: &str = "Weighted completion · illustrative, fixed at 58%";
pub(crate) const WEIGHTED_WORK_ACCESSIBILITY: &str = "Weighted work completion: 58 percent.";
pub(crate) const PHASE_TRACK_MISSING: &str = "Ticket phase is missing from the dashboard track.";
pub(crate) const INSPECT_WORK: &str = "Inspect work";
pub(crate) const INVENTORY_ID_MISSING: &str = "A dashboard delivery is missing from the fixed inventory.";
pub(crate) const HUMAN_WAIT_KIND: &str = "Human decision";
pub(crate) const DEPENDENCY_WAIT_KIND: &str = "Dependency";
pub(crate) const INFORMATIONAL_WAIT_KIND: &str = "Informational";
pub(crate) const LEGEND_COMPLETE: &str = "Completed stage";
pub(crate) const LEGEND_CURRENT: &str = "Current stage";
pub(crate) const LEGEND_UPCOMING: &str = "Upcoming stage";
pub(crate) const LEGEND_HUMAN: &str = "Human decision";
pub(crate) const WORKING: &str = "Working";
pub(crate) const IDLE: &str = "Idle";
pub(crate) const WAITING: &str = "Waiting";
pub(crate) const INFORMATIONAL_WAIT: &str = "Waiting for an update";
pub(crate) const PRIMARY_IDLE_WORKER_ACTIVE: &str = "Supervisor idle; subagent working";
pub(crate) const NO_ACTIVE_WORK: &str = "No active work reported";
pub(crate) const SESSION_PROGRESSING: &str = "Session is progressing";
pub(crate) const HUMAN_ACTION_EXPLORE: &str = "Give direction";
pub(crate) const HUMAN_ACTION_PLAN: &str = "Review plan";
pub(crate) const HUMAN_ACTION_VERIFY: &str = "Review findings";
pub(crate) fn project_name(name: &str) -> String {
    name.to_uppercase()
}
pub(crate) const COMMANDS: &str = "Commands";
pub(crate) const TIME_SCOPE_NOTE: &str = "Pathways show delivery state, not elapsed time.";

pub(crate) fn delivery_summary(deliveries: usize, projects: usize) -> String {
    format!("{deliveries} deliveries · {projects} projects")
}

pub(crate) fn wait_reason(kind: &str, reason: &str) -> String {
    format!("{kind} · {reason}")
}

pub(crate) fn delivery_count(count: usize) -> String {
    format!("{count}")
}

pub(crate) const PHASE_EXPLORE: &str = "Explore";
pub(crate) const PHASE_PLAN: &str = "Plan";
pub(crate) const PHASE_ARCHITECT: &str = "Architect";
pub(crate) const PHASE_ENGINEER: &str = "Engineer";
pub(crate) const PHASE_VERIFY: &str = "Verify";
pub(crate) const PHASE_DOCUMENT: &str = "Document";
pub(crate) const PROJECT_PRODUCT: &str = "Product";
pub(crate) const PROJECT_PLATFORM: &str = "Platform";
pub(crate) const PROJECT_DELIVERY: &str = "Delivery";
pub(crate) const TICKET_TOOL_SCOPE: &str = "Harness tool scope";
pub(crate) const TICKET_ACCOUNT_BOUNDARIES: &str = "Account setup boundaries";
pub(crate) const TICKET_NOTIFICATIONS: &str = "Notification preferences";
pub(crate) const TICKET_SCRIPT_IMPORTS: &str = "Script imports";
pub(crate) const TICKET_COMPLETION_TOOLS: &str = "Harness completion tools";
pub(crate) const TICKET_SETTINGS: &str = "Settings corrections";
pub(crate) const TICKET_TYPED_ERRORS: &str = "Typed bus errors";
pub(crate) const TICKET_ACCOUNT_REVIEW: &str = "Account setup review";
pub(crate) const TICKET_LESSONS: &str = "Workflow lessons";
pub(crate) const SUMMARY_DIRECTION: &str = "Scope is ready for your direction before discovery continues.";
pub(crate) const SUMMARY_DISCOVERY: &str = "The planner is mapping account setup boundaries.";
pub(crate) const SUMMARY_PLAN: &str = "The plan is ready for supervisory review.";
pub(crate) const SUMMARY_ARCHITECT: &str = "Plan findings are being checked against the task DAG.";
pub(crate) const SUMMARY_ENGINEER_DEPENDENCY: &str =
    "Six tasks are delivered; remaining work is waiting on a prerequisite.";
pub(crate) const SUMMARY_IDLE: &str = "No work is currently active; the session is not marked complete.";
pub(crate) const SUMMARY_VERIFY: &str = "Reviewers are checking typed bus error behavior.";
pub(crate) const SUMMARY_REVIEW: &str = "Your dispositions are needed; approved fixes are not implemented.";
pub(crate) const SUMMARY_DOCUMENT: &str = "The lesson task is waiting for an update; no intervention is requested.";
pub(crate) const ATTENTION_DIRECTION: &str = "The supervising agent needs your direction.";
pub(crate) const ATTENTION_REVIEW: &str = "The plan is waiting for supervisor review.";
pub(crate) const ATTENTION_DISPOSITIONS: &str = "The review awaits your finding dispositions.";
pub(crate) const ATTENTION_DEPENDENCY: &str = "Implementation is waiting on a prerequisite.";
pub(crate) const ATTENTION_INFORMATIONAL: &str = "No intervention is requested.";
pub(crate) const ROLE_SUPERVISOR: &str = "Supervisor";
pub(crate) const ROLE_REVIEWER: &str = "Reviewer";
pub(crate) const ROLE_WRITER: &str = "Writer";
pub(crate) const PLANNER: &str = "Planner";
pub(crate) const BUILDER: &str = "Builder";
pub(crate) const SCRIPT_REVIEWER: &str = "Script reviewer";
pub(crate) const PLATFORM_REVIEWER: &str = "Platform reviewer";
pub(crate) const ERROR_REVIEWER: &str = "Error reviewer";
pub(crate) const WRITER: &str = "Writer";
