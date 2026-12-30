use chrono::{Local, TimeZone as _};
use hades::project::canvas::ProjectCanvasAvailability;
use hades::project::{RoutineSourceAnnounceRefusal, RoutineSourceKind, RoutineTaskActivationState};

pub(crate) const WORKSPACE_DASHBOARD: &str = "Dashboard";
pub(crate) const ADD_PROJECT_PROMPT: &str = "Choose a project folder";
pub(crate) const ADD_PROJECT_FAILED: &str = "Unable to add that folder as a project.";
pub(crate) const PROJECTS_FAILED: &str = "Projects could not be loaded.";
pub(crate) const TASK_NO_NEXT_RUN: &str = "Not scheduled";
pub(crate) const TASK_NEXT_RUN_UNAVAILABLE: &str = "Unavailable";

pub(crate) fn task_schedule(schedule: &str) -> String {
    format!("Schedule: {schedule}")
}

pub(crate) fn task_event_selector(domain: &str, variant: &str) -> String {
    format!("{domain} - {variant}")
}

pub(crate) fn task_routine_source(kind: RoutineSourceKind, receiving_machine: &str, source_display: &str) -> String {
    let kind = match kind {
        RoutineSourceKind::Webhook => "Webhook",
        RoutineSourceKind::TytoMessage => "Message",
    };
    format!("{kind} · {source_display} · {receiving_machine}")
}

pub(crate) fn task_activation_state(state: &RoutineTaskActivationState) -> Option<&'static str> {
    match state {
        RoutineTaskActivationState::AwaitingAcknowledgement {
            refusal: Some(reason), ..
        } => Some(match reason {
            RoutineSourceAnnounceRefusal::StalePair => "Source refused: stale binding version",
            RoutineSourceAnnounceRefusal::PairConflict => "Source refused: binding version conflict",
            RoutineSourceAnnounceRefusal::NotOwner => "Source refused: not the owner",
            RoutineSourceAnnounceRefusal::NotAuthorized => "Source refused: not authorized",
            RoutineSourceAnnounceRefusal::WrongReceiver => "Source refused: wrong receiver",
            RoutineSourceAnnounceRefusal::SourceUnavailable => "Source refused: source unavailable",
            RoutineSourceAnnounceRefusal::InvalidConfiguration => "Source refused: invalid configuration",
            RoutineSourceAnnounceRefusal::AlreadyBound => "Source refused: already bound",
            RoutineSourceAnnounceRefusal::NotBound => "Source refused: not bound",
        }),
        RoutineTaskActivationState::AwaitingAcknowledgement { refusal: None, .. } => Some("Awaiting acknowledgement"),
        RoutineTaskActivationState::Activating { .. } => Some("Activating"),
        RoutineTaskActivationState::Active => None,
    }
}

#[cfg(test)]
mod activation_tests {
    use super::*;
    use hades::project::AnnounceRoutineSourceAction;

    #[test]
    fn refusal_is_distinct_from_waiting() {
        let state = RoutineTaskActivationState::AwaitingAcknowledgement {
            action: AnnounceRoutineSourceAction::Create,
            refusal: Some(RoutineSourceAnnounceRefusal::SourceUnavailable),
        };
        assert_eq!(
            task_activation_state(&state),
            Some("Source refused: source unavailable")
        );
    }
}

pub(crate) fn task_last_result(result: &str) -> String {
    format!("Last result: {result}")
}

pub(crate) fn task_next_run(next: &str) -> String {
    format!("Next run: {next}")
}

// Project and agent selector.
pub(crate) const SELECTOR_ADD_PROJECT: &str = "Add a project";
pub(crate) const OPEN_PROJECT: &str = "Open project";

