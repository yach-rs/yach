// Stage legend, in display order.
pub(crate) const UPCOMING: &str = "upcoming";
pub(crate) const CURRENT: &str = "current";
pub(crate) const DECISION: &str = "need a decision";
pub(crate) const APPROVAL: &str = "need approval";
pub(crate) const COMPLETED: &str = "completed";
pub(crate) const WAITING: &str = "waiting";
pub(crate) const FAILED: &str = "failed";
pub(crate) const NEVER_STARTED: &str = "never started";
pub(crate) const WARNING: &str = "with warnings";
pub(crate) const UNAVAILABLE: &str = "unavailable";

pub(crate) fn stage_count(count: usize, status: &str) -> String {
    format!("{count} {status}")
}

// Agents, machines, and identity.
pub(crate) const AGENTS_IDLE: &str = "Agents idle";
pub(crate) const BUILDS_UNAVAILABLE: &str = "Builds unavailable";
pub(crate) const NEEDS_YOU: &str = "needs you";
pub(crate) const WORKING: &str = "working";
pub(crate) const IDENTITY_UNLOCKED: &str = "Identity unlocked";
pub(crate) const IDENTITY_LOCKED: &str = "Identity locked";
pub(crate) const IDENTITY_PLAINTEXT: &str = "Identity plaintext";
pub(crate) const IDENTITY_ROOTLESS: &str = "Identity rootless";
pub(crate) const STAGES_UNAVAILABLE: &str = "Phases unavailable";
pub(crate) const AGENTS_UNAVAILABLE: &str = "Agents unavailable";
pub(crate) const MACHINES_UNAVAILABLE: &str = "Machines unavailable";
pub(crate) const IDENTITY_UNAVAILABLE: &str = "Identity unavailable";
pub(crate) const NO_STAGES: &str = "No phases in flight";

/// Names the current project's working directory and checked-out branch.
pub(crate) fn project_location(path: &str, branch: &str) -> String {
    format!("{path} on branch {branch}")
}

/// Counts the sessions waiting on the user.
pub(crate) fn needs_you(count: usize) -> String {
    format!("{count} {NEEDS_YOU}")
}

/// Counts the sessions with a turn in progress.
pub(crate) fn working(count: usize) -> String {
    format!("{count} {WORKING}")
}

pub(crate) fn builds_running(count: usize) -> String {
    let noun = if count == 1 { "build" } else { "builds" };
    format!("{count} {noun} running")
}

/// Counts subagents still working for sessions whose own agent is done.
pub(crate) fn subagents(count: usize) -> String {
    let noun = if count == 1 { "subagent" } else { "subagents" };
    format!("{count} {noun} working")
}

/// Names a session the bar has no title for yet.
pub(crate) fn unnamed_session(id: &str) -> String {
    format!("Session {}", id.get(..8).unwrap_or(id))
}

/// One session's line in the agents tooltip.
pub(crate) fn agent_line(name: &str, activity: &str) -> String {
    format!("{name} · {activity}")
}

/// The agents tooltip: one line per session.
pub(crate) fn agent_summary(lines: &[String]) -> String {
    lines.join("\n")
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
