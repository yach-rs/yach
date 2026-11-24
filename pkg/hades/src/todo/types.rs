use std::collections::BTreeMap;

use aves::auth::AvesAuthError;
use aves::bus::DispatchContextError;
use aves::runtime::GeneratedCallError;
use aves::utils::database::DatabaseError;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;
use uuid::Uuid;

use crate::ticket::{ProjectId, TicketId};

macro_rules! todo_id {
    ($name:ident, $description:literal) => {
        #[doc = $description]
        #[derive(
            Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema,
        )]
        #[serde(transparent)]
        pub struct $name(pub Uuid);
    };
}

todo_id!(TodoSchemaId, "Identity of a todo schema.");
todo_id!(TodoListId, "Identity of a todo list.");
todo_id!(TodoEntryId, "Identity of an authored list entry.");
todo_id!(TodoPlanId, "Identity of a pinned stage plan.");
todo_id!(TodoId, "Identity of a stage todo.");

/// References selected for a stage's todo plan.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum StageTodoSetup {
    /// Explicitly opt out of todos.
    #[default]
    Unconfigured,
    /// Permit dynamic entries against a schema.
    Dynamic { schema_id: TodoSchemaId },
    /// Copy a predefined list.
    Affixed { list_id: TodoListId },
    /// Combine dynamic entries and a predefined list.
    Hybrid {
        schema_id: TodoSchemaId,
        list_id: TodoListId,
    },
}

/// Supported authored field types.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TodoFieldKind {
    Text,
    Agent,
    FileList,
}

/// One authored schema field.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TodoField {
    pub name: String,
    pub kind: TodoFieldKind,
    pub required: bool,
}

/// Current schema revision and its project attachments.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TodoSchema {
    pub id: TodoSchemaId,
    pub name: String,
    pub revision: i64,
    pub fields: Vec<TodoField>,
    pub project_ids: Vec<ProjectId>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// An authored list entry with object-valued fields.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TodoListEntry {
    pub id: TodoEntryId,
    pub title: String,
    pub payload: BTreeMap<String, Value>,
}

/// An authored dependency between list entries.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TodoEntryDependency {
    pub entry_id: TodoEntryId,
    pub depends_on: TodoEntryId,
}

/// Current list revision and its pinned schema revision.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TodoList {
    pub id: TodoListId,
    pub name: String,
    pub schema_id: TodoSchemaId,
    pub schema_revision: i64,
    pub revision: i64,
    pub entries: Vec<TodoListEntry>,
    pub dependencies: Vec<TodoEntryDependency>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Pinned stage plan mode.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TodoPlanMode {
    Dynamic,
    Affixed,
    Hybrid,
}

/// Pinned definitions needed to display a stage's payloads.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StagePlanSummary {
    pub plan_id: TodoPlanId,
    pub mode: TodoPlanMode,
    pub dynamic_fields: Option<Vec<TodoField>>,
    pub affixed_fields: Option<Vec<TodoField>>,
}

/// Origin of a stage todo.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TodoKind {
    Affixed,
    Dynamic,
}

/// Communicated progress, independent of stage execution.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TodoProgress {
    Pending,
    Claimed,
    Submitted,
    Approved,
    Completed,
}

macro_rules! database_names {
    ($type:ident { $($variant:ident => $name:literal),+ $(,)? }) => {
        impl $type {
            /// Returns the stable database representation.
            pub(super) const fn as_str(self) -> &'static str {
                match self { $(Self::$variant => $name),+ }
            }
            /// Parses a database representation.
            pub(super) fn from_db(value: &str) -> Result<Self, TodoError> {
                match value { $($name => Ok(Self::$variant),)+ _ => Err(TodoError::InvalidInput) }
            }
        }
    };
}
database_names!(TodoPlanMode { Dynamic => "dynamic", Affixed => "affixed", Hybrid => "hybrid" });
database_names!(TodoKind { Affixed => "affixed", Dynamic => "dynamic" });
database_names!(TodoProgress { Pending => "pending", Claimed => "claimed", Submitted => "submitted", Approved => "approved", Completed => "completed" });

/// One stage's persisted todo.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StageTodo {
    pub id: TodoId,
    pub kind: TodoKind,
    pub title: String,
    pub payload: BTreeMap<String, Value>,
    pub progress: TodoProgress,
    pub created_at: i64,
    pub updated_at: i64,
}

/// An informational dependency between stage todos.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TodoDependency {
    pub todo_id: TodoId,
    pub depends_on: TodoId,
}

/// Todo plan and entries belonging to one ticket stage.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StageTodos {
    pub ticket_id: TicketId,
    pub stage_number: u32,
    pub plan: Option<StagePlanSummary>,
    pub todos: Vec<StageTodo>,
    pub dependencies: Vec<TodoDependency>,
}

