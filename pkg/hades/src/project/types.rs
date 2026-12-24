use std::error::Error as StdError;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use aves::auth::{AvesAuthError, MachineIssuerId};
use aves::bus::DispatchContextError;
use aves::coordination::{ChainHalted, CoordinationError, DomainId, MachineId, SignedBody, UserId};
use aves::flow::{FlowError, FlowExecutionId, FlowExecutionStatus, FlowId, FlowTimestamp, LifecycleCorrelation};
use aves::machine::MachineError;
use aves::runtime::GeneratedCallError;
use aves::utils::database::DatabaseError;
use chrono::DateTime;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;
use uuid::Uuid;

use super::canvas::{CanvasErrorReason, ProjectCanvasReadiness};
use super::delegation::{DelegationError, client::DelegationClientError, launch::ReceiverPreparationError};
use super::routine_sources::{RoutineSourceSummary, RoutineTaskActivationState};
use crate::coordination::{
    Acceptance, Invitation, MachineBound, MemberIdentityProof, MemberRecord, MembershipDecision, SharingBootstrap,
    SharingDecision, SharingNoticeKey,
};
use crate::enclave::EnclaveError;
use crate::labels::builds as labels;
use crate::project::workspace::{
    ReviewParent, WorkspaceAgentIdentity, WorkspaceCancelMode, WorkspaceError, WorkspaceIntentSource, WorkspaceOwner,
};
use crate::publishing::PublishingError;
use crate::ticket::{ProjectId, TicketError, TicketId};
use crate::user::UserError;
use crate::utils::broadcast_selector::BroadcastSelector;
use crate::utils::error::YachError;
use crate::workshop::WorkshopColleague;

/// Whether a review has a recorded basis.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum ReviewBasisState {
    Unavailable(ReviewBasisUnavailable),
    Live(LiveReviewBasis),
    Landed(ReviewBasis),
}

/// Why a recorded review basis cannot be established.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum ReviewBasisUnavailable {
    NoAcceptedLanding,
    UnreadableLandingRecord,
    UnresolvedBase,
    MissingObject,
    UnresolvedChronology,
    UnboundAttempt,
    TimeBound,
    AttemptBound,
    UnsupportedRoot,
}

/// A ticket's accepted changes and coverage.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ReviewBasis {
    pub landings: Vec<ReviewRecordedLanding>,
    pub paths: Vec<ReviewPathDelta>,
    pub head_commit: Option<String>,
    pub head_unavailable: Option<ReviewBasisUnavailable>,
    pub complete: bool,
    pub notes: Vec<ProjectFileNote>,
    /// Unknown when discovery stopped before all changes could be counted.
    pub unidentified_changes: Option<u64>,
}

/// An accepted attempt and its recorded landing time, if known.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ReviewRecordedLanding {
    pub stage_number: u32,
    pub execution_id: String,
    pub base_commit: String,
    pub landed_commit: String,
    pub landed_at_ms: Option<i64>,
}

/// A running attempt's recorded pair, never the working copy.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct LiveReviewBasis {
    pub base_commit: String,
    pub checkpoint_commit: String,
    pub checkpoint_at_ms: Option<i64>,
}

/// One review unit across its changing paths.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ReviewPathDelta {
    pub path: String,
    pub source_path: Option<String>,
    pub landings: Vec<ReviewLandingDelta>,
    pub composed: bool,
    pub combined_pair: Option<ReviewCommitPair>,
}

/// A proven composition's recorded endpoints.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ReviewCommitPair {
    pub base_commit: String,
    pub landed_commit: String,
}

/// One accepted landing's contribution to a review unit.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ReviewLandingDelta {
    pub stage_number: u32,
    pub execution_id: String,
    pub base_commit: String,
    pub landed_commit: String,
    pub old_path: String,
    pub new_path: String,
    pub evidence: ReviewSectionEvidence,
}

/// Both recorded sides, or a reason they could not be read.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum ReviewSectionEvidence {
    Available {
        old: ReviewEntryState,
        new: ReviewEntryState,
    },
    Unavailable(ReviewBasisUnavailable),
}

/// Identity and kind are both needed to compare tree entries.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum ReviewEntryState {
    Absent,
    Present { blob: String, kind: ReviewEntryKind },
}

/// Kinds of file entries supported by the evidence reader.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum ReviewEntryKind {
    Blob,
    Executable,
    Link,
}

/// One file's recorded review diff.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ReviewFileDiff {
    pub path: String,
    pub source_path: Option<String>,
    pub sections: Vec<ReviewDiffSection>,
}

/// A single recorded or proven composed commit pair.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ReviewDiffSection {
    pub base_commit: String,
    pub landed_commit: String,
    pub old_path: String,
    pub new_path: String,
    pub hunks: Vec<ReviewHunk>,
}

/// Line ranges and verified task links for one hunk.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ReviewHunk {
    pub old_start: u32,
    pub old_len: u32,
    pub new_start: u32,
    pub new_len: u32,
    pub lines: Vec<ReviewDiffLine>,
    pub tasks: Vec<ReviewTaskLink>,
}

/// One line in a unified diff, numbered on each side where it exists.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ReviewDiffLine {
    pub kind: ReviewDiffLineKind,
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
    pub text: String,
}

/// The side or sides to which a diff line belongs.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum ReviewDiffLineKind {
    Context,
    Added,
    Removed,
}

/// A task proven to have contributed to a hunk.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ReviewTaskLink {
    pub task_id: String,
    pub stage_number: u32,
}

/// A diff or a typed reason it cannot be displayed.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum ReviewDiffOutcome {
    Diff(ReviewFileDiff),
    Refused,
    Binary,
    TooLarge,
    TooManyLines,
    MissingObject,
    NotAFile,
    EntryKindChanged,
}

/// State of a file change or task association.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum ProjectFileState {
    InProgress,
    Completed,
}

/// A path changed by an execution; rename sources and destinations are not additions.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ProjectFileChange {
    pub path: String,
    pub state: ProjectFileState,
    pub stage_number: Option<u32>,
    pub execution_id: String,
    pub current_attempt: bool,
    pub added: bool,
}

/// An execution's captured association between a task and a path.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ProjectTaskEdge {
    pub task_id: String,
    pub path: String,
    pub state: ProjectFileState,
    pub stage_number: Option<u32>,
    pub execution_id: String,
    pub current_attempt: bool,
    /// Verified local capture-row time in milliseconds, never a commit or landing time.
    pub at_ms: Option<i64>,
}