// Masthead figures and check names.
pub(crate) const CHECKS_ON_THIS_MACHINE: &str = "Checks on this machine";
pub(crate) const NEXT_ROUTINE: &str = "Next routine";
pub(crate) const CHECK_PROJECT_ROOT: &str = "project root";
pub(crate) const CHECK_COMPARISON_BASE: &str = "comparison base";
pub(crate) const CHECK_MACHINE: &str = "machine";
pub(crate) const CHECK_NETWORK: &str = "local peer transport";
pub(crate) const NONE: &str = "None";
pub(crate) const NO_BRANCH: &str = "No branch";
pub(crate) const FIGURE_UNAVAILABLE: &str = "Unavailable";
pub(crate) const COMPARISON_BASE_UNAVAILABLE: &str = "No comparison base is recorded.";
pub(crate) const COMPARISON_BASE_MISSING: &str = "The recorded base branch no longer exists.";
pub(crate) const COMPARISON_UNBORN: &str = "The current branch has no commits yet.";
pub(crate) const COMPARISON_MISSING_REF: &str = "Your copy has no stage ref yet.";
pub(crate) const COMPARISON_TRUNCATED: &str = "Comparison is too large to count exactly.";

/// Shortens local and remote branch refs for display without changing their identities.
pub(crate) fn short_ref(reference: &str) -> &str {
    reference
        .strip_prefix("refs/heads/")
        .or_else(|| reference.strip_prefix("refs/remotes/"))
        .unwrap_or(reference)
}

/// Names the configured comparison base, not the checked-out branch.
pub(crate) fn ahead_of(base: &str) -> String {
    format!("Ahead of {base}")
}

/// Summarizes the four local project checks.
pub(crate) fn checks_pass(count: usize) -> String {
    format!("{count} of 4 pass")
}

/// Summarizes checks while naming a failing check.
pub(crate) fn checks_failing(count: usize, check: &str) -> String {
    format!("{count} of 4 · {check}")
}

/// Names a local check and its result without relying on the mark's colour.
pub(crate) fn check_status(check: &str, state: &ProjectCanvasAvailability) -> String {
    let status = match state {
        ProjectCanvasAvailability::Available => "Passed",
        ProjectCanvasAvailability::Invalid => "Invalid",
        ProjectCanvasAvailability::NotChosen => "Not selected",
        ProjectCanvasAvailability::Unavailable => FIGURE_UNAVAILABLE,
    };
    format!("{check} · {status}")
}

/// Formats the count ahead of the comparison base.
pub(crate) fn change_count(count: usize) -> String {
    let noun = if count == 1 { "change" } else { "changes" };
    format!("{count} {noun}")
}

/// Separates the masthead path and branch from the Choose a logo action.
pub(crate) const INLINE_SEPARATOR: &str = " · ";

/// Abbreviates a path under the supplied home directory for display only.
pub(crate) fn display_path(path: &str, home: Option<&str>) -> String {
    home.filter(|home| !home.is_empty())
        .and_then(|home| {
            let suffix = path.strip_prefix(home)?;
            if suffix.is_empty() || suffix.starts_with('/') || suffix.starts_with('\\') {
                Some(format!("~{suffix}"))
            } else {
                None
            }
        })
        .unwrap_or_else(|| path.to_owned())
}

/// Formats the next firing in local time, or an honest unavailable state.
pub(crate) fn next_task_time(epoch_ms: i64) -> String {
    Local
        .timestamp_millis_opt(epoch_ms)
        .single()
        .map(|at| at.format("%a %-d, %H:%M").to_string())
        .unwrap_or_else(|| FIGURE_UNAVAILABLE.to_owned())
}

// Project logo chooser.
pub(crate) const CHOOSE_LOGO: &str = "Choose a logo";
pub(crate) const RENAME_PROJECT: &str = "Rename project";
pub(crate) const LOGO_REFUSED: &str = "That image could not be used as this project's logo. Choose a static PNG, JPEG, GIF or WebP up to 16 MiB (64 MiB decoded).";

