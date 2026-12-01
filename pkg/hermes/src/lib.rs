//! Hermes: the client state every interface shares: the Discuss bridge (the retained session state built from
//! the Discuss stream) and the shared store of projects, tickets and the user's own state, fed by the bus
//! broadcasts.

mod discuss;
mod errors;
mod pipe;
mod projects;

pub use discuss::{
    DiscussBridge, PendingTurnQueue, QueueEvent, QueueOutcome, QueuedAttachment, SessionIssue, SessionPhase,
    SessionRevision, SessionSnapshot, SnapshotRef,
};
pub use errors::BridgeError;
pub use errors::PipeError;
pub use pipe::{PeerProof, PipeAttempt, PipeBridge};
pub use projects::{
    Avatar, BuildLogs, BuildRunFeed, CanvasContext, FLOWS_KEY, GlobalUnit, Landings, MessageRecipient,
    MessageRecipientAddress, ModelCatalog, ProjectFacts, ProjectList, RunningBuilds, Scope, SharedProjects,
    StoreChange, Stored, StoredTicket, UserUnit, merge_ticket_order,
};
