use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use aves::auth::{AvesAuthError, MachineIssuerId};
use aves::bus::DispatchContextError;
use aves::coordination::{
    Acceptance, ChainHalted, CoordinationError, DomainId, Invitation, MachineBound, MachineId, MemberIdentityProof,
    MemberRecord, MembershipDecision, SharingBootstrap, SharingDecision, SharingNoticeKey, SignedBody, UserId,
};
use aves::flow::{FlowError, FlowExecutionId, FlowExecutionStatus, FlowId, FlowTimestamp, LifecycleCorrelation};
use aves::machine::MachineError;
use aves::runtime::GeneratedCallError;
use aves::utils::database::DatabaseError;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;
use uuid::Uuid;

use super::canvas::{CanvasErrorReason, ProjectCanvasPushers, ProjectCanvasReadiness};
use super::delegation::{DelegationError, client::DelegationClientError, launch::ReceiverPreparationError};
use crate::application_ui::labels::project as labels;
use crate::enclave::EnclaveError;
use crate::project::workspace::{
    ReviewParent, WorkspaceAgentIdentity, WorkspaceCancelMode, WorkspaceError, WorkspaceIntentSource, WorkspaceOwner,
};
use crate::publishing::PublishingError;
use crate::ticket::{ProjectId, TicketError};
use crate::user::UserError;
use crate::utils::error::YachError;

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
    pub status_message: String,
    pub halted: Option<ChainHalted>,
    pub halted_message: Option<String>,
}

/// Admission state for a member's latest collective split record.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum MemberParticipationStatus {
    Committed,
    Pending,
    Rejected,
}

impl MemberParticipationStatus {
    /// Returns the localized explanation for the latest split disposition.
    pub fn label(self) -> &'static str {
        match self {
            Self::Committed => labels::member_split::COMMITTED,
            Self::Pending => labels::member_split::PENDING,
            Self::Rejected => labels::member_split::REJECTED,
        }
    }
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

/// Local checks and publishing configuration for a project's dashboard.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ProjectChecksRead {
    pub readiness: ProjectCanvasReadiness,
    pub pushers: ProjectCanvasPushers,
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
}

/// Machine-local facts associated with a shared project.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectLocalBinding {
    pub root: Option<PathBuf>,
    /// Machine-local logo selection, never serialized.
    #[serde(skip)]
    #[specta(skip)]
    #[schemars(skip)]
    pub logo: Option<PathBuf>,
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
    pub next_fire_at: Option<FlowTimestamp>,
    /// Whether Aves currently reports an active or aborting execution for this task's flow.
    pub is_active: bool,
    pub last_result: Option<ProjectTaskResult>,
    // --- project patch (subtask 13) ---
    /// Machine currently owning the task scheduler.
    #[serde(default)]
    pub owner_machine: Option<String>,
}

/// A named project-defined schema for a ticket value.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSlotDefinition {
    pub name: String,
    pub schema: Value,
}

