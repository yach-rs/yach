//! The wire both ends of the pipe share. Calls: what a client may ask of its host and the
//! host's replies. Feeds: what a client may follow on its host and the updates the host
//! sends. Both with their bounded encoding.

use std::{
    collections::VecDeque,
    io::{Error, Write},
    path::{Component, Path},
};

use corv::{
    AnswerElicitationInput, AnswerPermissionInput, CancelElicitationInput, DiscussElicitationAnswer,
    DiscussImageAttachment, DiscussPermissionOption, DiscussResourceLink, DiscussSessionId, DiscussStreamEvent,
    ElicitationRequestId, PermissionRequestId,
};
use hades::gate::StageRunBasis;
use hades::project::{BlameResult, ProjectError};
use hades::reviews::{Review, ReviewSchemaId};
use hades::ticket::{BuildRun, Ticket, TicketId};
use hades::utils::events::YachBroadcast;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use thiserror::{Error as ThisError};
use uuid::Uuid;

use crate::discuss::QueuedAttachment;

/// Serializable mirrors of Corv's privileged decision inputs.
#[derive(Serialize, Deserialize)]
pub struct WireAnswerPermission {
    pub discuss_session_id: DiscussSessionId,
    pub permission_request_id: PermissionRequestId,
    pub option: DiscussPermissionOption,
}
#[derive(Serialize, Deserialize)]
pub struct WireAnswerElicitation {
    pub discuss_session_id: DiscussSessionId,
    pub elicitation_request_id: ElicitationRequestId,
    pub answer: DiscussElicitationAnswer,
}
#[derive(Serialize, Deserialize)]
pub struct WireCancelElicitation {
    pub discuss_session_id: DiscussSessionId,
    pub elicitation_request_id: ElicitationRequestId,
}

macro_rules! wire_input {
    ($wire:ident, $input:ident, $($field:ident),+) => {
        impl From<$input> for $wire { fn from(value: $input) -> Self { Self { $($field: value.$field),+ } } }
        impl From<$wire> for $input { fn from(value: $wire) -> Self { Self { $($field: value.$field),+ } } }
    };
}
wire_input!(
    WireAnswerPermission,
    AnswerPermissionInput,
    discuss_session_id,
    permission_request_id,
    option
);
wire_input!(
    WireAnswerElicitation,
    AnswerElicitationInput,
    discuss_session_id,
    elicitation_request_id,
    answer
);
wire_input!(
    WireCancelElicitation,
    CancelElicitationInput,
    discuss_session_id,
    elicitation_request_id
);

/// Maximum encoded body, matching the remote bus message limit.
pub(super) const MAX_CALL_BODY: usize = 512 * 1024;

/// An attachment accepted by the bridge queue.
#[derive(Clone, Serialize, Deserialize)]
pub enum WireAttachment {
    Image(DiscussImageAttachment),
    Resource(DiscussResourceLink),
}

impl From<QueuedAttachment> for WireAttachment {
    fn from(value: QueuedAttachment) -> Self {
        match value {
            QueuedAttachment::Image(image) => Self::Image(image),
            QueuedAttachment::Resource(resource) => Self::Resource(resource),
        }
    }
}

impl From<WireAttachment> for QueuedAttachment {
    fn from(value: WireAttachment) -> Self {
        match value {
            WireAttachment::Image(image) => Self::Image(image),
            WireAttachment::Resource(resource) => Self::Resource(resource),
        }
    }
}

/// A request and its connection-scoped correlation identity.
#[derive(Serialize, Deserialize)]
pub struct CallRequest {
    pub correlation_id: Uuid,
    pub generation: u64,
    pub call: Call,
}

/// Identifies the host-resolved root for attribution.
#[derive(Serialize, Deserialize)]
pub enum BlameSource {
    Project { project_id: String },
    Personal,
}

