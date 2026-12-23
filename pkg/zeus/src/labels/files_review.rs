//! Display text for human review of ticket files and received work.

use hades::ticket::LOCAL_USER_KEY;

pub(crate) const OVERVIEW: &str = "Overview";
pub(crate) const TREE: &str = "Tree";
pub(crate) const FEEDBACK: &str = "Feedback";
pub(crate) const VIEW_OVERVIEW: &str = "Show Files overview";
pub(crate) const VIEW_TREE: &str = "Show Files tree";
pub(crate) const VIEW_FEEDBACK: &str = "Show Files feedback";

pub(crate) const FOLLOW_LIVE: &str = "Follow live";
pub(crate) const ACCEPTED: &str = "Accepted";
pub(crate) const NOTES: &str = "Notes";
pub(crate) const KIND_RUST: &str = "Rust";
pub(crate) const KIND_SQL: &str = "SQL";
pub(crate) const KIND_MARKDOWN: &str = "Markdown";
pub(crate) const KIND_OTHER: &str = "Other";
pub(crate) const INCOMPLETE_EVIDENCE: &str = "Review evidence is incomplete; some landed changes may be unavailable.";

pub(crate) const BINARY_CHANGED: &str = "Binary file changed.";
pub(crate) const DIFF_TOO_LARGE: &str = "This diff is too large to show in full.";
pub(crate) const DIFF_UNAVAILABLE: &str = "Diff evidence is unavailable.";
pub(crate) const NO_LANDED_CHANGE: &str = "No landed change for this file.";
pub(crate) const PER_LANDING: &str = "Shown by landing.";
pub(crate) const NOTE: &str = "Note";
pub(crate) const DISCARD_NOTE: &str = "Discard note";
pub(crate) const NOTE_FAILED: &str = "The note could not be saved.";
pub(crate) const NOTHING_WRITTEN: &str = "Nothing written yet.";
pub(crate) const SESSION_NOT_STARTED: &str = "The stage's session has not started yet.";
pub(crate) const NO_EVIDENCE: &str = "No landed or live evidence can be read.";
pub(crate) const REMAINING: &str = "Remaining";
pub(crate) const ALL_FILES: &str = "All files";
pub(crate) const SEARCH_FILES: &str = "Search files";
pub(crate) const NO_MATCHING_FILES: &str = "No matching files.";
pub(crate) const STEER_NOT_READY: &str = "The session is not ready.";
pub(crate) const STEER_NOT_ADMITTED: &str = "The session does not admit turns.";
pub(crate) const STEER_INACTIVE: &str = "The ticket is inactive.";
pub(crate) const STEER_HARNESS_DRIVEN: &str = "The session is controlled by its harness.";
pub(crate) const ACCEPT: &str = "Accept";
pub(crate) const ACCEPT_ALL: &str = "Accept all";
pub(crate) const ACCEPT_NOTE: &str = "Optional note for each file";
pub(crate) const ACCEPT_FAILED: &str = "Files could not be accepted.";
pub(crate) const ACCEPT_UNAVAILABLE: &str = "Acceptance evidence is unavailable for the selection.";
pub(crate) const ACCEPT_STALE: &str = "The landed evidence changed. Review the current basis before accepting.";
pub(crate) const ACCEPT_SAVING: &str = "Accepting files…";
pub(crate) const CURRENT_LIVE_BASIS: &str = "Current basis is live work.";
pub(crate) const CURRENT_UNAVAILABLE_BASIS: &str = "Current basis is unavailable.";
pub(crate) const RECEIVED_STALE: &str =
    "The received evidence changed. Review the current evidence before trying again.";

pub(crate) fn current_received_basis(
    height: u64,
    artifact: &str,
    coverage: &hades::ticket::FileReviewCoverage,
) -> String {
    let evidence = if coverage.incomplete.is_empty() {
        EVIDENCE_COMPLETE
    } else {
        EVIDENCE_INCOMPLETE
    };
    format!(
        "Current received evidence: height {height} · artifact {artifact} · {} changed · {} accepted · {} remaining. {evidence}",
        coverage.changed, coverage.accepted, coverage.remaining
    )
}

pub(crate) fn current_basis(head: Option<&str>, files: usize) -> String {
    match head {
        Some(head) => format!("Current basis: {head} · {files} files"),
        None => "Current basis is unavailable.".to_owned(),
    }
}

pub(crate) const SUBMIT_TITLE: &str = "Submit review";
pub(crate) const SUMMARY: &str = "Summary";
pub(crate) const APPROVE: &str = "Approve";
pub(crate) const REQUEST_CHANGES: &str = "Request changes";
pub(crate) const COMMENT: &str = "Comment";
pub(crate) const SUBMIT: &str = "Submit review";
pub(crate) const EVIDENCE_COMPLETE: &str = "Evidence is complete.";
pub(crate) const EVIDENCE_INCOMPLETE: &str = "Evidence is incomplete.";
pub(crate) const SUBMITTED_REVIEWS: &str = "Submitted reviews";
pub(crate) const VERDICT: &str = "Verdict";
pub(crate) const SUBMIT_FAILED: &str = "The review could not be submitted.";
pub(crate) const SUBMIT_STALE: &str = "The landed evidence changed. Review the current basis before submitting.";

pub(crate) fn feedback_action(count: usize) -> String {
    format!("Feedback · {count}")
}