/// Why file evidence is incomplete.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum ProjectFileNoteReason {
    MissingObject,
    BaseUnresolved,
    RecordUnreadable,
    UnsupportedRoot,
    BrokenChain,
    UnboundRecord,
    AssociationAbsent,
    AttemptBound,
    CommitBound,
    TreeBound,
    PathBound,
    TimeBound,
    NoLocalRecord,
}

/// An evidence limitation, optionally scoped to a stage.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ProjectFileNote {
    pub reason: ProjectFileNoteReason,
    pub stage_number: Option<u32>,
}

/// Project-owned evidence for a ticket's files.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct TicketFileEvidence {
    #[serde(default)]
    pub attribute_groups: std::collections::BTreeMap<String, Vec<String>>,
    pub changes: Vec<ProjectFileChange>,
    pub edges: Vec<ProjectTaskEdge>,
    pub notes: Vec<ProjectFileNote>,
}

/// A ticket stage attempt whose file evidence is requested.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct FileEvidenceAttempt {
    pub stage_number: u32,
    pub flow_id: String,
    pub execution_id: String,
}

/// Verified agent identity recorded when a task is completed.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct CaptureCompleter {
    pub provider: String,
    pub agent_name: String,
    pub session_id: String,
}

/// Immutable execution and commit that supplied a viewer's landed snapshot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LandedSnapshotBinding {
    /// The execution whose landing supplied the file.
    #[schemars(with = "String")]
    pub execution_id: FlowExecutionId,
    /// The landed Git commit containing the file.
    pub landed_commit_id: String,
}

/// Attribution of one zero-based snapshot line, when its origin is known.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LandedLineAttribution {
    pub line: usize,
    pub stage_number: u32,
    pub task_id: Option<String>,
}

impl LandedSnapshotBinding {
    /// Returns whether a snapshot is bound to this exact execution and landed commit.
    pub fn matches(&self, execution_id: FlowExecutionId, landed_commit_id: &str) -> bool {
        self.execution_id == execution_id && self.landed_commit_id == landed_commit_id
    }
}

#[cfg(test)]
mod landed_snapshot_binding_tests {
    use aves::flow::FlowExecutionId;
    use uuid::Uuid;

    use super::LandedSnapshotBinding;

    #[test]
    fn requires_both_execution_and_commit_to_match() {
        let execution = FlowExecutionId(Uuid::from_u128(1));
        let binding = LandedSnapshotBinding {
            execution_id: execution,
            landed_commit_id: "commit-a".into(),
        };
        assert!(binding.matches(execution, "commit-a"));
        assert!(!binding.matches(execution, "commit-b"));
        assert!(!binding.matches(FlowExecutionId(Uuid::from_u128(2)), "commit-a"));
    }
}

/// A destination addressed without exposing a session identity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum SessionMessageDestination {
    ProjectSonya,
    Ticket { ticket_id: TicketId },
    ProjectTicketSessions,
    WorkshopColleague(WorkshopColleague),
}

/// Why a direct session message could not be queued.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SessionMessageRefusal {
    SenderUnresolved,
    SenderNotCurrentStage,
    DestinationNotAllowed,
    SelfTarget,
    WrongProject,
    TargetUnavailable,
    EnqueueUnavailable,
    ResolverFailed,
    WorkshopToProject,
    ProjectToWorkshop,
    WorkshopCapacityExceeded,
    WorkshopTextTooLong,
}

/// Result of a direct session message request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum SessionMessageOutcome {
    Queued,
    Stored { brief_id: String },
    Refused { reason: SessionMessageRefusal },
}

/// Queue acceptance for one ticket in a broadcast.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TicketMessageOutcome {
    pub ticket_id: TicketId,
    pub queued: bool,
}

/// Direct or broadcast result of a session message request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum SessionMessageReply {
    Direct { outcome: SessionMessageOutcome },
    Broadcast { outcomes: Vec<TicketMessageOutcome> },
}

/// Verified source used by the host to label a message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub(crate) enum SessionMessageSource {
    Ticket { ticket_title: String },
    ProjectSonya,
    WorkshopColleague,
}

/// Local binding lifecycle, with membership read from committed Coordination state.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum ProjectSharingState {
    Disabled,
    Enabling,
    Enabled {
        domain: DomainId,
        owner: UserId,
        members: Vec<MemberRecord>,
    },
}

/// Whether this machine's collective certificate is not yet committed or is settled.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum MemberMachineCertificationState {
    Pending,
    Committed,
    Rejected,
}

/// Current local member power and committed machine allocation on a collective.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectMyCollectiveParticipation {
    pub total_power: u64,
    pub my_split: Vec<(MachineId, u64)>,
    /// Normalized voting weights from the committed effective roster.
    pub effective_weights: Vec<(MachineId, u64)>,
    pub status: MemberParticipationStatus,
    pub status_message: MemberParticipationStatus,
    pub halted: Option<ChainHalted>,
    pub halted_message: Option<ProjectSharingNotice>,
}

/// Admission state for a member's latest collective split record.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum MemberParticipationStatus {
    Committed,
    Pending,
    Rejected,
}

/// A factual notice associated with project sharing.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ProjectSharingNotice {
    /// No eligible validators remain in the collective.
    NoEligibleValidators,
    /// Previously downloaded copies cannot be recalled.
    CopiesNotRecalled,
}

/// Owner-signed invitation evidence and the immutable bootstrap pin.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SharingInvitationReceipt {
    pub key: SharingNoticeKey,
    pub owner_peer_id: MachineIssuerId,
    pub source_proof: MemberIdentityProof,
    pub invitation: SignedBody<Invitation>,
    pub bootstrap: SharingBootstrap,
}

/// Signed recipient identity proof without profile or adoption-bundle data.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SharingIdentityProof {
    pub source_domain: DomainId,
    pub certificate: SignedBody<MachineBound>,
}

/// Owner decision evidence addressed to the invitation recipient.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SharingDecisionEvidence {
    pub decision: SignedBody<MembershipDecision>,
}

/// Exact acceptance record frozen before submission or retry.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SharingAcceptanceEvidence {
    pub acceptance: SignedBody<Acceptance>,
}

/// User-selected outcome for an addressed invitation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SharingInvitationResponse {
    Accept,
    Dismiss,
}

/// Local receipt submission progress on this machine.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SharingReceiptPhase {
    Prepared,
    Admitted,
    Committed,
    Rejected,
}

/// Response currently persisted for a local invitation receipt.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SharingReceiptResponseState {
    Pending,
    Accepted,
    Dismissed,
}