/// The complete set of privileged user-path calls.
#[derive(Serialize, Deserialize)]
pub enum Call {
    ApproveStage {
        ticket_id: TicketId,
        stage_number: u32,
        run: StageRunBasis,
        destination_override: Option<String>,
        prepared_message_edit: Option<String>,
    },
    CancelTicket {
        ticket_id: TicketId,
    },
    ArchiveTicket {
        ticket_id: TicketId,
    },
    /// Approves one workspace setup command of a project, as the user.
    ApproveSetupCommand {
        project_id: String,
        command: String,
    },
    RunBuildAsUser {
        ticket_id: TicketId,
        build_id: Uuid,
    },
    ListBuildRuns {
        ticket_id: TicketId,
    },
    ReadBuildRun {
        run_id: Uuid,
    },
    CancelBuildRun {
        run_id: Uuid,
    },
    CreateReviewAsUser {
        ticket_id: TicketId,
        stage_number: u32,
        request: String,
        schema_id: Option<ReviewSchemaId>,
    },
    SendUserTurn {
        session: DiscussSessionId,
        text: String,
        images: Vec<DiscussImageAttachment>,
    },
    AnswerPermission(WireAnswerPermission),
    AnswerElicitation(WireAnswerElicitation),
    CancelElicitation(WireCancelElicitation),
    CancelTurn {
        session: DiscussSessionId,
    },
    CancelSession {
        session: DiscussSessionId,
    },
    ResetSession {
        session: DiscussSessionId,
    },
    Enqueue {
        session: DiscussSessionId,
        text: String,
        attachments: Vec<WireAttachment>,
        restored_count: Option<usize>,
    },
    EditQueuedTurn {
        session: DiscussSessionId,
        id: u64,
        text: String,
    },
    DeleteQueuedTurn {
        session: DiscussSessionId,
        id: u64,
    },
    SteerQueue {
        session: DiscussSessionId,
        entry: Option<u64>,
    },
    RetryQueue {
        session: DiscussSessionId,
    },
    Blame {
        source: BlameSource,
        relative_path: String,
    },
}

/// The payload returned by a successful call.
#[derive(Serialize, Deserialize)]
pub enum CallSuccess {
    Approved,
    TicketCancelled { ticket: Ticket },
    TicketArchived { ticket_id: TicketId, pending: bool },
    SetupCommandApproved,
    BuildStarted { run: BuildRun },
    BuildRuns { runs: Vec<BuildRun> },
    BuildRun { run: BuildRun },
    BuildCancelled { run_id: Uuid },
    ReviewCreated { review: Review },
    TurnSent,
    PermissionAnswered,
    ElicitationAnswered,
    ElicitationCancelled,
    TurnCancelled,
    SessionCancelled,
    SessionReset,
    Enqueued { enqueued: bool },
    QueuedTurnEdited { edited: bool },
    QueuedTurnDeleted { deleted: bool },
    QueueSteered,
    QueueRetried,
    Blame { result: BlameResult },
}

/// A reply always retains the caller's identity and generation.
#[derive(Serialize, Deserialize)]
pub struct CallReply {
    pub correlation_id: Uuid,
    pub generation: u64,
    pub result: CallResult,
}

/// Closed outcomes for a call.
#[derive(Serialize, Deserialize)]
pub enum CallResult {
    Success(Box<CallSuccess>),
    NotAuthorized,
    /// The host failed the call; the cause is logged on the host.
    HostError,
}

impl CallRequest {
    /// Constructs a reply with the original correlation identity.
    pub fn reply(&self, result: CallResult) -> CallReply {
        CallReply {
            correlation_id: self.correlation_id,
            generation: self.generation,
            result,
        }
    }

    /// Rejects paths which cannot be confined to a project root.
    fn validate(&self) -> Result<(), ProjectError> {
        if let Call::Blame { relative_path, .. } = &self.call {
            let path = Path::new(relative_path);
            if path.as_os_str().is_empty()
                || relative_path.contains(['\\', ':'])
                || !path
                    .components()
                    .all(|part| matches!(part, Component::Normal(_)))
            {
                return Err(ProjectError::InvalidContextPath);
            }
        }
        Ok(())
    }
}

