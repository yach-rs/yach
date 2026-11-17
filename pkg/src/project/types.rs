use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use aves::auth::{AvesAuthError, MachineIssuerId};
use aves::bus::DispatchContextError;
use aves::flow::{FlowError, FlowExecutionId, FlowExecutionStatus, FlowId, FlowTimestamp, LifecycleCorrelation};
use aves::machine::MachineError;
use aves::runtime::GeneratedCallError;
use aves::utils::database::DatabaseError;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;
use uuid::Uuid;

use super::canvas::CanvasErrorReason;
use super::delegation::{DelegationError, client::DelegationClientError, launch::ReceiverPreparationError};
use crate::application_ui::labels::project as labels;
use crate::enclave::EnclaveError;
use crate::project::workspace::{
    ReviewParent, WorkspaceAgentIdentity, WorkspaceCancelMode, WorkspaceError, WorkspaceIntentSource, WorkspaceOwner,
};
use crate::ticket::{ProjectId, TicketError};
use crate::user::UserError;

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
    /// No workspace intent exists for the publication flow.
    #[error("{}", labels::PUBLICATION_INTENT_MISSING)]
    PublicationIntentMissing,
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
    /// The requested task placement predates the durable generation.
    #[error("{}", labels::PROJECT_TASK_STALE_GENERATION)]
    StaleTaskGeneration,
    /// A task cannot move while a firing is active.
    #[error("{}", labels::PROJECT_TASK_ACTIVE)]
    TaskActive,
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
            Self::PublicationIntentMissing => "publication_intent_missing",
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
            Self::PeerIdentityMismatch => "peer_identity_mismatch",
            Self::StartOutcomeUnknown => "delegation_start_outcome_unknown",
            Self::UnexpectedResponse { .. } => "unexpected_response",
            Self::RootUnavailable(_) => "project_root_unavailable",
            Self::LocalRootMissing => "project_local_root_missing",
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
            Self::StaleTaskGeneration => "stale_task_generation",
            Self::TaskActive => "task_active",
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
