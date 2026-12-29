use aves::auth::AvesAuthError;
use aves::auth::MachineIssuerId;
use aves::bus::DispatchContextError;
use aves::flow::{FlowDefinition, FlowError, FlowId};
use aves::runtime::GeneratedCallError;
use aves::utils::database::DatabaseError;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;
use turso::Error as TursoError;
use uuid::Uuid;

use super::apply_builds::BuildValidationError;
use super::permission_store::PermissionError;
use crate::labels::user as labels;
use crate::user::Researcher;

use crate::documents::StageWorkbook;
use crate::gate::GatePolicySelection;
use crate::tasks::StageTaskSetup;
use crate::ticket::{CommitPreparation, MergeBackConfig, StageWorkspace};

/// The supported version of serialized room payloads.
pub const ROOM_PAYLOAD_VERSION: u32 = 1;
pub use crate::user::WorkshopRoom;

/// A built-in colleague with a durable Workshop conversation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum WorkshopColleague {
    /// Sonya's application-wide conversation.
    AppSonya,
    /// A researcher's conversation shared by their Workshop rooms.
    Researcher(Researcher),
}

impl WorkshopRoom {
    /// Returns the stable database name of this room.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Stages => "stages",
            Self::Tasks => "tasks",
            Self::Build => "build",
            Self::Context => "context",
            Self::Terrain => "terrain",
        }
    }
    /// Parses a room's database name, rejecting unknown names.
    pub(crate) fn from_db(value: &str) -> Result<Self, WorkshopError> {
        match value {
            "stages" => Ok(Self::Stages),
            "tasks" => Ok(Self::Tasks),
            "build" => Ok(Self::Build),
            "context" => Ok(Self::Context),
            "terrain" => Ok(Self::Terrain),
            _ => Err(WorkshopError::InvalidInput),
        }
    }
}