/// Local invitation receipt and its latest submitted notice status.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SharingReceipt {
    pub key: SharingNoticeKey,
    pub revision: u64,
    pub phase: SharingReceiptPhase,
    pub signer: Option<MachineIssuerId>,
    pub response: SharingReceiptResponseState,
    pub owner_decision: Option<SharingDecision>,
}

/// Local checks for a project's dashboard.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ProjectChecksRead {
    pub readiness: ProjectCanvasReadiness,
    pub branch: Option<String>,
    /// Feeds only the "Ahead of <base>" label; never the displayed branch.
    pub comparison_base: Option<String>,
}

/// Durable metadata for one user-selected Git project.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: String,
    pub name: String,
    #[serde(skip)]
    #[specta(skip)]
    #[schemars(skip)]
    pub local_binding: Option<ProjectLocalBinding>,
    pub created_at: i64,
    pub machine_kind: ProjectMachineKind,
    /// Where build logs go; `None` uses `.tmp/build` inside the phase's workspace.
    pub build_log_dir: Option<String>,
    /// Whether this machine has archived the project; not replicated to peers.
    #[serde(default)]
    pub archived: bool,
}

/// Project-specific guidance for preparing commit messages; no text means unconfigured.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CommitInstructions {
    pub text: Option<String>,
}

/// Machine-local facts associated with a shared project.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectLocalBinding {
    pub root: Option<PathBuf>,
    /// The machine-local logo as PNG bytes held in the database, never serialized.
    #[serde(skip)]
    #[specta(skip)]
    #[schemars(skip)]
    pub logo: Option<Arc<[u8]>>,
}

/// The authorized local repository for a ticket publication.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct PublicationProjectContext {
    pub project_id: ProjectId,
    pub repository_path: PathBuf,
}

impl Project {
    /// Returns the explicitly authorized local root, if this machine has one.
    pub(crate) fn local_root(&self) -> Result<&Path, ProjectError> {
        self.local_binding
            .as_ref()
            .and_then(|binding| binding.root.as_deref())
            .ok_or(ProjectError::LocalRootMissing)
    }
}

/// Classification on this machine, not a statement about remote peers.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum ProjectMachineKind {
    UserRepository,
    YachAgent,
}

impl ProjectMachineKind {
    pub(super) fn from_db(value: &str) -> Result<Self, ProjectError> {
        match value {
            "user_repository" => Ok(Self::UserRepository),
            "yach_agent" => Ok(Self::YachAgent),
            _ => Err(ProjectError::TaskDataInvalid),
        }
    }
}

/// Terminal outcome of the latest durable task execution.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum ProjectTaskOutcome {
    Succeeded,
    Failed,
    Aborted,
}

/// Durable result; the execution identity is a detail field, not a display label.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectTaskResult {
    pub outcome: ProjectTaskOutcome,
    #[schemars(with = "String")]
    pub execution_id: FlowExecutionId,
    pub landed_at: i64,
}

/// Live schedule, execution activity, and latest durable result for a project task.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectTaskView {
    #[schemars(with = "String")]
    pub flow_id: FlowId,
    pub name: String,
    pub schedule: String,
    #[serde(default)]
    pub event_selector: Option<BroadcastSelector>,
    #[serde(default)]
    pub source: Option<RoutineSourceSummary>,
    #[serde(default)]
    pub activation_state: Option<RoutineTaskActivationState>,
    pub next_fire_at: Option<FlowTimestamp>,
    /// Whether Aves currently reports an active or aborting execution for this task's flow.
    pub is_active: bool,
    pub last_result: Option<ProjectTaskResult>,
    // --- project patch (subtask 13) ---
    /// Machine currently owning the task scheduler.
    #[serde(default)]
    pub owner_machine: Option<String>,
}

impl ProjectTaskView {
    /// Returns the next firing as Unix milliseconds, if it can be read.
    pub fn next_fire_millis(&self) -> Option<i64> {
        self.next_fire_at
            .as_ref()
            .and_then(|time| serde_json::to_value(time).ok())
            .and_then(|value| {
                value
                    .as_str()
                    .and_then(|text| DateTime::parse_from_rfc3339(text).ok())
            })
            .map(|time| time.timestamp_millis())
    }
}

/// A named project-defined schema for a ticket value.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSlotDefinition {
    pub name: String,
    pub schema: Value,
}

/// Validates a value against a project schema without fetching external resources.
pub fn validate_slot_value(schema: &Value, value: &Value) -> Result<(), ProjectError> {
    let validator = jsonschema::options()
        .offline()
        .build(schema)
        .map_err(|error| ProjectError::InvalidSchema(Box::new(error)))?;
    validator
        .validate(value)
        .map_err(|error| ProjectError::InvalidSlotValue(Box::new(error.to_owned())))
}

/// Typed, per-run workspace intent supplied by Ticket before starting its child Flow.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ProjectWorkspaceIntent {
    pub(crate) flow_id: FlowId,
    pub(crate) project_id: Option<ProjectId>,
    pub(crate) source: WorkspaceIntentSource,
    pub(crate) scope: Option<Vec<PathBuf>>,
    pub(crate) agent_identity: Option<WorkspaceAgentIdentity>,
    pub(crate) team: Option<WorkspaceAgentIdentity>,
    pub(crate) cancel_mode: WorkspaceCancelMode,
    pub(crate) owner: Option<WorkspaceOwner>,
    pub(crate) controller: Option<String>,
    #[serde(default)]
    pub(crate) review_parent: Option<ReviewParent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) phase_branch: Option<String>,
}

/// Terminal evidence and the validated workspace for one stage review.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum StageReviewWorkspace {
    Ready {
        #[schemars(with = "String")]
        flow_id: FlowId,
        #[schemars(with = "String")]
        execution_id: FlowExecutionId,
        status: FlowExecutionStatus,
        correlations: Vec<LifecycleCorrelation>,
        root_id: String,
        mount_point: PathBuf,
    },
    Pending {
        reason: StageReviewPending,
    },
}

/// Why a stage workspace is not yet available for review.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum StageReviewPending {
    ResultNotFetched,
    EvidenceMissing,
    MaterializationInProgress,
}

/// Durable evidence for one child execution's workspace landing.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ProjectLanding {
    #[schemars(with = "String")]
    pub flow_id: FlowId,
    #[schemars(with = "String")]
    pub execution_id: FlowExecutionId,
    pub record_location: String,
    pub root_id: String,
    pub workspace_path: PathBuf,
    pub work: Option<ProjectWorkIdentity>,
}

