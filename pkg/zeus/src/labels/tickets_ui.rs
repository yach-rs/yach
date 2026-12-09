pub(crate) const DASHBOARD: &str = "Dashboard";
pub(crate) const PROJECT_PAGE: &str = "Project";
pub(crate) const RENAME_TICKET: &str = "Rename ticket";
pub(crate) const TAGS: &str = "Tags";
pub(crate) const TAGS_EMPTY: &str = "No tags yet.";
pub(crate) const TAG_ADD: &str = "Add tag";
pub(crate) const TAG_REMOVE: &str = "Remove tag";
pub(crate) const TAG_FAILED: &str = "The tag could not be changed. Tags must be 1–64 characters, contain no control characters, and are limited to 32 per ticket.";
pub(crate) const RENAME_STAGE: &str = "Rename flow";
pub(crate) const STAGE_RENAME_FAILED: &str = "Could not rename the flow. Try again.";
pub(crate) const CHANGES: &str = "Work";
pub(crate) const CHANGES_NO_STAGES: &str = "This ticket has no flows yet.";
pub(crate) const CHANGES_COMMITS: &str = "Commits";
pub(crate) const CHANGES_ACTING: &str = "Acting";
pub(crate) const CHANGES_GATE: &str = "Gate";
pub(crate) const CHANGES_UPCOMING: &str = "Not started";
pub(crate) const CHANGES_RUNNING: &str = "Running";
pub(crate) const CHANGES_FINISHED: &str = "Finished";
pub(crate) const CHANGES_WAITING: &str = "Waiting";
pub(crate) const CHANGES_FAILED: &str = "Failed";
/// A stage with no flow name, by its number.
pub(crate) fn changes_stage(number: u32) -> String {
    format!("Flow {number}")
}
/// One stage's summary line when no stage is selected.
pub(crate) fn changes_stage_line(name: &str, status: &str) -> String {
    format!("{name} · {status}")
}
pub(crate) const CONTEXT: &str = "Context";
pub(crate) const RETRY_SETUP: &str = "Retry";
pub(crate) const RETRYING_START: &str = "Starting phase…";
pub(crate) const START_FAILED: &str = "The phase could not be started.";
pub(crate) const SETUP_FAILED: &str = "Workspace setup failed. Check the project's workspace setup before retrying.";
pub(crate) const LOADING: &str = "Loading ticket…";
pub(crate) const LOAD_FAILED: &str = "Ticket could not be loaded.";
pub(crate) const NO_TICKET: &str = "Open a ticket to see its work.";
pub(crate) const PUBLICATION: &str = "Publication";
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
pub(crate) const WAITING_FOR_REVIEWERS: &str = "waiting for reviewers";
pub(crate) const GATE_OPENED: &str = "opened";
pub(crate) const YOU_ARE_HERE: &str = "You are here";
pub(crate) const MEASURING: &str = "Preparing layout…";
pub(crate) const OPEN_FULL_PAGE: &str = "Open ticket";
pub(crate) const VOTE_NO: &str = "Vote no";
pub(crate) const CLOSE_FLYOVER: &str = "Close ticket";
pub(crate) const BACK_TO_TASKS: &str = "← Tasks";
pub(crate) const BACK_TO_REVIEWS: &str = "← Reviews";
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

/// The selected stage's place in the ticket, beside its name.
pub(crate) fn stage_of(number: u32, total: usize, status: &str) -> String {
    format!("stage {number} of {total} · {status}")
}

/// A quorum rule's progress, under its role's name.
pub(crate) fn review_rule(yes: u64, required: u64, eligible: u64, remaining: u64) -> String {
    format!("{yes} of {required} needed · {eligible} eligible · {remaining} possible")
}

/// A rule's progress once its quorum can no longer be reached.
pub(crate) fn review_rule_unattainable(progress: &str) -> String {
    format!("{progress} · {UNATTAINABLE}")
}

/// A vote's line under its reviewer: the vote, any reason, then when.
pub(crate) fn vote_meta(vote: &str, reason: Option<&str>, when: &str) -> String {
    match reason {
        Some(reason) => format!("{vote} · {reason} · {when}"),
        None => format!("{vote} · {when}"),
    }
}

/// A review session's line under its reviewer: its state, and whether it is the human review.
pub(crate) fn review_session_meta(status: &str, human: bool) -> String {
    if human {
        format!("{status} · {HUMAN_REVIEW}")
    } else {
        status.to_owned()
    }
}

pub(crate) fn review_identity(provider: &str, agent: &str) -> String {
    format!("{provider} · {agent}")
}
