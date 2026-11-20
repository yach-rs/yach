mod manager;
mod state;

pub use manager::DiscussBridge;
pub(crate) use state::{SessionPhase, SessionSnapshot};
#[cfg(test)]
mod tests;
