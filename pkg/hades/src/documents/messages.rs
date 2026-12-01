use aves::bus::BusRpcContext;
use kea::KnowledgeContentType;
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

use super::domain::DocumentsDomain;
use super::types::{
    DocsResource, DocsResourceContents, DocumentId, DocumentSnapshot, DocumentsError, FiledDocumentText,
    FilingAttribution, GalleryImage, TicketBundle, TicketDocument, WorkbookEntry, WorkbookSchema, WorkbookSchemaId,
    WorkbookSchemaRevision, WorkbookSchemaTemplate,
};
use crate::ticket::TicketId;
use uuid::Uuid;

/// Documents actor request routed over the application bus.
pub struct DocumentsRequest {
    pub payload: DocumentsRequestPayload,
    pub reply_to: oneshot::Sender<Result<DocumentsResponse, DocumentsError>>,
}

/// Ticket documents and workbook catalog operations.
#[aves::bus_requests(marker = DocumentsDomain, context = BusRpcContext, root_error = DocumentsError, domain_error = DocumentsError)]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum DocumentsRequestPayload {
    /// List the embedded engineering documents.
    #[operation(name = "listDocsResources", kind = "query", response = DocsResourcesListedOutput, response_variant = "DocsResourcesListed")]
    ListDocsResources {},
    /// Read an embedded engineering document by exact URI.
    #[operation(name = "readDocsResource", kind = "query", response = DocsResourceReadOutput, response_variant = "DocsResourceRead")]
    ReadDocsResource { uri: String },
    /// Read a ticket's pinned bundle.
    #[operation(name = "getTicketBundle", kind = "query", response = TicketBundleRetrievedOutput, response_variant = "TicketBundleRetrieved")]
    GetTicketBundle { ticket_id: TicketId },
    /// Read document location and immutable version metadata.
    #[operation(name = "getTicketDocument", kind = "query", response = TicketDocumentRetrievedOutput, response_variant = "TicketDocumentRetrieved")]
    GetTicketDocument {
        ticket_id: TicketId,
        document_id: DocumentId,
    },
    /// Read one or two snapshots of the same document.
    #[operation(name = "readTicketDocumentVersions", kind = "query", response = TicketDocumentVersionsReadOutput, response_variant = "TicketDocumentVersionsRead")]
    ReadTicketDocumentVersions {
        ticket_id: TicketId,
        document_id: DocumentId,
        version: i64,
        compare_with: Option<i64>,
    },
    /// File or revise a document in the caller's ticket.
    #[operation(name = "fileTicketDocument", kind = "mutation", response = TicketDocumentFiledOutput, response_variant = "TicketDocumentFiled")]
    FileTicketDocument {
        kind: String,
        title: String,
        content: String,
        content_type: KnowledgeContentType,
        document_id: Option<DocumentId>,
        expected_version: Option<i64>,
    },
    /// File an image from the current phase's workspace into its ticket workbook gallery.
    #[operation(name = "addTicketGalleryImage", kind = "mutation", response = TicketGalleryImageAddedOutput, response_variant = "TicketGalleryImageAdded")]
    AddTicketGalleryImage {
        path: String,
        label: String,
        caption: String,
    },
    /// View one image from the caller's ticket workbook gallery.
    #[operation(name = "readTicketGalleryImage", kind = "query", response = TicketGalleryImageReadOutput, response_variant = "TicketGalleryImageRead")]
    ReadTicketGalleryImage { image_id: Uuid },
    /// Export the stored PNG to a new file inside the caller's phase workspace. Its parent must exist.
    #[operation(name = "exportTicketGalleryImage", kind = "mutation", response = TicketGalleryImagesExportedOutput, response_variant = "TicketGalleryImagesExported")]
    ExportTicketGalleryImage { image_id: Uuid, path: String },
    /// Export all stored PNGs as `<label>.png` into an existing workspace directory, without overwriting.
    /// If a write fails, files already exported remain in the directory.
    #[operation(name = "exportTicketGallery", kind = "mutation", response = TicketGalleryImagesExportedOutput, response_variant = "TicketGalleryImagesExported")]
    ExportTicketGallery { directory: String },
    #[privileged(reason = "The native viewer reads gallery images on behalf of the user")]
    #[serde(skip)]
    OpenTicketGalleryImage { ticket_id: TicketId, image_id: Uuid },
    #[serde(skip)]
    AttributedFiling {
        payload: Box<DocumentsRequestPayload>,
        attribution: FilingAttribution,
    },
    /// List workbook schemas: the entry kinds ticket workbooks hold.
    #[operation(name = "listWorkbookSchemas", kind = "query", response = WorkbookSchemasListedOutput, response_variant = "WorkbookSchemasListed")]
    ListWorkbookSchemas {},
    /// Read a workbook schema and its immutable revisions.
    #[operation(name = "getWorkbookSchema", kind = "query", response = WorkbookSchemaRetrievedOutput, response_variant = "WorkbookSchemaRetrieved")]
    GetWorkbookSchema { schema_id: WorkbookSchemaId },
    /// List built-in starting points for workbook schemas.
    #[operation(name = "listWorkbookSchemaTemplates", kind = "query", response = WorkbookSchemaTemplatesListedOutput, response_variant = "WorkbookSchemaTemplatesListed")]
    ListWorkbookSchemaTemplates {},
    /// Create (omit id) or revise a workbook schema.
    #[operation(name = "saveWorkbookSchema", kind = "mutation", response = WorkbookSchemaSavedOutput, response_variant = "WorkbookSchemaSaved")]
    SaveWorkbookSchema {
        id: Option<WorkbookSchemaId>,
        name: String,
        entries: Vec<WorkbookEntry>,
        /// Omit to keep the previous revision's setting, or start without a gallery.
        has_gallery: Option<bool>,
    },
    /// Remove a workbook schema and its revisions. Tickets keep the entries they pinned; a phase that still names
    /// it gives new tickets an unavailable workbook.
    #[operation(name = "deleteWorkbookSchema", kind = "mutation", response = WorkbookSchemaDeletedOutput, response_variant = "WorkbookSchemaDeleted")]
    DeleteWorkbookSchema { schema_id: WorkbookSchemaId },
    /// Return the current text of every document filed in a ticket's workbook when the ticket's workbook id is
    /// among the given ids; otherwise nothing.
    #[operation(name = "resolveTicketWorkbook", kind = "query", response = TicketWorkbookResolvedOutput, response_variant = "TicketWorkbookResolved")]
    ResolveTicketWorkbook {
        ticket_id: TicketId,
        workbook_ids: Vec<Uuid>,
    },
}