/// Distinct identities of the work archived by a landing.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ProjectWorkIdentity {
    pub logical: String,
    pub state: String,
    pub physical: String,
    /// Immutable inputs for a successor after the originating workspace is released.
    #[serde(default)]
    pub restart: Option<ProjectRestartFacts>,
}

/// Project and scope associated with retained accepted work.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ProjectRestartFacts {
    pub project_root: PathBuf,
    pub scope: Vec<PathBuf>,
}

/// Current durable landing evidence, independent of Flow terminal status.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum ProjectLandingState {
    Landed { landing: ProjectLanding },
    NotLanded { reason: Option<String> },
    Unavailable,
}

/// Result of creating or recognizing the stage's create-only ref.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ProjectCommitBack {
    pub local_ref: String,
    pub commit_id: String,
    pub commits: Vec<String>,
    pub git_baseline: Option<String>,
    pub already_done: bool,
}

/// A ticket ref resolved within its explicitly handed-over project repository.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ProjectTicketCommit {
    pub root_path: String,
    pub commit_id: String,
    pub reason: crate::ticket::ReopenReason,
}

/// Availability of the recorded workspace dependencies for one execution.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum ProjectRecordDependency {
    Available,
    RootUnavailable,
    ObjectUnavailable,
    ChainUnavailable,
}

