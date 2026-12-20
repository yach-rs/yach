use hades::ticket::TicketFileNoteKind;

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
pub(crate) const FILES_TAB: &str = "Files";
pub(crate) const FILES_HEADING: &str = "Files";
pub(crate) const FILES_TREE: &str = "Tree";
pub(crate) const FILES_MAP: &str = "Map";
pub(crate) const FILES_LEGEND_PLANNED: &str = "Planned";
pub(crate) const FILES_LEGEND_IN_PROGRESS: &str = "In progress";
pub(crate) const FILES_LEGEND_COMPLETED: &str = "Completed";
pub(crate) const FILES_LEGEND_NEW: &str = "New";
pub(crate) const FILES_LEGEND_STEPS: &str = "1 → 5+ tasks";
pub(crate) const FILES_EMPTY: &str = "No files yet.";
pub(crate) const FILES_LOADING: &str = "Loading files…";
pub(crate) const FILES_LOAD_FAILED: &str = "Files could not be loaded.";
pub(crate) const FILES_EVIDENCE_UNAVAILABLE: &str = "Some file evidence is unavailable.";
pub(crate) const FILES_ENTRIES_OMITTED: &str =
    "Some entries were left out because the file list is too large or too deep.";
pub(crate) const FILES_SHOW_MORE: &str = "Show more";
pub(crate) const FILES_STATE_PLANNED: &str = "planned";
pub(crate) const FILES_STATE_IN_PROGRESS: &str = "in progress";
pub(crate) const FILES_STATE_COMPLETED: &str = "completed";
pub(crate) const FILES_STATE_NEW: &str = "new";
pub(crate) const FILES_EXPAND: &str = "Expand";
pub(crate) const FILES_COLLAPSE: &str = "Collapse";

/// Describes an evidence limitation and its optional flow scope.
pub(crate) fn files_note(kind: TicketFileNoteKind, stage: Option<u32>, count: u32) -> String {
    let scope = match stage {
        Some(stage) => format!("Flow {stage}"),
        None => "Ticket".to_owned(),
    };
    match kind {
        TicketFileNoteKind::EvidenceUnreadable => format!("{scope}: file evidence could not be read ({count})."),
        TicketFileNoteKind::EvidenceCutShort => format!("{scope}: file evidence was cut short ({count})."),
        TicketFileNoteKind::NoRecordedEvidence => format!("{scope}: no file evidence was recorded here ({count})."),
        TicketFileNoteKind::CoverageUnknown => format!("{scope}: file evidence coverage is unknown ({count})."),
        TicketFileNoteKind::DeclarationsUnavailable => format!("{scope}: file declarations are unavailable ({count})."),
        TicketFileNoteKind::DeclaredPathsOmitted => format!("{scope}: declared paths omitted ({count})."),
    }
}

pub(crate) fn task_count(n: u32) -> String {
    let noun = if n == 1 { "task" } else { "tasks" };
    format!("{n} {noun}")
}

pub(crate) fn files_and_tasks(files: u32, tasks: u32) -> String {
    let noun = if files == 1 { "file" } else { "files" };
    format!("{files} {noun} · {}", task_count(tasks))
}

pub(crate) fn files_cell_detail(path: &str, states: &str, tasks: u32) -> String {
    format!("{path} · {states} · {}", task_count(tasks))
}

pub(crate) fn files_folder_detail(path: &str, states: &str, files: u32, tasks: u32) -> String {
    format!("{path} · {states} · {}", files_and_tasks(files, tasks))
}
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

#[cfg(test)]
mod tests {
    use super::{files_and_tasks, files_cell_detail, files_folder_detail, files_note, task_count};
    use hades::ticket::TicketFileNoteKind;

    #[test]
    fn file_counts_and_details_pluralize_independently() {
        assert_eq!(task_count(0), "0 tasks");
        assert_eq!(task_count(1), "1 task");
        assert_eq!(task_count(2), "2 tasks");
        assert_eq!(files_and_tasks(1, 2), "1 file · 2 tasks");
        assert_eq!(files_and_tasks(2, 1), "2 files · 1 task");
        assert_eq!(files_cell_detail("a", "planned", 0), "a · planned · 0 tasks");
        assert_eq!(
            files_folder_detail("a", "planned, completed", 1, 2),
            "a · planned, completed · 1 file · 2 tasks"
        );
    }

    #[test]
    fn each_note_includes_its_scope_and_count() {
        for kind in [
            TicketFileNoteKind::EvidenceUnreadable,
            TicketFileNoteKind::EvidenceCutShort,
            TicketFileNoteKind::NoRecordedEvidence,
            TicketFileNoteKind::CoverageUnknown,
            TicketFileNoteKind::DeclarationsUnavailable,
            TicketFileNoteKind::DeclaredPathsOmitted,
        ] {
            let note = files_note(kind, Some(3), 7);
            assert!(note.contains("Flow 3"));
            assert!(note.contains('7'));
            assert!(files_note(kind, None, 7).contains("Ticket"));
        }
    }
}
