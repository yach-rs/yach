//! The one store every interface reads projects, tickets and the user's own state from. It holds the project
//! list; per project its canvas context, masthead facts, landings and ticket order; one entry per ticket; and the
//! user's profile, avatar, sticky notes and saved responses. It is loaded once at
//! start and from then on fed by the bus broadcasts, each of which touches only the unit it names. Every change
//! is announced with the unit it concerns, so an interface redraws only what it shows.

mod builds;
mod changes;
mod debate_candidates;
mod debates;
mod host;
mod models;
mod queries;
mod reads;
mod recipients;
mod tickets;
mod types;
mod user;

pub use builds::{BuildLogs, BuildRunFeed, RunningBuilds};
pub use debate_candidates::{DebateAvailability, DebateCandidate, DebateCandidateKind};
pub use host::{Operations, RemoteHost};
pub use models::ModelCatalog;
pub use queries::{Held, WorkbookCandidate, shared, workbook_candidates};
pub use reads::merge_ticket_order;
pub use recipients::{
    MessageRecipient, MessageRecipientAddress, file_reference_token, rank_mention_matches, workbook_reference_token,
};
pub use tickets::{Approval, TicketAction, approvable, approval, stage_run, stage_session, ticket_actions};
pub use types::{
    CanvasContext, FLOWS_KEY, GlobalUnit, Landings, ProjectFacts, ProjectList, Scope, Store, StoreChange, Stored,
    StoredTicket,
};
pub use user::{Avatar, UserUnit};
