pub(crate) const STREAM_CLOSED: &str = "Discuss event stream closed";
pub(crate) const FAILURE_RELAY_UNAVAILABLE: &str =
    "Session failure could not be recorded; ticket status may be incomplete";
pub(crate) const UTILITY_EVICTED: &str = "Older utility state was evicted from this view";
pub(crate) const HISTORY_EVICTED: &str =
    "Older session history was evicted; reload its persisted transcript before relying on completeness";
pub(crate) const UNANSWERED_SESSION_CAPACITY: &str =
    "Session capacity reached while all retained sessions have unanswered requests";
pub(crate) const PENDING_CAPACITY: &str =
    "Pending-request capacity exceeded; cancelling this session rather than losing a user decision";
pub(crate) const PROVIDER_CAPACITY: &str = "Provider-state capacity exceeded";

pub(crate) fn missed_broadcasts(count: u64) -> String {
    format!("Missed {count} lifecycle broadcasts; session status may be incomplete")
}
