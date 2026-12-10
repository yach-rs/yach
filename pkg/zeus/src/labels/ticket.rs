pub(crate) fn current_fact(text: hades::ticket::CurrentFactText, uncertain: bool) -> String {
    use hades::ticket::CurrentFactText;
    let text = match text {
        CurrentFactText::Archived => ARCHIVED_RECORD,
        CurrentFactText::SetupApproval => FACT_SETUP_APPROVAL,
        CurrentFactText::WorkFailed => FACT_WORK_FAILED,
        CurrentFactText::Closed => FACT_CLOSED,
        CurrentFactText::Cancelling => FACT_CANCELLING,
        CurrentFactText::Settling => FACT_SETTLING,
        CurrentFactText::ReviewBlocked => FACT_REVIEW_BLOCKED,
        CurrentFactText::Approval => FACT_APPROVAL,
        CurrentFactText::WaitingForReviewers => FACT_WAITING_FOR_REVIEWERS,
        CurrentFactText::Working => FACT_WORKING,
        CurrentFactText::Waiting => FACT_WAITING,
        CurrentFactText::LandingLost => FACT_LANDING_LOST,
        CurrentFactText::LaunchFailed => FACT_LAUNCH_FAILED,
        CurrentFactText::LandingPending => FACT_LANDING_PENDING,
        CurrentFactText::SessionDisconnected => FACT_SESSION_DISCONNECTED,
    };
    if uncertain {
        instruction_uncertain_fact(text)
    } else {
        text.to_owned()
    }
}

pub(crate) fn landing_note(note: &hades::ticket::LandingNote) -> String {
    use hades::ticket::LandingNote;
    match note {
        LandingNote::Lost => LANDING_LOST.to_owned(),
        LandingNote::HandoffPending => LANDING_HANDOFF_PENDING.to_owned(),
        LandingNote::Required => LANDING_REQUIRED.to_owned(),
        LandingNote::LaunchFailed => LAUNCH_START_FAILED.to_owned(),
        LandingNote::External(text) => text.clone(),
    }
}

pub(crate) const ARCHIVE_TICKET: &str = "Archive ticket";
pub(crate) const ARCHIVE: &str = "Archive";
pub(crate) const REOPEN: &str = "Reopen";
pub(crate) const REFRESH: &str = "Refresh";
pub(crate) const REOPEN_TICKET: &str = "Reopen ticket";
pub(crate) const REOPEN_FAILED: &str = "The ticket could not be reopened. Try again.";
pub(crate) const REOPEN_NO_PROVIDER: &str = "Choose a harness for Sonya before reopening the ticket.";
pub(crate) const ARCHIVE_CONFIRM_TITLE: &str = "Archive this ticket?";
pub(crate) const ARCHIVE_CONFIRM_BODY: &str = "Save a private, read-only record of this ticket, including available chats, workbook, tasks, reviews, builds and history. Ticket-owned live data is removed after the record is saved. Nothing is shared with collaborators. This cannot be undone.";
pub(crate) const EXPORT_ARCHIVE: &str = "Export to collaborators";
pub(crate) const EXPORT_ARCHIVE_TITLE: &str = "Export this archived ticket?";
pub(crate) const EXPORT_ARCHIVE_BODY: &str = "Share the available patch series, accepted source snapshot, task list and current ticket-owned workbook documents with authorized collaborators. The private archive is never sent.";
pub(crate) const EXPORT_ARCHIVE_FAILED: &str = "The collaborator export could not be shared.";
pub(crate) const ARCHIVE_UNREADABLE: &str = "The private archive is missing or could not be read.";
pub(crate) const ARCHIVES_LOAD_FAILED: &str = "Archived tickets could not be loaded.";
pub(crate) const ARCHIVES_LOADING: &str = "Loading archived tickets…";
pub(crate) const ARCHIVE_OPEN: &str = "Open";
pub(crate) const ARCHIVE_TASKS: &str = "Tasks";
pub(crate) const ARCHIVE_REVIEWS: &str = "Reviews";
pub(crate) const ARCHIVE_BUILDS: &str = "Builds";
pub(crate) const ARCHIVE_DOCUMENTS: &str = "Workbook documents";
pub(crate) const ARCHIVE_CHATS: &str = "Chats";
pub(crate) const ARCHIVE_STDOUT: &str = "Standard output";
pub(crate) const ARCHIVE_STDERR: &str = "Standard error";
pub(crate) fn archive_document_version(version: i64) -> String {
    format!("Version {version}")
}
pub(crate) fn archive_state(state: hades::ticket::TicketState) -> &'static str {
    use hades::ticket::{CloseReason, TicketState};
    match state {
        TicketState::Active => "Active",
        TicketState::Cancelling { .. } => "Cancelling",
        TicketState::Closed {
            reason: CloseReason::Completed,
        } => "Completed",
        TicketState::Closed {
            reason: CloseReason::Published,
        } => "Published",
        TicketState::Closed {
            reason: CloseReason::Declined,
        } => "Declined",
        TicketState::Closed {
            reason: CloseReason::Cancelled,
        } => "Cancelled",
        TicketState::Closed {
            reason: CloseReason::PublicationFailed,
        } => "Publication failed",
    }
}
pub(crate) const ARCHIVE_FAILED: &str = "The ticket could not be archived. Try again.";
pub(crate) const CANCEL_TICKET: &str = "Cancel ticket";
pub(crate) const CANCEL_CONFIRM_TITLE: &str = "Cancel this ticket?";
pub(crate) const CANCEL_CONFIRM_BODY: &str = "Stop any work still running and close the ticket. Phases that have not started never will. You can archive it afterwards.";
pub(crate) const CANCEL_KEEP: &str = "Keep ticket";
pub(crate) const CANCEL_FAILED: &str = "The ticket could not be cancelled. Try again.";
pub(crate) const CONTEXT_PLAIN_SESSION_LIMITATION: &str = "Context not delivered to plain provider sessions";
pub(crate) const MERGE_BACK: &str = "Return to branch";
pub(crate) const MERGE_BACK_FENCED: &str = "Return to branch must finish before the ticket can continue.";
pub(crate) fn merge_back_attempt(attempt: &str) -> String {
    format!("Attempt: {attempt}")
}
pub(crate) fn merge_back_destination(destination: &str) -> String {
    format!("Destination: {destination}")
}
pub(crate) fn merge_back_returned(commit: &str) -> String {
    format!("Returned commit: {commit}")
}
pub(crate) const REFRESH_BASE: &str = "Refresh base";
pub(crate) const REFRESH_BASE_FAILED: &str =
    "The base could not be refreshed. Check the remote placement and try again.";
