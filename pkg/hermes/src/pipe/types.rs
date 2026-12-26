//! The wire both ends of the pipe share. Calls: what a client may ask of its host and the
//! host's replies. Feeds: what a client may follow on its host and the updates the host
//! sends. Both with their bounded encoding.

use std::{
    collections::BTreeMap,
    io::{Error, Write},
    path::{Component, Path},
};

use aves::auth::MachineIssuerId;
use corv::{
    AnswerElicitationInput, AnswerPermissionInput, CancelElicitationInput, DiscussElicitationAnswer,
    DiscussImageAttachment, DiscussPermissionOption, DiscussResourceLink, DiscussSessionId, DiscussStreamEvent,
    ElicitationRequestId, PermissionRequestId,
};
use hades::gate::StageRunBasis;
use hades::project::{BlameResult, BuildTargetMachine, ProjectError};
use hades::reviews::{DecisionKind, FindingId, Review, ReviewId, ReviewSchemaId};
use hades::ticket::{BuildChoice, BuildRun, Ticket, TicketId};
use hades::user::WorkshopRoom;
use hades::utils::events::YachBroadcast;
use hades::workshop::BuildPayload;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use thiserror::Error as ThisError;
use uuid::Uuid;

use super::payloads::{
    BuildLinkSummary, HostFeatures, RepositoryEntry, RepositoryUnavailable, ScopeSelection, TerminalAppRun,
    TerminalInputItem, TerminalRefusal, TerminalSessionId, TerminalSize, TerminalSnapshot,
};
use crate::discuss::QueuedAttachment;
use crate::{ConnectionRecord, SessionSnapshot, VoiceAdmissionRefusal, VoiceAttachment};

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
// A 4 MiB image from the mobile picker expands to over 5 MiB in a base64 JSON call.
pub(super) const MAX_CALL_BODY: usize = 6 * 1024 * 1024;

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
#[serde(deny_unknown_fields)]
pub enum Call {
    ReadNamedMachines {},
    ListChatFiles {
        session: DiscussSessionId,
        project_id: Option<String>,
        ticket_id: Option<TicketId>,
        stage: Option<u32>,
    },
    ReadChatFile {
        project_id: String,
        ticket_id: Option<TicketId>,
        stage: Option<u32>,
        session: Option<DiscussSessionId>,
        path: String,
    },
    ReadChatImage {
        session: DiscussSessionId,
        path: String,
    },
    VoteNo {
        ticket_id: TicketId,
        stage_number: u32,
        execution_id: aves::flow::FlowExecutionId,
    },
    OverrideGate {
        ticket_id: TicketId,
        stage_number: u32,
    },
    ApproveStage {
        ticket_id: TicketId,
        stage_number: u32,
        run: StageRunBasis,
        destination_override: Option<String>,
        prepared_message_edit: Option<String>,
    },
    RerunMergeBack {
        ticket_id: TicketId,
        stage_number: u32,
        destination: Option<String>,
    },
    ConfirmMergeBack {
        ticket_id: TicketId,
        stage_number: u32,
        attempt_id: Uuid,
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
        #[serde(default)]
        answers: BTreeMap<String, String>,
        #[serde(default)]
        target: Option<BuildChoice>,
        #[serde(default)]
        fallback_of: Option<Uuid>,
    },
    ListBuildRuns {
        ticket_id: TicketId,
        #[serde(default)]
        remote_builds: bool,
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
    DecideFindingAsUser {
        finding_id: FindingId,
        decision: DecisionKind,
        reason: Option<String>,
    },
    FinalizeReviewAsUser {
        ticket_id: TicketId,
        review_id: ReviewId,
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
        /// The sender's identity for this draft; the host queues one submission once.
        #[serde(default)]
        submission: Option<Uuid>,
    },
    Voice {
        session: DiscussSessionId,
        attachment: VoiceAttachment,
        submission: Option<Uuid>,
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
    OpenTerminal {
        app_run: TerminalAppRun,
        project_id: String,
        size: TerminalSize,
    },
    TerminalInput {
        app_run: TerminalAppRun,
        session: TerminalSessionId,
        items: Vec<TerminalInputItem>,
    },
    ResizeTerminal {
        app_run: TerminalAppRun,
        session: TerminalSessionId,
        size: TerminalSize,
    },
    CloseTerminal {
        app_run: TerminalAppRun,
    },
    ListRepositoryFolder {
        project_id: String,
        folder: String,
    },
    ReadRepositoryFile {
        project_id: String,
        path: String,
    },
    ListLinkedPhaseSets {
        project_id: String,
    },
    EnsureScopeSession {
        scope: ScopeSelection,
    },
    OpenResearcherSession {
        room: WorkshopRoom,
    },
    ListBuildLinks {},
    SaveBuild {
        work_item_id: Option<Uuid>,
        payload: BuildPayload,
    },
    DeleteBuild {
        work_item_id: Uuid,
    },
    LinkBuild {
        work_item_id: Uuid,
        project_id: String,
        revision: i64,
    },
    UnlinkBuild {
        work_item_id: Uuid,
        project_id: String,
    },
}

/// The payload returned by a successful call.
#[derive(Serialize, Deserialize)]
pub enum CallSuccess {
    NamedMachines {
        status: aves::machine::MachineStatus,
        names: BTreeMap<String, String>,
    },
    ChatFiles {
        files: super::host_calls::ChatWorkspaceFiles,
    },
    GateDecisionRecorded,
    ChatFile {
        content: String,
    },
    ChatImage {
        data: String,
    },
    Approved,
    MergeBackAccepted,
    TicketCancelled {
        ticket: Ticket,
    },
    TicketArchived {
        ticket_id: TicketId,
        pending: bool,
    },
    SetupCommandApproved,
    BuildStarted {
        run: BuildRun,
    },
    BuildRuns {
        runs: Vec<BuildRun>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        targets: Option<Vec<BuildTargetMachine>>,
    },
    BuildRun {
        run: BuildRun,
    },
    BuildCancelled {
        run_id: Uuid,
    },
    ReviewCreated {
        review: Review,
    },
    ReviewActionRecorded,
    TurnSent,
    PermissionAnswered,
    ElicitationAnswered,
    ElicitationCancelled,
    TurnCancelled,
    SessionCancelled,
    SessionReset,
    Enqueued {
        enqueued: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        submission: Option<Uuid>,
    },
    Voiced {
        enqueued: bool,
        submission: Option<Uuid>,
    },
    VoiceRefused {
        refusal: VoiceAdmissionRefusal,
    },
    QueuedTurnEdited {
        edited: bool,
    },
    QueuedTurnDeleted {
        deleted: bool,
    },
    QueueSteered,
    QueueRetried,
    Blame {
        result: BlameResult,
    },
    TerminalOpened {
        session: TerminalSessionId,
        size: TerminalSize,
        max_columns: u16,
        max_rows: u16,
    },
    TerminalRefused {
        refusal: TerminalRefusal,
    },
    TerminalAccepted,
    RepositoryFolder {
        entries: Vec<RepositoryEntry>,
        truncated: bool,
    },
    RepositoryFile {
        content: String,
    },
    RepositoryFileTooLarge {
        limit: u64,
    },
    RepositoryUnavailable {
        reason: RepositoryUnavailable,
    },
    ScopeSession {
        session: DiscussSessionId,
    },
    ResearcherSession {
        session: DiscussSessionId,
    },
    BuildLinks {
        links: Vec<BuildLinkSummary>,
    },
    LinkedPhaseSets {
        sets: Vec<hades::workshop::LinkedStageSet>,
    },
    BuildSaved {
        work_item_id: Uuid,
    },
    BuildDeleted,
    BuildLinked {
        link: BuildLinkSummary,
    },
}

/// A reply always retains the caller's identity and generation.
#[derive(Serialize, Deserialize)]
pub struct CallReply {
    pub correlation_id: Uuid,
    pub generation: u64,
    pub result: CallResult,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub features: Option<HostFeatures>,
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
            features: None,
        }
    }