impl StageTodos {
    /// Returns the pinned fields for the todo's origin, if available.
    pub fn fields_for(&self, kind: TodoKind) -> &[TodoField] {
        self.plan
            .as_ref()
            .and_then(|plan| match kind {
                TodoKind::Affixed => plan.affixed_fields.as_deref(),
                TodoKind::Dynamic => plan.dynamic_fields.as_deref(),
            })
            .unwrap_or_default()
    }
}

/// Safe classification of a schema validation failure.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TodoValidationCode {
    Missing,
    WrongType,
    NotAllowed,
    Invalid,
}

impl TodoValidationCode {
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
pub struct TodoValidationIssue {
    pub field: String,
    pub code: TodoValidationCode,
}

/// A setup reference that cannot be used for a project.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum TodoSetupIssue {
    UnknownSchema { schema_id: TodoSchemaId },
    UnknownList { list_id: TodoListId },
    UnattachedSchema { schema_id: TodoSchemaId },
}

/// Safe todo operation failures.
#[derive(Debug, Error, specta::Type)]
pub enum TodoError {
    /// The requested record does not exist.
    #[error("The requested todo record does not exist.")]
    NotFound,
    /// Input is invalid.
    #[error("The todo input is invalid.")]
    InvalidInput,
    /// A title is required.
    #[error("A todo title is required.")]
    TitleRequired,
    /// The ticket or stage is unavailable for writes.
    #[error("This ticket stage cannot accept todo changes.")]
    StageNotEnabled,
    /// The referenced stage plan has been replaced.
    #[error("This stage's todo plan has changed. Refresh and try again.")]
    PlanStale,
    /// The plan does not permit dynamic entries.
    #[error("This stage does not accept dynamic todos.")]
    DynamicWritesRefused,
    /// Payload fields violate the pinned schema.
    #[error("The todo fields do not match the stage's schema.")]
    SchemaValidation { issues: Vec<TodoValidationIssue> },
    /// Setup references are unavailable or unattached.
    #[error("The todo setup is not available for this project.")]
    SetupRejected { issues: Vec<TodoSetupIssue> },
    /// The requested dependency is not permitted.
    #[error("This todo dependency is not allowed.")]
    DependencyNotAllowed,
    /// Storage failed; the source is retained for diagnostics.
    #[error("Could not read or write todo storage.")]
    #[specta(skip)]
    Storage(#[from] DatabaseError),
    /// JSON processing failed; the source is retained for diagnostics.
    #[error("Could not process todo data.")]
    #[specta(skip)]
    Serialization(#[from] serde_json::Error),
    /// Authentication failed; the source is retained for diagnostics.
    #[error("Could not receive the todo response.")]
    #[specta(skip)]
    Auth(#[from] AvesAuthError),
    /// The dispatch context could not be established.
    #[error("Could not receive the todo response.")]
    #[specta(skip)]
    DispatchContext(#[from] DispatchContextError),
    /// A request returned an unexpected response type.
    #[error("Could not receive the todo response.")]
    UnexpectedResponse { expected: String, actual: String },
    /// The request channel closed.
    #[error("Could not deliver the todo request.")]
    ChannelSend,
    /// The reply channel closed.
    #[error("Could not receive the todo response.")]
    ChannelReceive,
}

impl rspc::Error for TodoError {
    fn into_procedure_error(self) -> rspc::ProcedureError {
        rspc::ProcedureError::Resolver(rspc::ResolverError::new(self.to_string(), Some(self)))
    }
}

impl From<turso::Error> for TodoError {
    fn from(error: turso::Error) -> Self {
        Self::Storage(DatabaseError::from(error))
    }
}

impl From<GeneratedCallError<TodoError>> for TodoError {
    fn from(error: GeneratedCallError<TodoError>) -> Self {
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

impl TodoError {
    /// Returns the stable RPC classification.
    pub(crate) fn rpc_code(&self) -> &'static str {
        match self {
            Self::NotFound => "not_found",
            Self::InvalidInput => "invalid_input",
            Self::TitleRequired => "title_required",
            Self::StageNotEnabled => "stage_not_enabled",
            Self::PlanStale => "plan_stale",
            Self::DynamicWritesRefused => "dynamic_writes_refused",
            Self::SchemaValidation { .. } => "schema_validation",
            Self::SetupRejected { .. } => "setup_rejected",
            Self::DependencyNotAllowed => "dependency_not_allowed",
            Self::Storage(_) => "database",
            Self::Serialization(_) => "serialization",
            Self::Auth(_) | Self::DispatchContext(_) | Self::ChannelSend | Self::ChannelReceive => "infrastructure",
            Self::UnexpectedResponse { .. } => "unexpected_response",
        }
    }
}