#[expect(
    clippy::disallowed_macros,
    reason = "Aves-generated protocol diagnostics use format!"
)]
mod responses {
    use super::{
        DocsResource, DocsResourceContents, DocumentId, DocumentSnapshot, FiledDocumentText, GalleryImage,
        TicketBundle, TicketDocument, WorkbookSchema, WorkbookSchemaId, WorkbookSchemaRevision, WorkbookSchemaTemplate,
    };
    use serde::{Deserialize, Serialize};

    /// Responses to documents requests.
    #[aves::bus_responses]
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub enum DocumentsResponse {
        DocsResourcesListed {
            resources: Vec<DocsResource>,
        },
        DocsResourceRead {
            contents: Option<DocsResourceContents>,
        },
        TicketBundleRetrieved {
            bundle: TicketBundle,
        },
        TicketDocumentRetrieved {
            document: TicketDocument,
        },
        TicketDocumentVersionsRead {
            version: DocumentSnapshot,
            compare_with: Option<DocumentSnapshot>,
        },
        TicketDocumentFiled {
            document_id: DocumentId,
            version: i64,
        },
        TicketGalleryImageAdded {
            entry: GalleryImage,
        },
        TicketGalleryImageRead {
            image: Vec<u8>,
            content: Option<String>,
            data: Option<GalleryImage>,
        },
        TicketGalleryImageOpened {
            png: Vec<u8>,
        },
        TicketGalleryImagesExported {
            paths: Vec<String>,
        },
        WorkbookSchemasListed {
            schemas: Vec<WorkbookSchema>,
        },
        WorkbookSchemaRetrieved {
            schema: WorkbookSchema,
            revisions: Vec<WorkbookSchemaRevision>,
        },
        WorkbookSchemaTemplatesListed {
            templates: Vec<WorkbookSchemaTemplate>,
        },
        WorkbookSchemaSaved {
            schema: WorkbookSchema,
        },
        WorkbookSchemaDeleted {
            schema_id: WorkbookSchemaId,
        },
        TicketWorkbookResolved {
            documents: Vec<FiledDocumentText>,
            gallery: Vec<GalleryImage>,
        },
    }
}

pub use responses::{
    DocsResourceReadOutput, DocsResourcesListedOutput, DocumentsResponse, TicketBundleRetrievedOutput,
    TicketDocumentFiledOutput, TicketDocumentRetrievedOutput, TicketDocumentVersionsReadOutput,
    TicketGalleryImageAddedOutput, TicketGalleryImageOpenedOutput, TicketGalleryImageReadOutput,
    TicketGalleryImagesExportedOutput, TicketWorkbookResolvedOutput, WorkbookSchemaDeletedOutput,
    WorkbookSchemaRetrievedOutput, WorkbookSchemaSavedOutput, WorkbookSchemaTemplatesListedOutput,
    WorkbookSchemasListedOutput,
};

/// Outbound bundle changes.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum DocumentsBroadcast {
    DocumentsChanged {
        ticket_id: TicketId,
    },
    /// The workbook schema catalog changed.
    WorkbookCatalogChanged,
}
