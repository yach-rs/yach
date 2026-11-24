//! Hermes: the client state every interface shares: the Discuss bridge (the retained session state built from
//! the Discuss stream) and the shared project list.

mod discuss;
mod errors;
mod projects;

pub use discuss::{DiscussBridge, SessionIssue, SessionPhase, SessionRevision, SessionSnapshot};
pub use errors::BridgeError;
pub use projects::{CanvasContext, ProjectList, SharedProjects};
