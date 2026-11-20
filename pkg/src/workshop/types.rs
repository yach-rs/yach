use aves::auth::AvesAuthError;
use aves::auth::MachineIssuerId;
use aves::bus::DispatchContextError;
use aves::flow::{FlowDefinition, FlowError, FlowId};
use aves::runtime::GeneratedCallError;
use aves::utils::database::DatabaseError;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::error::Error as StdError;
use std::fmt::{self, Display};
use thiserror::Error;
use turso::Error as TursoError;
use uuid::Uuid;

use crate::application_ui::labels::workshop as labels;
use crate::gate::GatePolicySelection;
use crate::utils::error::YachError;

/// The supported version of serialized room payloads.
pub const ROOM_PAYLOAD_VERSION: u32 = 1;
pub use crate::user::WorkshopRoom;

impl WorkshopRoom {
    /// Returns the stable database name of this room.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Stages => "stages",
            Self::Tasks => "tasks",
            Self::Publication => "publication",
            Self::Context => "context",
            Self::Terrain => "terrain",
        }
    }
    /// Parses a room's database name, rejecting unknown names.
    pub(crate) fn from_db(value: &str) -> Result<Self, WorkshopError> {
        match value {
            "stages" => Ok(Self::Stages),
            "tasks" => Ok(Self::Tasks),
            "publication" => Ok(Self::Publication),
            "context" => Ok(Self::Context),
            "terrain" => Ok(Self::Terrain),
            _ => Err(WorkshopError::InvalidInput),
        }
    }
}

/// Failures while composing a project Context team.
#[derive(Debug)]
pub enum ContextCompositionError {
    /// The Discuss operation failed.
    Dispatch(Box<YachError>),
    /// The Discuss response could not be decoded.
    Response(serde_json::Error),
    /// The requested team or its required metadata is unavailable.
    MissingTeam,
}

impl Display for ContextCompositionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(labels::CONTEXT_DELIVERY_UNAVAILABLE)
    }
}

impl StdError for ContextCompositionError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Dispatch(error) => Some(error.as_ref()),
            Self::Response(error) => Some(error),
            Self::MissingTeam => None,
        }
    }
}

