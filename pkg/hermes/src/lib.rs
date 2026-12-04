//! Hermes: the client state every interface shares: the Discuss bridge (the retained session state built from
//! the Discuss stream) and the shared store of projects, tickets and the user's own state, fed by the bus
//! broadcasts.

mod discuss;
mod errors;
mod pipe;
mod store;

pub use corv::{
    DiscussElicitationClassification, DiscussRestrictedFormField, DiscussRestrictedFormFieldType,
    DiscussRestrictedFormOption, DiscussRestrictedFormSchema,
};
pub use discuss::{
    DiscussBridge, PendingTurnQueue, QueueEvent, QueueOutcome, QueuedAttachment, SessionIssue, SessionPhase,
    SessionRevision, SessionSnapshot, SnapshotRef, is_accepted_turn, split_session_message,
};
pub use errors::BridgeError;
pub use errors::PipeError;
pub use errors::{BusError, CallError, ReopenError};
pub use pipe::types::{
    BlameSource, BuildOutput, Call, CallReply, CallRequest, CallResult, CallSuccess, ChatMark, ChatSubject, DecisionId,
    FeedError, FeedMessage, FeedRefusal, FeedSelection, FeedUpdate, IdleEvidence, NotificationSignal, QueueEntry,
    QueueResult, SignalSnapshot, SignalUpdate, TranscriptCursor, TranscriptUpdate, WireAttachment,
};
pub use pipe::{
    ApplicationFrame, ChatLive, ConnectionPhase, HostSelection, PeerProof, PipeAttempt, PipeBridge, PipeClient,
    PipeHostServices, SelectedHost, Snapshot,
};
pub use store::{
    Approval, Avatar, BuildLogs, BuildRunFeed, CanvasContext, FLOWS_KEY, GlobalUnit, Held, Landings, MessageRecipient,
    MessageRecipientAddress, ModelCatalog, Operations, ProjectFacts, ProjectList, RemoteHost, RunningBuilds, Scope,
    Store, StoreChange, Stored, StoredTicket, TicketAction, UserUnit, approvable, approval, merge_ticket_order, shared,
    stage_run, stage_session, ticket_actions,
};
