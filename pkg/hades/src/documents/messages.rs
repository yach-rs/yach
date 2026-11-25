use aves::bus::BusRpcContext;
use kea::KnowledgeContentType;
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

use super::domain::DocumentsDomain;
use super::types::{
    BundleMatrixRow, BundleSchema, BundleSchemaAttachment, BundleSchemaId, BundleSchemaIssue, BundleSchemaRevision,
    BundleSchemaTemplate, BundleSlot, DocumentId, DocumentSnapshot, DocumentsError, FilingAttribution, TicketBundle,
    TicketDocument,
};
use crate::ticket::{ProjectId, TicketId};

/// Documents actor request routed over the application bus.
pub struct DocumentsRequest {
    pub payload: DocumentsRequestPayload,
    pub reply_to: oneshot::Sender<Result<DocumentsResponse, DocumentsError>>,
}

/// Bundle schema catalog operations.
#[aves::bus_requests(marker = DocumentsDomain, context = BusRpcContext, root_error = DocumentsError, domain_error = DocumentsError)]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum DocumentsRequestPayload {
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
    /// Read the project matrix over its non-archived tickets.
    #[operation(name = "getProjectBundleMatrix", kind = "query", response = ProjectBundleMatrixRetrievedOutput, response_variant = "ProjectBundleMatrixRetrieved")]
    GetProjectBundleMatrix { project_id: ProjectId },
    #[serde(skip)]
    ResolvedProjectBundleMatrix { tickets: Vec<(TicketId, String)> },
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
    #[serde(skip)]
    AttributedFiling {
        payload: Box<DocumentsRequestPayload>,
        attribution: FilingAttribution,
    },
    /// List schema heads.
    #[operation(name = "listBundleSchemas", kind = "query", response = BundleSchemasListedOutput, response_variant = "BundleSchemasListed")]
    ListBundleSchemas {},
    /// Read a schema and its immutable revisions.
    #[operation(name = "getBundleSchema", kind = "query", response = BundleSchemaRetrievedOutput, response_variant = "BundleSchemaRetrieved")]
    GetBundleSchema { schema_id: BundleSchemaId },
    /// List current project attachments.
    #[operation(name = "listBundleSchemaAttachments", kind = "query", response = BundleSchemaAttachmentsListedOutput, response_variant = "BundleSchemaAttachmentsListed")]
    ListBundleSchemaAttachments {},
    /// Report informational attachment issues.
    #[operation(name = "checkBundleSchemaEligibility", kind = "query", response = BundleSchemaEligibilityCheckedOutput, response_variant = "BundleSchemaEligibilityChecked")]
    CheckBundleSchemaEligibility { project_id: ProjectId },
    /// List built-in starting points.
    #[operation(name = "listBundleSchemaTemplates", kind = "query", response = BundleSchemaTemplatesListedOutput, response_variant = "BundleSchemaTemplatesListed")]
    ListBundleSchemaTemplates {},
    /// Create or revise a schema.
    #[privileged(reason = "Only the user may edit bundle schemas")]
    #[serde(skip)]
    #[operation(name = "saveBundleSchema", kind = "mutation", response = BundleSchemaSavedOutput, response_variant = "BundleSchemaSaved")]
    SaveBundleSchema {
        id: Option<BundleSchemaId>,
        name: String,
        slots: Vec<BundleSlot>,
    },
    /// Select the schema for new tickets in a project.
    #[privileged(reason = "Only the user may change project bundle schemas")]
    #[serde(skip)]
    #[operation(name = "applyBundleSchemaToProject", kind = "mutation", response = BundleSchemaAppliedOutput, response_variant = "BundleSchemaApplied")]
    ApplyBundleSchemaToProject {
        project_id: ProjectId,
        schema_id: BundleSchemaId,
    },
    /// Remove a project's selection.
    #[privileged(reason = "Only the user may change project bundle schemas")]
    #[serde(skip)]
    #[operation(name = "detachBundleSchema", kind = "mutation", response = BundleSchemaDetachedOutput, response_variant = "BundleSchemaDetached")]
    DetachBundleSchema { project_id: ProjectId },
    /// Archive or restore a schema.
    #[privileged(reason = "Only the user may archive bundle schemas")]
    #[serde(skip)]
    #[operation(name = "setBundleSchemaArchived", kind = "mutation", response = BundleSchemaArchiveChangedOutput, response_variant = "BundleSchemaArchiveChanged")]
    SetBundleSchemaArchived { schema_id: BundleSchemaId, archived: bool },
}

#[expect(
    clippy::disallowed_macros,
    reason = "Aves-generated protocol diagnostics use format!"
)]
mod responses {
    use super::{
        BundleMatrixRow, BundleSchema, BundleSchemaAttachment, BundleSchemaIssue, BundleSchemaRevision,
        BundleSchemaTemplate, DocumentId, DocumentSnapshot, TicketBundle, TicketDocument,
    };
    use serde::{Deserialize, Serialize};

    /// Responses to documents requests.
    #[aves::bus_responses]
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub enum DocumentsResponse {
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
        ProjectBundleMatrixRetrieved {
            rows: Vec<BundleMatrixRow>,
        },
        TicketDocumentFiled {
            document_id: DocumentId,
            version: i64,
        },
        BundleSchemasListed {
            schemas: Vec<BundleSchema>,
        },
        BundleSchemaRetrieved {
            schema: BundleSchema,
            revisions: Vec<BundleSchemaRevision>,
        },
        BundleSchemaAttachmentsListed {
            attachments: Vec<BundleSchemaAttachment>,
        },
        BundleSchemaEligibilityChecked {
            issues: Vec<BundleSchemaIssue>,
        },
        BundleSchemaTemplatesListed {
            templates: Vec<BundleSchemaTemplate>,
        },
        BundleSchemaSaved {
            schema: BundleSchema,
        },
        BundleSchemaApplied {
            attachment: BundleSchemaAttachment,
        },
        BundleSchemaDetached {},
        BundleSchemaArchiveChanged {
            schema: BundleSchema,
        },
    }
}

pub use responses::{
    BundleSchemaAppliedOutput, BundleSchemaArchiveChangedOutput, BundleSchemaAttachmentsListedOutput,
    BundleSchemaDetachedOutput, BundleSchemaEligibilityCheckedOutput, BundleSchemaRetrievedOutput,
    BundleSchemaSavedOutput, BundleSchemaTemplatesListedOutput, BundleSchemasListedOutput, DocumentsResponse,
    ProjectBundleMatrixRetrievedOutput, TicketBundleRetrievedOutput, TicketDocumentFiledOutput,
    TicketDocumentRetrievedOutput, TicketDocumentVersionsReadOutput,
};

/// Outbound bundle changes.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum DocumentsBroadcast {
    DocumentsChanged {
        ticket_id: TicketId,
    },
    /// Bundle schema catalog or attachment changed.
    BundleSchemaCatalogChanged,
}
