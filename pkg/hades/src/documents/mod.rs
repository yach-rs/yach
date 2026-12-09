mod actor;
mod catalog;
mod domain;
mod embedded;
mod estimate;
mod filing;
mod gallery;
pub(crate) use gallery::CAPACITY as GALLERY_CAPACITY;
mod forwarder;
mod handle;
mod messages;
mod reads;
mod seam;
mod templates;
mod types;

pub(crate) use seam::{pin_ticket_bundle, purge_ticket_workbook};

pub use domain::DocumentsDomain;
pub use estimate::estimate_tokens;
pub use messages::{
    DeleteWorkbookSchemaInput, GetWorkbookSchemaInput, ListWorkbookSchemaTemplatesInput, ListWorkbookSchemasInput,
    ResolveTicketWorkbookInput, SaveWorkbookSchemaInput, dispatch_delete_workbook_schema, dispatch_get_workbook_schema,
    dispatch_list_workbook_schema_templates, dispatch_list_workbook_schemas, dispatch_resolve_ticket_workbook,
    dispatch_save_workbook_schema,
};
pub use messages::{DocumentsBroadcast, documents_operation_descriptors_with_root_error};
pub use messages::{GetTicketBundleInput, dispatch_get_ticket_bundle};
pub use messages::{
    GetTicketDocumentInput, ReadTicketDocumentVersionsInput, dispatch_get_ticket_document,
    dispatch_read_ticket_document_versions,
};
pub use messages::{
    TicketBundleRetrievedOutput, TicketDocumentRetrievedOutput, TicketDocumentVersionsReadOutput,
    WorkbookSchemaRetrievedOutput,
};
pub use types::{
    BundlePinState, DocumentSnapshot, DocumentSummary, FiledDocumentText, GalleryImage, TicketBundle, TicketDocument,
};
pub use types::{
    DocumentId, DocumentsError, StageWorkbook, UnresolvedSessionClass, WorkbookEntry, WorkbookSchema, WorkbookSchemaId,
    WorkbookSchemaTemplate,
};
/// Phase workbook access key for the gallery, outside the text entry kind namespace.
pub const GALLERY_ACCESS: &str = "$gallery";

pub use domain::DocumentsSudoService;
pub use messages::{OpenTicketGalleryImageInput, TicketGalleryImageOpenedOutput};