/// Encoding or decoding failed, or exceeded the maximum body size.
#[derive(Debug, ThisError)]
pub(super) enum CodecError {
    #[error("encoded body exceeds the limit")]
    Oversized,
    #[error("invalid encoded body")]
    Invalid,
    #[error("invalid path")]
    InvalidPath(#[source] ProjectError),
}

/// Encode without retaining an unbounded serialized body.
pub(super) fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>, CodecError> {
    struct Limited(Vec<u8>);
    impl Write for Limited {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if bytes.len() > MAX_CALL_BODY.saturating_sub(self.0.len()) {
                return Err(Error::other("body exceeds limit"));
            }
            self.0.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut output = Limited(Vec::new());
    serde_json::to_writer(&mut output, value).map_err(|error| {
        if error.is_io() {
            CodecError::Oversized
        } else {
            CodecError::Invalid
        }
    })?;
    Ok(output.0)
}

/// Decode only a complete, bounded body.
fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, CodecError> {
    if bytes.len() > MAX_CALL_BODY {
        return Err(CodecError::Oversized);
    }
    serde_json::from_slice(bytes).map_err(|_| CodecError::Invalid)
}

/// Decode and validate a request before it can reach a handler.
pub(super) fn decode_request(bytes: &[u8]) -> Result<CallRequest, CodecError> {
    let request: CallRequest = decode(bytes)?;
    request.validate().map_err(CodecError::InvalidPath)?;
    Ok(request)
}

/// Decode a reply from the authenticated host.
pub(super) fn decode_reply(bytes: &[u8]) -> Result<CallReply, CodecError> {
    decode(bytes)
}

/// Maximum encoded feed message size, including JSON framing.
pub(super) const MAX_FEED_BYTES: usize = 512 * 1024;

/// A cursor identifies the next event in one host session epoch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TranscriptCursor {
    pub epoch: u64,
    pub offset: u64,
}

/// One connection's requested feed. Replacing a subscription drops its old receiver.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum FeedSelection {
    Transcript {
        session: DiscussSessionId,
        cursor: Option<TranscriptCursor>,
    },
    Signals {
        sessions: Vec<DiscussSessionId>,
    },
    ChatStates {
        subjects: Vec<ChatSubject>,
    },
    BuildOutput {
        ticket: TicketId,
        run: Uuid,
    },
    /// The host's work-domain broadcasts, which keep a following store current.
    Broadcasts,
}

/// Subscription commands and updates are scoped to the indicated connection generation.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum FeedMessage {
    Subscribe {
        generation: u64,
        subscription: Uuid,
        selection: FeedSelection,
    },
    Unsubscribe {
        generation: u64,
        subscription: Uuid,
    },
    Update {
        generation: u64,
        subscription: Uuid,
        update: FeedUpdate,
    },
    Refused {
        generation: u64,
        subscription: Uuid,
        refusal: FeedRefusal,
    },
}

/// A snapshot replaces retained transcript state; a suffix resumes from a valid cursor.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum TranscriptUpdate {
    Snapshot {
        start: TranscriptCursor,
        next: TranscriptCursor,
        events: Vec<DiscussStreamEvent>,
    },
    Suffix {
        start: TranscriptCursor,
        next: TranscriptCursor,
        events: Vec<DiscussStreamEvent>,
    },
}

/// Bounded retained transcript events for one host session epoch.
pub(super) struct TranscriptBuffer {
    epoch: u64,
    next: u64,
    bytes: usize,
    events: VecDeque<(DiscussStreamEvent, usize)>,
}

impl TranscriptBuffer {
    /// Begin a new epoch when the host session's event offsets reset.
    pub(super) fn new(epoch: u64, offset: u64) -> Self {
        Self {
            epoch,
            next: offset,
            bytes: 0,
            events: VecDeque::new(),
        }
    }