/// Failures encountered while operating the Workshop.
#[derive(Debug, Error, specta::Type)]
pub enum WorkshopError {
    /// The requested Workshop record does not exist.
    #[error("{}", labels::NOT_FOUND)]
    NotFound,
    /// The supplied input is invalid.
    #[error("{}", labels::INVALID_INPUT)]
    InvalidInput,
    /// Context team composition could not be completed.
    #[error("{}", labels::CONTEXT_DELIVERY_UNAVAILABLE)]
    #[specta(skip)]
    ContextUnavailable(#[source] ContextCompositionError),
    // --- bill evidence (subtask 14) ---
    /// The required Bill evidence cannot be established.
    #[error("{}", labels::EVIDENCE_UNAVAILABLE)]
    EvidenceUnavailable,
    /// The requested state transition is not permitted.
    #[error("{}", labels::INVALID_TRANSITION)]
    InvalidTransition,
    /// The room payload version is missing or unsupported.
    #[error("{}", labels::UNKNOWN_PAYLOAD_VERSION)]
    UnknownPayloadVersion,
    /// The target no longer matches the expected state.
    #[error("{}", labels::STALE_TARGET)]
    StaleTarget,
    // --- links (subtask 07) ---
    /// The expected work revision is stale.
    #[error("{}", labels::STALE_REVISION)]
    StaleRevision,
    /// The work is already linked to the project.
    #[error("{}", labels::ALREADY_LINKED)]
    AlreadyLinked,
    /// A link application is still pending.
    #[error("{}", labels::APPLICATION_PENDING)]
    ApplicationPending,
    /// Trials are not supported for this room.
    #[error("{}", labels::TRIAL_NOT_SUPPORTED)]
    TrialRoomNotSupported,
    // --- acceptance (subtask 07) ---
    /// The trial result does not support acceptance.
    #[error("{}", labels::TRIAL_DOES_NOT_SUPPORT_ACCEPTANCE)]
    TrialDoesNotSupportAcceptance,
    /// The trial schedule is invalid or cannot be used.
    #[error("{}", labels::INVALID_INPUT)]
    InvalidTrialSchedule,
    /// A storage operation failed.
    #[error("{}", labels::STORAGE)]
    #[specta(skip)]
    Storage(#[from] DatabaseError),
    /// Authentication or authorization failed.
    #[error("{}", labels::AUTH)]
    #[specta(skip)]
    Auth(#[from] AvesAuthError),
    /// JSON serialization or deserialization failed.
    #[error("{}", labels::SERIALIZATION)]
    #[specta(skip)]
    Serialization(#[from] serde_json::Error),
    /// A dispatch context could not be established.
    #[error("{}", labels::DISPATCH)]
    #[specta(skip)]
    DispatchContext(#[from] DispatchContextError),
    /// The request channel closed before sending.
    #[error("{}", labels::CHANNEL_SEND)]
    ChannelSend,
    /// The response channel closed before replying.
    #[error("{}", labels::CHANNEL_RECEIVE)]
    ChannelReceive,
    /// A dispatched request returned a different response type than expected.
    #[error("{}", labels::unexpected_response(.expected, .actual))]
    UnexpectedResponse { expected: String, actual: String },
    /// A Flow request returned an unexpected response, retaining its source error.
    #[error("{}", labels::unexpected_response(.expected, &.source.to_string()))]
    #[specta(skip)]
    FlowResponse { expected: &'static str, source: FlowError },
    /// The requested researcher is unavailable.
    #[error("{}", labels::RESEARCHER_UNAVAILABLE)]
    ResearcherUnavailable,
    /// The researcher session could not start because Discuss failed.
    #[error("{}", labels::RESEARCHER_UNAVAILABLE)]
    #[specta(skip)]
    ResearcherDiscussUnavailable(#[source] corv::DiscussError),
    /// The submitter does not match the expected identity.
    #[error("{}", labels::SUBMITTER_MISMATCH)]
    SubmitterMismatch,
    /// The identity service is unavailable.
    #[error("{}", labels::IDENTITY_SERVICE_UNAVAILABLE)]
    IdentityServiceUnavailable,
    /// Resolving an identity through Discuss failed.
    #[error("{}", labels::IDENTITY_RESOLUTION)]
    #[specta(skip)]
    IdentityResolution(#[from] corv::DiscussError),
    /// A project operation failed.
    #[error("{}", labels::DISPATCH)]
    #[specta(skip)]
    Project(#[from] crate::project::ProjectError),
    /// A ticket operation failed.
    #[error("{}", labels::DISPATCH)]
    #[specta(skip)]
    Ticket(#[from] crate::ticket::TicketError),
    /// A machine operation failed.
    #[error("{}", labels::DISPATCH)]
    #[specta(skip)]
    Machine(#[from] aves::machine::MachineError),
    // --- publication apply (subtask 10) ---
    /// A publishing operation failed.
    #[error("{}", labels::DISPATCH)]
    #[specta(skip)]
    Publishing(#[from] crate::publishing::PublishingError),
}

impl rspc::Error for WorkshopError {
    fn into_procedure_error(self) -> rspc::ProcedureError {
        rspc::ProcedureError::Resolver(rspc::ResolverError::new(self.to_string(), Some(self)))
    }
}

impl WorkshopError {
    /// Returns the stable RPC classification for this error.
    pub(crate) fn rpc_code(&self) -> &'static str {
        match self {
            Self::NotFound => "not_found",
            Self::InvalidInput => "invalid_input",
            Self::ContextUnavailable(_) => "context_unavailable",
            Self::EvidenceUnavailable => "evidence_unavailable",
            Self::InvalidTransition => "invalid_transition",
            Self::UnknownPayloadVersion => "unknown_payload_version",
            Self::StaleTarget => "stale_target",
            Self::StaleRevision => "stale_revision",
            Self::AlreadyLinked => "already_linked",
            Self::ApplicationPending => "application_pending",
            Self::TrialRoomNotSupported => "trial_room_not_supported",
            Self::TrialDoesNotSupportAcceptance => "trial_does_not_support_acceptance",
            Self::InvalidTrialSchedule => "invalid_trial_schedule",
            Self::Storage(_) => "database",
            Self::Serialization(_) => "serialization",
            Self::UnexpectedResponse { .. } | Self::FlowResponse { .. } => "unexpected_response",
            Self::ResearcherUnavailable | Self::ResearcherDiscussUnavailable(_) => "researcher_unavailable",
            Self::SubmitterMismatch => "submitter_mismatch",
            Self::IdentityResolution(_)
            | Self::IdentityServiceUnavailable
            | Self::DispatchContext(_)
            | Self::Auth(_)
            | Self::ChannelSend
            | Self::ChannelReceive
            | Self::Project(_)
            | Self::Ticket(_)
            | Self::Machine(_)
            | Self::Publishing(_) => "infrastructure",
        }
    }
}

impl From<TursoError> for WorkshopError {
    fn from(error: TursoError) -> Self {
        Self::Storage(DatabaseError::from(error))
    }
}

impl From<GeneratedCallError<WorkshopError>> for WorkshopError {
    fn from(error: GeneratedCallError<WorkshopError>) -> Self {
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

/// Facts observed when checking an intent's proposed inputs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReadinessReport {
    pub satisfied: Vec<ReadinessCheck>,
    pub missing: Vec<MissingInput>,
}

/// A successfully checked prerequisite.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ReadinessCheck {
    Definition,
    Schedule,
    PublicationSettings,
    Knowledge { id: String },
    Machine,
    Baseline,
}

/// A prerequisite that could not be established.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum MissingInput {
    Definition,
    Schedule,
    PublicationSettings { detail: Option<String> },
    Knowledge { id: String },
    KnowledgeUnavailable,
    Machine,
    BaselineUnavailable,
}

impl ReadinessCheck {
    /// Returns the display label for this satisfied prerequisite.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Definition => labels::READINESS_DEFINITION,
            Self::Schedule => labels::READINESS_SCHEDULE,
            Self::PublicationSettings => labels::READINESS_PUBLICATION,
            Self::Knowledge { .. } => labels::READINESS_KNOWLEDGE,
            Self::Machine => labels::READINESS_MACHINE,
            Self::Baseline => labels::READINESS_BASELINE,
        }
    }
}

impl MissingInput {
    /// Returns the display label for this missing prerequisite.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Definition => labels::READINESS_DEFINITION_MISSING,
            Self::Schedule => labels::READINESS_SCHEDULE_MISSING,
            Self::PublicationSettings { .. } => labels::READINESS_PUBLICATION_MISSING,
            Self::Knowledge { .. } => labels::READINESS_KNOWLEDGE_MISSING,
            Self::KnowledgeUnavailable => labels::READINESS_KNOWLEDGE_UNAVAILABLE,
            Self::Machine => labels::READINESS_MACHINE_MISSING,
            Self::BaselineUnavailable => labels::READINESS_BASELINE_UNAVAILABLE,
        }
    }
}

/// A versioned work payload for one Workshop room.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(tag = "room", rename_all = "camelCase")]
pub enum RoomPayload {
    Stages(StagePayload),
    Tasks(TaskPayload),
    Publication(PublicationPayload),
    Context(ContextPayload),
    Terrain(TerrainPayload),
}

impl RoomPayload {
    /// Returns the room corresponding to this payload.
    pub fn room(&self) -> WorkshopRoom {
        match self {
            Self::Stages(_) => WorkshopRoom::Stages,
            Self::Tasks(_) => WorkshopRoom::Tasks,
            Self::Publication(_) => WorkshopRoom::Publication,
            Self::Context(_) => WorkshopRoom::Context,
            Self::Terrain(_) => WorkshopRoom::Terrain,
        }
    }

    /// Decodes JSON with the current payload version, rejecting missing or unsupported versions.
    pub fn decode(json: &str) -> Result<Self, WorkshopError> {
        let value: Value = serde_json::from_str(json)?;
        let version = value
            .get("payloadVersion")
            .and_then(Value::as_u64)
            .unwrap_or_default();
        if version != u64::from(ROOM_PAYLOAD_VERSION) {
            return Err(WorkshopError::UnknownPayloadVersion);
        }
        Ok(serde_json::from_value(value)?)
    }
}

/// A stage's flow, gate and permissions.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StagePayload {
    pub payload_version: u32,
    pub name: Option<String>,
    pub child: FlowDefinition,
    pub gate: GatePolicySelection,
    pub permission_set_ids: Vec<String>,
}

/// A scheduled task and its flow definition.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TaskPayload {
    pub payload_version: u32,
    pub name: String,
    pub schedule: String,
    pub definition: FlowDefinition,
}

/// Publication provider, destination and settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PublicationPayload {
    pub payload_version: u32,
    pub provider: String,
    pub destination: String,
    pub settings: Value,
}

/// Instructions, guidance and knowledge used as context.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ContextPayload {
    pub payload_version: u32,
    pub instructions: String,
    pub guidance: Vec<String>,
    pub knowledge_ids: Vec<String>,
}

/// The kinds of work to which a machine placement applies.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TerrainScope {
    Stages,
    Tasks,
    StagesAndTasks,
}

/// Machine placement and the work it applies to.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TerrainPayload {
    pub payload_version: u32,
    pub machine: MachineIssuerId,
    pub scope: TerrainScope,
}

