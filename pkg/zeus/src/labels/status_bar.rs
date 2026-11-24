// Stage legend, in display order.
pub(crate) const UPCOMING: &str = "Upcoming";
pub(crate) const CURRENT: &str = "Current";
pub(crate) const DECISION: &str = "Decision";
pub(crate) const APPROVAL: &str = "Approval";
pub(crate) const COMPLETED: &str = "Completed";

// Agents, machines, and identity.
pub(crate) const SONYA_WORKING: &str = "Sonya working";
pub(crate) const SONYA_IDLE: &str = "Sonya idle";
pub(crate) const IDENTITY_UNLOCKED: &str = "Identity unlocked";
pub(crate) const IDENTITY_LOCKED: &str = "Identity locked";
pub(crate) const IDENTITY_PLAINTEXT: &str = "Identity plaintext";
pub(crate) const IDENTITY_ROOTLESS: &str = "Identity rootless";
pub(crate) const STAGES_UNAVAILABLE: &str = "Phases unavailable";
pub(crate) const AGENTS_UNAVAILABLE: &str = "Agents unavailable";
pub(crate) const MACHINES_UNAVAILABLE: &str = "Machines unavailable";
pub(crate) const IDENTITY_UNAVAILABLE: &str = "Identity unavailable";
pub(crate) const HARNESS_UNAVAILABLE: &str = "Harness unavailable";
pub(crate) const NO_STAGES: &str = "No phases in flight";

/// Names the current project's working directory and checked-out branch.
pub(crate) fn project_location(path: &str, branch: &str) -> String {
    format!("{path} on branch {branch}")
}

/// Formats the count of sessions with an active turn.
pub(crate) fn sessions(count: usize) -> String {
    let noun = if count == 1 { "session" } else { "sessions" };
    format!("{count} {noun}")
}

/// Joins provider-supplied harness names.
pub(crate) fn harnesses(names: &[&str]) -> String {
    names.join(", ")
}

/// Names the open chat's harness, session and connection state.
pub(crate) fn chat_session(harness: &str, session: &str, connection: &str) -> String {
    format!("{harness} session {session}: {connection}")
}

/// Names the local machine and its known running stages.
pub(crate) fn machine_running(name: &str, count: usize) -> String {
    format!("{name} {count} running")
}

/// Formats admitted peers without implying their reachability.
pub(crate) fn peers(count: usize) -> String {
    let noun = if count == 1 { "peer" } else { "peers" };
    format!("{count} {noun}")
}

/// Identifies one stage cell for its tooltip and accessible name.
pub(crate) fn cell_accessible_name(project: &str, ticket: &str, stage: &str, state: &str) -> String {
    format!("{project} · {ticket} · {stage} · {state}")
}

/// Lists all in-flight stage names, including cells hidden by overflow.
pub(crate) fn strip_summary(stages: &[String]) -> String {
    if stages.is_empty() {
        NO_STAGES.to_owned()
    } else {
        stages.join("; ")
    }
}