pub(crate) fn verdict(verdict: hades::ticket::FileReviewVerdict) -> &'static str {
    use hades::ticket::FileReviewVerdict;
    match verdict {
        FileReviewVerdict::Approve => APPROVE,
        FileReviewVerdict::RequestChanges => REQUEST_CHANGES,
        FileReviewVerdict::Comment => COMMENT,
    }
}

pub(crate) fn incomplete_reason(key: &str) -> &'static str {
    match key {
        "missing_object" => "A required object is missing.",
        "base_unresolved" | "unresolved_base" => "The base could not be resolved.",
        "record_unreadable" | "unreadable_landing_record" => "A landing record could not be read.",
        "unsupported_root" => "The repository root is unsupported.",
        "broken_chain" => "The evidence chain is broken.",
        "unbound_record" | "unbound_attempt" => "Evidence is not bound to the work.",
        "association_absent" => "An evidence association is missing.",
        "attempt_bound" => "The attempt limit was reached.",
        "commit_bound" => "The commit limit was reached.",
        "tree_bound" => "The tree limit was reached.",
        "path_bound" => "The path limit was reached.",
        "time_bound" => "The evidence time limit was reached.",
        "no_local_record" => "No local record is available.",
        "no_accepted_landing" => "No accepted landing is available.",
        "unresolved_chronology" => "The landing order is unknown.",
        _ => INCOMPLETE_EVIDENCE,
    }
}

pub(crate) const TASK_FLYOVER_TITLE: &str = "Task";
pub(crate) const TASK_FLYOVER_CLOSE: &str = "Close task";
pub(crate) const UNNAMED_TASK: &str = "Unnamed task";
pub(crate) const LOCAL_AUTHOR: &str = "You";
pub(crate) const RECEIVED_READ_ONLY: &str = "Received work is read-only.";
pub(crate) const RECEIVED_ADDED: &str = "Review added to the project chain.";
pub(crate) const RECEIVED_NOT_RETURNED: &str = "This review was not returned to the sender, and no notice was sent.";
pub(crate) const RECEIVED_LOCAL_ACCESS: &str = "Your local draft and notes remain readable after access is revoked. Submission and retry require current authorization.";
pub(crate) const RECEIVED_NOT_SUBMITTED: &str = "Review not submitted.";
pub(crate) const RECEIVED_ADDING: &str = "Review is being added to the project chain.";
pub(crate) const RECEIVED_NOT_ADDED: &str = "Review not added to the project chain.";
pub(crate) const RECEIVED_WRITE_FAILED: &str = "The review operation could not be completed.";
pub(crate) const RECEIVED_REJECTED: &str = "Registration rejected:";
pub(crate) const RECEIVED_SIGNING_REFUSED: &str = "Signing refused:";
pub(crate) const RECEIVED_REGISTRATION_PENDING: &str = "Registration pending:";
pub(crate) const RECEIVED_STEP_NONE: &str = "Registration reserved.";
pub(crate) const RECEIVED_STEP_SIGNING: &str = "Awaiting signing.";
pub(crate) const RECEIVED_STEP_SUBMISSION: &str = "Awaiting submission.";
pub(crate) const RECEIVED_STEP_COMMIT: &str = "Awaiting chain commit.";

pub(crate) fn note_count(count: usize) -> String {
    let noun = if count == 1 { "note" } else { "notes" };
    format!("{count} {noun}")
}

pub(crate) fn notes_heading(count: usize) -> String {
    format!("{NOTES} · {count}")
}

pub(crate) fn line_target(line: u32) -> String {
    format!("L{line}")
}

pub(crate) fn state_count(count: u32, state: &str) -> String {
    format!("{count} {state}")
}

/// Capitalizes the first letter of each word, leaving the rest as written.
pub(crate) fn title_case(text: &str) -> String {
    text.split(' ')
        .map(|word| {
            let mut letters = word.chars();
            letters
                .next()
                .map_or_else(String::new, |first| first.to_uppercase().chain(letters).collect())
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn changed_and_notes(changed: usize, notes: usize) -> String {
    let noun = if changed == 1 { "file" } else { "files" };
    format!("{changed} {noun} changed · {}", note_count(notes))
}

pub(crate) fn remaining(count: usize) -> String {
    let noun = if count == 1 { "file" } else { "files" };
    format!("{count} {noun} remaining")
}

pub(crate) fn accepted(count: usize) -> String {
    let noun = if count == 1 { "file" } else { "files" };
    format!("{count} {noun} accepted")
}

pub(crate) fn accept_count(count: usize) -> String {
    format!("Accept {count}")
}

pub(crate) fn landing_section(landing: &str) -> String {
    format!("Landing · {landing}")
}

pub(crate) fn note_author(author: &str) -> &str {
    if author == LOCAL_USER_KEY { LOCAL_AUTHOR } else { author }
}

pub(crate) fn submission_evidence(remaining_files: usize, complete: bool) -> String {
    let evidence = if complete {
        EVIDENCE_COMPLETE
    } else {
        EVIDENCE_INCOMPLETE
    };
    format!("{}. {evidence}", remaining(remaining_files))
}

pub(crate) fn submitted_review(reviewer: &str, time: &str, summary: &str, verdict: &str) -> String {
    format!("{reviewer} · {time} · {verdict} · {summary}")
}