// --- project patch (subtask 13) ---
/// Lifecycle state of a proposed project patch.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProjectPatchStatus {
    Proposed,
    Applied,
    Stale,
    Failed,
    Dismissed,
}

impl ProjectPatchStatus {
    /// Returns the stable database name of this status.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Proposed => "proposed",
            Self::Applied => "applied",
            Self::Stale => "stale",
            Self::Failed => "failed",
            Self::Dismissed => "dismissed",
        }
    }
    /// Parses a database status, rejecting unknown values.
    pub(crate) fn from_db(value: &str) -> Result<Self, WorkshopError> {
        match value {
            "proposed" => Ok(Self::Proposed),
            "applied" => Ok(Self::Applied),
            "stale" => Ok(Self::Stale),
            "failed" => Ok(Self::Failed),
            "dismissed" => Ok(Self::Dismissed),
            _ => Err(WorkshopError::InvalidInput),
        }
    }
}

/// A persisted project patch and its provenance and status.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectPatchRow {
    pub id: Uuid,
    pub project_id: String,
    pub patch: ProjectPatch,
    pub room: WorkshopRoom,
    pub rationale: String,
    pub intent_id: Option<Uuid>,
    pub attribution: Attribution,
    pub status: ProjectPatchStatus,
    pub reason: Option<String>,
    pub created_at: i64,
}

