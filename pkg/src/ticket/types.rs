use aves::auth::AvesAuthError;
use aves::bus::DispatchContextError;
use aves::flow::{FlowDefinition, FlowError, FlowExecutionId, FlowId};
use aves::runtime::GeneratedCallError;
use aves::utils::database::DatabaseError;
use corv::DiscussSessionId;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use super::capabilities::CapabilitySubject;
use super::storage_error::TicketStorageError;
use crate::application_ui::labels::{session_names, ticket as labels};
use crate::gate::GateError;
use crate::gate::GatePolicySelection;
use crate::project::ProjectError;

/// Identity of a durable Ticket, distinct from Flow and fixture identities.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(transparent)]
pub struct TicketId(pub String);

/// The durable identity of a launched stage.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum StageLaunch {
    /// A regular child flow execution.
    Execution {
        #[schemars(with = "String")]
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    },
    /// The ticket-owned Sonya conversation.
    Conversation { session_id: DiscussSessionId },
}

/// Dashboard group whose ticket order is independently persisted.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TicketGroup {
    /// Tickets requiring the user's attention.
    NeedsYou,
    /// Tickets currently in flight.
    InFlight,
}

impl TicketGroup {
    pub(super) fn database_key(self) -> &'static str {
        match self {
            Self::NeedsYou => "needs_you",
            Self::InFlight => "in_flight",
        }
    }
}

/// Stored ticket orders for both dashboard groups in one project.
#[derive(Clone, Debug, Default, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct TicketOrders {
    pub needs_you: Vec<TicketId>,
    pub in_flight: Vec<TicketId>,
}

/// The project record referenced by a Ticket.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(transparent)]
pub struct ProjectId(pub String);

/// Workshop publication configuration captured at ticket creation.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct PublicationPin {
    pub adoption_id: Uuid,
    pub work_item_id: Uuid,
    pub revision: i64,
    pub destination: String,
    pub node_kind: String,
    pub node_configuration: serde_json::Value,
}

/// The ticket and project authorized for a publication execution.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct PublicationContext {
    pub ticket_id: TicketId,
    pub project_id: ProjectId,
    #[serde(default)]
    pub publication_pin: Option<PublicationPin>,
}

/// Configuration for the existing non-interactive agent actor.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AgentConfig {
    pub provider: String,
    pub agent: String,
    pub prompt: String,
    pub max_turns: Option<u64>,
    pub max_tool_calls: Option<u64>,
    pub timeout_seconds: Option<u64>,
    pub max_ticks: Option<u64>,
    pub max_duration_ms: Option<u64>,
    pub sluice_mcp_enabled: bool,
}

/// Configuration for an interactive session actor.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InteractiveConfig {
    pub provider: String,
    /// Only an explicitly selected subject supplies an assignment.
    #[serde(default)]
    pub subject: Option<CapabilitySubject>,
    /// Explicit session tooling, including independent native rule sources.
    #[serde(default)]
    pub tooling: corv::SessionLaunchConfig,
}

/// The accepted Workshop revision from which a child was captured.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkshopProvenance {
    pub adoption_id: Uuid,
    pub work_item_id: Uuid,
    pub revision: i64,
}

/// A stage's Flow source or execution-free conversation.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ChildSource {
    Referenced {
        #[schemars(with = "String")]
        flow_id: FlowId,
    },
    /// An immutable full child definition captured from accepted Workshop Work; never re-resolved.
    Pinned {
        definition: FlowDefinition,
        #[serde(default)]
        provenance: Option<WorkshopProvenance>,
    },
    Agent {
        config: AgentConfig,
    },
    Interactive {
        config: InteractiveConfig,
    },
    /// A ticket-owned conversation that never launches a child Flow.
    Conversation {
        config: InteractiveConfig,
    },
}

/// The stage pair is represented together, so it cannot omit its gate.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StageDefinition {
    /// User-chosen step name, such as `plan`; Yach fills one in at creation when unset.
    #[serde(default)]
    pub name: Option<String>,
    pub child: ChildSource,
    pub gate: GatePolicySelection,
    /// Project-resolved permission sets attached to this stage's child Flow.
    #[serde(default)]
    pub permission_set_ids: Vec<String>,
}