/// Typed Project persistence and handed-over-root failures.
#[derive(Debug, Error, specta::Type)]
pub enum ProjectError {
    /// A received review has an invalid binding, shape, or format version.
    #[error("{}", crate::labels::project::RECEIVED_REVIEW_INVALID)]
    ReceivedReviewInvalid,
    /// The registration is not in a retryable outcome.
    #[error("{}", crate::labels::project::RECEIVED_REVIEW_RETRY_NOT_NEEDED)]
    ReceivedReviewRetryNotNeeded,
    /// A received review artifact could not be serialized.
    #[error("{}", crate::labels::project::RECEIVED_REVIEW_ENCODING)]
    #[specta(skip)]
    ReceivedReviewEncoding(#[source] serde_json::Error),
    /// The received review's Parquet container could not be processed.
    #[error("{}", crate::labels::project::RECEIVED_REVIEW_ENCODING)]
    #[specta(skip)]
    ReceivedReviewContainer(#[source] Box<dyn StdError + Send + Sync>),
    /// Only one post-pair import may run at a time.
    #[error("{}", crate::labels::pairing::PROFILE_IMPORT_BUSY)]
    ProfileImportBusy,
    /// Promotion requires two distinct vaults.
    #[error("{}", crate::labels::project::PROMOTION_SAME_VAULT)]
    PromotionSameVault,
    /// Kea could not read or create the note.
    #[error("{}", crate::labels::project::PROMOTION_KNOWLEDGE)]
    PromotionKnowledge(#[from] kea::KnowledgeError),
    /// A project context path is outside the authorized root or is not a permitted document.
    #[error("{}", crate::labels::project::INVALID_CONTEXT_PATH)]
    InvalidContextPath,
    /// A context document or its service cannot be read.
    #[error("{}", crate::labels::project::CONTEXT_UNAVAILABLE)]
    ContextUnavailable,
    /// Built-in agent projects are not part of the project vault system.
    #[error("{}", crate::labels::project::AGENT_PROJECT_HAS_NO_VAULT)]
    AgentProjectHasNoVault,
    /// The project vault is missing or not a directory.
    #[error("{}", crate::labels::project::GAP_VAULT_MISSING)]
    GapVaultMissing,
    /// YAML frontmatter has an invalid shape.
    #[error("{}", crate::labels::project::INVALID_FRONTMATTER)]
    InvalidFrontmatter,
    /// The selected vault path is outside the authorized project root.
    #[error("{}", crate::labels::project::INVALID_VAULT_ROOT)]
    InvalidVaultRoot,
    /// The project workbook does not exist.
    #[error("{}", crate::labels::project::WORKBOOK_NOT_FOUND)]
    WorkbookNotFound,
    /// A project workbook needs a name.
    #[error("{}", crate::labels::project::WORKBOOK_NAME_REQUIRED)]
    WorkbookNameRequired,
    /// A workbook doc is not a file inside a known vault.
    #[error("{}", crate::labels::project::WORKBOOK_DOC_OUTSIDE_VAULTS)]
    WorkbookDocOutsideVaults,
    /// A workbook exemplar is not a file inside the project's repository.
    #[error("{}", crate::labels::project::WORKBOOK_EXEMPLAR_OUTSIDE_REPO)]
    WorkbookExemplarOutsideRepo,
    /// The project is not locally owned and rooted.
    #[error("Only the local project owner can enable sharing")]
    SharingNotOwner,
    /// Root custody is locked.
    #[error("Unlock the root to enable sharing")]
    SharingRootLocked,
    /// The original immutable genesis inputs cannot be reconstructed.
    #[error("The original sharing genesis inputs have changed")]
    SharingGenesisInputsChanged,
    /// A required sharing service or commitment is not ready.
    #[error("Project sharing is not ready yet")]
    SharingPending,
    /// Coordination rejected the owner registration.
    #[error("The project sharing registration was rejected")]
    SharingRejected,
    /// The requested chain policy is not supported by this application.
    #[error("This chain policy version is not supported by this application.")]
    SharingPolicyUnsupported,
    /// The local user is not an active member of the collective.
    #[error("This machine's user is not an active project member.")]
    SharingMemberNotActive,
    /// The supplied split is empty, duplicated, nonpositive, or names an uncertified machine.
    #[error("Choose a positive split for each of your certified machines.")]
    SharingSplitInvalid,
    /// The authenticated machine is not covered by a committed sharing grant.
    #[error("The requester is not authorized to read this shared story")]
    SharedRecordNotAuthorized,
    /// A shared publication is not committed or the retained envelope is not ready.
    #[error("The shared story is not committed or ready yet")]
    SharedRecordPending,
    /// The retained envelope does not match its committed reference and digest.
    #[error("The shared story is temporarily unavailable")]
    SharedRecordMismatch,
    /// Sharing invitation delivery is not yet available.
    #[error("Project sharing is not ready yet.")]
    SharingHandshakeUnavailable,
    /// The invitation response revision has advanced.
    #[error("This invitation has changed; refresh it before responding.")]
    StaleSharingResponse,
    /// A competing response already owns this invitation revision.
    #[error("A different response is already recorded for this invitation.")]
    ConflictingSharingResponse,
    /// The authenticated machine is not authorized for this invitation.
    #[error("This machine is not authorized to access this invitation.")]
    SharingHandshakeUnauthorized,
    /// Root signing failed for a reason other than a locked root.
    #[error("Project sharing is not ready yet")]
    #[specta(skip)]
    SharingEnclave(#[source] Box<EnclaveError>),
    /// A Coordination command failed for a reason other than a sharing service not being ready.
    #[error("Project sharing could not complete the coordination step")]
    #[specta(skip)]
    SharingCoordination(#[source] Box<CoordinationError>),
    /// A signed sharing record could not be decoded.
    #[error("Project sharing could not read a signed record")]
    #[specta(skip)]
    SharingSerialization(#[source] serde_json::Error),
    /// The operating system could not supply secure random bytes.
    #[error("Project sharing could not generate a secure identifier")]
    #[specta(skip)]
    SharingRandomness(#[source] getrandom::Error),
    /// Stored or received sharing data violates its expected shape.
    #[error("Project sharing received a malformed record")]
    SharingMalformedRecord,
    /// A call to the owner machine failed.
    #[error("Delegation transport or authentication is unavailable")]
    #[specta(skip)]
    SharingPeerCall(#[source] Box<DelegationClientError>),
    /// The shared publication store failed to read a retained envelope.
    #[error("Project sharing could not read the shared publication")]
    #[specta(skip)]
    SharingPublishing(#[source] Box<PublishingError>),
    /// A user identity lookup for sharing failed.
    #[error("Project sharing could not read the user identity")]
    #[specta(skip)]
    SharingUser(#[source] Box<UserError>),
    /// A machine status lookup for sharing failed.
    #[error("Project sharing could not read this machine's status")]
    #[specta(skip)]
    SharingMachine(#[source] Box<MachineError>),
    /// No workspace intent exists for the publication flow.
    #[error("Publication workspace intent is missing")]
    PublicationIntentMissing,
    /// The frozen source records or their owner identity are not ready.
    #[error("Publication records are not ready")]
    PublicationSnapshotNotReady,
    /// The workspace belongs to something other than a publication.
    #[error("Workspace is not owned by a publication")]
    PublicationOwnerMismatch,
    /// The workspace intent names a different project.
    #[error("Publication project does not match")]
    PublicationProjectMismatch,
    /// This machine has no project repository binding.
    #[error("Publication project has no local repository binding")]
    PublicationBindingMissing,
    /// The recorded execution root does not match the callback.
    #[error("Publication execution root does not match")]
    PublicationMountMismatch,
    /// The binding no longer matches the execution's recorded project root.
    #[error("Publication repository binding has changed")]
    PublicationRootMismatch,
    /// No execution root is recorded for the flow execution.
    #[error("Publication execution root is missing")]
    PublicationRootMissing,
    /// Pairing identity exchange could not be completed.
    #[error("Pairing identity exchange failed. Check that both machines have confirmed trust and try again.")]
    PairingFailed,
    /// The phone reached the remote identity exchange but could not read its pairing bundle.
    #[error("Could not obtain identity certification from the desktop: {0}")]
    #[specta(skip)]
    PairingBundleUnavailable(#[source] Box<DelegationClientError>),
    /// The selected executor could not be reached.
    #[error("Delegation transport or authentication is unavailable")]
    RemoteUnavailable,
    /// Local shared user identity has not been established.
    #[error("The shared user identity is not available")]
    MachineUserMissing,
    /// Machine unbinding could not be verified or applied.
    #[error("The machine removal could not be applied")]
    MachineUnbindingFailed,
    /// User identity lookup failed during machine unbinding.
    #[error("The machine removal could not be applied")]
    #[specta(skip)]
    UnbindingUser(#[source] Box<UserError>),
    /// Enclave verification failed during machine unbinding.
    #[error("The machine removal could not be applied")]
    #[specta(skip)]
    UnbindingEnclave(#[source] Box<EnclaveError>),
    /// Machine issuer parsing failed during machine unbinding.
    #[error("The machine removal could not be applied")]
    #[specta(skip)]
    UnbindingIssuer(#[source] <MachineIssuerId as std::str::FromStr>::Err),
    /// Delegation journal update failed during machine unbinding.
    #[error("The machine removal could not be applied")]
    #[specta(skip)]
    UnbindingJournal(#[source] Box<DelegationError>),
    /// Peer revocation failed during machine unbinding.
    #[error("The machine removal could not be applied")]
    #[specta(skip)]
    UnbindingAuth(#[source] AvesAuthError),
    /// Receiver preparation failed while preserving its underlying cause.
    #[error("Project storage could not be accessed")]
    #[specta(skip)]
    DelegationPreparation(#[source] Box<ReceiverPreparationError>),
    /// Machine status lookup failed during delegated preparation.
    #[error("Project storage could not be accessed")]
    #[specta(skip)]
    DelegationMachine(#[source] Box<MachineError>),
    /// Delegation journal lookup failed.
    #[error("Project storage could not be accessed")]
    #[specta(skip)]
    DelegationJournal(#[source] Box<DelegationError>),
    /// Remote result reconciliation failed.
    #[error("Project storage could not be accessed")]
    #[specta(skip)]
    DelegationResult(#[source] Box<DelegationClientError>),
    /// A remote build transport failed, retaining its outcome category.
    #[error("{}", labels::REMOTE_TRANSPORT_FAILED)]
    #[specta(skip)]
    RemoteBuildTransport(#[source] Box<DelegationClientError>),
    /// The build logs folder contains a NUL character.
    #[error("{}", labels::INVALID_LOG_DIR)]
    InvalidBuildLogDir,
    /// A branch action needs a clean project folder, and this one has uncommitted changes (or can't be read).
    #[error("{}", labels::BRANCH_DIRTY)]
    BranchDirty,
    /// The checked-out branch and the base are never deleted.
    #[error("{}", labels::BRANCH_PROTECTED)]
    BranchProtected,
    /// The named local branch does not exist.
    #[error("{}", labels::BRANCH_NOT_FOUND)]
    BranchNotFound,
    /// A new branch's name is already taken.
    #[error("{}", labels::BRANCH_EXISTS)]
    BranchExists,
    /// A new branch's name is not a valid Git branch name.
    #[error("{}", labels::BRANCH_NAME_INVALID)]
    BranchNameInvalid,
    /// A Git operation for a user-initiated branch action failed.
    #[error("{}", labels::BRANCH_OPERATION_FAILED)]
    #[specta(skip)]
    BranchGit(#[source] Box<dyn StdError + Send + Sync>),
    /// Remote task handoff failed.
    #[error("Delegation transport or authentication is unavailable")]
    #[specta(skip)]
    HandoffRemote(#[source] Box<DelegationClientError>),
    /// Machine status lookup failed during task handoff.
    #[error("Delegation transport or authentication is unavailable")]
    #[specta(skip)]
    HandoffMachine(#[source] Box<MachineError>),
    /// An existing rotation delivery has a different payload for the same identity.
    #[error("A different certificate rotation is already queued for this peer")]
    RotationPayloadConflict,
    /// Shared application database opening failed.
    #[error("Project data could not be accessed")]
    #[specta(skip)]
    Database(#[from] DatabaseError),
    /// Project SQL failed.
    #[error("Project storage could not be accessed")]
    #[specta(skip)]
    Query(#[from] turso::Error),
    /// A bus dispatch context was rejected before reaching Project.
    #[error("Project request could not be initialized")]
    #[specta(skip)]
    DispatchContext(#[from] DispatchContextError),
    /// Authentication failed before the request reached Project.
    #[error("Project request could not be authenticated")]
    #[specta(skip)]
    Auth(#[from] AvesAuthError),
    /// The requested peer identity differs from the authenticated issuer.
    #[error("Project request could not be authenticated")]
    PeerIdentityMismatch,
    /// A start was attempted but no unique execution can be established.
    #[error("Delegated execution start outcome is unknown")]
    StartOutcomeUnknown,
    /// The generated actor request could not be delivered.
    #[error("Project request could not be sent")]
    ChannelSend,
    /// The generated actor reply could not be received.
    #[error("Project response could not be received")]
    ChannelReceive,
    /// The Discuss service needed to move Sonya's session is unavailable.
    #[error("Sonya's session service is unavailable")]
    SonyaServiceUnavailable,
    /// The keyed onboarding ticket does not belong to the expected active Just do it.
    #[error("{}", crate::labels::project::HELLO_WORLD_TICKET_INVALID)]
    HelloWorldTicketInvalid,
    /// A ticket session cannot be used after its ticket stops being active.
    #[error("This ticket is no longer active.")]
    TicketNotActive,
    /// Ensuring a scope session failed in a composed domain.
    #[error(transparent)]
    #[specta(skip)]
    SonyaSession(Box<YachError>),
    /// A generated dispatcher received an unexpected response variant.
    #[error("Expected {expected}, received {actual}")]
    UnexpectedResponse { expected: String, actual: String },
    /// The selected filesystem path could not be resolved.
    #[error("The selected directory cannot be accessed")]
    #[specta(skip)]
    RootUnavailable(#[from] std::io::Error),
    /// No local root has been handed over for this project.
    #[error("The selected directory cannot be accessed")]
    LocalRootMissing,
    /// The chosen logo is unavailable or is not a regular file.
    #[error("The selected logo is not an accessible file")]
    LogoUnavailable,
    /// A ticket order names the same ticket more than once.
    #[error("A ticket cannot appear twice in the project's order.")]
    DuplicateTicketOrder,
    /// The selected repository's HEAD does not descend from the recorded base.
    #[error("The selected repository does not descend from this project's known base.")]
    RootDivergent,
    /// There is no landed stage available for an initial checkout.
    #[error("No landed phase is available to check out.")]
    NothingToCheckOut,
    /// The supplied path is not a valid directory.
    #[error("The selected directory is not a valid folder")]
    InvalidRoot,
    /// The supplied directory is not a Git repository.
    #[error("{reason}")]
    #[specta(skip)]
    NotGitRepository {
        reason: String,
        #[source]
        source: Box<gix::Error>,
    },
    /// The selected root cannot be stored as a UTF-8 path.
    #[error("The selected directory is not a valid folder")]
    InvalidRootEncoding,
    /// A project name was empty or whitespace-only.
    #[error("Project name cannot be empty")]
    NameRequired,
    /// A task schedule is not a valid five-field cron expression.
    #[error("Invalid task schedule; enter a five-field cron expression.")]
    #[specta(skip)]
    InvalidTaskCron(#[source] serde_json::Error),
    /// The routine trigger selection is missing, ambiguous or undeclared.
    #[error("{}", crate::labels::project::INVALID_TASK_TRIGGER)]
    InvalidTaskTrigger,
    /// A Flow catalog operation failed.
    #[error(transparent)]
    #[specta(skip)]
    Flow(#[from] Box<FlowError>),
    /// The receiver rejected the delegated Flow definition before execution.
    #[error("The delegated flow was rejected by the receiver")]
    ManifestRejected,
    /// A stored task or its corresponding trigger is invalid or unavailable.
    #[error("Project storage could not be accessed")]
    TaskDataInvalid,
    /// A task revision must be applied on its current owner.
    #[error("This machine does not own the task.")]
    TaskNotOwnerLocal,
    /// A task cannot be revised during a handoff or adoption.
    #[error("The task is moving to another machine.")]
    TaskHandoffInProgress,
    /// A source routine must have an active binding before it can move.
    #[error("The task source binding is not active.")]
    TaskSourceNotActive,
    /// The task has advanced beyond the requested revision.
    #[error("The task revision is stale.")]
    StaleTaskRevision,
    /// The requested task placement predates the durable generation.
    #[error("The task placement generation is stale.")]
    StaleTaskGeneration,
    /// A task cannot move while a firing is active.
    #[error("The task is running and cannot be moved.")]
    TaskActive,
    /// A machine-local system task cannot be handed off.
    #[error("My Day briefing stays on this machine and can't be handed off.")]
    SystemTaskHandoffUnavailable,
    /// A project identifier does not resolve to a stored project.
    #[error("Project not found")]
    NotFound,
    /// The project is not an idle user project.
    #[error("{}", crate::labels::project::ARCHIVE_UNAVAILABLE)]
    ArchiveUnavailable,
    /// The system clock could not provide a Unix timestamp.
    #[error("The system clock is unavailable")]
    Clock,
    /// A schema is invalid or references an unavailable external resource.
    #[error("Invalid slot schema: {}: {}", .0.kind().keyword(), .0)]
    #[specta(skip)]
    InvalidSchema(#[source] Box<jsonschema::ValidationError<'static>>),
    /// A value failed a schema keyword, retaining the validator's typed operands.
    #[error("Invalid slot value: {}: {}", .0.kind().keyword(), .0)]
    #[specta(skip)]
    InvalidSlotValue(#[source] Box<jsonschema::ValidationError<'static>>),
    /// A persisted schema cannot be decoded.
    #[error("Stored project schema is invalid JSON")]
    #[specta(skip)]
    InvalidStoredSchema(#[from] serde_json::Error),
    /// A slot identity is empty.
    #[error("Slot name cannot be empty")]
    SlotNameRequired,
    /// The requested project slot has no definition.
    #[error("The project does not define this slot.")]
    SlotNotFound,
    /// A workspace operation failed without losing its concrete workspace cause.
    #[error(transparent)]
    #[specta(skip)]
    Workspace(Box<WorkspaceError>),
    /// Repository transfer preparation or publication failed.
    #[error("The machine could not fetch or decrypt the repository transfer")]
    #[specta(skip)]
    Transfer(#[source] Box<super::transfer::TransferError>),
    /// Ticket domain lookup failed.
    #[error(transparent)]
    #[specta(skip)]
    Ticket(Box<TicketError>),
    /// Ticket service has not been published.
    #[error("Ticket service is unavailable.")]
    TicketServiceUnavailable,
    /// The selected ticket belongs to a different project.
    #[error("The ticket does not belong to the selected project.")]
    TicketProjectMismatch,
    /// The configured Knowledge vault could not be read.
    #[error("Project storage could not be accessed")]
    #[specta(skip)]
    Knowledge(#[source] Box<super::knowledge_summary::KnowledgeSummaryError>),
    /// The controller or authorization policy refused the remote build.
    #[error("{}", crate::labels::project::REMOTE_BUILD_REFUSED)]
    RemoteBuildRefused,
    /// Routine source discovery was refused by the authorization or routing policy.
    #[error("{}", crate::labels::project::ROUTINE_SOURCE_DISCOVERY_REFUSED)]
    RoutineSourceDiscoveryRefused,
    /// A remote build request or its durable data is invalid.
    #[error("{}", crate::labels::project::REMOTE_BUILD_INVALID)]
    RemoteBuildInvalid,
    /// The remote build journal could not be accessed.
    #[error("{}", crate::labels::project::REMOTE_BUILD_JOURNAL)]
    #[specta(skip)]
    RemoteBuildJournal(#[source] Box<dyn StdError + Send + Sync>),
    /// A script set failed representative validation.
    #[error("Canvas script '{script}' was refused for representative context '{context}': {reason}")]
    CanvasRefused {
        script: String,
        context: String,
        line: Option<usize>,
        column: Option<usize>,
        #[source]
        reason: Box<CanvasErrorReason>,
    },
}

impl From<WorkspaceError> for ProjectError {
    fn from(error: WorkspaceError) -> Self {
        Self::Workspace(Box::new(error))
    }
}

impl From<TicketError> for ProjectError {
    fn from(error: TicketError) -> Self {
        Self::Ticket(Box::new(error))
    }
}

impl ProjectError {
    /// Stable client-facing error code for Project bus failures.
    pub(crate) fn rpc_code(&self) -> &'static str {
        match self {
            Self::ReceivedReviewInvalid => "received_review_invalid",
            Self::ReceivedReviewRetryNotNeeded => "received_review_retry_not_needed",
            Self::ReceivedReviewEncoding(_) => "received_review_encoding",
            Self::ReceivedReviewContainer(_) => "received_review_container",
            Self::PromotionSameVault => "promotion_same_vault",
            Self::PromotionKnowledge(_) => "promotion_knowledge",
            Self::InvalidContextPath => "invalid_context_path",
            Self::ContextUnavailable => "context_unavailable",
            Self::AgentProjectHasNoVault => "agent_project_has_no_vault",
            Self::GapVaultMissing => "gap_vault_missing",
            Self::WorkbookNotFound => "workbook_not_found",
            Self::WorkbookNameRequired => "workbook_name_required",
            Self::WorkbookDocOutsideVaults => "workbook_doc_outside_vaults",
            Self::WorkbookExemplarOutsideRepo => "workbook_exemplar_outside_repo",
            Self::InvalidFrontmatter => "invalid_frontmatter",
            Self::InvalidVaultRoot => "invalid_vault_root",
            Self::SharingNotOwner => "sharing_not_owner",
            Self::SharingRootLocked => "sharing_root_locked",
            Self::SharingGenesisInputsChanged => "sharing_genesis_inputs_changed",
            Self::SharingPending => "sharing_pending",
            Self::SharingRejected => "sharing_rejected",
            Self::SharingPolicyUnsupported => "sharing_policy_unsupported",
            Self::SharingMemberNotActive => "sharing_member_not_active",
            Self::SharingSplitInvalid => "sharing_split_invalid",
            Self::SharingHandshakeUnavailable => "sharing_handshake_unavailable",
            Self::StaleSharingResponse => "stale_sharing_response",
            Self::ConflictingSharingResponse => "conflicting_sharing_response",
            Self::SharingHandshakeUnauthorized => "sharing_handshake_unauthorized",
            Self::SharingEnclave(_) => "sharing_enclave_failed",
            Self::SharingCoordination(_) => "sharing_coordination_failed",
            Self::SharingSerialization(_) => "sharing_serialization_failed",
            Self::SharingMalformedRecord => "sharing_record_malformed",
            Self::SharingRandomness(_) => "sharing_randomness_failed",
            Self::SharingPeerCall(_) => "sharing_peer_call_failed",
            Self::SharingMachine(_) => "sharing_machine_failed",
            Self::SharingPublishing(_) => "sharing_publishing_failed",
            Self::SharingUser(_) => "sharing_user_failed",
            Self::SharedRecordNotAuthorized => "shared_record_not_authorized",
            Self::SharedRecordPending => "shared_record_pending",
            Self::SharedRecordMismatch => "shared_record_unavailable",
            Self::PublicationIntentMissing => "publication_intent_missing",
            Self::PublicationSnapshotNotReady => "publication_snapshot_not_ready",
            Self::PublicationOwnerMismatch => "publication_owner_mismatch",
            Self::PublicationProjectMismatch => "publication_project_mismatch",
            Self::PublicationBindingMissing => "publication_binding_missing",
            Self::PublicationMountMismatch => "publication_mount_mismatch",
            Self::PublicationRootMismatch => "publication_root_mismatch",
            Self::PublicationRootMissing => "publication_root_missing",
            Self::PairingFailed => "pairing_failed",
            Self::PairingBundleUnavailable(_) => "pairing_bundle_unavailable",
            Self::RemoteUnavailable => "remote_unavailable",
            Self::MachineUserMissing => "machine_user_missing",
            Self::MachineUnbindingFailed
            | Self::UnbindingUser(_)
            | Self::UnbindingEnclave(_)
            | Self::UnbindingIssuer(_)
            | Self::UnbindingJournal(_)
            | Self::UnbindingAuth(_) => "machine_unbinding_failed",
            Self::DelegationPreparation(_)
            | Self::DelegationMachine(_)
            | Self::DelegationJournal(_)
            | Self::DelegationResult(_) => "task_data_invalid",
            Self::HandoffRemote(_) | Self::HandoffMachine(_) | Self::RemoteBuildTransport(_) => "remote_unavailable",
            Self::RotationPayloadConflict => "rotation_payload_conflict",
            Self::ProfileImportBusy => "profile_import_busy",
            Self::Database(_) | Self::Query(_) => "database",
            Self::DispatchContext(_) | Self::Auth(_) | Self::ChannelSend | Self::ChannelReceive => "infrastructure",
            Self::TicketNotActive => "ticket_not_active",
            Self::SonyaServiceUnavailable => "sonya_service_unavailable",
            Self::HelloWorldTicketInvalid => "hello_world_ticket_invalid",
            Self::SonyaSession(_) => "sonya_session_failed",
            Self::PeerIdentityMismatch => "peer_identity_mismatch",
            Self::StartOutcomeUnknown => "delegation_start_outcome_unknown",
            Self::UnexpectedResponse { .. } => "unexpected_response",
            Self::RootUnavailable(_) => "project_root_unavailable",
            Self::LocalRootMissing => "project_local_root_missing",
            Self::LogoUnavailable => "project_logo_unavailable",
            Self::InvalidBuildLogDir => "invalid_build_log_dir",
            Self::BranchDirty => "project_branch_dirty",
            Self::BranchProtected => "project_branch_protected",
            Self::BranchNotFound => "project_branch_not_found",
            Self::BranchExists => "project_branch_exists",
            Self::BranchNameInvalid => "project_branch_name_invalid",
            // Preserve the historical RPC identity for branch Git failures.
            Self::BranchGit(_) => "jj",
            Self::DuplicateTicketOrder => "project_duplicate_ticket_order",
            Self::RootDivergent => "project_root_divergent",
            Self::NothingToCheckOut => "nothing_to_check_out",
            Self::InvalidRoot => "invalid_project_root",
            Self::NotGitRepository { .. } => "not_git_repository",
            Self::InvalidRootEncoding => "invalid_project_root_encoding",
            Self::NameRequired => "project_name_required",
            Self::InvalidTaskCron(_) => "invalid_task_cron",
            Self::InvalidTaskTrigger => "invalid_task_trigger",
            Self::Flow(_) => "flow_operation_failed",
            Self::ManifestRejected => "delegation_manifest_rejected",
            Self::TaskDataInvalid => "task_data_invalid",
            Self::TaskNotOwnerLocal => "task_not_owner_local",
            Self::TaskHandoffInProgress => "task_handoff_in_progress",
            Self::TaskSourceNotActive => "task_source_not_active",
            Self::StaleTaskRevision => "stale_task_revision",
            Self::StaleTaskGeneration => "stale_task_generation",
            Self::TaskActive => "task_active",
            Self::SystemTaskHandoffUnavailable => "system_task_handoff_unavailable",
            Self::NotFound => "project_not_found",
            Self::ArchiveUnavailable => "project_archive_unavailable",
            Self::Clock => "clock_unavailable",
            Self::InvalidSchema(_) => "invalid_slot_schema",
            Self::InvalidSlotValue(_) => "invalid_slot_value",
            Self::InvalidStoredSchema(_) => "invalid_stored_schema",
            Self::SlotNameRequired => "slot_name_required",
            Self::SlotNotFound => "slot_not_found",
            Self::Workspace(error) => error.rpc_code(),
            Self::Transfer(_) => "repository_transfer_failed",
            Self::Ticket(error) => error.rpc_code(),
            Self::TicketServiceUnavailable => "ticket_service_unavailable",
            Self::TicketProjectMismatch => "ticket_project_mismatch",
            Self::Knowledge(_) => "knowledge_unavailable",
            Self::RemoteBuildRefused => "remote_build_refused",
            Self::RoutineSourceDiscoveryRefused => "routine_source_discovery_refused",
            Self::RemoteBuildInvalid => "remote_build_invalid",
            Self::RemoteBuildJournal(_) => "remote_build_journal",
            Self::CanvasRefused { .. } => "canvas_refused",
        }
    }
}

impl From<GeneratedCallError<ProjectError>> for ProjectError {
    fn from(error: GeneratedCallError<ProjectError>) -> Self {
        match error {
            GeneratedCallError::DomainError(error) => error,
            GeneratedCallError::Authentication(error) => error.into(),
            GeneratedCallError::InputClosed => Self::ChannelSend,
            GeneratedCallError::ReplyDropped => Self::ChannelReceive,
            GeneratedCallError::UnexpectedResponse { expected, actual } => Self::UnexpectedResponse {
                expected: expected.to_owned(),
                actual: actual.to_owned(),
            },
        }
    }
}

/// Canonicalized path explicitly handed to Yach by the caller.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct HandedOverProjectRoot(PathBuf);

/// Portable project identity and its ticket count, without machine-local paths.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, specta::Type, schemars::JsonSchema)]
pub struct KnownTransferProject {
    pub id: String,
    pub name: String,
    pub ticket_count: u64,
}

impl HandedOverProjectRoot {
    pub(super) fn path(&self) -> &Path {
        &self.0
    }

    /// Canonicalizes only the supplied path and opens it without searching parent directories.
    pub(super) fn validate(path: &Path) -> Result<(Self, String), ProjectError> {
        let supplied = std::fs::symlink_metadata(path)?;
        if supplied.file_type().is_symlink() || !supplied.is_dir() {
            return Err(ProjectError::InvalidRoot);
        }
        let canonical = std::fs::canonicalize(path)?;
        let metadata = std::fs::symlink_metadata(&canonical)?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(ProjectError::InvalidRoot);
        }
        let _repository = gix::open(&canonical).map_err(|source| ProjectError::NotGitRepository {
            reason: "The selected directory is not a Git repository".to_owned(),
            source: Box::new(source),
        })?;
        let name = canonical
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| !name.trim().is_empty())
            .ok_or(ProjectError::InvalidRootEncoding)?
            .to_owned();
        Ok((Self(canonical), name))
    }
}

/// Creates a UUID string for a new project record.
pub(super) fn project_id() -> String {
    Uuid::new_v4().to_string()
}

/// Returns a checked Unix timestamp for a persisted project.
pub(super) fn created_at() -> Result<i64, ProjectError> {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| ProjectError::Clock)?
        .as_secs();
    i64::try_from(seconds).map_err(|_| ProjectError::Clock)
}