/// A proposed change to a project-owned value.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ProjectPatch {
    Task {
        project_id: String,
        task_flow_id: FlowId,
        expected_revision: i64,
        schedule: String,
        definition: FlowDefinition,
    },
    Profile {
        project_id: String,
        profile_id: Uuid,
        expected_settings: Value,
        settings: Value,
    },
    Placement {
        project_id: String,
        target: PlacementTarget,
        expected_machine: Option<MachineIssuerId>,
        machine: Option<MachineIssuerId>,
    },
    ContextSlot {
        project_id: String,
        slot_name: String,
        expected_value: Option<Value>,
        value: Value,
    },
}

/// The task or stage whose machine placement is changed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum PlacementTarget {
    Task { task_flow_id: FlowId },
    Stage { ticket_id: String, stage: u32 },
}

/// Lifecycle state of a Workshop intent.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum IntentState {
    Evidence,
    Readiness,
    Trial,
    Rule,
    Accepted,
    Won,
}
impl IntentState {
    /// Returns the stable database name of this state.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Evidence => "evidence",
            Self::Readiness => "readiness",
            Self::Trial => "trial",
            Self::Rule => "rule",
            Self::Accepted => "accepted",
            Self::Won => "won",
        }
    }
    /// Parses a database state, rejecting unknown values.
    pub(crate) fn from_db(value: &str) -> Result<Self, WorkshopError> {
        match value {
            "evidence" => Ok(Self::Evidence),
            "readiness" => Ok(Self::Readiness),
            "trial" => Ok(Self::Trial),
            "rule" => Ok(Self::Rule),
            "accepted" => Ok(Self::Accepted),
            "won" => Ok(Self::Won),
            _ => Err(WorkshopError::InvalidInput),
        }
    }
}

// --- submissions (subtask 04) ---
/// Whether a suggestion proposes an intent or a tweak.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SuggestionKind {
    Intent,
    Tweak,
}

