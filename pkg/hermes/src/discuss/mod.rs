mod manager;
mod state;

pub use manager::DiscussBridge;
pub use state::{SessionIssue, SessionPhase, SessionRevision, SessionSnapshot, SnapshotRef};
#[cfg(test)]
mod tests;