/// A publication has a child Flow but no gate.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SequenceDefinition {
    Stage {
        stage: StageDefinition,
    },
    Publication {
        child: ChildSource,
        /// Step name; Yach fills in `publish` at creation when unset.
        #[serde(default)]
        name: Option<String>,
    },
}

impl SequenceDefinition {
    /// The step's name, falling back to the creation default for records stored before names existed.
    pub(crate) fn step_name(&self, stage_number: u32) -> String {
        match self {
            Self::Stage { stage } => stage
                .name
                .clone()
                .unwrap_or_else(|| session_names::stage(stage_number)),
            Self::Publication { name, .. } => name
                .clone()
                .unwrap_or_else(|| session_names::PUBLISH.to_owned()),
        }
    }

    /// Trim the given step name, filling in the default when none was chosen.
    pub(crate) fn with_step_name(mut self, stage_number: u32) -> Self {
        let chosen = self
            .name_slot()
            .take()
            .map(|name| name.trim().to_owned())
            .filter(|name| !name.is_empty());
        *self.name_slot() = chosen;
        let name = self.step_name(stage_number);
        *self.name_slot() = Some(name);
        self
    }

    fn name_slot(&mut self) -> &mut Option<String> {
        match self {
            Self::Stage { stage } => &mut stage.name,
            Self::Publication { name, .. } => name,
        }
    }

    /// The child source this entry runs.
    pub(crate) fn child(&self) -> &ChildSource {
        match self {
            Self::Stage { stage } => &stage.child,
            Self::Publication { child, .. } => child,
        }
    }
}

/// Outcome of a stage that was started.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum FinishedStage {
    Completed,
    OverrideSettled,
    Declined,
    /// An ungated publication ended unsuccessfully.
    Failed,
}

/// Persisted per-entry execution status.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum EntryStatus {
    Upcoming,
    Running,
    /// Flow rejected start and reconciliation found no execution.
    LaunchFailed,
    Finished {
        outcome: FinishedStage,
    },
    NeverStartedDeclined,
    /// Unstarted work closed by a ticket cancellation; no execution was ever created.
    NeverStartedCancelled,
}

/// Actual Project landing evidence, independent of gate policy.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum StageLandingState {
    Landed {
        record_location: String,
        has_work: bool,
        /// Commit of the landed work; the stage's commit fact until ref creation lands with landExecution.
        #[serde(default)]
        work_commit: Option<String>,
    },
    NotLanded {
        reason: Option<String>,
    },
    Unavailable,
}

/// Durable landing and gate evaluation for the stage's latest execution.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SequenceState {
    pub landing: StageLandingState,
    pub gate: crate::gate::GateEvaluation,
    /// The landing handoff is recorded but not yet confirmed by Project; the actor retries it.
    #[serde(default)]
    pub handoff_pending: bool,
}

/// Provider continuity is unknown after restart until Discuss reports readiness.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum InteractiveSessionState {
    UnknownInterrupted,
    Ready,
}

/// Durable delivery status for an interactive session's work instruction.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum InstructionState {
    Ready,
    Claimed,
    Sent,
    Unknown,
}

impl InstructionState {
    pub(super) fn database_key(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Claimed => "claimed",
            Self::Sent => "sent",
            Self::Unknown => "unknown",
        }
    }
}

/// Persisted, non-stringly classification of a failed launch attempt.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum LaunchFailure {
    StartRejected,
    FlowOperation,
    Workspace,
    LandingUnavailable,
    Storage,
    InvalidStage,
    /// A claimed settle has no matching durable Flow execution.
    SettleExecutionMissing,
}

/// Close reason is distinct from the status of the final child.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum CloseReason {
    Completed,
    Published,
    Declined,
    Cancelled,
    /// The ungated publication ended unsuccessfully.
    PublicationFailed,
}

/// Durable Ticket lifecycle state.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TicketState {
    Active,
    Closed {
        reason: CloseReason,
    },
    /// A cancel request is durably recorded; the id is the stable settlement claim identity.
    Cancelling {
        request_id: Uuid,
    },
}

