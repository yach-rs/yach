mod manager;
mod queue;
mod state;

pub use manager::DiscussBridge;
pub use queue::{PendingTurnQueue, QueueEvent, QueueOutcome, QueuedAttachment};
pub use state::{SessionIssue, SessionPhase, SessionRevision, SessionSnapshot, SnapshotRef, is_accepted_turn};
#[cfg(test)]
mod tests;