    /// Retain an event or reject it without advancing the cursor.
    pub(super) fn push(&mut self, event: DiscussStreamEvent) -> Result<(), FeedError> {
        let size = bounded(&event)?.len();
        if size > MAX_FEED_BYTES / 2 {
            return Err(FeedError::TooLarge);
        }
        let next = self.next.checked_add(1).ok_or(FeedError::Invalid)?;
        while self.bytes.saturating_add(size) > MAX_FEED_BYTES / 2 {
            let Some((_, removed)) = self.events.pop_front() else {
                return Err(FeedError::TooLarge);
            };
            self.bytes -= removed;
        }
        self.events.push_back((event, size));
        self.bytes += size;
        self.next = next;
        Ok(())
    }

    /// Resume only within the retained epoch and range; otherwise replace with a snapshot.
    pub(super) fn read(&self, cursor: Option<TranscriptCursor>) -> TranscriptUpdate {
        let first = self.next - self.events.len() as u64;
        let resumed =
            cursor.filter(|cursor| cursor.epoch == self.epoch && (first..=self.next).contains(&cursor.offset));
        let start = resumed.unwrap_or(TranscriptCursor {
            epoch: self.epoch,
            offset: first,
        });
        let next = TranscriptCursor {
            epoch: self.epoch,
            offset: self.next,
        };
        let events = self
            .events
            .iter()
            .skip((start.offset - first) as usize)
            .map(|(event, _)| event.clone())
            .collect();
        if resumed.is_some() {
            TranscriptUpdate::Suffix { start, next, events }
        } else {
            TranscriptUpdate::Snapshot { start, next, events }
        }
    }
}

/// A decision identity remains stable until the host resolves the request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum DecisionId {
    Permission(String),
    Elicitation(String),
}

/// Host state replaces the client's pending decisions and queue after reconnect.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignalSnapshot {
    pub pending: Vec<DiscussStreamEvent>,
    pub queue: Vec<QueueEntry>,
}

/// A queue row uses the bridge's stable entry identity, not its dispatch identity.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueueEntry {
    pub id: u64,
    pub text: String,
    pub claimed: bool,
}

/// Changes are reconciled against a fresh host snapshot after reconnect or lag.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum SignalUpdate {
    Snapshot(SignalSnapshot),
    Resolved(DecisionId),
    QueueStarted {
        dispatch: u64,
        generation: u64,
        offset: u64,
    },
    QueueFinished {
        dispatch: u64,
        generation: u64,
        offset: u64,
        outcome: QueueResult,
    },
}

/// Outcome of the bridge's queued batch dispatch.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub enum QueueResult {
    Accepted,
    Failed,
    Deferred,
}

/// Idle requires positive host evidence; unknown is not an idle chat.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum ChatMark {
    Unknown,
    NoChat,
    Idle { evidence: IdleEvidence },
    Working,
    BuildRunning,
    SubagentsWorking { count: u32 },
    NeedsDecision,
}

/// Evidence of an observed end of work, rather than merely an inactive turn flag.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum IdleEvidence {
    StopReason,
    HostIdleRevision(u64),
}

/// An output update contains text only, never the host's log paths.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildOutput {
    pub stdout: String,
    pub stderr: String,
    pub unavailable: bool,
    pub watch_failed: bool,
}

/// One update of a feed.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum FeedUpdate {
    Transcript {
        session: DiscussSessionId,
        update: TranscriptUpdate,
    },
    Signals {
        session: DiscussSessionId,
        update: SignalUpdate,
    },
    ChatState {
        subject: ChatSubject,
        revision: u64,
        mark: ChatMark,
    },
    Broadcast(Box<YachBroadcast>),
    /// The feed has just started or lost broadcasts; the follower reads everything again.
    BroadcastsReset,
    BuildOutput {
        run: Uuid,
        tail: BuildOutput,
    },
}

/// A ticket can have no current chat; project conversations have a session identity.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum ChatSubject {
    Ticket(TicketId),
    Session(DiscussSessionId),
}

