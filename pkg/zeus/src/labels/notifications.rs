//! Desktop notification text: the route catalog, notification bodies, actions and the settings page.

pub const APP_NAME: &str = "Yach";

pub(crate) const GROUP_NEEDS_YOU: &str = "Needs you";
pub(crate) const GROUP_TICKETS: &str = "Tickets";
pub(crate) const GROUP_PROBLEMS: &str = "Problems";
pub(crate) const GROUP_FLOWS: &str = "Flows";

pub(crate) const PERMISSION_TITLE: &str = "Agent asks permission";
pub const PERMISSION_DESCRIPTION: &str = "An agent needs your permission before it can continue.";
pub(crate) const QUESTION_TITLE: &str = "Agent asks a question";
pub(crate) const QUESTION_DESCRIPTION: &str = "An agent is waiting for your answer.";
pub(crate) const APPROVAL_TITLE: &str = "Gate waiting for your approval";
pub(crate) const APPROVAL_DESCRIPTION: &str = "A flow finished and its gate waits for your approval.";
pub(crate) const SETUP_TITLE: &str = "Workspace setup needs approval";
pub(crate) const SETUP_DESCRIPTION: &str = "A flow is waiting for you to approve the project's workspace setup.";
pub(crate) const REVIEW_BLOCKED_TITLE: &str = "Review blocked";
pub(crate) const REVIEW_BLOCKED_DESCRIPTION: &str =
    "A gate's reviewers can no longer reach quorum; your decision is needed.";
pub(crate) const PHASE_STARTED_TITLE: &str = "Ticket flow started";
pub(crate) const PHASE_STARTED_DESCRIPTION: &str = "A ticket's flow started working.";
pub(crate) const PHASE_FINISHED_TITLE: &str = "Ticket moved past a gate";
pub(crate) const PHASE_FINISHED_DESCRIPTION: &str = "A ticket's flow finished and its gate opened.";
pub(crate) const TICKET_CLOSED_TITLE: &str = "Ticket closed";
pub(crate) const TICKET_CLOSED_DESCRIPTION: &str = "A ticket completed, published, or was closed.";
pub(crate) const PHASE_FAILED_TITLE: &str = "Ticket flow needs attention";
pub(crate) const PHASE_FAILED_DESCRIPTION: &str = "A flow could not start, its work failed, or its landing failed.";
pub(crate) const SESSION_FAILED_TITLE: &str = "Agent session failed";
pub(crate) const SESSION_FAILED_DESCRIPTION: &str = "An agent session stopped with an error.";
pub(crate) const FLOW_SUCCEEDED_TITLE: &str = "Flow succeeded";
pub(crate) const FLOW_SUCCEEDED_DESCRIPTION: &str = "A flow run, such as a routine, completed successfully.";
pub(crate) const FLOW_FAILED_TITLE: &str = "Flow failed";
pub(crate) const FLOW_FAILED_DESCRIPTION: &str = "A flow run, such as a routine, failed.";

pub const ACTION_OPEN: &str = "Open";
pub const ACTION_ALLOW_ONCE: &str = "Allow once";
pub const ACTION_REJECT: &str = "Reject";
pub const ACTION_APPROVE: &str = "Approve";

pub const UNKNOWN_SESSION: &str = "An agent session";

/// `project · ticket · phase`.
pub fn ticket_body(project: &str, ticket: &str, phase: &str) -> String {
    format!("{project} · {ticket} · {phase}")
}

/// A session's name, then what it asks or reports.
pub fn session_body(session: &str, detail: &str) -> String {
    format!("{session}\n{detail}")
}

pub(crate) const SETTINGS_AREA: &str = "Notifications";
pub(crate) const SETTINGS_INTRO: &str = "Choose which events can notify you. Search events or filter by category.";
pub(crate) const SETTINGS_MASTER: &str = "Desktop alerts";
pub(crate) const SETTINGS_MASTER_HINT: &str = "Allow Yach to show desktop notifications.";
pub(crate) const SETTINGS_ENABLED: &str = "Enabled";
pub(crate) const SETTINGS_FILTERS: &str = "Event filters";
pub(crate) const SETTINGS_FILTERS_HINT: &str = "Narrow the events shown below.";
pub(crate) const SETTINGS_SEARCH: &str = "Search events";
pub(crate) const SETTINGS_ALL_GROUPS: &str = "All categories";
pub(crate) const SETTINGS_ENABLED_ONLY: &str = "Enabled only";
pub(crate) const SETTINGS_SAVE_FAILED: &str = "Could not save notification settings.";
pub(crate) const SETTINGS_RETRY: &str = "Try again";
pub(crate) const SETTINGS_NONE_MATCH: &str = "No events match these filters.";

/// "N of M".
pub(crate) fn settings_count(shown: usize, total: usize) -> String {
    format!("{shown} of {total}")
}

/// "1 event" / "N events".
pub(crate) fn settings_group_count(count: usize) -> String {
    if count == 1 {
        "1 event".to_owned()
    } else {
        format!("{count} events")
    }
}
