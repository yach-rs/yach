use aves::auth::AvesAuthError;
use aves::bus::DispatchContextError;
use aves::runtime::GeneratedCallError;
use aves::utils::database::DatabaseError;
use corv::DiscussError;
use serde::{Deserialize, Serialize};
use serde_json::Error as JsonError;
use thiserror::Error;
use turso::Error as TursoError;
use uuid::Uuid;

use super::project_docs::ProjectDocsError;
use crate::labels::documents as labels;
use crate::ticket::{ProjectId, TicketError, TicketId};

/// Identity of a bundle schema.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(transparent)]
pub struct BundleSchemaId(pub Uuid);

/// Identity of a filed ticket document.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(transparent)]
pub struct DocumentId(pub Uuid);

/// Verified filing origin, supplied only by the forwarding layer.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct FilingAttribution {
    pub ticket_id: TicketId,
    pub stage_number: u32,
    pub filing: StageFiling,
    pub session_id: String,
    pub provider: String,
    pub agent: String,
}

/// One authored bundle slot.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BundleSlot {
    pub kind: String,
    pub enabled: bool,
    pub description: String,
    pub repeats: bool,
}

/// Current schema metadata.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BundleSchema {
    pub id: BundleSchemaId,
    pub name: String,
    pub current_revision: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

/// An immutable snapshot of a bundle schema.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BundleSchemaRevision {
    pub schema_id: BundleSchemaId,
    pub revision: i64,
    pub slots: Vec<BundleSlot>,
    pub created_at: i64,
}

/// Current bundle schema selection for one project.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BundleSchemaAttachment {
    pub project_id: ProjectId,
    pub schema_id: BundleSchemaId,
    pub attached_at: i64,
}

/// Built-in starting point for an authored schema.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BundleSchemaTemplate {
    pub name: String,
    pub slots: Vec<BundleSlot>,
}

/// Informational problems with a project's schema selection.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum BundleSchemaIssue {
    NoAttachment,
    UnknownSchema { schema_id: BundleSchemaId },
}

/// Location chosen by the stage that first files a document.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum StageFiling {
    #[default]
    WithTicket,
    InProjectDocs,
}

/// State of the immutable bundle schema pin.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum BundlePinState {
    Pinned,
    Unattached,
    Unavailable,
}

/// Most recent project document delivery attempt.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum WriteOutcome {
    None,
    Succeeded,
    Failed { error: Option<String>, at: Option<i64> },
}

/// Current document metadata without its content.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DocumentSummary {
    pub document_id: DocumentId,
    pub title: String,
    pub current_version: i64,
    pub excerpt: String,
    pub filer_agent: String,
    pub filer_provider: String,
    pub stage_number: i64,
    pub updated_at: i64,
    pub size_estimate: i64,
    pub filing_location: StageFiling,
    pub last_project_revision: Option<i64>,
    pub write_outcome: WriteOutcome,
}

/// One pinned slot and its current documents.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BundleSlotRead {
    pub slot: BundleSlot,
    pub documents: Vec<DocumentSummary>,
}

/// A ticket's pinned bundle and all current documents.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TicketBundle {
    pub pin_state: BundlePinState,
    pub slots: Vec<BundleSlotRead>,
    pub other: Vec<DocumentSummary>,
    pub estimated_total: i64,
}

/// Immutable version metadata.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DocumentVersion {
    pub version: i64,
    pub title: String,
    pub filer_agent: String,
    pub filer_provider: String,
    pub stage_number: i64,
    pub created_at: i64,
    pub size_estimate: i64,
}

/// Document location and history, without content.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TicketDocument {
    pub filing_location: StageFiling,
    pub vault_backend_id: Option<String>,
    pub last_project_revision: Option<i64>,
    pub write_outcome: WriteOutcome,
    pub versions: Vec<DocumentVersion>,
}

/// One immutable document snapshot.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DocumentSnapshot {
    pub version: i64,
    pub content: String,
}

/// A project matrix cell identifies one current document.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BundleMatrixCell {
    pub document_id: DocumentId,
    pub current_version: i64,
    pub filer_agent: String,
    pub filer_provider: String,
    pub updated_at: i64,
    pub size_estimate: i64,
}

/// A ticket's own pinned slot; an empty cells list means not yet filed.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BundleMatrixSlot {
    pub slot: BundleSlot,
    pub cells: Vec<BundleMatrixCell>,
}

/// One non-archived ticket in a project bundle matrix.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BundleMatrixRow {
    pub ticket_id: TicketId,
    pub title: String,
    pub pin_state: BundlePinState,
    pub slots: Vec<BundleMatrixSlot>,
    pub estimated_total: i64,
}

/// Session classes that cannot be resolved to a filing stage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum UnresolvedSessionClass {
    ReviewerFlowAgent,
    WorkshopResearcher,
    ProjectOrApplicationSonya,
    TicketSonyaOutsideConversation,
    /// Ad-hoc chats, delegated-harness subagents and flow agents with no recorded session mapping.
    /// The delegation root files on behalf of delegated-harness subagents.
    Unrecorded,
}