/// Failures encountered while operating the Workshop.
#[derive(Debug, Error, specta::Type)]
pub enum WorkshopError {
    /// A direct brief cannot be addressed to its sender.
    #[error("{}", crate::labels::project::DIRECT_BRIEF_SELF)]
    DirectBriefSelf,
    /// The target's pending brief capacity has been reached.
    #[error("{}", crate::labels::project::DIRECT_BRIEF_CAPACITY)]
    DirectBriefCapacity,
    /// The brief exceeds the allowed byte length.
    #[error("{}", crate::labels::project::DIRECT_BRIEF_TOO_LONG)]
    DirectBriefTooLong,
    /// Permission definition not found.
    #[error("{}", labels::PERMISSION_SET_NOT_FOUND)]
    PermissionSetNotFound,
    /// Permission definition revision is stale.
    #[error("{}", labels::PERMISSION_STALE)]
    PermissionStaleRevision,
    /// Harness cannot be altered.
    #[error("{}", labels::PERMISSION_HARNESS_IMMUTABLE)]
    PermissionHarnessImmutable,
    /// Assignment harness differs from the set.
    #[error("{}", labels::PERMISSION_HARNESS_MISMATCH)]
    PermissionHarnessMismatch,
    /// Assignment does not exist.
    #[error("{}", labels::PERMISSION_ASSIGNMENT_NOT_FOUND)]
    PermissionAssignmentNotFound,
    /// A reorder must contain exactly one complete assignment scope.
    #[error("{}", labels::PERMISSION_REORDER_SCOPE_MISMATCH)]
    PermissionReorderScopeMismatch,
    /// Revision is not in the assignment's lineage.
    #[error("{}", labels::PERMISSION_VERSION_NOT_IN_LINEAGE)]
    PermissionVersionNotInLineage,
    /// Applying a revision must advance the assignment.
    #[error("{}", labels::PERMISSION_VERSION_NOT_NEWER)]
    PermissionVersionNotNewer,
    /// The set is still assigned and cannot be removed.
    #[error("{}", labels::PERMISSION_SET_ASSIGNED)]
    PermissionSetAssigned,
    /// An approved revision is absent.
    #[error("{}", labels::PERMISSION_MISSING_REVISION)]
    PermissionMissingApprovedRevision,
    /// The requested Workshop record does not exist.
    #[error("Workshop record was not found")]
    NotFound,
    /// The supplied input is invalid.
    #[error("Workshop input is invalid")]
    InvalidInput,
    /// A build definition failed validation.
    #[error(transparent)]
    InvalidBuild(#[from] BuildValidationError),
    // --- bill evidence (subtask 14) ---
    /// The required Bill evidence cannot be established.
    #[error("Workshop Bill evidence could not be verified")]
    EvidenceUnavailable,
    /// The requested state transition is not permitted.
    #[error("Workshop transition is invalid")]
    InvalidTransition,
    /// No harness is chosen yet, so the built-in Just do it set cannot be created.
    #[error("Choose a harness before using Just do it")]
    JustDoItProviderUnknown,
    /// The built-in Just do it set can be edited but never archived or taken apart.
    #[error("The Just do it phase set is built in and cannot be removed")]
    BuiltInSet,
    /// The room payload version is missing or unsupported.
    #[error("Workshop payload version is not supported")]
    UnknownPayloadVersion,
    /// The target no longer matches the expected state.
    #[error("Workshop target changed since it was read")]
    StaleTarget,
    // --- links (subtask 07) ---
    /// The expected work revision is stale.
    #[error("The accepted work has changed since approval")]
    StaleRevision,
    /// The work is already linked to the project.
    #[error("This work is already linked to the project")]
    AlreadyLinked,
    /// A link application is still pending.
    #[error("The work is still waiting to be applied")]
    ApplicationPending,
    /// Trials are not supported for this room.
    #[error("Trials for this Workshop room are not supported yet")]
    TrialRoomNotSupported,
    // --- acceptance (subtask 07) ---
    /// The trial result does not support acceptance.
    #[error("This trial does not support acceptance")]
    TrialDoesNotSupportAcceptance,
    /// The trial schedule is invalid or cannot be used.
    #[error("Workshop input is invalid")]
    InvalidTrialSchedule,
    /// A stage trial runs one stage; the proposed set holds more or none.
    #[error("A phase trial runs one phase; propose a set with exactly one phase.")]
    StageTrialNeedsOneStage,
    /// A storage operation failed.
    #[error("Workshop storage failed")]
    #[specta(skip)]
    Storage(#[from] DatabaseError),
    /// Authentication or authorization failed.
    #[error("Workshop authentication failed")]
    #[specta(skip)]
    Auth(#[from] AvesAuthError),
    /// JSON serialization or deserialization failed.
    #[error("Workshop data could not be encoded or decoded")]
    #[specta(skip)]
    Serialization(#[from] serde_json::Error),
    /// A dispatch context could not be established.
    #[error("Workshop dispatch failed")]
    #[specta(skip)]
    DispatchContext(#[from] DispatchContextError),
    /// The request channel closed before sending.
    #[error("Workshop request could not be sent")]
    ChannelSend,
    /// The response channel closed before replying.
    #[error("Workshop response could not be received")]
    ChannelReceive,
    /// A dispatched request returned a different response type than expected.
    #[error("Workshop expected response {expected}, received {actual}")]
    UnexpectedResponse { expected: String, actual: String },
    /// A Flow request returned an unexpected response, retaining its source error.
    #[error("Workshop expected response {expected}, received {source}")]
    #[specta(skip)]
    FlowResponse { expected: &'static str, source: FlowError },
    /// Flow has not supplied its registered node kinds yet.
    #[error("Flow has not made its node catalog available yet")]
    StageBuildingBlocksUnavailable,
    /// The requested researcher is unavailable.
    #[error("The researcher session could not be started with the configured provider")]
    ResearcherUnavailable,
    /// The researcher session could not start because Discuss failed.
    #[error("The researcher session could not be started with the configured provider")]
    #[specta(skip)]
    ResearcherDiscussUnavailable(#[source] corv::DiscussError),
    /// The submitter does not match the expected identity.
    #[error("This session is not authorized to submit for this Workshop room")]
    SubmitterMismatch,
    /// The identity service is unavailable.
    #[error("Researcher identity verification is unavailable")]
    IdentityServiceUnavailable,
    /// Resolving an identity through Discuss failed.
    #[error("The Workshop session identity could not be resolved")]
    #[specta(skip)]
    IdentityResolution(#[from] corv::DiscussError),
    /// A project operation failed.
    #[error("Workshop dispatch failed")]
    #[specta(skip)]
    Project(#[from] crate::project::ProjectError),
    /// A knowledge operation failed.
    #[error("Workshop dispatch failed")]
    #[specta(skip)]
    Knowledge(#[from] kea::KnowledgeError),
    /// A ticket operation failed.
    #[error("Workshop dispatch failed")]
    #[specta(skip)]
    Ticket(#[from] crate::ticket::TicketError),
    /// A machine operation failed.
    #[error("Workshop dispatch failed")]
    #[specta(skip)]
    Machine(#[from] aves::machine::MachineError),
}

impl WorkshopError {
    /// Returns the stable RPC classification for this error.
    pub(crate) fn rpc_code(&self) -> &'static str {
        match self {
            Self::DirectBriefSelf => "direct_brief_self",
            Self::DirectBriefCapacity => "direct_brief_capacity",
            Self::DirectBriefTooLong => "direct_brief_too_long",
            Self::PermissionSetNotFound => "permission_set_not_found",
            Self::PermissionStaleRevision => "permission_stale_revision",
            Self::PermissionHarnessImmutable => "permission_harness_immutable",
            Self::PermissionHarnessMismatch => "permission_harness_mismatch",
            Self::PermissionAssignmentNotFound => "permission_assignment_not_found",
            Self::PermissionReorderScopeMismatch => "permission_reorder_scope_mismatch",
            Self::PermissionVersionNotInLineage => "permission_version_not_in_lineage",
            Self::PermissionVersionNotNewer => "permission_version_not_newer",
            Self::PermissionMissingApprovedRevision => "permission_missing_approved_revision",
            Self::PermissionSetAssigned => "permission_set_assigned",
            Self::NotFound => "not_found",
            Self::InvalidInput => "invalid_input",
            Self::InvalidBuild(error) => error.as_str(),
            Self::EvidenceUnavailable => "evidence_unavailable",
            Self::InvalidTransition => "invalid_transition",
            Self::JustDoItProviderUnknown => "just_do_it_provider_unknown",
            Self::BuiltInSet => "built_in_set",
            Self::UnknownPayloadVersion => "unknown_payload_version",
            Self::StaleTarget => "stale_target",
            Self::StaleRevision => "stale_revision",
            Self::AlreadyLinked => "already_linked",
            Self::ApplicationPending => "application_pending",
            Self::TrialRoomNotSupported => "trial_room_not_supported",
            Self::TrialDoesNotSupportAcceptance => "trial_does_not_support_acceptance",
            Self::InvalidTrialSchedule => "invalid_trial_schedule",
            Self::StageTrialNeedsOneStage => "stage_trial_needs_one_stage",
            Self::Storage(_) => "database",
            Self::Serialization(_) => "serialization",
            Self::UnexpectedResponse { .. } | Self::FlowResponse { .. } => "unexpected_response",
            Self::StageBuildingBlocksUnavailable => "stage_building_blocks_unavailable",
            Self::ResearcherUnavailable | Self::ResearcherDiscussUnavailable(_) => "researcher_unavailable",
            Self::SubmitterMismatch => "submitter_mismatch",
            Self::IdentityResolution(_)
            | Self::IdentityServiceUnavailable
            | Self::DispatchContext(_)
            | Self::Auth(_)
            | Self::ChannelSend
            | Self::ChannelReceive
            | Self::Project(_)
            | Self::Knowledge(_)
            | Self::Ticket(_)
            | Self::Machine(_) => "infrastructure",
        }
    }
}

impl From<PermissionError> for WorkshopError {
    fn from(error: PermissionError) -> Self {
        match error {
            PermissionError::SetNotFound => Self::PermissionSetNotFound,
            PermissionError::StaleRevision => Self::PermissionStaleRevision,
            PermissionError::HarnessImmutable => Self::PermissionHarnessImmutable,
            PermissionError::HarnessMismatch => Self::PermissionHarnessMismatch,
            PermissionError::AssignmentNotFound => Self::PermissionAssignmentNotFound,
            PermissionError::ReorderScopeMismatch => Self::PermissionReorderScopeMismatch,
            PermissionError::VersionNotInLineage => Self::PermissionVersionNotInLineage,
            PermissionError::VersionNotNewer => Self::PermissionVersionNotNewer,
            PermissionError::MissingApprovedRevision => Self::PermissionMissingApprovedRevision,
            PermissionError::SetAssigned => Self::PermissionSetAssigned,
            PermissionError::InvalidData => Self::InvalidInput,
            PermissionError::Database(error) => error.into(),
            PermissionError::Json(error) => error.into(),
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

/// Facts observed when checking proposed trial inputs.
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
    Machine,
    Baseline,
}

/// A prerequisite that could not be established.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum MissingInput {
    Definition,
    Schedule,
    Machine,
    BaselineUnavailable,
}

/// A versioned work payload for one Workshop room.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(tag = "room", rename_all = "camelCase")]
pub enum RoomPayload {
    Stages(StagePayload),
    Tasks(TaskPayload),
    Terrain(TerrainPayload),
    Build(BuildPayload),
}

impl RoomPayload {
    /// Returns the room corresponding to this payload.
    pub fn room(&self) -> WorkshopRoom {
        match self {
            Self::Stages(_) => WorkshopRoom::Stages,
            Self::Tasks(_) => WorkshopRoom::Tasks,
            Self::Terrain(_) => WorkshopRoom::Terrain,
            Self::Build(_) => WorkshopRoom::Build,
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

/// A named sequence of shell instructions.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BuildPayload {
    pub payload_version: u32,
    pub name: String,
    pub steps: Vec<BuildStep>,
}

/// A build available to a project at its followed revision.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectBuild {
    pub work_item_id: String,
    pub name: String,
    pub steps: Vec<BuildStep>,
}

/// One shell instruction executed by the build runner.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BuildStep {
    #[serde(default = "default_build_interpreter")]
    pub interpreter: String,
    pub command: String,
    /// Absolute on the executing machine, relative to the workspace, or unset for the workspace root.
    pub cwd: Option<String>,
    pub timeout_secs: Option<u64>,
}

fn default_build_interpreter() -> String {
    "sh".to_owned()
}

/// Build input labels in first-use order, deduplicated across steps.
pub fn build_questions(steps: &[BuildStep]) -> Vec<String> {
    let mut questions = Vec::new();
    for step in steps {
        for (_, _, question) in build_placeholders(&step.command) {
            if !questions.iter().any(|existing| existing == question) {
                questions.push(question.to_owned());
            }
        }
    }
    questions
}

/// Byte ranges and trimmed labels for complete, nonempty placeholders.
pub(crate) fn build_placeholders(command: &str) -> impl Iterator<Item = (usize, usize, &str)> {
    let mut offset = 0;
    std::iter::from_fn(move || {
        loop {
            let start = offset + command[offset..].find("{{")?;
            let body = start + 2;
            let end = body + command[body..].find("}}")?;
            offset = end + 2;
            let question = command[body..end].trim();
            if !question.is_empty() {
                return Some((start, offset, question));
            }
        }
    })
}

/// Node kind names captured from Flow's registry at startup.
pub(crate) type StageNodeKinds = std::sync::Arc<std::sync::OnceLock<Vec<String>>>;

/// The kinds of gate selection a stage can use.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum StageGateKind {
    /// The user opens the gate.
    UserOpen,
    /// An existing quorum policy opens the gate; the selection requires a policy ID.
    Quorum,
}

/// A named, ordered set of stages that a ticket runs in order, optionally ending in one publication.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StagePayload {
    pub payload_version: u32,
    pub name: String,
    pub stages: Vec<StageStep>,
    /// The flow that sends approved work out after the last gate; it has no gate of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publication: Option<PublicationStep>,
}

/// A phase set's publication: an ordinary flow, any node kinds, with no gate after it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PublicationStep {
    pub name: Option<String>,
    pub child: FlowDefinition,
}

impl StagePayload {
    /// Whether the set can be saved: a name and at least one stage.
    pub(crate) fn is_complete(&self) -> bool {
        self.payload_version == ROOM_PAYLOAD_VERSION && !self.name.trim().is_empty() && !self.stages.is_empty()
    }
}

/// One stage of a set: the flow that does the work, then the gate that follows it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StageStep {
    pub name: Option<String>,
    pub child: FlowDefinition,
    pub gate: GatePolicySelection,
    #[serde(default, rename = "todo")]
    pub task: StageTaskSetup,
    #[serde(default, skip_serializing_if = "StageWorkspace::is_agent")]
    pub workspace: StageWorkspace,
    /// The workbook entries this phase writes and reads; left out of stored definitions when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workbook: Option<StageWorkbook>,
    /// Global workbooks every task of this phase carries; left out of stored definitions when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub global_workbooks: Vec<Uuid>,
    /// The reusable review schema this phase selects.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_schema_id: Option<crate::reviews::ReviewSchemaId>,
    /// Optional return of accepted phase work to a chosen branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge_back: Option<MergeBackConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_preparation: Option<Box<CommitPreparation>>,
}

/// An open phase-set or context-set draft from an agent, in one or more alternative shapes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StageDraftRow {
    pub id: String,
    /// What the user asked for, in their words.
    pub request: String,
    pub shapes: Vec<SetPayload>,
    /// False while the researcher is still drafting.
    pub ready: bool,
    /// The saved set this draft revises, if any.
    pub work_item_id: Option<String>,
    pub attribution: Attribution,
    pub created_at: i64,
    pub updated_at: i64,
}

/// A linked stage set, ready for a ticket, with each stage pinned to the applied revision.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LinkedStageSet {
    pub work_item_id: String,
    pub revision: i64,
    pub name: String,
    pub stages: Vec<crate::ticket::StageDefinition>,
    /// The set's closing publication, pinned like its stages; a ticket from the set ends with it.
    #[serde(default)]
    pub publication: Option<crate::ticket::SequenceDefinition>,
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

/// What a Phases draft or save carries: a phase set.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(untagged)]
pub enum SetPayload {
    Stages(StagePayload),
}

impl SetPayload {
    /// Returns the room corresponding to this set.
    pub fn room(&self) -> WorkshopRoom {
        WorkshopRoom::Stages
    }

    /// The payload version every shape carries.
    pub(crate) fn payload_version(&self) -> u32 {
        match self {
            Self::Stages(payload) => payload.payload_version,
        }
    }

    pub(crate) fn is_complete(&self) -> bool {
        match self {
            Self::Stages(payload) => payload.is_complete(),
        }
    }

    /// The library payload this set saves as.
    pub(crate) fn into_room_payload(self) -> Option<RoomPayload> {
        match self {
            Self::Stages(payload) => Some(RoomPayload::Stages(payload)),
        }
    }
}

impl From<StagePayload> for SetPayload {
    fn from(payload: StagePayload) -> Self {
        Self::Stages(payload)
    }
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
        definition: Box<FlowDefinition>,
    },
    Placement {
        project_id: String,
        target: PlacementTarget,
        expected_machine: Option<MachineIssuerId>,
        machine: Option<MachineIssuerId>,
    },
}

/// The task or stage whose machine placement is changed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum PlacementTarget {
    Task { task_flow_id: FlowId },
    Stage { ticket_id: String, stage: u32 },
}

// --- submissions (subtask 04) ---
/// Whether a suggestion proposes research or a tweak.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SuggestionKind {
    Research,
    Tweak,
}

impl SuggestionKind {
    /// Returns the stable database name of this kind.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Research => "research",
            Self::Tweak => "tweak",
        }
    }
    pub(crate) fn from_db(value: &str) -> Result<Self, WorkshopError> {
        match value {
            "research" => Ok(Self::Research),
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
    DelegatedExecution,
}
impl LaunchType {
    /// Returns the stable database name of this launch type.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::StageLaunch => "stage_launch",
            Self::TaskFiring => "task_firing",
            Self::Session => "session",
            Self::DelegatedExecution => "delegated_execution",
        }
    }
    /// Parses a database launch type, rejecting unknown values.
    pub(crate) fn from_db(value: &str) -> Result<Self, WorkshopError> {
        match value {
            "stage_launch" => Ok(Self::StageLaunch),
            "task_firing" => Ok(Self::TaskFiring),
            "session" => Ok(Self::Session),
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

/// A persisted suggestion and its evidence.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SuggestionRow {
    pub id: String,
    pub room: WorkshopRoom,
    pub kind: SuggestionKind,
    pub objective: String,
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
    pub room: WorkshopRoom,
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
    pub state: WorkItemState,
    pub revisions: Vec<WorkRevision>,
}

/// Where a work item sits in the user's library; deleted items are never listed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum WorkItemState {
    Active,
    /// Out of view in its own segment; restorable.
    Archived,
    /// Moved back to an open draft; saving the draft restores it, dismissing it deletes it.
    Drafted,
}

impl WorkItemState {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Archived => "archived",
            Self::Drafted => "drafted",
        }
    }

    pub(crate) fn from_db(value: &str) -> Result<Self, WorkshopError> {
        match value {
            "active" => Ok(Self::Active),
            "archived" => Ok(Self::Archived),
            "drafted" => Ok(Self::Drafted),
            _ => Err(WorkshopError::InvalidInput),
        }
    }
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
    /// A linked build revision.
    Build { revision: i64 },
    /// An installed scheduled task.
    Tasks(TaskTarget),
    /// A project placement default.
    Terrain {
        machine: MachineIssuerId,
        scope: TerrainScope,
    },
}

/// The reason an accepted revision could not be applied to a project.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ApplyFailureReason {
    NoLibraryWork,
    InvalidBuild,
    InvalidStage,
    InvalidGate,
    TaskEligibilityReadFailed,
    #[serde(alias = "task_schemas_unattached")]
    TaskSetupInvalid,
    InvalidTerrain,
    MachineNotAdmitted,
    InvalidTask,
    TaskUnavailable,
    RevisionNotApplied,
    TaskNotOwnerLocal,
    TaskHandoffInProgress,
    /// A historical reason recorded before structured failure codes.
    Legacy(String),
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
    pub pending_reason: Option<ApplyFailureReason>,
    pub pending_reason_code: Option<String>,
    pub journal_step: Option<String>,
    pub journal: Option<Value>,
    pub target: Option<AppliedTarget>,
    pub created_at: i64,
    pub updated_at: i64,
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