impl SuggestionKind {
    /// Returns the stable database name of this kind.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Intent => "intent",
            Self::Tweak => "tweak",
        }
    }
    pub(crate) fn from_db(value: &str) -> Result<Self, WorkshopError> {
        match value {
            "intent" => Ok(Self::Intent),
            "tweak" => Ok(Self::Tweak),
            _ => Err(WorkshopError::InvalidInput),
        }
    }
}

/// A reference to work supporting a suggestion.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum EvidenceReference {
    Ticket {
        project_id: String,
        ticket_id: String,
    },
    TaskJob {
        project_id: String,
        flow_id: FlowId,
        execution_id: String,
    },
    Session {
        session_id: String,
    },
}

/// Lifecycle state of a suggestion.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SuggestionState {
    Open,
    Started,
    Dismissed,
}

impl SuggestionState {
    /// Returns the stable database name of this state.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Started => "started",
            Self::Dismissed => "dismissed",
        }
    }
    /// Parses a database state, rejecting unknown values.
    pub(crate) fn from_db(value: &str) -> Result<Self, WorkshopError> {
        match value {
            "open" => Ok(Self::Open),
            "started" => Ok(Self::Started),
            "dismissed" => Ok(Self::Dismissed),
            _ => Err(WorkshopError::InvalidInput),
        }
    }
}

/// Lifecycle or outcome state of a trial.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TrialStatus {
    Pending,
    Running,
    Succeeded,
    Failed,
    Inconclusive,
    Uncertain,
}

/// The project state used as the starting point for a trial.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TrialSource {
    RecordedLanding {
        project_id: String,
        flow_id: FlowId,
        execution_id: String,
    },
    GitCommit {
        project_id: String,
        commit_id: String,
    },
    ProjectRoot {
        project_id: String,
    },
}

/// A recorded execution used as a trial comparison baseline.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TrialBaseline {
    pub flow_id: FlowId,
    pub execution_id: String,
}

/// The outcome of comparing a trial against its baseline.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ComparisonOutcome {
    Supports,
    DoesNotSupport,
    Inconclusive,
}

impl TrialStatus {
    /// Returns the stable database name of this status.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Inconclusive => "inconclusive",
            Self::Uncertain => "uncertain",
        }
    }
    /// Parses a database status, rejecting unknown values.
    pub(crate) fn from_db(value: &str) -> Result<Self, WorkshopError> {
        match value {
            "pending" => Ok(Self::Pending),
            "running" => Ok(Self::Running),
            "succeeded" => Ok(Self::Succeeded),
            "failed" => Ok(Self::Failed),
            "inconclusive" => Ok(Self::Inconclusive),
            "uncertain" => Ok(Self::Uncertain),
            _ => Err(WorkshopError::InvalidInput),
        }
    }
}

/// Whether a project uses linked work or a copy.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LinkMode {
    Linked,
    Copied,
}
impl LinkMode {
    /// Returns the stable database name of this mode.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Linked => "linked",
            Self::Copied => "copied",
        }
    }
    /// Parses a database mode, rejecting unknown values.
    pub(crate) fn from_db(value: &str) -> Result<Self, WorkshopError> {
        match value {
            "linked" => Ok(Self::Linked),
            "copied" => Ok(Self::Copied),
            _ => Err(WorkshopError::InvalidInput),
        }
    }
}

/// The kind of execution associated with Workshop evidence.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LaunchType {
    StageLaunch,
    TaskFiring,
    Session,
    PublicationOperation,
    DelegatedExecution,
}
impl LaunchType {
    /// Returns the stable database name of this launch type.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::StageLaunch => "stage_launch",
            Self::TaskFiring => "task_firing",
            Self::Session => "session",
            Self::PublicationOperation => "publication_operation",
            Self::DelegatedExecution => "delegated_execution",
        }
    }
    /// Parses a database launch type, rejecting unknown values.
    pub(crate) fn from_db(value: &str) -> Result<Self, WorkshopError> {
        match value {
            "stage_launch" => Ok(Self::StageLaunch),
            "task_firing" => Ok(Self::TaskFiring),
            "session" => Ok(Self::Session),
            "publication_operation" => Ok(Self::PublicationOperation),
            "delegated_execution" => Ok(Self::DelegatedExecution),
            _ => Err(WorkshopError::InvalidInput),
        }
    }
}

