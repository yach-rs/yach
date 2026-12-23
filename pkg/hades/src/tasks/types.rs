use std::collections::BTreeMap;

use aves::auth::AvesAuthError;
use aves::bus::DispatchContextError;
use aves::runtime::GeneratedCallError;
use aves::utils::database::DatabaseError;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;
use uuid::Uuid;

use crate::documents::{FiledDocumentText, GalleryImage};
use crate::labels::TASK_CAPTURE_FIELD_INVALID;
use crate::project::ResolvedWorkbooks;
use crate::ticket::{ProjectId, TicketId};

macro_rules! task_id {
    ($name:ident, $description:literal) => {
        #[doc = $description]
        #[derive(
            Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema,
        )]
        #[serde(transparent)]
        pub struct $name(pub Uuid);
    };
}

task_id!(TaskSchemaId, "Identity of a task schema.");
task_id!(TaskListId, "Identity of a task list.");
task_id!(TaskEntryId, "Identity of an authored list entry.");
task_id!(TaskPlanId, "Identity of a pinned stage plan.");
task_id!(TaskId, "Identity of a stage task.");

pub use crate::project::CaptureCompleter as TaskCompleter;

/// References selected for a stage's task plan.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum StageTaskSetup {
    /// Explicitly opt out of tasks.
    #[default]
    Unconfigured,
    /// Permit dynamic entries against a schema.
    Dynamic { schema_id: TaskSchemaId },
    /// Copy a predefined list.
    Affixed { list_id: TaskListId },
    /// Combine dynamic entries and a predefined list.
    Hybrid {
        schema_id: TaskSchemaId,
        list_id: TaskListId,
    },
}

/// Supported authored field types.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TaskFieldKind {
    Text,
    Agent,
    FileList,
    /// Project workbook ids; each resolves against the ticket's project when the task is read.
    Workbooks,
}

/// One authored schema field.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TaskField {
    pub name: String,
    pub kind: TaskFieldKind,
    pub required: bool,
}

/// Current schema revision and its project attachments.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TaskSchema {
    pub id: TaskSchemaId,
    pub name: String,
    pub revision: i64,
    pub fields: Vec<TaskField>,
    pub project_ids: Vec<ProjectId>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// A user-designated capture field on one schema revision.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TaskSchemaCaptureField {
    pub schema_id: TaskSchemaId,
    pub revision: i64,
    pub field_name: String,
}

/// A task's declared paths and local-clock timestamps in milliseconds.
/// The update time reflects any task change, not necessarily a file-list revision.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TaskFileDeclaration {
    pub task_id: String,
    pub stage_number: u32,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub paths: Vec<String>,
    /// The declaring task's progress; it sets the state of the paths it names.
    pub progress: TaskProgress,
}

/// An authored list entry with object-valued fields.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TaskListEntry {
    pub id: TaskEntryId,
    pub title: String,
    pub payload: BTreeMap<String, Value>,
}

/// An authored dependency between list entries.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TaskEntryDependency {
    pub entry_id: TaskEntryId,
    pub depends_on: TaskEntryId,
}

/// Current list revision and its pinned schema revision.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TaskList {
    pub id: TaskListId,
    pub name: String,
    pub schema_id: TaskSchemaId,
    pub schema_revision: i64,
    pub revision: i64,
    pub entries: Vec<TaskListEntry>,
    pub dependencies: Vec<TaskEntryDependency>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Pinned stage plan mode.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TaskPlanMode {
    Dynamic,
    Affixed,
    Hybrid,
}

/// Pinned definitions needed to display a stage's payloads.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StagePlanSummary {
    pub plan_id: TaskPlanId,
    pub mode: TaskPlanMode,
    pub dynamic_fields: Option<Vec<TaskField>>,
    pub affixed_fields: Option<Vec<TaskField>>,
}

/// Origin of a stage task.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TaskKind {
    Affixed,
    Dynamic,
}

/// Communicated progress, independent of stage execution.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TaskProgress {
    Pending,
    Claimed,
    Submitted,
    Approved,
    Completed,
    Cancelled,
}

macro_rules! database_names {
    ($type:ident { $($variant:ident => $name:literal),+ $(,)? }) => {
        impl $type {
            /// Returns the stable database representation.
            pub(super) const fn as_str(self) -> &'static str {
                match self { $(Self::$variant => $name),+ }
            }
            /// Parses a database representation.
            pub(super) fn from_db(value: &str) -> Result<Self, TaskError> {
                match value { $($name => Ok(Self::$variant),)+ _ => Err(TaskError::InvalidInput) }
            }
        }
    };
}
database_names!(TaskPlanMode { Dynamic => "dynamic", Affixed => "affixed", Hybrid => "hybrid" });
database_names!(TaskKind { Affixed => "affixed", Dynamic => "dynamic" });
database_names!(TaskProgress { Pending => "pending", Claimed => "claimed", Submitted => "submitted", Approved => "approved", Completed => "completed", Cancelled => "cancelled" });

/// One stage's persisted task.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StageTask {
    pub id: TaskId,
    pub kind: TaskKind,
    pub title: String,
    pub payload: BTreeMap<String, Value>,
    pub progress: TaskProgress,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub superseded_by: Option<TaskId>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// One task as a worker reads it: its stage, the task itself, the full text behind the workbooks its phase attaches
/// and it names, and the documents filed in the ticket workbook when the task names it.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StageTaskDetail {
    pub ticket_id: TicketId,
    pub stage_number: u32,
    pub task: StageTask,
    pub workbooks: ResolvedWorkbooks,
    pub filed: Vec<FiledDocumentText>,
    #[serde(default)]
    pub gallery: Vec<GalleryImage>,
}