pub(crate) const REFRESH_BASE_SAVED: &str = "Base refreshed.";
pub(crate) const FACT_APPROVAL: &str = "The completed work is waiting for your approval.";
pub(crate) const FACT_WAITING_FOR_REVIEWERS: &str = "The completed work is waiting for its reviewers' votes.";
pub(crate) const FACT_REVIEW_BLOCKED: &str = "Review is blocked; your decision is needed.";
pub(crate) const FACT_CLOSED: &str = "The ticket is closed.";
pub(crate) const FACT_LANDING_LOST: &str =
    "This phase's work was lost and can't land. Archive the ticket to put it away.";
pub(crate) const FACT_LAUNCH_FAILED: &str = "This phase couldn't start.";
pub(crate) const FACT_LANDING_PENDING: &str = "This phase's work hasn't landed yet; Yach keeps retrying.";
pub(crate) const FACT_SESSION_DISCONNECTED: &str = "This phase's session disconnected. Reconnect it to carry on.";
pub(crate) const FACT_WORK_FAILED: &str = "This phase's work failed.";
pub(crate) const FACT_SETTLING: &str = "The declined work is settling.";
pub(crate) const FACT_CANCELLING: &str = "Cancellation is pending while running work settles.";
pub(crate) const FACT_WAITING: &str = "The ticket is waiting for work.";
pub(crate) const FACT_WORKING: &str = "The flow is working.";
pub(crate) fn instruction_uncertain_fact(fact: &str) -> String {
    format!("{fact} Instruction delivery uncertain — send it from the chat if needed.")
}
pub(crate) const FACT_SETUP_APPROVAL: &str = "This phase is waiting for you to approve its workspace setup.";
pub(crate) const LANDING_REQUIRED: &str = "The previous phase has no available landed work.";
pub(crate) const LANDING_HANDOFF_PENDING: &str = "Project has not confirmed the landing yet; it will be retried.";
pub(crate) const LAUNCH_START_FAILED: &str = "The phase could not be started.";
pub(crate) const LANDING_LOST: &str =
    "This phase's work cannot land: the repository holding its commits no longer has them.";