/// Failures of a documents operation.
#[derive(Debug, Error, specta::Type)]
pub enum DocumentsError {
    /// The requested document does not exist.
    #[error("{}", labels::DOCUMENT_NOT_FOUND)]
    DocumentNotFound,
    /// The filing session identity could not be resolved.
    #[error("{}", labels::RESPONSE)]
    #[specta(skip)]
    IdentityResolution(#[source] DiscussError),
    /// A ticket operation failed.
    #[error("{}", labels::TICKET_OPERATION_FAILED)]
    #[specta(skip)]
    Ticket(#[from] TicketError),
    /// The immutable version was recorded, but the project vault write failed.
    #[error("{}", labels::PROJECT_WRITE_FAILED)]
    #[specta(skip)]
    ProjectWriteFailed {
        version: i64,
        #[source]
        source: ProjectDocsError,
    },
    /// A slot kind has an invalid form.
    #[error("{}", labels::INVALID_SLOT_KIND)]
    InvalidSlotKind,
    /// A slot kind appears more than once.
    #[error("{}", labels::DUPLICATE_SLOT_KIND)]
    DuplicateSlotKind,
    /// The schema name is empty.
    #[error("{}", labels::SCHEMA_NAME_EMPTY)]
    SchemaNameEmpty,
    /// The schema name is already used.
    #[error("{}", labels::SCHEMA_NAME_EXISTS)]
    SchemaNameExists,
    /// Stored JSON could not be processed.
    #[error("{}", labels::STORAGE)]
    #[specta(skip)]
    Json(#[from] JsonError),
    /// The selected schema is unavailable.
    #[error("{}", labels::SCHEMA_UNAVAILABLE)]
    SchemaUnavailable,
    /// The ticket has no schema slots.
    #[error("{}", labels::NO_SCHEMA_SLOTS)]
    NoSchemaSlots,
    /// The requested slot is unknown.
    #[error("{}", labels::UNKNOWN_SLOT)]
    UnknownSlot,
    /// The requested slot is disabled.
    #[error("{}", labels::SLOT_DISABLED)]
    SlotDisabled,
    /// The slot does not allow another document.
    #[error("{}", labels::SLOT_NOT_REPEATABLE)]
    SlotNotRepeatable,
    /// The supplied document version is stale.
    #[error("{}", labels::VERSION_STALE)]
    VersionStale,
    /// The ticket is not active.
    #[error("{}", labels::TICKET_NOT_ACTIVE)]
    TicketNotActive,
    /// The ticket is archived.
    #[error("{}", labels::TICKET_ARCHIVED)]
    TicketArchived,
    /// Document content is empty.
    #[error("{}", labels::CONTENT_EMPTY)]
    ContentEmpty,
    /// Document content exceeds the limit.
    #[error("{}", labels::CONTENT_TOO_LARGE)]
    ContentTooLarge,
    /// The session cannot be resolved to a stage.
    #[error("{}", labels::STAGE_UNRESOLVED)]
    StageUnresolved(UnresolvedSessionClass),
    /// Document storage failed.
    #[error("{}", labels::STORAGE)]
    #[specta(skip)]
    Storage(#[from] DatabaseError),
    /// Authentication failed.
    #[error("{}", labels::RESPONSE)]
    #[specta(skip)]
    Auth(#[from] AvesAuthError),
    /// A dispatch context could not be constructed.
    #[error("{}", labels::RESPONSE)]
    #[specta(skip)]
    DispatchContext(#[from] DispatchContextError),
    /// A dispatched operation returned an unexpected response.
    #[error("{}", labels::RESPONSE)]
    UnexpectedResponse { expected: String, actual: String },
    /// The request channel is closed.
    #[error("{}", labels::REQUEST)]
    ChannelSend,
    /// The response channel was dropped.
    #[error("{}", labels::RESPONSE)]
    ChannelReceive,
}

impl rspc::Error for DocumentsError {
    fn into_procedure_error(self) -> rspc::ProcedureError {
        rspc::ProcedureError::Resolver(rspc::ResolverError::new(self.to_string(), Some(self)))
    }
}

impl From<TursoError> for DocumentsError {
    fn from(error: TursoError) -> Self {
        Self::Storage(DatabaseError::from(error))
    }
}

impl From<GeneratedCallError<DocumentsError>> for DocumentsError {
    fn from(error: GeneratedCallError<DocumentsError>) -> Self {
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

impl From<GeneratedCallError<TicketError>> for DocumentsError {
    fn from(error: GeneratedCallError<TicketError>) -> Self {
        match error {
            GeneratedCallError::DomainError(error) => Self::Ticket(error),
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

impl DocumentsError {
    /// Returns the stable RPC classification.
    pub(crate) fn rpc_code(&self) -> &'static str {
        match self {
            Self::DocumentNotFound => "document_not_found",
            Self::IdentityResolution(_) | Self::Ticket(_) => "infrastructure",
            Self::ProjectWriteFailed { source, .. } => match source {
                ProjectDocsError::Knowledge(source) => source.rpc_identity().0,
                ProjectDocsError::Project(_) => "project_vault_lookup_failed",
            },
            Self::InvalidSlotKind => "invalid_slot_kind",
            Self::DuplicateSlotKind => "duplicate_slot_kind",
            Self::SchemaNameEmpty => "schema_name_empty",
            Self::SchemaNameExists => "schema_name_exists",
            Self::Json(_) => "database",
            Self::SchemaUnavailable => "schema_unavailable",
            Self::NoSchemaSlots => "no_schema_slots",
            Self::UnknownSlot => "unknown_slot",
            Self::SlotDisabled => "slot_disabled",
            Self::SlotNotRepeatable => "slot_not_repeatable",
            Self::VersionStale => "version_stale",
            Self::TicketNotActive => "ticket_not_active",
            Self::TicketArchived => "ticket_archived",
            Self::ContentEmpty => "content_empty",
            Self::ContentTooLarge => "content_too_large",
            Self::StageUnresolved(_) => "stage_unresolved",
            Self::Storage(_) => "database",
            Self::UnexpectedResponse { .. } => "unexpected_response",
            Self::Auth(_) | Self::DispatchContext(_) | Self::ChannelSend | Self::ChannelReceive => "infrastructure",
        }
    }
}