    /// Rejects paths which cannot be confined to a project root.
    fn validate(&self) -> Result<(), ProjectError> {
        let relative_path = match &self.call {
            Call::Blame { relative_path, .. } => Some(relative_path),
            Call::ReadRepositoryFile { path, .. } => Some(path),
            Call::ListRepositoryFolder { folder, .. } if !folder.is_empty() => Some(folder),
            _ => None,
        };
        if let Some(relative_path) = relative_path {
            let path = Path::new(relative_path);
            if path.as_os_str().is_empty()
                || relative_path.contains(['\\', ':', '\0'])
                || (!matches!(&self.call, Call::Blame { .. })
                    && relative_path
                        .split('/')
                        .any(|part| part.is_empty() || part == "." || part == ".."))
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
    encode_limited(value, MAX_CALL_BODY)
}

fn encode_limited<T: Serialize>(value: &T, limit: usize) -> Result<Vec<u8>, CodecError> {
    struct Limited(Vec<u8>, usize);
    impl Write for Limited {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if bytes.len() > self.1.saturating_sub(self.0.len()) {
                return Err(Error::other("body exceeds limit"));
            }
            self.0.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut output = Limited(Vec::new(), limit);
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
    /// Full inputs for named sessions; an empty scope requests only notification metadata.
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
    Terminal {
        app_run: TerminalAppRun,
        session: TerminalSessionId,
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

impl TranscriptUpdate {
    /// Copy one wire-sized batch from the host's retained conversation, not a subscriber cache.
    pub(super) fn batch(
        snapshot: &SessionSnapshot,
        cursor: Option<TranscriptCursor>,
    ) -> Option<(Self, TranscriptCursor)> {
        let epoch = snapshot.connection_generation;
        let first = snapshot.truncated_events.max(snapshot.epoch_start_offset);
        let end = snapshot.truncated_events + snapshot.events.len() as u64;
        let resumed = cursor.filter(|cursor| cursor.epoch == epoch && (first..=end).contains(&cursor.offset));
        if resumed.is_some_and(|cursor| cursor.offset == end) {
            return None;
        }
        let mut replace = resumed.is_none();
        let mut start = resumed.unwrap_or(TranscriptCursor { epoch, offset: first });
        let mut bytes = 0;
        let mut events = Vec::new();
        for event in snapshot
            .events
            .iter()
            .skip((start.offset - snapshot.truncated_events) as usize)
        {
            let size = bounded(event.as_ref())
                .ok()
                .map(|encoded| encoded.len() + 1);
            match size.filter(|size| *size <= MAX_FEED_BYTES / 2) {
                Some(size) if bytes + size <= MAX_FEED_BYTES / 2 => {
                    bytes += size;
                    events.push((**event).clone());
                }
                // An unrepresentable event creates a gap, but must not stall later events.
                None if events.is_empty() => {
                    start.offset += 1;
                    replace = true;
                }
                _ => break,
            }
        }
        let next = TranscriptCursor {
            epoch,
            offset: start.offset + events.len() as u64,
        };
        let update = if replace {
            Self::Snapshot { start, next, events }
        } else {
            Self::Suffix { start, next, events }
        };
        Some((update, next))
    }
}

/// A decision identity remains stable until the host resolves the request.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum DecisionId {
    Permission(String),
    Elicitation(String),
}

/// A notification-relevant change to the host's Discuss sessions.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum NotificationSignal {
    Pending {
        session: DiscussSessionId,
        request: DecisionId,
    },
    Resolved {
        session: DiscussSessionId,
        request: DecisionId,
    },
    SessionFailed {
        session: DiscussSessionId,
    },
}

/// The currently proven host and its selection generation.
#[derive(Clone, Debug, PartialEq)]
pub struct HostBinding {
    pub generation: u64,
    pub host: MachineIssuerId,
}

/// The host bridge's current connection and its generation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectionSnapshot {
    pub generation: u64,
    pub record: ConnectionRecord,
}

/// Host state replaces the client's pending decisions and queue after reconnect.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignalSnapshot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection: Option<ConnectionSnapshot>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accepted_submissions: Vec<Uuid>,
    #[serde(default)]
    pub recipients: Vec<crate::MessageRecipient>,
    pub pending: Vec<DiscussStreamEvent>,
    pub queue: Vec<QueueEntry>,
}

/// A queue row uses the bridge's stable entry identity, not its dispatch identity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueueEntry {
    pub id: u64,
    pub text: String,
    pub claimed: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub voice: bool,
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
        #[serde(default, skip_serializing_if = "Option::is_none")]
        voice_submission: Option<Uuid>,
    },
}

