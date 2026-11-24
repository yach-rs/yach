pub(crate) const DASHBOARD: &str = "Dashboard";
pub(crate) const PROJECT_PAGE: &str = "Project";
pub(crate) const RENAME_TICKET: &str = "Rename ticket";
pub(crate) const RENAME_STAGE: &str = "Rename phase";
pub(crate) const STAGE_RENAME_FAILED: &str = "Could not rename the phase. Try again.";
pub(crate) const CHANGES: &str = "Work";
pub(crate) const CHANGES_NO_STAGES: &str = "This ticket has no phases yet.";
pub(crate) const CHANGES_COMMITS: &str = "Commits";
pub(crate) const CHANGES_ACTING: &str = "Acting";
pub(crate) const CHANGES_GATE: &str = "Gate";
pub(crate) const CHANGES_LANDING: &str = "Landing";
pub(crate) const CHANGES_UPCOMING: &str = "Not started";
pub(crate) const CHANGES_RUNNING: &str = "Running";
pub(crate) const CHANGES_FINISHED: &str = "Finished";
pub(crate) const CHANGES_WAITING: &str = "Waiting";
pub(crate) const CHANGES_FAILED: &str = "Failed";
pub(crate) const GATE_WAITING_FOR_WORK: &str = "Waiting for the flow to finish";
pub(crate) const GATE_WAITING_FOR_APPROVAL: &str = "Waiting for approval";
pub(crate) const GATE_BLOCKED: &str = "Held: its quorum can no longer be reached";
pub(crate) const GATE_OPEN: &str = "Open";
pub(crate) const GATE_OVERRIDDEN: &str = "Opened by your override";
pub(crate) const GATE_DECLINED: &str = "Declined";
pub(crate) const LANDING_LANDED: &str = "Landed";
pub(crate) const LANDING_NO_WORK: &str = "Landed with no changes";
pub(crate) const LANDING_NOT_LANDED: &str = "Not landed";
pub(crate) const LANDING_UNAVAILABLE: &str = "Landing unavailable";
/// A stage with no flow name, by its number.
pub(crate) fn changes_stage(number: u32) -> String {
    format!("Phase {number}")
}
/// One stage's summary line when no stage is selected.
pub(crate) fn changes_stage_line(name: &str, status: &str) -> String {
    format!("{name} · {status}")
}
pub(crate) const CONTEXT: &str = "Context";
pub(crate) const UPCOMING_STAGES: &str = "Upcoming phases";
pub(crate) const UPCOMING_NONE: &str = "No phases after the current one.";
pub(crate) const UPCOMING_ADD: &str = "Add a phase";
pub(crate) const UPCOMING_SAVE: &str = "Save phases";
pub(crate) const UPCOMING_DISCARD: &str = "Discard changes";
pub(crate) const UPCOMING_SAVING: &str = "Saving the phases…";
pub(crate) const UPCOMING_FAILED: &str = "Could not save the phases. Try again.";
pub(crate) const UPCOMING_PUBLICATION: &str = "Publication, no gate";
pub(crate) const OPEN_CHAT: &str = "Open chat";
pub(crate) const PHASE_ACTIONS: &str = "Phase Actions";
pub(crate) const TICKET_ACTIONS: &str = "Ticket Actions";
pub(crate) const RETRY_SETUP: &str = "Retry Setup";
pub(crate) const SETUP_FAILED: &str = "Workspace setup failed. Check the project's workspace setup before retrying.";
pub(crate) const LOADING: &str = "Loading ticket…";
pub(crate) const LOAD_FAILED: &str = "Ticket could not be loaded.";
pub(crate) const NO_TICKET: &str = "Open a ticket to see its work.";
pub(crate) const PUBLICATION: &str = "Publication";
pub(crate) const OLDER_RECORD: &str = "Older record";
pub(crate) const GIT_ONLY: &str = "Git only, record not loaded";
pub(crate) const FULL_RECORD_UNAVAILABLE: &str = "Full ticket record unavailable";
pub(crate) const SHOWING_GIT_ONLY: &str = "Showing Git information only.";
pub(crate) const CAPTURE_UNAVAILABLE: &str = "This record's captured layout is unavailable.";
pub(crate) const ACTIVE: &str = "● Working";
pub(crate) const WAITING: &str = "○ Waiting";
pub(crate) const UPCOMING: &str = "○ Upcoming";
pub(crate) const PASSED: &str = "✓ Completed";
pub(crate) const FAILED: &str = "× Failed";
pub(crate) const OVERRIDE_USER: &str = "✎ Override · you";
pub(crate) const OVERRIDE_AGENT: &str = "✎ Override · agent";
pub(crate) const SESSION_NOT_FOUND: &str = "The recorded session is not available in Chat.";
pub(crate) const DECLINED: &str = "× Declined";
pub(crate) const NEVER_STARTED: &str = "○ Not started · declined";
pub(crate) const OVERRIDDEN: &str = "✎ Override";
pub(crate) const GATE_NAME: &str = "gate";
pub(crate) const PUBLISH_MARK: &str = "publish ↗";
pub(crate) const GLYPH_PASSED: &str = "✓";
pub(crate) const GLYPH_FAILED: &str = "×";
pub(crate) const APPROVAL_DUE: &str = "approval due";
pub(crate) const GATE_OPENED: &str = "opened";
pub(crate) const CLICK_FOR_DETAILS: &str = "click a step for details";
pub(crate) const MEASURING: &str = "Preparing layout…";
pub(crate) const OPEN_FULL_PAGE: &str = "Open ticket";
pub(crate) const VOTE_NO: &str = "Vote no";
pub(crate) const CLOSE_FLYOVER: &str = "Close ticket";
pub(crate) const SCROLL_LEFT: &str = "‹";
pub(crate) const SCROLL_RIGHT: &str = "›";
pub(crate) const REVIEW_BLOCKED: &str = "◇ Review blocked — your decision";
pub(crate) const UNATTAINABLE: &str = "Unattainable";
pub(crate) const YOU: &str = "You";
pub(crate) const YES: &str = "Yes";
pub(crate) const NO: &str = "No";
pub(crate) const RETRY: &str = "Retry";
pub(crate) const OPEN_RECONCILIATION: &str = "Open reconciliation";
pub(crate) const REVIEW_PENDING: &str = "Pending";
pub(crate) const REVIEW_LAUNCHED: &str = "Launched";
pub(crate) const REVIEW_ANSWERED: &str = "Answered";
pub(crate) const REVIEW_EXPIRED: &str = "Expired";
pub(crate) const REVIEW_SUPERSEDED: &str = "Superseded";
pub(crate) const REVIEW_FAILED: &str = "Failed";
pub(crate) const REVIEW_UNKNOWN: &str = "Launch unknown";
pub(crate) const REVIEW_NO_VOTE: &str = "Completed without vote";
pub(crate) const REVIEW_QUIESCING: &str = "Quiescing";
pub(crate) const REVIEW_CLOSED: &str = "Closed";
pub(crate) const RECONCILIATION_READY: &str = "Reconciliation brief ready to send";
pub(crate) const RECONCILIATION_CLAIMED: &str = "Reconciliation brief delivery in progress";
pub(crate) const RECONCILIATION_SENT: &str = "Reconciliation brief sent";
pub(crate) const REVIEW_OVERRIDE_USER: &str = "✎ Override · You";
pub(crate) const MESSAGE_REQUEST: &str = "Request approval by message";
pub(crate) const MESSAGE_CONNECTION: &str = "Messaging connection";
pub(crate) const MESSAGE_DESTINATION: &str = "Destination";
pub(crate) const MESSAGE_DURATION: &str = "Duration in seconds";
pub(crate) const MESSAGE_CONNECTION_REQUIRED: &str = "Choose a messaging connection.";
pub(crate) const MESSAGE_DESTINATION_REQUIRED: &str = "Enter a destination.";
pub(crate) const MESSAGE_DURATION_REQUIRED: &str = "Enter a positive whole number of seconds.";
pub(crate) const MESSAGE_LOAD_FAILED: &str = "Messaging connections or the current gate could not be loaded.";
pub(crate) const HUMAN_REVIEW: &str = "Message request";

/// A gate still waiting on its flow, said so it never reads as a request for the user.
pub(crate) fn waiting_on(flow: &str) -> String {
    format!("waiting on {flow} · not on you")
}

/// The current step's caption.
pub(crate) fn here(status: &str) -> String {
    format!("{status} · You are here")
}

/// The quiet link up to the ticket's project, named after it.
pub(crate) fn up_to(project: &str) -> String {
    format!("↑ {project}")
}

pub(crate) fn review_rule(role: &str, yes: u64, required: u64, eligible: u64, remaining: u64) -> String {
    format!("{role} · {yes} of {required} needed · {eligible} eligible · {remaining} possible")
}

pub(crate) fn review_identity(provider: &str, agent: &str) -> String {
    format!("{provider} · {agent}")
}
pub(crate) const TODO_PENDING_MARK: &str = "○";
pub(crate) const TODO_CLAIMED_MARK: &str = "●";
pub(crate) const TODO_REVIEW_MARK: &str = "◆";