/// User-facing approval policy for a stage.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ApprovalBehavior {
    NormalCompletion,
    Override,
}

/// A sequence entry and its distinct one-run Flow identities.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TicketEntry {
    pub stage_number: u32,
    pub definition: SequenceDefinition,
    pub status: EntryStatus,
    #[schemars(with = "Option<String>")]
    pub child_flow_id: Option<FlowId>,
    #[schemars(with = "Option<String>")]
    pub execution_id: Option<FlowExecutionId>,
    /// The durable interactive session identity for this stage, if one was started.
    pub session_id: Option<DiscussSessionId>,
    /// Live provider evidence, not inferred from the persisted session identity.
    #[serde(default)]
    pub session_state: Option<InteractiveSessionState>,
    /// Most recent launch failure, cleared when an execution is adopted.
    #[serde(default)]
    pub launch_failure: Option<LaunchFailure>,
    /// Last durable terminal evidence and gate evaluation.
    #[serde(default)]
    pub sequence_state: Option<SequenceState>,
    /// Explains when a reopened stage uses a Git ref instead of an earlier workspace record.
    #[serde(default)]
    pub reopen_reason: Option<String>,
}

impl TicketEntry {
    /// Commit of the stage's landed work, when Project's landing evidence names one.
    pub(crate) fn landed_commit(&self) -> Option<&str> {
        match &self.sequence_state.as_ref()?.landing {
            StageLandingState::Landed { work_commit, .. } => work_commit.as_deref(),
            StageLandingState::NotLanded { .. } | StageLandingState::Unavailable => None,
        }
    }

    /// Whether a recorded landing handoff is still waiting for Project's confirmation.
    pub(crate) fn handoff_pending(&self) -> bool {
        self.sequence_state
            .as_ref()
            .is_some_and(|state| state.handoff_pending)
    }
}

/// Ticket-owned ordered shape and progress; a Ticket is not an Aves Flow.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Ticket {
    pub id: TicketId,
    pub project_id: ProjectId,
    pub title: String,
    /// The full work instruction supplied when the ticket was created.
    #[serde(default)]
    pub work_instruction: Option<String>,
    pub state: TicketState,
    pub current_stage: u32,
    pub entries: Vec<TicketEntry>,
}

impl Ticket {
    /// The step name of one of this ticket's stages.
    pub(crate) fn step_name(&self, stage_number: u32) -> String {
        self.entries
            .iter()
            .find(|entry| entry.stage_number == stage_number)
            .map_or_else(
                || session_names::stage(stage_number),
                |entry| entry.definition.step_name(stage_number),
            )
    }

    /// `project | ticket | step` for a session working on one of this ticket's stages.
    pub(crate) fn stage_session_name(&self, project_name: &str, stage_number: u32) -> String {
        session_names::ticket_step(project_name, &self.title, &self.step_name(stage_number))
    }
}

/// Identity supplied to each child Flow's blackboard by the later launch protocol.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StageIdentity {
    pub ticket_id: TicketId,
    pub stage_number: u32,
}