/// Outcome of the bridge's queued batch dispatch.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub enum QueueResult {
    Accepted,
    Failed,
    Deferred,
}

#[cfg(test)]
mod voice_signal_tests {
    use super::{QueueResult, SignalUpdate};

    #[test]
    fn queue_finished_accepts_legacy_wire_and_round_trips_submission() {
        let legacy = r#"{"QueueFinished":{"dispatch":1,"generation":2,"offset":3,"outcome":"Failed"}}"#;
        let signal: SignalUpdate = serde_json::from_str(legacy).unwrap();
        assert!(matches!(
            signal,
            SignalUpdate::QueueFinished {
                voice_submission: None,
                ..
            }
        ));
        let id = uuid::Uuid::new_v4();
        let signal = SignalUpdate::QueueFinished {
            dispatch: 1,
            generation: 2,
            offset: 3,
            outcome: QueueResult::Failed,
            voice_submission: Some(id),
        };
        let encoded = serde_json::to_string(&signal).unwrap();
        let decoded: SignalUpdate = serde_json::from_str(&encoded).unwrap();
        assert!(matches!(decoded, SignalUpdate::QueueFinished { voice_submission: Some(actual), .. } if actual == id));
    }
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
    Notification(NotificationSignal),
    BuildOutput {
        run: Uuid,
        tail: BuildOutput,
    },
    TerminalScreen {
        session: TerminalSessionId,
        snapshot: TerminalSnapshot,
    },
    TerminalEnded {
        session: TerminalSessionId,
    },
    TerminalOversize {
        session: TerminalSessionId,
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
    encode_limited(value, MAX_FEED_BYTES).map_err(|error| match error {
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
    use super::super::payloads::{
        MAX_TERMINAL_CELL_BYTES, MAX_TERMINAL_COLUMNS, MAX_TERMINAL_ROWS, MAX_TERMINAL_SNAPSHOT_BYTES, TerminalCursor,
        TerminalCursorShape, TerminalNamedKey, TerminalRow, TerminalRun, TerminalStyle,
    };
    use super::*;
    use crate::DiscussBridge;
    use aves::machine::types::{MachineInventory, MachineRecord, MachineStatus, OnlineState, PeerAvailability};
    use base64::{Engine as _, engine::general_purpose::STANDARD};

    #[test]
    fn paired_host_calls_and_successes_round_trip() {
        let id = Uuid::nil();
        let session = TerminalSessionId("terminal".into());
        let app_run = TerminalAppRun("run".into());
        let size = TerminalSize { columns: 80, rows: 24 };
        let project = String::from("project");
        let calls = vec![
            Call::ReadNamedMachines {},
            Call::OpenTerminal {
                app_run: app_run.clone(),
                project_id: project.clone(),
                size,
            },
            Call::TerminalInput {
                app_run: app_run.clone(),
                session: session.clone(),
                items: vec![
                    TerminalInputItem::Text("a".into()),
                    TerminalInputItem::Key(TerminalNamedKey::Return),
                    TerminalInputItem::Text("b".into()),
                ],
            },
            Call::ResizeTerminal {
                app_run: app_run.clone(),
                session: session.clone(),
                size,
            },
            Call::CloseTerminal { app_run },
            Call::ListRepositoryFolder {
                project_id: project.clone(),
                folder: String::new(),
            },
            Call::ReadRepositoryFile {
                project_id: project.clone(),
                path: "src/main.rs".into(),
            },
            Call::ListLinkedPhaseSets {
                project_id: project.clone(),
            },
            Call::EnsureScopeSession {
                scope: ScopeSelection::Project {
                    project_id: project.clone(),
                },
            },
            Call::OpenResearcherSession {
                room: WorkshopRoom::Build,
            },
            Call::ListBuildLinks {},
            Call::SaveBuild {
                work_item_id: Some(id),
                payload: BuildPayload {
                    payload_version: 1,
                    name: "build".into(),
                    steps: vec![],
                },
            },
            Call::DeleteBuild { work_item_id: id },
            Call::LinkBuild {
                work_item_id: id,
                project_id: project.clone(),
                revision: 1,
            },
            Call::UnlinkBuild {
                work_item_id: id,
                project_id: project.clone(),
            },
        ];
        for call in calls {
            let request = CallRequest {
                correlation_id: id,
                generation: 1,
                call,
            };
            let bytes = encode(&request).unwrap();
            let decoded = decode_request(&bytes).unwrap();
            assert_eq!(
                serde_json::to_value(&request).unwrap(),
                serde_json::to_value(decoded).unwrap()
            );
        }
        let link = BuildLinkSummary {
            id: "build".into(),
            project_id: project,
            revision: 1,
            pending_revision: Some(2),
            pending_reason: None,
        };
        let discuss = DiscussSessionId::new();
        let machine_key = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";
        let successes = vec![
            CallSuccess::NamedMachines {
                status: MachineStatus {
                    inventory: MachineInventory {
                        local: MachineRecord {
                            machine_key: machine_key.into(),
                            name: "host".into(),
                        },
                    },
                    transport_identity: machine_key.parse().unwrap(),
                    peers: PeerAvailability {
                        admitted_remote_machines: vec!["peer-key".into()],
                        online: OnlineState::Unavailable,
                    },
                },
                names: BTreeMap::from([("peer-key".into(), "Peer machine".into())]),
            },
            CallSuccess::TerminalOpened {
                session,
                size,
                max_columns: 80,
                max_rows: 24,
            },
            CallSuccess::TerminalRefused {
                refusal: TerminalRefusal::Capacity,
            },
            CallSuccess::TerminalAccepted,
            CallSuccess::RepositoryFolder {
                entries: vec![RepositoryEntry {
                    name: "a".into(),
                    path: "a".into(),
                    is_directory: false,
                }],
                truncated: true,
            },
            CallSuccess::RepositoryFile {
                content: "contents".into(),
            },
            CallSuccess::RepositoryFileTooLarge { limit: 42 },
            CallSuccess::RepositoryUnavailable {
                reason: RepositoryUnavailable::NotFound,
            },
            CallSuccess::ScopeSession { session: discuss },
            CallSuccess::ResearcherSession { session: discuss },
            CallSuccess::BuildLinks {
                links: vec![link.clone()],
            },
            CallSuccess::LinkedPhaseSets {
                sets: vec![hades::workshop::LinkedStageSet {
                    work_item_id: "set".into(),
                    name: "set".into(),
                    revision: 1,
                    stages: vec![],
                    publication: None,
                }],
            },
            CallSuccess::BuildSaved { work_item_id: id },
            CallSuccess::BuildDeleted,
            CallSuccess::BuildLinked { link },
        ];
        for success in successes {
            let bytes = encode(&success).unwrap();
            let decoded: CallSuccess = decode(&bytes).unwrap();
            if let CallSuccess::NamedMachines { status, names } = &decoded {
                assert_eq!(status.inventory.local.name, "host");
                assert_eq!(status.peers.admitted_remote_machines, ["peer-key"]);
                assert_eq!(names.get("peer-key").map(String::as_str), Some("Peer machine"));
            }
            assert_eq!(
                serde_json::to_value(success).unwrap(),
                serde_json::to_value(decoded).unwrap()
            );
        }
    }

    #[test]
    fn reply_features_are_optional_and_independent() {
        let mut reply = CallRequest {
            correlation_id: Uuid::nil(),
            generation: 1,
            call: Call::ListBuildLinks {},
        }
        .reply(CallResult::HostError);
        let legacy = encode(&reply).unwrap();
        assert!(decode_reply(&legacy).unwrap().features.is_none());
        assert!(
            serde_json::from_slice::<serde_json::Value>(&legacy)
                .unwrap()
                .get("features")
                .is_none()
        );
        reply.features = Some(HostFeatures {
            project: false,
            scope_sessions: false,
            builds: true,
            machine_names: false,
        });
        assert_eq!(decode_reply(&encode(&reply).unwrap()).unwrap().features, reply.features);
    }

    #[test]
    fn repository_paths_are_confined_and_only_folder_accepts_empty() {
        for path in ["", "../a", "/a", "a/../b", "a/./b", "a//b", "a\\b", "C:a", "./a"] {
            let request = CallRequest {
                correlation_id: Uuid::nil(),
                generation: 1,
                call: Call::ReadRepositoryFile {
                    project_id: "p".into(),
                    path: path.into(),
                },
            };
            assert!(decode_request(&encode(&request).unwrap()).is_err(), "{path}");
        }
        for folder in ["../a", "/a", "a/../b", "a/./b", "a//b", "a\\b", "C:a", "./a"] {
            let request = CallRequest {
                correlation_id: Uuid::nil(),
                generation: 1,
                call: Call::ListRepositoryFolder {
                    project_id: "p".into(),
                    folder: folder.into(),
                },
            };
            assert!(decode_request(&encode(&request).unwrap()).is_err(), "{folder}");
        }
        for folder in ["", "src/nested"] {
            let request = CallRequest {
                correlation_id: Uuid::nil(),
                generation: 1,
                call: Call::ListRepositoryFolder {
                    project_id: "p".into(),
                    folder: folder.into(),
                },
            };
            assert!(decode_request(&encode(&request).unwrap()).is_ok());
        }
    }

    #[test]
    fn maximum_terminal_snapshot_fits_with_escaped_cells_and_full_styles() {
        let size = TerminalSize {
            columns: MAX_TERMINAL_COLUMNS,
            rows: MAX_TERMINAL_ROWS,
        };
        let style = TerminalStyle {
            foreground: Some(15),
            background: Some(15),
            bold: true,
            italic: true,
            underline: true,
            inverse: true,
            dim: true,
        };
        let runs = (0..size.columns)
            .map(|column| TerminalRun {
                text: "\u{0001}".repeat(MAX_TERMINAL_CELL_BYTES),
                style: TerminalStyle {
                    foreground: Some(14 + (column % 2) as u8),
                    ..style
                },
            })
            .collect();
        let snapshot = TerminalSnapshot {
            size,
            rows: vec![TerminalRow { runs }; usize::from(size.rows)],
            cursor: TerminalCursor {
                row: size.rows - 1,
                column: size.columns - 1,
                shown: true,
                shape: TerminalCursorShape::Underline,
            },
        };
        assert!(serde_json::to_vec(&snapshot).unwrap().len() <= MAX_TERMINAL_SNAPSHOT_BYTES);
        // JSON spells false one byte longer than true, so also bound that encoding.
        let mut longest = snapshot.clone();
        longest.cursor.shown = false;
        for row in &mut longest.rows {
            for run in &mut row.runs {
                run.style.foreground = None;
                run.style.background = None;
                run.style.bold = false;
                run.style.italic = false;
                run.style.underline = false;
                run.style.inverse = false;
                run.style.dim = false;
            }
        }
        assert!(serde_json::to_vec(&longest).unwrap().len() <= MAX_TERMINAL_SNAPSHOT_BYTES);
        assert!(MAX_TERMINAL_SNAPSHOT_BYTES < MAX_FEED_BYTES);
        let session = TerminalSessionId("terminal".into());
        let selection = FeedMessage::Subscribe {
            generation: 1,
            subscription: Uuid::nil(),
            selection: FeedSelection::Terminal {
                app_run: TerminalAppRun("run".into()),
                session: session.clone(),
            },
        };
        let screen = FeedMessage::Update {
            generation: 1,
            subscription: Uuid::nil(),
            update: FeedUpdate::TerminalScreen {
                session: session.clone(),
                snapshot,
            },
        };
        let ended = FeedMessage::Update {
            generation: 1,
            subscription: Uuid::nil(),
            update: FeedUpdate::TerminalEnded {
                session: session.clone(),
            },
        };
        let oversize = FeedMessage::Update {
            generation: 1,
            subscription: Uuid::nil(),
            update: FeedUpdate::TerminalOversize { session },
        };
        for message in [selection, screen, ended, oversize] {
            let encoded = encode_feed(&message).unwrap();
            let decoded = decode_feed(&encoded).unwrap();
            assert_eq!(
                serde_json::to_value(message).unwrap(),
                serde_json::to_value(decoded).unwrap()
            );
        }
    }

    #[test]
    fn voice_wire_is_solo_and_fits_the_call_bound() {
        let request = CallRequest {
            correlation_id: Uuid::nil(),
            generation: 1,
            call: Call::Voice {
                session: DiscussSessionId::new(),
                attachment: VoiceAttachment {
                    mime_type: crate::VOICE_MIME_TYPE.into(),
                    data: STANDARD.encode(vec![1; crate::VOICE_MAX_BYTES]),
                },
                submission: Some(Uuid::nil()),
            },
        };
        let bytes = encode(&request).unwrap();
        assert!(matches!(decode_request(&bytes).unwrap().call, Call::Voice { .. }));
        let mut value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        value["call"]["Voice"]["text"] = serde_json::json!("not allowed");
        assert!(decode_request(&serde_json::to_vec(&value).unwrap()).is_err());
        value["call"]["Voice"]
            .as_object_mut()
            .unwrap()
            .remove("text");
        value["call"]["Voice"]["attachments"] = serde_json::json!([]);
        assert!(decode_request(&serde_json::to_vec(&value).unwrap()).is_err());
    }

    #[test]
    fn legacy_signal_and_queue_fields_default_and_new_fields_round_trip() {
        let legacy = r#"{"pending":[],"queue":[{"id":1,"text":"","claimed":false}]}"#;
        let snapshot: SignalSnapshot = serde_json::from_str(legacy).unwrap();
        assert!(snapshot.connection.is_none());
        assert!(!snapshot.queue[0].voice);
        let snapshot = SignalSnapshot {
            connection: Some(ConnectionSnapshot {
                generation: 3,
                record: ConnectionRecord {
                    revision: 2,
                    worker_ready: true,
                    audio_input: true,
                },
            }),
            queue: vec![QueueEntry {
                id: 1,
                text: String::new(),
                claimed: false,
                voice: true,
            }],
            ..snapshot
        };
        let decoded: SignalSnapshot = serde_json::from_slice(&serde_json::to_vec(&snapshot).unwrap()).unwrap();
        assert_eq!(decoded.connection, snapshot.connection);
        assert!(decoded.queue[0].voice);
    }

    #[test]
    fn default_signal_fields_keep_the_previous_wire_shape() {
        let snapshot = SignalSnapshot {
            connection: None,
            accepted_submissions: Vec::new(),
            recipients: Vec::new(),
            pending: Vec::new(),
            queue: vec![QueueEntry {
                id: 1,
                text: String::new(),
                claimed: false,
                voice: false,
            }],
        };
        let previous = serde_json::json!({
            "recipients": [],
            "pending": [],
            "queue": [{"id": 1, "text": "", "claimed": false}]
        });
        let encoded = serde_json::to_value(&snapshot).unwrap();
        assert_eq!(encoded, previous);
        let decoded: SignalSnapshot = serde_json::from_value(previous).unwrap();
        assert!(decoded.connection.is_none());
        assert!(!decoded.queue[0].voice);
    }

    #[test]
    fn old_build_calls_and_reply_decode() {
        let call: Call = serde_json::from_str(r#"{"RunBuildAsUser":{"ticket_id":"ticket","build_id":"00000000-0000-0000-0000-000000000000","answers":{}}}"#).unwrap();
        assert!(matches!(
            call,
            Call::RunBuildAsUser {
                target: None,
                fallback_of: None,
                ..
            }
        ));
        let call: Call = serde_json::from_str(r#"{"ListBuildRuns":{"ticket_id":"ticket"}}"#).unwrap();
        assert!(matches!(
            call,
            Call::ListBuildRuns {
                remote_builds: false,
                ..
            }
        ));
        let reply: CallSuccess = serde_json::from_str(r#"{"BuildRuns":{"runs":[]}}"#).unwrap();
        assert!(matches!(reply, CallSuccess::BuildRuns { targets: None, .. }));
    }

    #[test]
    fn legacy_enqueue_reply_has_no_submission() {
        let reply: CallSuccess = serde_json::from_str(r#"{"Enqueued":{"enqueued":true}}"#).unwrap();
        assert!(matches!(
            reply,
            CallSuccess::Enqueued {
                enqueued: true,
                submission: None,
            }
        ));
    }

    #[test]
    fn chat_file_listing_wire_round_trips_truncation() {
        let request = CallRequest {
            correlation_id: Uuid::nil(),
            generation: 1,
            call: Call::ListChatFiles {
                session: DiscussSessionId::new(),
                project_id: None,
                ticket_id: None,
                stage: None,
            },
        };
        let decoded = decode_request(&encode(&request).unwrap()).unwrap();
        assert!(matches!(decoded.call, Call::ListChatFiles { .. }));
        let reply = request.reply(CallResult::Success(Box::new(CallSuccess::ChatFiles {
            files: super::super::host_calls::ChatWorkspaceFiles {
                paths: vec!["src/main.rs".into()],
                truncated: true,
            },
        })));
        let decoded = decode_reply(&encode(&reply).unwrap()).unwrap();
        let CallResult::Success(value) = decoded.result else {
            panic!("expected success")
        };
        let CallSuccess::ChatFiles { files } = *value else {
            panic!("expected files")
        };
        assert!(files.truncated);
        assert_eq!(files.paths, [std::path::PathBuf::from("src/main.rs")]);
        let failure = request.reply(CallResult::HostError);
        let decoded = decode_reply(&encode(&failure).unwrap()).unwrap();
        assert!(matches!(decoded.result, CallResult::HostError));
    }

    #[test]
    fn subscribers_resume_independently_from_the_same_retained_events() {
        let bridge = DiscussBridge::new(None, None);
        let session = DiscussSessionId::new();
        let event = DiscussStreamEvent::AgentMessage {
            discuss_session_id: session,
            acp_session_id: "".into(),
            turn_usage: None,
            turn_author: None,
            payload: corv::AcpAgentMessagePayload::Dispatch {
                session_id: String::new(),
                dispatch: corv::AcpDispatchPayload::Notification {
                    method: "session/update".into(),
                    params: serde_json::json!({"update":{"sessionUpdate":"agent_message_chunk"}}),
                },
            },
        };
        bridge
            .follow_events(session, true, (3, 8), vec![event.clone(), event])
            .unwrap();
        let held = bridge.session_snapshot(session).unwrap().unwrap();

        let (initial, next) = TranscriptUpdate::batch(&held, None).unwrap();
        assert!(
            matches!(initial, TranscriptUpdate::Snapshot { start, events, .. } if start.offset == 8 && events.len() == 2)
        );
        let (resumed, resumed_next) =
            TranscriptUpdate::batch(&held, Some(TranscriptCursor { epoch: 3, offset: 9 })).unwrap();
        assert!(
            matches!(resumed, TranscriptUpdate::Suffix { start, events, .. } if start.offset == 9 && events.len() == 1)
        );
        assert_eq!(next, TranscriptCursor { epoch: 3, offset: 10 });
        assert_eq!(resumed_next, next);
        assert!(TranscriptUpdate::batch(&held, Some(next)).is_none());
    }

    #[test]
    fn pending_notification_round_trips_only_request_identity() {
        let session: DiscussSessionId = Uuid::nil().to_string().parse().expect("valid session id");
        let message = FeedMessage::Update {
            generation: 5,
            subscription: Uuid::nil(),
            update: FeedUpdate::Notification(NotificationSignal::Pending {
                session,
                request: DecisionId::Permission("pending-42".into()),
            }),
        };
        let bytes = encode_feed(&message).expect("encode notification");
        let FeedMessage::Update {
            generation: 5,
            update:
                FeedUpdate::Notification(NotificationSignal::Pending {
                    session: received,
                    request: DecisionId::Permission(request),
                }),
            ..
        } = decode_feed(&bytes).expect("decode notification")
        else {
            panic!("expected a pending permission")
        };
        assert_eq!(received, session);
        assert_eq!(request, "pending-42");
    }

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
