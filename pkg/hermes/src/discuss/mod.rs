mod manager;
mod state;

pub use manager::DiscussBridge;
pub use state::{SessionIssue, SessionPhase, SessionRevision, SessionSnapshot};
#[cfg(test)]
mod tests;