// Ticket groups and actions.
pub(crate) const NEEDS_YOU: &str = "Needs you";
pub(crate) const IN_FLIGHT: &str = "In flight";
pub(crate) const RECENTLY_LANDED: &str = "Recently landed";
pub(crate) const LAST_SEVEN_DAYS: &str = "Last 7 days";
pub(crate) const NEEDS_YOU_EMPTY: &str = "Nothing needs you right now.";
pub(crate) const IN_FLIGHT_EMPTY: &str = "No tickets in flight.";
pub(crate) const RECENTLY_LANDED_EMPTY: &str = "No tickets landed in the last 7 days.";
pub(crate) const APPROVE: &str = "Approve";
pub(crate) const APPROVE_FAILED: &str = "Couldn't approve. Try again or open the ticket.";
pub(crate) const GIVE_DIRECTION: &str = "Give direction";
pub(crate) const INSPECT: &str = "Inspect";
pub(crate) const OPEN_CHAT: &str = "Open chat";
pub(crate) const START: &str = "Start";
pub(crate) const START_FAILED: &str = "Couldn't start this phase. Open the ticket for details.";
pub(crate) const OPEN_TICKET: &str = "Open ticket";
pub(crate) const MORE_PROJECT_ACTIONS: &str = "More project actions";
pub(crate) const ROW_MORE: &str = "More ticket actions";

// Landing axis and rows.
pub(crate) const TODAY: &str = "Today";
pub(crate) const LANDING_TIME_UNAVAILABLE: &str = "Landing time unavailable";

/// Formats a landing timestamp as a relative age.
pub(crate) fn landing_time(epoch_ms: i64) -> String {
    Local
        .timestamp_millis_opt(epoch_ms)
        .single()
        .map(|at| super::chat::session_relative_time(at.timestamp_millis()))
        .unwrap_or_else(|| LANDING_TIME_UNAVAILABLE.to_owned())
}

/// Formats a seven-day axis tick in local time.
pub(crate) fn landing_axis_day(epoch_ms: i64) -> String {
    Local
        .timestamp_millis_opt(epoch_ms)
        .single()
        .map(|at| at.format("%a %-d").to_string())
        .unwrap_or_else(|| LANDING_TIME_UNAVAILABLE.to_owned())
}

pub(crate) fn landing_count(count: usize) -> String {
    format!("×{count}")
}

// Build box and phase set picker.
pub(crate) const CHOOSE_FLOW: &str = "Choose a phase set";
pub(crate) const JUST_DO_IT: &str = "Just do it";
pub(crate) const LAUNCHING: &str = "Launching…";
pub(crate) const LAUNCH_FAILED: &str = "Work could not be launched. Your text is still here.";
pub(crate) const FLOW_INELIGIBLE: &str = "This flow cannot take the work instruction.";
pub(crate) const FLOWS_LOADING: &str = "Loading phase sets…";
pub(crate) const FLOWS_FAILED: &str = "Phase sets could not be loaded.";
pub(crate) const FLOWS_EMPTY: &str = "No phase sets linked to this project yet.";

/// Describes the selected project's one-session start.
pub(crate) fn build_placeholder(project: &str) -> String {
    format!("Describe the work for {project}. One session, then one gate you approve.")
}

// Accessible state names for dashboard marks.
pub(crate) const STATE_UPCOMING: &str = "Upcoming";
pub(crate) const STATE_CURRENT: &str = "Current";
pub(crate) const STATE_WAITING: &str = "Waiting";
pub(crate) const STATE_APPROVAL: &str = "Approval due";
pub(crate) const STATE_DECISION: &str = "Decision";
pub(crate) const STATE_FAILED: &str = "Failed";
pub(crate) const STATE_WARNING: &str = "Warning";
pub(crate) const STATE_UNAVAILABLE: &str = "Unavailable";
pub(crate) const STATE_COMPLETED: &str = "Completed";
pub(crate) const STATE_CANCELLED: &str = "Cancelled";

/// Names a mark without using display text as an identity.
pub(crate) fn mark_accessible_name(project: &str, ticket: &str, stage: &str, state: &str) -> String {
    format!("{project} · {ticket} · {stage} · {state}")
}