/// Invalid, oversized or unavailable feed data is never accepted as a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeedError {
    Invalid,
    TooLarge,
    Unavailable,
    NotAuthorized,
}

/// A subscription refusal that does not end the pipe.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FeedRefusal {
    NotAuthorized,
    Unavailable,
    Invalid,
    TooLarge,
}

impl From<FeedError> for FeedRefusal {
    fn from(error: FeedError) -> Self {
        match error {
            FeedError::NotAuthorized => Self::NotAuthorized,
            FeedError::Unavailable => Self::Unavailable,
            FeedError::Invalid => Self::Invalid,
            FeedError::TooLarge => Self::TooLarge,
        }
    }
}

/// Encode a valid feed message within the shared wire limit.
pub fn encode_feed(message: &FeedMessage) -> Result<Vec<u8>, FeedError> {
    validate_feed(message)?;
    bounded(message)
}

fn bounded<T: Serialize>(value: &T) -> Result<Vec<u8>, FeedError> {
    encode(value).map_err(|error| match error {
        CodecError::Oversized => FeedError::TooLarge,
        _ => FeedError::Invalid,
    })
}

/// Reject oversized, malformed, unknown or trailing feed input.
pub fn decode_feed(bytes: &[u8]) -> Result<FeedMessage, FeedError> {
    if bytes.len() > MAX_FEED_BYTES {
        return Err(FeedError::TooLarge);
    }
    let message = serde_json::from_slice(bytes).map_err(|_| FeedError::Invalid)?;
    validate_feed(&message)?;
    Ok(message)
}

fn validate_feed(message: &FeedMessage) -> Result<(), FeedError> {
    if let FeedMessage::Update {
        update: FeedUpdate::Transcript { update, .. },
        ..
    } = message
    {
        let (start, next, events) = match update {
            TranscriptUpdate::Snapshot { start, next, events } | TranscriptUpdate::Suffix { start, next, events } => {
                (start, next, events)
            }
        };
        if start.epoch != next.epoch || next.offset.checked_sub(start.offset) != u64::try_from(events.len()).ok() {
            return Err(FeedError::Invalid);
        }
    }
    if let FeedMessage::Update {
        update: FeedUpdate::Signals { session, update },
        ..
    } = message
    {
        let pending = |event: &DiscussStreamEvent| match event {
            DiscussStreamEvent::PermissionRequested { discuss_session_id, .. }
            | DiscussStreamEvent::ElicitationRequested { discuss_session_id, .. } => discuss_session_id == session,
            _ => false,
        };
        let valid = match update {
            SignalUpdate::Snapshot(snapshot) => snapshot.pending.iter().all(pending),
            SignalUpdate::Resolved(_) | SignalUpdate::QueueStarted { .. } | SignalUpdate::QueueFinished { .. } => true,
        };
        if !valid {
            return Err(FeedError::Invalid);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn transcript(start: TranscriptCursor, next: TranscriptCursor) -> FeedMessage {
        FeedMessage::Update {
            generation: 1,
            subscription: Uuid::nil(),
            update: FeedUpdate::Transcript {
                session: Uuid::nil().to_string().parse().expect("valid session id"),
                update: TranscriptUpdate::Snapshot {
                    start,
                    next,
                    events: Vec::new(),
                },
            },
        }
    }

    #[test]
    fn transcript_cursors_require_one_epoch_and_exact_event_count() {
        let start = TranscriptCursor { epoch: 1, offset: 4 };
        assert!(encode_feed(&transcript(start, start)).is_ok());
        assert_eq!(
            encode_feed(&transcript(start, TranscriptCursor { epoch: 2, offset: 4 })),
            Err(FeedError::Invalid)
        );
        assert_eq!(
            encode_feed(&transcript(start, TranscriptCursor { epoch: 1, offset: 5 })),
            Err(FeedError::Invalid)
        );
        assert_eq!(
            encode_feed(&transcript(start, TranscriptCursor { epoch: 1, offset: 3 })),
            Err(FeedError::Invalid)
        );
    }
}