/// Typed causes reported through the ticket shape failure boundary.
#[derive(Debug, Error)]
pub enum TicketShapeError {
    /// Shape file access failed.
    #[error("{0}")]
    Io(#[from] std::io::Error),
    /// Arrow record construction failed.
    #[error("{0}")]
    Arrow(#[from] arrow::error::ArrowError),
    /// Parquet writing failed.
    #[error("{0}")]
    Parquet(#[from] parquet::errors::ParquetError),
    /// A blocking operation failed to join.
    #[error("{0}")]
    Join(#[from] tokio::task::JoinError),
    /// A stored execution identity was invalid.
    #[error("{0}")]
    Uuid(#[from] uuid::Error),
    /// A session operation failed.
    #[error("{0}")]
    Discuss(#[from] corv::DiscussError),
    /// Dispatching a session operation failed.
    #[error("{0}")]
    DiscussCall(#[from] GeneratedCallError<corv::DiscussError>),
    /// A gate operation failed.
    #[error("{0}")]
    Gate(#[from] GateError),
}

/// Failures validating or persisting a ticket and its immutable shape.
#[derive(Debug, Error, specta::Type)]
pub enum TicketError {
    /// A ticket order cannot contain the same ticket more than once.
    #[error("{}", labels::DUPLICATE_TICKET_ORDER)]
    DuplicateTicketOrder,
    /// A ticket order exceeds the range of stored positions.
    #[error("{}", labels::TICKET_ORDER_TOO_LARGE)]
    TicketOrderTooLarge,
    /// The flow is not the current final publication.
    #[error("{}", labels::NOT_PUBLICATION)]
    NotPublication,
    /// The launch has adopted a different execution.
    #[error("{}", labels::PUBLICATION_EXECUTION_MISMATCH)]
    PublicationExecutionMismatch,
    /// The preceding stage has not settled successfully.
    #[error("{}", labels::PUBLICATION_PREVIOUS_UNSETTLED)]
    PublicationPreviousUnsettled,
    #[error("{}", labels::DATABASE_FAILED)]
    #[specta(skip)]
    Database(#[from] DatabaseError),
    #[error("{}", labels::QUERY_FAILED)]
    #[specta(skip)]
    Query(#[from] turso::Error),
    #[error("{}", labels::DISPATCH_FAILED)]
    #[specta(skip)]
    DispatchContext(#[from] DispatchContextError),
    #[error("{}", labels::AUTH_FAILED)]
    #[specta(skip)]
    Auth(#[from] AvesAuthError),
    #[error("{}", labels::CHANNEL_SEND_FAILED)]
    ChannelSend {
        target_domain: String,
        operation: String,
        cause: String,
    },
    #[error("{}", labels::CHANNEL_RECEIVE_FAILED)]
    ChannelRecv {
        target_domain: String,
        operation: String,
        cause: String,
    },
    #[error("{}", labels::STAGE_REQUIRED)]
    StageRequired,
    #[error("{}", labels::PUBLICATION_POSITION_INVALID)]
    PublicationPositionInvalid,
    /// The publication child does not match the pin.
    #[error("{}", labels::PUBLICATION_PIN_MISMATCH)]
    PublicationPinMismatch,
    /// A stage cannot safely receive the supplied work instruction.
    #[error("{}", labels::INSTRUCTION_INELIGIBLE)]
    InstructionIneligible,
    /// A referenced stage became ineligible before composition.
    #[error("{}", labels::INSTRUCTION_INELIGIBLE_AT_COMPOSITION)]
    InstructionIneligibleAtComposition,
    /// A conversation cannot be composed as a child Flow.
    #[error("{}", labels::CONVERSATION_NOT_FLOW)]
    ConversationNotFlow,
    /// The shape editor cannot create or alter conversation stages.
    #[error("{}", labels::CONVERSATION_SHAPE_CREATION_NOT_ALLOWED)]
    ConversationShapeCreationNotAllowed,
    /// A conversation stage has no execution to place on another machine.
    #[error("{}", labels::CONVERSATION_PLACEMENT_LOCAL_ONLY)]
    ConversationPlacementLocalOnly,
    /// An instruction-bearing interactive stage cannot run on another machine.
    #[error("{}", labels::INTERACTIVE_INSTRUCTION_LOCAL_ONLY)]
    InteractiveInstructionLocalOnly,
    #[error("{}", labels::TITLE_REQUIRED)]
    TitleRequired,
    #[error("{}", labels::NOT_FOUND)]
    NotFound,
    /// The requested Project does not exist.
    #[error("{}", labels::PROJECT_NOT_FOUND)]
    ProjectNotFound,
    /// No project slot has this identity.
    #[error("{}", labels::UNKNOWN_SLOT)]
    UnknownSlot,
    /// Project validation failed for a reason other than absence.
    #[error(transparent)]
    #[specta(skip)]
    ProjectValidation(Box<ProjectError>),
    #[error("{}", labels::STORED_DATA_INVALID)]
    #[specta(skip)]
    StoredData(#[from] serde_json::Error),
    #[error("{}", labels::SHAPE_FAILED)]
    #[specta(skip)]
    Shape(#[source] Box<TicketShapeError>),
    #[error("{}", labels::STAGE_NUMBER_INVALID)]
    StageNumberInvalid,
    /// A stage is already claimed, started, or finished, or the shape changed concurrently.
    #[error("{}", labels::STAGE_FROZEN)]
    StageFrozen,
    /// The gate or the latest reviewer attempt does not permit a retry.
    #[error("{}", labels::REVIEW_RETRY_NOT_ALLOWED)]
    ReviewRetryNotAllowed,
    /// The messaging request is missing a required destination or duration.
    #[error("{}", labels::MESSAGING_REQUEST_INVALID)]
    MessagingRequestInvalid,
    /// The selected gate execution cannot receive a messaging request.
    #[error("{}", labels::MESSAGING_REQUEST_NOT_ALLOWED)]
    MessagingRequestNotAllowed,
    /// A closed ticket can only reopen with an interactive first stage.
    #[error("{}", labels::REOPEN_INTERACTIVE_REQUIRED)]
    ReopenInteractiveRequired,
    /// More than one execution exists for a supposedly single-run child Flow.
    #[error("{}", labels::LAUNCH_AMBIGUOUS)]
    LaunchAmbiguous,
    /// A stage launch is already in flight for this ticket.
    #[error("{}", labels::LAUNCH_BUSY)]
    LaunchBusy,
    /// The previous stage does not have a usable landed workspace.
    #[error("{}", labels::LANDING_REQUIRED)]
    LandingRequired,
    /// Approval requires terminal evidence for the exact child execution.
    #[error("{}", labels::WORK_NOT_FINISHED)]
    WorkNotFinished,
    /// The requested approval does not identify the current stage's work.
    #[error("{}", labels::APPROVAL_RUN_MISMATCH)]
    ApprovalRunMismatch,
    /// A different landing decision was already settled for this execution.
    #[error("{}", labels::LANDING_DISPOSITION_CONFLICT)]
    LandingDispositionConflict,
    /// Explicit placement names a machine, and delegated execution is not available yet.
    #[error("{}", labels::REMOTE_EXECUTION_UNAVAILABLE)]
    RemoteExecutionUnavailable,
    /// The chosen placement machine is not one this machine has paired with.
    #[error("{}", labels::PLACEMENT_MACHINE_UNKNOWN)]
    PlacementMachineUnknown,
    /// The paired machines could not be checked before placing the stage.
    #[error("{}", labels::PLACEMENT_MACHINE_UNAVAILABLE)]
    PlacementMachineUnavailable,
    /// The project's committed base commit could not be read for a placement.
    #[error("{}", labels::KNOWN_BASE_UNAVAILABLE)]
    KnownBaseUnavailable,
    /// Gate policy or decision storage rejected the request.
    #[error(transparent)]
    #[specta(skip)]
    Gate(#[from] GateError),
    /// Flow rejected a start and reconciliation found no execution.
    #[error("{}", labels::LAUNCH_START_FAILED)]
    #[specta(skip)]
    StartFailed(#[source] Box<FlowError>),
    /// A known session failure could not be recorded; interactive status is uncertain.
    #[error("{}", labels::INTERACTIVE_FAILURE_RECORDING_UNAVAILABLE)]
    InteractiveFailureRecordingUnavailable,
    /// Session persistence failed with its original typed cause.
    #[error("{}", labels::SESSION_FAILED)]
    #[specta(skip)]
    Session(#[source] Box<TicketStorageError>),
    #[error("{}", labels::unexpected_response(.expected, .actual))]
    UnexpectedResponse { expected: String, actual: String },
}

impl From<TicketStorageError> for TicketError {
    fn from(error: TicketStorageError) -> Self {
        Self::Session(Box::new(error))
    }
}

impl rspc::Error for TicketError {
    fn into_procedure_error(self) -> rspc::ProcedureError {
        rspc::ProcedureError::Resolver(rspc::ResolverError::new(self.to_string(), Some(self)))
    }
}

impl TicketError {
    pub(crate) fn rpc_code(&self) -> &'static str {
        match self {
            Self::DuplicateTicketOrder => "duplicate_ticket_order",
            Self::TicketOrderTooLarge => "ticket_order_too_large",
            Self::NotPublication => "not_publication",
            Self::PublicationExecutionMismatch => "publication_execution_mismatch",
            Self::PublicationPreviousUnsettled => "publication_previous_unsettled",
            Self::Database(_) | Self::Query(_) => "database",
            Self::DispatchContext(_) | Self::Auth(_) | Self::ChannelSend { .. } | Self::ChannelRecv { .. } => {
                "infrastructure"
            }
            Self::StageRequired => "stage_required",
            Self::PublicationPositionInvalid => "publication_position_invalid",
            Self::PublicationPinMismatch => "publication_pin_mismatch",
            Self::InstructionIneligible => "instruction_ineligible",
            Self::InstructionIneligibleAtComposition => "instruction_ineligible_at_composition",
            Self::ConversationNotFlow => "conversation_not_flow",
            Self::ConversationShapeCreationNotAllowed => "conversation_shape_creation_not_allowed",
            Self::ConversationPlacementLocalOnly => "conversation_placement_local_only",
            Self::InteractiveInstructionLocalOnly => "interactive_instruction_local_only",
            Self::TitleRequired => "title_required",
            Self::NotFound => "ticket_not_found",
            Self::ProjectNotFound => "project_not_found",
            Self::UnknownSlot => "unknown_slot",
            Self::ProjectValidation(error) => error.rpc_code(),
            Self::StoredData(_) => "ticket_stored_data_invalid",
            Self::Shape(_) => "ticket_shape_failed",
            Self::StageNumberInvalid => "stage_number_invalid",
            Self::StageFrozen => "stage_frozen",
            Self::ReviewRetryNotAllowed => "review_retry_not_allowed",
            Self::MessagingRequestInvalid => "messaging_request_invalid",
            Self::MessagingRequestNotAllowed => "messaging_request_not_allowed",
            Self::ReopenInteractiveRequired => "reopen_interactive_required",
            Self::LaunchAmbiguous => "launch_ambiguous",
            Self::LaunchBusy => "launch_busy",
            Self::LandingRequired => "landing_required",
            Self::WorkNotFinished => "work_not_finished",
            Self::ApprovalRunMismatch => "approval_run_mismatch",
            Self::LandingDispositionConflict => "landing_disposition_conflict",
            Self::RemoteExecutionUnavailable => "remote_execution_unavailable",
            Self::PlacementMachineUnknown => "placement_machine_unknown",
            Self::PlacementMachineUnavailable => "placement_machine_unavailable",
            Self::KnownBaseUnavailable => "known_base_unavailable",
            Self::Gate(error) => error.rpc_code(),
            Self::StartFailed(_) => "launch_start_failed",
            Self::InteractiveFailureRecordingUnavailable => "interactive_failure_recording_unavailable",
            Self::Session(error) => error.rpc_code(),
            Self::UnexpectedResponse { .. } => "unexpected_response",
        }
    }
}

impl From<GeneratedCallError<TicketError>> for TicketError {
    fn from(error: GeneratedCallError<TicketError>) -> Self {
        match error {
            GeneratedCallError::DomainError(error) => error,
            GeneratedCallError::Authentication(error) => error.into(),
            GeneratedCallError::InputClosed => Self::ChannelSend {
                target_domain: "ticket".to_owned(),
                operation: "dispatch".to_owned(),
                cause: labels::CHANNEL_SEND_FAILED.to_owned(),
            },
            GeneratedCallError::ReplyDropped => Self::ChannelRecv {
                target_domain: "ticket".to_owned(),
                operation: "dispatch".to_owned(),
                cause: labels::CHANNEL_RECEIVE_FAILED.to_owned(),
            },
            GeneratedCallError::UnexpectedResponse { expected, actual } => Self::UnexpectedResponse {
                expected: expected.to_owned(),
                actual: actual.to_owned(),
            },
        }
    }
}