/// An informational dependency between stage tasks.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TaskDependency {
    pub task_id: TaskId,
    pub depends_on: TaskId,
}

/// Task plan and entries belonging to one ticket stage.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StageTasks {
    pub ticket_id: TicketId,
    pub stage_number: u32,
    pub plan: Option<StagePlanSummary>,
    pub tasks: Vec<StageTask>,
    pub dependencies: Vec<TaskDependency>,
}

impl StageTasks {
    /// Returns the pinned fields for the task's origin, if available.
    pub fn fields_for(&self, kind: TaskKind) -> &[TaskField] {
        self.plan
            .as_ref()
            .and_then(|plan| match kind {
                TaskKind::Affixed => plan.affixed_fields.as_deref(),
                TaskKind::Dynamic => plan.dynamic_fields.as_deref(),
            })
            .unwrap_or_default()
    }
}

/// Safe classification of a schema validation failure.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TaskValidationCode {
    Missing,
    WrongType,
    NotAllowed,
    Invalid,
}

impl TaskValidationCode {
    /// Returns the stable machine-readable classification.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::WrongType => "wrong_type",
            Self::NotAllowed => "not_allowed",
            Self::Invalid => "invalid",
        }
    }
}

/// An authored field or path and its validation classification.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TaskValidationIssue {
    pub field: String,
    pub code: TaskValidationCode,
}

/// A setup reference that cannot be used for a project.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum TaskSetupIssue {
    UnknownSchema { schema_id: TaskSchemaId },
    UnknownList { list_id: TaskListId },
    UnattachedSchema { schema_id: TaskSchemaId },
}

/// Safe task operation failures.
#[derive(Debug, Error, specta::Type)]
pub enum TaskError {
    /// The selected capture field is absent or is not a file list.
    #[error("{}", TASK_CAPTURE_FIELD_INVALID)]
    CaptureFieldInvalid,
    /// The requested record does not exist.
    #[error("The requested task record does not exist.")]
    NotFound,
    /// Input is invalid.
    #[error("The task input is invalid.")]
    InvalidInput,
    /// A title is required.
    #[error("A task title is required.")]
    TitleRequired,
    /// The ticket or stage is unavailable for writes.
    #[error("This ticket stage cannot accept task changes.")]
    StageNotEnabled,
    /// The referenced stage plan has been replaced.
    #[error("This stage's task plan has changed. Refresh and try again.")]
    PlanStale,
    /// The plan does not permit dynamic entries.
    #[error("This stage does not accept dynamic tasks.")]
    DynamicWritesRefused,
    /// Payload fields violate the pinned schema.
    #[error("The task fields do not match the stage's schema.")]
    SchemaValidation { issues: Vec<TaskValidationIssue> },
    /// Setup references are unavailable or unattached.
    #[error("The task setup is not available for this project.")]
    SetupRejected { issues: Vec<TaskSetupIssue> },
    /// The requested dependency is not permitted.
    #[error("This task dependency is not allowed.")]
    DependencyNotAllowed,
    /// A task list still uses the schema being removed.
    #[error("A task list still uses this schema. Remove or change that list first.")]
    SchemaInUse,
    /// Storage failed; the source is retained for diagnostics.
    #[error("Could not read or write task storage.")]
    #[specta(skip)]
    Storage(#[from] DatabaseError),
    /// JSON processing failed; the source is retained for diagnostics.
    #[error("Could not process task data.")]
    #[specta(skip)]
    Serialization(#[from] serde_json::Error),
    /// Authentication failed; the source is retained for diagnostics.
    #[error("Could not receive the task response.")]
    #[specta(skip)]
    Auth(#[from] AvesAuthError),
    /// The dispatch context could not be established.
    #[error("Could not receive the task response.")]
    #[specta(skip)]
    DispatchContext(#[from] DispatchContextError),
    /// A request returned an unexpected response type.
    #[error("Could not receive the task response.")]
    UnexpectedResponse { expected: String, actual: String },
    /// The request channel closed.
    #[error("Could not deliver the task request.")]
    ChannelSend,
    /// The reply channel closed.
    #[error("Could not receive the task response.")]
    ChannelReceive,
}

impl From<turso::Error> for TaskError {
    fn from(error: turso::Error) -> Self {
        Self::Storage(DatabaseError::from(error))
    }
}

impl From<GeneratedCallError<TaskError>> for TaskError {
    fn from(error: GeneratedCallError<TaskError>) -> Self {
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

impl TaskError {
    /// Returns the stable RPC classification.
    pub(crate) fn rpc_code(&self) -> &'static str {
        match self {
            Self::CaptureFieldInvalid => "capture_field_invalid",
            Self::NotFound => "not_found",
            Self::InvalidInput => "invalid_input",
            Self::TitleRequired => "title_required",
            Self::StageNotEnabled => "stage_not_enabled",
            Self::PlanStale => "plan_stale",
            Self::DynamicWritesRefused => "dynamic_writes_refused",
            Self::SchemaValidation { .. } => "schema_validation",
            Self::SetupRejected { .. } => "setup_rejected",
            Self::DependencyNotAllowed => "dependency_not_allowed",
            Self::SchemaInUse => "schema_in_use",
            Self::Storage(_) => "database",
            Self::Serialization(_) => "serialization",
            Self::Auth(_) | Self::DispatchContext(_) | Self::ChannelSend | Self::ChannelReceive => "infrastructure",
            Self::UnexpectedResponse { .. } => "unexpected_response",
        }
    }
}
