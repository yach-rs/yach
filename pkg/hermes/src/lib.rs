//! Hermes: the client state every interface shares: the Discuss bridge (the retained session state built from
//! the Discuss stream) and the shared store of projects, tickets and the user's own state, fed by the bus
//! broadcasts.

mod debate_feed;
mod discuss;
mod errors;
mod labels;
mod pipe;
pub mod plugins;
mod poll;
mod store;

pub use corv::{
    DiscussElicitationClassification, DiscussRestrictedFormField, DiscussRestrictedFormFieldType,
    DiscussRestrictedFormOption, DiscussRestrictedFormSchema,
};
pub use debate_feed::start_debate_feed;
pub use discuss::{
    ConnectionRecord, DiscussBridge, PendingTurnQueue, QueueEvent, QueueOutcome, QueuedAttachment, SessionIssue,
    SessionPhase, SessionRevision, SessionSnapshot, SnapshotRef, VOICE_MAX_BYTES, VOICE_MIME_TYPE,
    VoiceAdmissionRefusal, VoiceAttachment, VoiceFailure, VoiceOutcome, is_accepted_turn, split_session_message,
    utterances,
};
pub use errors::BridgeError;
pub use errors::PipeError;
pub use errors::{BusError, CallError, ReopenError};
pub use pipe::payloads::{
    BuildLinkSummary, HostFeatures, RepositoryEntry, RepositoryUnavailable, ScopeSelection, TerminalAppRun,
    TerminalCursor, TerminalCursorShape, TerminalInputItem, TerminalNamedKey, TerminalRefusal, TerminalRow,
    TerminalRun, TerminalSessionId, TerminalSize, TerminalSnapshot, TerminalStyle,
};
pub use pipe::terminal::{
    ConnectionGuard, MAX_TERMINAL_CELL_BYTES, MAX_TERMINAL_COLUMNS, MAX_TERMINAL_INPUT_BYTES, MAX_TERMINAL_INPUT_ITEMS,
    MAX_TERMINAL_ROWS, MAX_TERMINAL_SESSIONS_PER_PEER, MAX_TERMINAL_SNAPSHOT_BYTES, TerminalEvent, TerminalFactory,
    TerminalOpenFailure, TerminalSession,
};
pub use pipe::types::{
    BlameSource, BuildOutput, Call, CallReply, CallRequest, CallResult, CallSuccess, ChatMark, ChatSubject,
    ConnectionSnapshot, DecisionId, FeedError, FeedMessage, FeedRefusal, FeedSelection, FeedUpdate, HostBinding,
    IdleEvidence, NotificationSignal, QueueEntry, QueueResult, SignalSnapshot, SignalUpdate, TranscriptCursor,
    TranscriptUpdate, WireAttachment,
};
pub use pipe::{
    ApplicationFrame, BuildLinkBridge, ChatLive, ChatWorkspaceFiles, ConnectionPhase, HostSelection, PeerProof,
    PipeAttempt, PipeBridge, PipeClient, PipeHostServices, SelectedHost, Snapshot, TerminalLive,
    list_chat_workspace_files, notify_review_finalized,
};
pub use plugins::{
    CaptureFailure, CaptureOutcome, CaptureResult, ChoiceLayer, ChoiceOption, ClaimStatus, ClaimWinner,
    CommandDescriptor, Origin, PluginCommand, PluginCommandStatus, PluginError, PluginService, PluginSpace,
    PluginState, PluginStatus, SessionPlugins, SpaceNode, Tone,
};
pub use poll::{
    CurrentAllowanceReply, MAX_CONCURRENT_READS, MAX_DAY_KEYS, POLL_INTERVAL, PollError, PollKey, PollLease, PollRead,
    PollReading, Poller, current_allowance_key, current_allowance_read, discuss_read,
};
pub use store::{
    Approval, Avatar, BuildLogs, BuildRunFeed, CanvasContext, DebateAvailability, DebateCandidate, DebateCandidateKind,
    FLOWS_KEY, GlobalUnit, Held, Landings, MessageRecipient, MessageRecipientAddress, ModelCatalog, Operations,
    ProjectFacts, ProjectList, RemoteHost, RunningBuilds, Scope, Store, StoreChange, Stored, StoredTicket,
    TicketAction, UserUnit, WorkbookCandidate, approvable, approval, file_reference_token, merge_ticket_order,
    rank_mention_matches, shared, stage_run, stage_session, ticket_actions, workbook_candidates,
    workbook_reference_token,
};
