//! Hermes: the client state every interface shares: the Discuss bridge (the retained session state built from
//! the Discuss stream) and the shared store of projects and tickets, fed by the bus broadcasts.

mod discuss;
mod errors;
mod projects;

pub use discuss::{DiscussBridge, SessionIssue, SessionPhase, SessionRevision, SessionSnapshot, SnapshotRef};
pub use errors::BridgeError;
pub use projects::{
    BuildLogs, BuildRunFeed, CanvasContext, Landings, ProjectFacts, ProjectList, Scope, SharedProjects, StoreChange,
    Stored, StoredTicket, merge_ticket_order,
};