pub(crate) const RECORD_COLUMN_UNSUPPORTED: &str = "This column cannot be displayed with the current Arrow renderer.";
pub(crate) fn record_column_error(error: &hades::project::RecordColumnError) -> &'static str {
    match error {
        hades::project::RecordColumnError::Unsupported => RECORD_COLUMN_UNSUPPORTED,
    }
}

pub(crate) const ARCHIVED_RECORD: &str = "Archived execution · read only";

pub(crate) const BUNDLE_LOADING: &str = "Loading the workbook…";
pub(crate) const BUNDLE_FAILED: &str = "The workbook could not be read.";
pub(crate) const BUNDLE_UNATTACHED: &str = "This ticket's flows use no workbook";
pub(crate) const BUNDLE_SCHEMA_POINTER: &str = "Assign a workbook in Workshop → Phases.";
pub(crate) const BUNDLE_UNAVAILABLE: &str = "This ticket's workbook is unavailable.";
pub(crate) const BUNDLE_TITLE: &str = "Workbook";
pub(crate) const BUNDLE_OTHER: &str = "Other";
pub(crate) const BUNDLE_SEARCH: &str = "Search";
pub(crate) const BUNDLE_NO_MATCH: &str = "No documents match.";
pub(crate) const DOCUMENT_CHOOSE: &str = "Select a document to read it.";
pub(crate) const DOCUMENT_LOADING: &str = "Loading document…";
pub(crate) const DOCUMENT_FAILED: &str = "The document could not be read.";
pub(crate) const DOCUMENT_COMPARE: &str = "Compare versions";
pub(crate) const DOCUMENT_STOP_COMPARE: &str = "Stop comparing";

/// When something was filed, from its millisecond timestamp, as "3 days ago".
fn filed_ago(at_ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(at_ms)
        .map(|at| chrono_humanize::HumanTime::from(at - chrono::Utc::now()).to_string())
        .unwrap_or_default()
}

/// A workbook's total size as the agent sees it, e.g. "~10k tokens".
pub(crate) fn bundle_total(size: i64) -> String {
    crate::labels::workshop::workbook_tokens(usize::try_from(size).unwrap_or_default())
}

/// A document's rail line: "v2 · Planner · 3 days ago · ~616 tokens".
pub(crate) fn document_card_meta(version: i64, agent: &str, at_ms: i64, size: i64) -> String {
    format!("v{version} · {agent} · {} · {}", filed_ago(at_ms), bundle_total(size))
}

/// The open document's line: "context · v2 · filed by Planner (opencode) · 3 days ago".
pub(crate) fn document_meta(kind: &str, version: i64, agent: &str, provider: &str, at_ms: i64) -> String {
    format!(
        "{kind} · v{version} · filed by {agent} ({provider}) · {}",
        filed_ago(at_ms)
    )
}

/// A version's heading while two versions are compared.
pub(crate) fn document_version(version: i64) -> String {
    format!("v{version}")
}

/// The sidebar's Workbook label with its size.
pub(crate) fn bundle_heading(size: i64) -> String {
    format!("{BUNDLE_TITLE} · {}", bundle_total(size))
}

pub(crate) const MB_PENDING: &str = "Return pending";
pub(crate) const MB_RUNNING: &str = "Return in progress";
pub(crate) const MB_FAILED: &str = "Return failed; work preserved";
pub(crate) const MB_VERIFIED: &str = "Return verified";
pub(crate) const MB_RETURNED: &str = "Returned";

pub(crate) fn mb_source(branch: &str) -> String {
    format!("Source: {branch}")
}

pub(crate) fn mb_commit(commit: &str) -> String {
    format!("Source commit: {commit}")
}
pub(crate) const MB_RERUN: &str = "Re-run";
pub(crate) const MB_ACTION_FAILED: &str = "The return action could not be completed.";
pub(crate) const MB_CONFIRM_MANUAL: &str = "I’ve merged this";
pub(crate) const MB_CONFIRM_MANUAL_DETAIL: &str = "Confirm that you’ve already merged the phase into the destination branch. Yach will record the current branch tip and continue without running the script again.";
pub(crate) const MB_BRANCH_FAILED: &str = "Local branches could not be loaded.";
pub(crate) const MB_CHOOSE_BRANCH: &str = "Choose a local branch";
pub(crate) const MB_DEFAULT: &str = "Use the default branch";
pub(crate) const MB_TAKEOFF: &str = "Choose takeoff branch";
pub(crate) const MB_APPROVE: &str = "Approve";