/// The session, provider and agent credited with work.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Attribution {
    pub session_id: Option<String>,
    pub provider: Option<String>,
    pub agent: Option<String>,
}

/// A persisted Workshop intent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct IntentRow {
    pub id: String,
    pub room: WorkshopRoom,
    pub objective: String,
    pub state: IntentState,
    pub created_at: i64,
    pub updated_at: i64,
}
/// A persisted suggestion and its evidence.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SuggestionRow {
    pub id: String,
    pub room: WorkshopRoom,
    pub kind: SuggestionKind,
    pub objective: String,
    pub intent_id: Option<String>,
    pub evidence: Vec<EvidenceReference>,
    pub payload: Option<RoomPayload>,
    pub attribution: Attribution,
    pub state: SuggestionState,
    pub created_at: i64,
}
/// A persisted trial, its inputs and recorded outcomes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TrialRow {
    pub id: String,
    pub intent_id: String,
    pub payload: RoomPayload,
    pub payload_version: u32,
    pub source: Option<TrialSource>,
    pub baseline: Option<TrialBaseline>,
    pub flow_id: Option<String>,
    pub execution_id: Option<String>,
    pub status: TrialStatus,
    pub flow_outcome: Option<Value>,
    pub comparison_outcome: Option<ComparisonOutcome>,
    pub result: Option<Value>,
    pub observed: Option<Value>,
    pub projected: Option<Value>,
    pub attribution: Option<Attribution>,
    pub created_at: i64,
    pub updated_at: i64,
}
/// A revision of an accepted Workshop work item.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkRevision {
    pub id: String,
    pub work_item_id: String,
    pub revision: i64,
    pub payload: RoomPayload,
    pub payload_version: u32,
    pub trial_id: Option<String>,
    pub created_at: i64,
}
/// A work item and its recorded revisions.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkItemRow {
    pub id: String,
    pub room: WorkshopRoom,
    pub current_revision: i64,
    pub created_at: i64,
    pub revisions: Vec<WorkRevision>,
}
/// The task installed by applying a task revision.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct TaskTarget {
    /// The installed task flow.
    pub task_flow_id: FlowId,
    /// The task's schedule trigger.
    pub trigger_id: Uuid,
    /// The installed flow revision.
    pub flow_revision: i64,
}

/// The project resource installed by a room applier.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(tag = "room", rename_all = "camelCase")]
pub enum AppliedTarget {
    /// A staged flow and gate revision.
    Stages { revision: i64 },
    /// An installed scheduled task.
    Tasks(TaskTarget),
    /// A project-scoped publishing profile.
    Publication { profile_id: Uuid },
    /// A materialized Context skill.
    Context { skill_id: String },
    /// A project placement default.
    Terrain {
        machine: MachineIssuerId,
        scope: TerrainScope,
    },
}

/// A project's link to a work item and its application state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LinkRow {
    pub id: String,
    pub work_item_id: String,
    pub project_id: String,
    pub mode: LinkMode,
    pub detached: bool,
    pub last_applied_revision: Option<i64>,
    pub current_revision: i64,
    pub pending_revision: Option<i64>,
    pub pending_reason: Option<String>,
    pub pending_reason_code: Option<String>,
    pub journal_step: Option<String>,
    pub journal: Option<Value>,
    pub target: Option<AppliedTarget>,
    pub created_at: i64,
    pub updated_at: i64,
}
// --- context delivery (subtask 11) ---
/// A skill materialized from a linked Context revision.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LinkedContextSkill {
    pub work_item_id: String,
    pub revision: i64,
    pub skill_id: String,
}

/// Linked Context skills composed for a team leader.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LinkedContextTeam {
    pub leader_id: String,
    pub skills: Vec<LinkedContextSkill>,
}
// --- terrain apply (subtask 12) ---
/// A machine placement derived from a linked Terrain revision.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LinkedPlacement {
    pub link_id: String,
    pub work_item_id: String,
    pub revision: i64,
    pub machine: MachineIssuerId,
    pub scope: TerrainScope,
}
/// A room's researcher project association.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ResearcherRow {
    pub room: WorkshopRoom,
    pub project_id: String,
}

/// A researcher session associated with a room and project.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ResearcherSession {
    pub room: WorkshopRoom,
    pub project_id: String,
    pub session_id: String,
}