/// A project-local capability definition, keyed by the global set identity.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectPermissionSet {
    pub id: String,
    pub name: String,
    pub created_at: i64,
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
pub(crate) struct ProjectWorkspaceIntent {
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
    pub reason: String,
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
    /// The project is not locally owned and rooted.
    #[error("{}", labels::SHARING_NOT_OWNER)]
    SharingNotOwner,
    /// Root custody is locked.
    #[error("{}", labels::SHARING_ROOT_LOCKED)]
    SharingRootLocked,
    /// The original immutable genesis inputs cannot be reconstructed.
    #[error("{}", labels::SHARING_GENESIS_CHANGED)]
    SharingGenesisInputsChanged,
    /// A required sharing service or commitment is not ready.
    #[error("{}", labels::SHARING_PENDING)]
    SharingPending,
    /// Coordination rejected the owner registration.
    #[error("{}", labels::SHARING_REJECTED)]
    SharingRejected,
    /// The requested chain policy is not supported by this application.
    #[error("{}", labels::SHARING_POLICY_UNSUPPORTED)]
    SharingPolicyUnsupported,
    /// The local user is not an active member of the collective.
    #[error("{}", labels::member_split::NOT_MEMBER)]
    SharingMemberNotActive,
    /// The supplied split is empty, duplicated, nonpositive, or names an uncertified machine.
    #[error("{}", labels::member_split::INVALID)]
    SharingSplitInvalid,
    /// The authenticated machine is not covered by a committed sharing grant.
    #[error("{}", labels::shared_serving::NOT_AUTHORIZED)]
    SharedRecordNotAuthorized,
    /// A shared publication is not committed or the retained envelope is not ready.
    #[error("{}", labels::shared_serving::PENDING)]
    SharedRecordPending,
    /// The retained envelope does not match its committed reference and digest.
    #[error("{}", labels::shared_serving::UNAVAILABLE)]
    SharedRecordMismatch,
    /// Sharing invitation delivery is not yet available.
    #[error("{}", labels::sharing_handshake::UNAVAILABLE)]
    SharingHandshakeUnavailable,
    /// The invitation response revision has advanced.
    #[error("{}", labels::sharing_handshake::STALE)]
    StaleSharingResponse,
    /// A competing response already owns this invitation revision.
    #[error("{}", labels::sharing_handshake::CONFLICT)]
    ConflictingSharingResponse,
    /// The authenticated machine is not authorized for this invitation.
    #[error("{}", labels::sharing_handshake::UNAUTHORIZED)]
    SharingHandshakeUnauthorized,
    /// Root signing failed for a reason other than a locked root.
    #[error("{}", labels::SHARING_PENDING)]
    #[specta(skip)]
    SharingEnclave(#[source] Box<EnclaveError>),
    /// A Coordination command failed for a reason other than a sharing service not being ready.
    #[error("{}", labels::SHARING_COORDINATION_FAILED)]
    #[specta(skip)]
    SharingCoordination(#[source] Box<CoordinationError>),
    /// A signed sharing record could not be decoded.
    #[error("{}", labels::SHARING_SERIALIZATION_FAILED)]
    #[specta(skip)]
    SharingSerialization(#[source] serde_json::Error),
    /// The operating system could not supply secure random bytes.
    #[error("{}", labels::SHARING_RANDOMNESS_FAILED)]
    #[specta(skip)]
    SharingRandomness(#[source] getrandom::Error),
    /// Stored or received sharing data violates its expected shape.
    #[error("{}", labels::SHARING_RECORD_MALFORMED)]
    SharingMalformedRecord,
    /// A call to the owner machine failed.
    #[error("{}", labels::DELEGATION_REMOTE_UNAVAILABLE)]
    #[specta(skip)]
    SharingPeerCall(#[source] Box<DelegationClientError>),
    /// The shared publication store failed to read a retained envelope.
    #[error("{}", labels::SHARING_PUBLISHING_FAILED)]
    #[specta(skip)]
    SharingPublishing(#[source] Box<PublishingError>),
    /// A user identity lookup for sharing failed.
    #[error("{}", labels::SHARING_USER_FAILED)]
    #[specta(skip)]
    SharingUser(#[source] Box<UserError>),
    /// A machine status lookup for sharing failed.
    #[error("{}", labels::SHARING_MACHINE_FAILED)]
    #[specta(skip)]
    SharingMachine(#[source] Box<MachineError>),
    /// No workspace intent exists for the publication flow.
    #[error("{}", labels::PUBLICATION_INTENT_MISSING)]
    PublicationIntentMissing,
    /// The frozen source records or their owner identity are not ready.
    #[error("{}", labels::publication_snapshot::NOT_READY)]
    PublicationSnapshotNotReady,
    /// The workspace belongs to something other than a publication.
    #[error("{}", labels::PUBLICATION_OWNER_MISMATCH)]
    PublicationOwnerMismatch,
    /// The workspace intent names a different project.
    #[error("{}", labels::PUBLICATION_PROJECT_MISMATCH)]
    PublicationProjectMismatch,
    /// This machine has no project repository binding.
    #[error("{}", labels::PUBLICATION_BINDING_MISSING)]
    PublicationBindingMissing,
    /// The recorded execution root does not match the callback.
    #[error("{}", labels::PUBLICATION_MOUNT_MISMATCH)]
    PublicationMountMismatch,
    /// The binding no longer matches the execution's recorded project root.
    #[error("{}", labels::PUBLICATION_ROOT_MISMATCH)]
    PublicationRootMismatch,
    /// No execution root is recorded for the flow execution.
    #[error("{}", labels::PUBLICATION_ROOT_MISSING)]
    PublicationRootMissing,
    /// Pairing identity exchange could not be completed.
    #[error("{}", labels::PAIRING_FAILED)]
    PairingFailed,
    /// The selected executor could not be reached.
    #[error("{}", labels::DELEGATION_REMOTE_UNAVAILABLE)]
    RemoteUnavailable,
    /// Local shared user identity has not been established.
    #[error("{}", labels::MACHINE_USER_MISSING)]
    MachineUserMissing,
    /// Machine unbinding could not be verified or applied.
    #[error("{}", labels::MACHINE_UNBINDING_FAILED)]
    MachineUnbindingFailed,
    /// User identity lookup failed during machine unbinding.
    #[error("{}", labels::MACHINE_UNBINDING_FAILED)]
    #[specta(skip)]
    UnbindingUser(#[source] Box<UserError>),
    /// Enclave verification failed during machine unbinding.
    #[error("{}", labels::MACHINE_UNBINDING_FAILED)]
    #[specta(skip)]
    UnbindingEnclave(#[source] Box<EnclaveError>),
    /// Machine issuer parsing failed during machine unbinding.
    #[error("{}", labels::MACHINE_UNBINDING_FAILED)]
    #[specta(skip)]
    UnbindingIssuer(#[source] <MachineIssuerId as std::str::FromStr>::Err),
    /// Delegation journal update failed during machine unbinding.
    #[error("{}", labels::MACHINE_UNBINDING_FAILED)]
    #[specta(skip)]
    UnbindingJournal(#[source] Box<DelegationError>),
    /// Peer revocation failed during machine unbinding.
    #[error("{}", labels::MACHINE_UNBINDING_FAILED)]
    #[specta(skip)]
    UnbindingAuth(#[source] AvesAuthError),
    /// Receiver preparation failed while preserving its underlying cause.
    #[error("{}", labels::PROJECT_QUERY_FAILED)]
    #[specta(skip)]
    DelegationPreparation(#[source] Box<ReceiverPreparationError>),
    /// Machine status lookup failed during delegated preparation.
    #[error("{}", labels::PROJECT_QUERY_FAILED)]
    #[specta(skip)]
    DelegationMachine(#[source] Box<MachineError>),
    /// Delegation journal lookup failed.
    #[error("{}", labels::PROJECT_QUERY_FAILED)]
    #[specta(skip)]
    DelegationJournal(#[source] Box<DelegationError>),
    /// Remote result reconciliation failed.
    #[error("{}", labels::PROJECT_QUERY_FAILED)]
    #[specta(skip)]
    DelegationResult(#[source] Box<DelegationClientError>),
    /// Remote task handoff failed.
    #[error("{}", labels::DELEGATION_REMOTE_UNAVAILABLE)]
    #[specta(skip)]
    HandoffRemote(#[source] Box<DelegationClientError>),
    /// Machine status lookup failed during task handoff.
    #[error("{}", labels::DELEGATION_REMOTE_UNAVAILABLE)]
    #[specta(skip)]
    HandoffMachine(#[source] Box<MachineError>),
    /// An existing rotation delivery has a different payload for the same identity.
    #[error("{}", labels::ROTATION_PAYLOAD_CONFLICT)]
    RotationPayloadConflict,
    /// Shared application database opening failed.
    #[error("{}", labels::PROJECT_DATABASE_FAILED)]
    #[specta(skip)]
    Database(#[from] DatabaseError),
    /// Project SQL failed.
    #[error("{}", labels::PROJECT_QUERY_FAILED)]
    #[specta(skip)]
    Query(#[from] turso::Error),
    /// A bus dispatch context was rejected before reaching Project.
    #[error("{}", labels::PROJECT_DISPATCH_CONTEXT_INVALID)]
    #[specta(skip)]
    DispatchContext(#[from] DispatchContextError),
    /// Authentication failed before the request reached Project.
    #[error("{}", labels::PROJECT_AUTHENTICATION_FAILED)]
    #[specta(skip)]
    Auth(#[from] AvesAuthError),
    /// The requested peer identity differs from the authenticated issuer.
    #[error("{}", labels::PROJECT_AUTHENTICATION_FAILED)]
    PeerIdentityMismatch,
    /// A start was attempted but no unique execution can be established.
    #[error("{}", labels::DELEGATION_START_UNKNOWN)]
    StartOutcomeUnknown,
    /// The generated actor request could not be delivered.
    #[error("{}", labels::PROJECT_CHANNEL_SEND_FAILED)]
    ChannelSend,
    /// The generated actor reply could not be received.
    #[error("{}", labels::PROJECT_CHANNEL_RECEIVE_FAILED)]
    ChannelReceive,
    /// The Discuss service needed to move Sonya's session is unavailable.
    #[error("{}", labels::SONYA_SERVICE_UNAVAILABLE)]
    SonyaServiceUnavailable,
    /// Ensuring a scope session failed in a composed domain.
    #[error(transparent)]
    #[specta(skip)]
    SonyaSession(Box<YachError>),
    /// A generated dispatcher received an unexpected response variant.
    #[error("{}", labels::project_unexpected_response(.expected, .actual))]
    UnexpectedResponse { expected: String, actual: String },
    /// The selected filesystem path could not be resolved.
    #[error("{}", labels::PROJECT_ROOT_UNAVAILABLE)]
    #[specta(skip)]
    RootUnavailable(#[from] std::io::Error),
    /// No local root has been handed over for this project.
    #[error("{}", labels::PROJECT_ROOT_UNAVAILABLE)]
    LocalRootMissing,
    /// The chosen logo is unavailable or is not a regular file.
    #[error("{}", labels::PROJECT_LOGO_UNAVAILABLE)]
    LogoUnavailable,
    /// The chosen logo resolves outside the authorized project root.
    #[error("{}", labels::PROJECT_LOGO_OUTSIDE_ROOT)]
    LogoOutsideRoot,
    /// The chosen logo path cannot be stored as UTF-8.
    #[error("{}", labels::PROJECT_LOGO_UNAVAILABLE)]
    LogoInvalidEncoding,
    /// The selected repository's HEAD does not descend from the recorded base.
    #[error("{}", labels::PROJECT_ROOT_DIVERGENT)]
    RootDivergent,
    /// There is no landed stage available for an initial checkout.
    #[error("{}", labels::PROJECT_NOTHING_TO_CHECK_OUT)]
    NothingToCheckOut,
    /// The supplied path is not a valid directory.
    #[error("{}", labels::PROJECT_ROOT_INVALID)]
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
    #[error("{}", labels::PROJECT_ROOT_INVALID)]
    InvalidRootEncoding,
    /// A project name was empty or whitespace-only.
    #[error("{}", labels::PROJECT_NAME_REQUIRED)]
    NameRequired,
    /// A task schedule is not a valid five-field cron expression.
    #[error("{}", labels::PROJECT_TASK_CRON_INVALID)]
    #[specta(skip)]
    InvalidTaskCron(#[source] serde_json::Error),
    /// A Flow catalog operation failed.
    #[error(transparent)]
    #[specta(skip)]
    Flow(#[from] Box<FlowError>),
    /// The receiver rejected the delegated Flow definition before execution.
    #[error("{}", labels::DELEGATION_MANIFEST_REJECTED)]
    ManifestRejected,
    /// A stored task or its corresponding trigger is invalid or unavailable.
    #[error("{}", labels::PROJECT_QUERY_FAILED)]
    TaskDataInvalid,
    /// A task revision must be applied on its current owner.
    #[error("{}", labels::PROJECT_TASK_NOT_OWNER_LOCAL)]
    TaskNotOwnerLocal,
    /// A task cannot be revised during a handoff or adoption.
    #[error("{}", labels::PROJECT_TASK_HANDOFF_IN_PROGRESS)]
    TaskHandoffInProgress,
    /// The task has advanced beyond the requested revision.
    #[error("{}", labels::PROJECT_TASK_STALE_REVISION)]
    StaleTaskRevision,
    /// The requested task placement predates the durable generation.
    #[error("{}", labels::PROJECT_TASK_STALE_GENERATION)]
    StaleTaskGeneration,
    /// A task cannot move while a firing is active.
    #[error("{}", labels::PROJECT_TASK_ACTIVE)]
    TaskActive,
    /// A machine-local system task cannot be handed off.
    #[error("{}", labels::PROJECT_TASK_SYSTEM_HANDOFF_UNAVAILABLE)]
    SystemTaskHandoffUnavailable,
    /// A project identifier does not resolve to a stored project.
    #[error("{}", labels::PROJECT_NOT_FOUND)]
    NotFound,
    /// The system clock could not provide a Unix timestamp.
    #[error("{}", labels::PROJECT_CLOCK_UNAVAILABLE)]
    Clock,
    /// A schema is invalid or references an unavailable external resource.
    #[error("{}", labels::invalid_schema(.0.kind().keyword(), .0))]
    #[specta(skip)]
    InvalidSchema(#[source] Box<jsonschema::ValidationError<'static>>),
    /// A value failed a schema keyword, retaining the validator's typed operands.
    #[error("{}", labels::invalid_slot_value(.0.kind().keyword(), .0))]
    #[specta(skip)]
    InvalidSlotValue(#[source] Box<jsonschema::ValidationError<'static>>),
    /// A persisted schema cannot be decoded.
    #[error("{}", labels::PROJECT_STORED_JSON_INVALID)]
    #[specta(skip)]
    InvalidStoredSchema(#[from] serde_json::Error),
    /// A slot identity is empty.
    #[error("{}", labels::PROJECT_SLOT_NAME_REQUIRED)]
    SlotNameRequired,
    /// The requested project slot has no definition.
    #[error("{}", labels::PROJECT_SLOT_NOT_FOUND)]
    SlotNotFound,
    /// A permission set identity or name is empty.
    #[error("{}", labels::PROJECT_PERMISSION_SET_REQUIRED)]
    PermissionSetRequired,
    /// A project-local permission set could not be read after writing it.
    #[error("{}", labels::PROJECT_PERMISSION_SET_NOT_FOUND)]
    PermissionSetNotFound,
    /// The cache mapping or its stored representation is invalid.
    #[error("{}", labels::PROJECT_CACHE_INVALID)]
    InvalidCache,
    /// A destination is reserved or cannot be confined to the workspace.
    #[error("{}", labels::PROJECT_CACHE_DESTINATION_INVALID)]
    InvalidCacheDestination,
    /// The source no longer resolves to the user-authorized location.
    #[error("{}", labels::PROJECT_CACHE_SOURCE_CHANGED)]
    CacheSourceChanged,
    /// A workspace operation failed without losing its concrete workspace cause.
    #[error(transparent)]
    #[specta(skip)]
    Workspace(Box<WorkspaceError>),
    /// Repository transfer preparation or publication failed.
    #[error("{}", crate::application_ui::labels::transfer::FETCH_MACHINE_FAILED)]
    #[specta(skip)]
    Transfer(#[source] Box<super::transfer::TransferError>),
    /// Ticket domain lookup failed.
    #[error(transparent)]
    #[specta(skip)]
    Ticket(Box<TicketError>),
    /// Ticket service has not been published.
    #[error("{}", labels::PROJECT_TICKET_SERVICE_UNAVAILABLE)]
    TicketServiceUnavailable,
    /// The selected ticket belongs to a different project.
    #[error("{}", crate::application_ui::labels::canvas::TICKET_PROJECT_MISMATCH)]
    TicketProjectMismatch,
    /// The configured Knowledge vault could not be read.
    #[error("{}", labels::PROJECT_QUERY_FAILED)]
    #[specta(skip)]
    Knowledge(#[source] Box<super::knowledge_summary::KnowledgeSummaryError>),
    /// A script set failed representative validation.
    #[error("{}", crate::application_ui::labels::canvas::check_refusal(.script, .context, .reason))]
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

impl rspc::Error for ProjectError {
    fn into_procedure_error(self) -> rspc::ProcedureError {
        rspc::ProcedureError::Resolver(rspc::ResolverError::new(self.to_string(), Some(self)))
    }
}

impl ProjectError {
    /// Stable client-facing error code for Project bus failures.
    pub(crate) fn rpc_code(&self) -> &'static str {
        match self {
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
            Self::HandoffRemote(_) | Self::HandoffMachine(_) => "remote_unavailable",
            Self::RotationPayloadConflict => "rotation_payload_conflict",
            Self::Database(_) | Self::Query(_) => "database",
            Self::DispatchContext(_) | Self::Auth(_) | Self::ChannelSend | Self::ChannelReceive => "infrastructure",
            Self::SonyaServiceUnavailable => "sonya_service_unavailable",
            Self::SonyaSession(_) => "sonya_session_failed",
            Self::PeerIdentityMismatch => "peer_identity_mismatch",
            Self::StartOutcomeUnknown => "delegation_start_outcome_unknown",
            Self::UnexpectedResponse { .. } => "unexpected_response",
            Self::RootUnavailable(_) => "project_root_unavailable",
            Self::LocalRootMissing => "project_local_root_missing",
            Self::LogoUnavailable => "project_logo_unavailable",
            Self::LogoOutsideRoot => "project_logo_outside_root",
            Self::LogoInvalidEncoding => "project_logo_invalid_encoding",
            Self::RootDivergent => "project_root_divergent",
            Self::NothingToCheckOut => "nothing_to_check_out",
            Self::InvalidRoot => "invalid_project_root",
            Self::NotGitRepository { .. } => "not_git_repository",
            Self::InvalidRootEncoding => "invalid_project_root_encoding",
            Self::NameRequired => "project_name_required",
            Self::InvalidTaskCron(_) => "invalid_task_cron",
            Self::Flow(_) => "flow_operation_failed",
            Self::ManifestRejected => "delegation_manifest_rejected",
            Self::TaskDataInvalid => "task_data_invalid",
            Self::TaskNotOwnerLocal => "task_not_owner_local",
            Self::TaskHandoffInProgress => "task_handoff_in_progress",
            Self::StaleTaskRevision => "stale_task_revision",
            Self::StaleTaskGeneration => "stale_task_generation",
            Self::TaskActive => "task_active",
            Self::SystemTaskHandoffUnavailable => "system_task_handoff_unavailable",
            Self::NotFound => "project_not_found",
            Self::Clock => "clock_unavailable",
            Self::InvalidSchema(_) => "invalid_slot_schema",
            Self::InvalidSlotValue(_) => "invalid_slot_value",
            Self::InvalidStoredSchema(_) => "invalid_stored_schema",
            Self::SlotNameRequired => "slot_name_required",
            Self::SlotNotFound => "slot_not_found",
            Self::PermissionSetRequired => "permission_set_required",
            Self::PermissionSetNotFound => "permission_set_not_found",
            Self::InvalidCache => "invalid_cache",
            Self::InvalidCacheDestination => "invalid_cache_destination",
            Self::CacheSourceChanged => "cache_source_changed",
            Self::Workspace(error) => error.rpc_code(),
            Self::Transfer(_) => "repository_transfer_failed",
            Self::Ticket(error) => error.rpc_code(),
            Self::TicketServiceUnavailable => "ticket_service_unavailable",
            Self::TicketProjectMismatch => "ticket_project_mismatch",
            Self::Knowledge(_) => "knowledge_unavailable",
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
            reason: labels::PROJECT_NOT_GIT_REPOSITORY.to_owned(),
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
