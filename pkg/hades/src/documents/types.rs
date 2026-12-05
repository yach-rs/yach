use aves::auth::AvesAuthError;
use aves::bus::DispatchContextError;
use aves::runtime::GeneratedCallError;
use aves::utils::database::DatabaseError;
use corv::DiscussError;
use kea::KnowledgeContentType;
use serde::{Deserialize, Serialize};
use serde_json::Error as JsonError;
use thiserror::Error;
use turso::Error as TursoError;
use uuid::Uuid;

use crate::labels::documents as labels;
use crate::ticket::{TicketError, TicketId};
pub use crate::utils::session_attribution::UnresolvedSessionClass;

/// Identity of a workbook schema.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(transparent)]
pub struct WorkbookSchemaId(pub Uuid);

/// Identity of a filed ticket document.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(transparent)]
pub struct DocumentId(pub Uuid);

/// Metadata for an embedded engineering document.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DocsResource {
    pub uri: String,
    pub name: String,
    pub mime_type: String,
}

/// Contents of an embedded engineering document.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DocsResourceContents {
    pub uri: String,
    pub mime_type: String,
    pub text: String,
}

/// Verified filing origin, supplied only by the forwarding layer.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct FilingAttribution {
    pub ticket_id: TicketId,
    pub stage_number: u32,
    pub session_id: String,
    pub provider: String,
    pub agent: String,
}

/// One kind of entry a workbook holds.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkbookEntry {
    pub kind: String,
    pub enabled: bool,
    pub description: String,
    pub repeats: bool,
    #[serde(default)]
    pub marked: bool,
}

/// Current workbook schema metadata: the entry kinds a ticket workbook holds.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkbookSchema {
    pub id: WorkbookSchemaId,
    pub name: String,
    pub current_revision: i64,
    pub created_at: i64,
    pub updated_at: i64,
    #[serde(default)]
    pub has_gallery: bool,
}

/// An immutable snapshot of a workbook schema.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkbookSchemaRevision {
    pub schema_id: WorkbookSchemaId,
    pub revision: i64,
    pub entries: Vec<WorkbookEntry>,
    #[serde(default)]
    pub has_gallery: bool,
    pub created_at: i64,
}

/// Built-in starting point for an authored workbook schema.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkbookSchemaTemplate {
    pub name: String,
    pub entries: Vec<WorkbookEntry>,
}

/// The ticket workbook's schema for one phase, with the entries it writes and the ones it only reads; kinds not
/// listed are not shown to it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StageWorkbook {
    /// Stored phases and ticket stages keep the original `workbookId` key.
    #[serde(rename = "workbookId")]
    pub schema_id: WorkbookSchemaId,
    #[serde(default)]
    pub write: Vec<String>,
    #[serde(default)]
    pub read: Vec<String>,
}

/// State of the immutable bundle schema pin.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum BundlePinState {
    Pinned,
    Unattached,
    Unavailable,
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
}

/// One pinned slot and its current documents.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkbookEntryRead {
    pub slot: WorkbookEntry,
    pub documents: Vec<DocumentSummary>,
}

/// A ticket's pinned bundle and all current documents.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TicketBundle {
    /// The ticket workbook's own id, which tasks name to receive its filed documents.
    pub workbook_id: Option<Uuid>,
    pub pin_state: BundlePinState,
    pub slots: Vec<WorkbookEntryRead>,
    pub other: Vec<DocumentSummary>,
    pub estimated_total: i64,
    #[serde(default)]
    pub has_gallery: bool,
    #[serde(default)]
    pub gallery: Vec<GalleryImage>,
}

/// A filed image's stable identity and provenance, without its bytes or source path.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GalleryImage {
    pub id: Uuid,
    pub label: String,
    pub caption: String,
    pub filer_agent: String,
    pub filer_provider: String,
    pub stage_number: i64,
    pub created_at: i64,
}

/// The current text of one document filed in a ticket workbook.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FiledDocumentText {
    pub kind: String,
    pub title: String,
    pub content: String,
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

/// Document history, without content.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TicketDocument {
    /// Current content type; historical versions do not record their own type.
    pub content_type: KnowledgeContentType,
    pub versions: Vec<DocumentVersion>,
}

/// One immutable document snapshot.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DocumentSnapshot {
    pub version: i64,
    pub content: String,
}

/// Failures of a documents operation.
#[derive(Debug, Error, specta::Type)]
pub enum DocumentsError {
    /// The phase or workbook does not permit this gallery operation.
    #[error("{}", labels::GALLERY_UNAVAILABLE)]
    GalleryUnavailable,
    /// The workbook has reached its image limit.
    #[error("{}", labels::GALLERY_FULL)]
    GalleryFull,
    /// The input is not a supported, confined image or has invalid metadata.
    #[error("{}", labels::GALLERY_INVALID_IMAGE)]
    GalleryInvalidImage,
    /// The destination is invalid, already exists, or could not be written.
    #[error("{}", labels::GALLERY_EXPORT_FAILED)]
    GalleryExportFailed,
    /// Another image in this gallery already uses the label.
    #[error("{}", labels::GALLERY_DUPLICATE_LABEL)]
    GalleryDuplicateLabel,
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
    /// An entry kind has an invalid form.
    #[error("{}", labels::INVALID_ENTRY_KIND)]
    InvalidEntryKind,
    /// An entry kind appears more than once.
    #[error("{}", labels::DUPLICATE_ENTRY_KIND)]
    DuplicateEntryKind,
    /// More than one entry is marked in a workbook schema.
    #[error("{}", labels::MULTIPLE_MARKED_ENTRIES)]
    MultipleMarkedEntries,
    /// The workbook name is empty.
    #[error("{}", labels::WORKBOOK_NAME_EMPTY)]
    WorkbookNameEmpty,
    /// The workbook name is already used.
    #[error("{}", labels::WORKBOOK_NAME_EXISTS)]
    WorkbookNameExists,
    /// Stored JSON could not be processed.
    #[error("{}", labels::STORAGE)]
    #[specta(skip)]
    Json(#[from] JsonError),
    /// The selected workbook is unavailable.
    #[error("{}", labels::WORKBOOK_UNAVAILABLE)]
    WorkbookUnavailable,
    /// The ticket has no workbook entries.
    #[error("{}", labels::NO_WORKBOOK_ENTRIES)]
    NoWorkbookEntries,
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
            Self::GalleryUnavailable => "gallery_unavailable",
            Self::GalleryFull => "gallery_full",
            Self::GalleryInvalidImage => "gallery_invalid_image",
            Self::GalleryExportFailed => "gallery_export_failed",
            Self::GalleryDuplicateLabel => "gallery_duplicate_label",
            Self::DocumentNotFound => "document_not_found",
            Self::IdentityResolution(_) | Self::Ticket(_) => "infrastructure",
            Self::InvalidEntryKind => "invalid_entry_kind",
            Self::DuplicateEntryKind => "duplicate_entry_kind",
            Self::MultipleMarkedEntries => "multiple_marked_entries",
            Self::WorkbookNameEmpty => "workbook_name_empty",
            Self::WorkbookNameExists => "workbook_name_exists",
            Self::Json(_) => "database",
            Self::WorkbookUnavailable => "workbook_unavailable",
            Self::NoWorkbookEntries => "no_workbook_entries",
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
