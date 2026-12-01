use std::path::PathBuf;

use aves::bus::BusRpcContext;
use aves::runtime::ServiceReader;
use tokio::sync::mpsc;

use super::messages::{DocumentsBroadcast, DocumentsRequest, DocumentsRequestPayload, DocumentsResponse};
use super::templates::templates;
use super::types::{DocumentsError, UnresolvedSessionClass};
use crate::ticket::{TicketId, TicketSudoService};

/// Sequential owner of document requests.
#[derive(Clone)]
pub(super) struct DocumentsActor {
    pub(super) config_dir: PathBuf,
    broadcasts: mpsc::Sender<DocumentsBroadcast>,
    pub(super) context: Option<BusRpcContext>,
    pub(super) ticket_service: Option<ServiceReader<dyn TicketSudoService>>,
}

impl DocumentsActor {
    pub(super) fn new(config_dir: PathBuf, broadcasts: mpsc::Sender<DocumentsBroadcast>) -> Self {
        Self {
            config_dir,
            broadcasts,
            context: None,
            ticket_service: None,
        }
    }

    pub(super) fn with_context(mut self, context: BusRpcContext) -> Self {
        self.context = Some(context);
        self
    }

    pub(super) async fn run(self, mut requests: mpsc::Receiver<DocumentsRequest>) {
        let (filings, mut filing_requests) = mpsc::channel::<DocumentsRequest>(64);
        let filing_actor = self.clone();
        tokio::spawn(async move {
            while let Some(request) = filing_requests.recv().await {
                let result = filing_actor.handle_message(request.payload).await;
                let _ = request.reply_to.send(result);
            }
        });
        while let Some(request) = requests.recv().await {
            if matches!(&request.payload, DocumentsRequestPayload::AttributedFiling { .. }) {
                if let Err(error) = filings.send(request).await {
                    let _ = error.0.reply_to.send(Err(DocumentsError::ChannelSend));
                }
                continue;
            }
            let result = self.handle_message(request.payload).await;
            let _ = request.reply_to.send(result);
        }
    }

    async fn handle_message(&self, payload: DocumentsRequestPayload) -> Result<DocumentsResponse, DocumentsError> {
        match payload {
            DocumentsRequestPayload::ListDocsResources {} => Ok(DocumentsResponse::DocsResourcesListed {
                resources: self.list_docs_resources(),
            }),
            DocumentsRequestPayload::ReadDocsResource { uri } => Ok(DocumentsResponse::DocsResourceRead {
                contents: self.read_docs_resource(&uri),
            }),
            DocumentsRequestPayload::GetTicketBundle { ticket_id } => Ok(DocumentsResponse::TicketBundleRetrieved {
                bundle: self.get_ticket_bundle(ticket_id).await?,
            }),
            DocumentsRequestPayload::OpenTicketGalleryImage { ticket_id, image_id } => {
                Ok(DocumentsResponse::TicketGalleryImageOpened {
                    png: self.gallery_png(&ticket_id, image_id).await?,
                })
            }
            DocumentsRequestPayload::GetTicketDocument { ticket_id, document_id } => {
                Ok(DocumentsResponse::TicketDocumentRetrieved {
                    document: self.get_ticket_document(ticket_id, document_id).await?,
                })
            }
            DocumentsRequestPayload::ReadTicketDocumentVersions {
                ticket_id,
                document_id,
                version,
                compare_with,
            } => {
                let (version, compare_with) = self
                    .read_ticket_document_versions(ticket_id, document_id, version, compare_with)
                    .await?;
                Ok(DocumentsResponse::TicketDocumentVersionsRead { version, compare_with })
            }
            DocumentsRequestPayload::FileTicketDocument { .. }
            | DocumentsRequestPayload::AddTicketGalleryImage { .. }
            | DocumentsRequestPayload::ReadTicketGalleryImage { .. }
            | DocumentsRequestPayload::ExportTicketGalleryImage { .. }
            | DocumentsRequestPayload::ExportTicketGallery { .. } => {
                Err(DocumentsError::StageUnresolved(UnresolvedSessionClass::Unrecorded))
            }
            DocumentsRequestPayload::AttributedFiling { payload, attribution } => {
                let ticket_id = attribution.ticket_id.clone();
                let result = match *payload {
                    DocumentsRequestPayload::AddTicketGalleryImage { path, label, caption } => self
                        .add_gallery_image(attribution, path, label, caption)
                        .await
                        .map(|entry| DocumentsResponse::TicketGalleryImageAdded { entry }),
                    DocumentsRequestPayload::ReadTicketGalleryImage { image_id } => {
                        return self
                            .read_gallery_image(attribution, image_id)
                            .await
                            .map(|image| DocumentsResponse::TicketGalleryImageRead {
                                image,
                                content: None,
                                data: None,
                            });
                    }
                    DocumentsRequestPayload::ExportTicketGalleryImage { image_id, path } => {
                        return self
                            .export_gallery(attribution, Some(image_id), path)
                            .await
                            .map(|paths| DocumentsResponse::TicketGalleryImagesExported { paths });
                    }
                    DocumentsRequestPayload::ExportTicketGallery { directory } => {
                        return self
                            .export_gallery(attribution, None, directory)
                            .await
                            .map(|paths| DocumentsResponse::TicketGalleryImagesExported { paths });
                    }
                    payload => self.file_document(payload, attribution).await,
                };
                self.finish_filing(ticket_id, result).await
            }
            DocumentsRequestPayload::ListWorkbookSchemas {} => Ok(DocumentsResponse::WorkbookSchemasListed {
                schemas: self.list_workbook_schemas().await?,
            }),
            DocumentsRequestPayload::GetWorkbookSchema { schema_id } => {
                let (schema, revisions) = self.get_workbook_schema(schema_id).await?;
                Ok(DocumentsResponse::WorkbookSchemaRetrieved { schema, revisions })
            }
            DocumentsRequestPayload::ListWorkbookSchemaTemplates {} => {
                Ok(DocumentsResponse::WorkbookSchemaTemplatesListed { templates: templates() })
            }
            DocumentsRequestPayload::SaveWorkbookSchema {
                id,
                name,
                entries,
                has_gallery,
            } => {
                let schema = self
                    .save_workbook_schema(id, name, entries, has_gallery)
                    .await?;
                let _ = self
                    .broadcasts
                    .send(DocumentsBroadcast::WorkbookCatalogChanged)
                    .await;
                Ok(DocumentsResponse::WorkbookSchemaSaved { schema })
            }
            DocumentsRequestPayload::DeleteWorkbookSchema { schema_id } => {
                self.delete_workbook_schema(schema_id).await?;
                let _ = self
                    .broadcasts
                    .send(DocumentsBroadcast::WorkbookCatalogChanged)
                    .await;
                Ok(DocumentsResponse::WorkbookSchemaDeleted { schema_id })
            }
            DocumentsRequestPayload::ResolveTicketWorkbook {
                ticket_id,
                workbook_ids,
            } => {
                let (documents, gallery) = self
                    .resolve_ticket_workbook(ticket_id, workbook_ids)
                    .await?;
                Ok(DocumentsResponse::TicketWorkbookResolved { documents, gallery })
            }
        }
    }

    pub(super) async fn finish_filing(
        &self,
        ticket_id: TicketId,
        result: Result<DocumentsResponse, DocumentsError>,
    ) -> Result<DocumentsResponse, DocumentsError> {
        let _ = self
            .broadcasts
            .send(DocumentsBroadcast::DocumentsChanged { ticket_id })
            .await;
        result
    }
}

#[cfg(test)]
mod tests;
