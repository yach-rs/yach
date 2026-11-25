use std::path::PathBuf;

use aves::bus::BusRpcContext;
use tokio::sync::mpsc;

use super::messages::{DocumentsBroadcast, DocumentsRequest, DocumentsRequestPayload, DocumentsResponse};
use super::templates::templates;
use super::types::{DocumentsError, UnresolvedSessionClass};
use crate::ticket::TicketId;

/// Sequential owner of document requests.
#[derive(Clone)]
pub(super) struct DocumentsActor {
    pub(super) config_dir: PathBuf,
    broadcasts: mpsc::Sender<DocumentsBroadcast>,
    pub(super) context: Option<BusRpcContext>,
}

impl DocumentsActor {
    pub(super) fn new(config_dir: PathBuf, broadcasts: mpsc::Sender<DocumentsBroadcast>) -> Self {
        Self {
            config_dir,
            broadcasts,
            context: None,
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
            DocumentsRequestPayload::GetTicketBundle { ticket_id } => Ok(DocumentsResponse::TicketBundleRetrieved {
                bundle: self.get_ticket_bundle(ticket_id).await?,
            }),
            DocumentsRequestPayload::GetProjectBundleMatrix { .. } => Err(DocumentsError::ChannelReceive),
            DocumentsRequestPayload::ResolvedProjectBundleMatrix { tickets } => {
                Ok(DocumentsResponse::ProjectBundleMatrixRetrieved {
                    rows: self.get_project_bundle_matrix(tickets).await?,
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
            DocumentsRequestPayload::FileTicketDocument { .. } => {
                Err(DocumentsError::StageUnresolved(UnresolvedSessionClass::Unrecorded))
            }
            DocumentsRequestPayload::AttributedFiling { payload, attribution } => {
                let ticket_id = attribution.ticket_id.clone();
                let result = self.file_document(*payload, attribution).await;
                self.finish_filing(ticket_id, result).await
            }
            DocumentsRequestPayload::ListBundleSchemas {} => Ok(DocumentsResponse::BundleSchemasListed {
                schemas: self.list_schemas().await?,
            }),
            DocumentsRequestPayload::GetBundleSchema { schema_id } => {
                let (schema, revisions) = self.get_schema(schema_id).await?;
                Ok(DocumentsResponse::BundleSchemaRetrieved { schema, revisions })
            }
            DocumentsRequestPayload::ListBundleSchemaAttachments {} => {
                Ok(DocumentsResponse::BundleSchemaAttachmentsListed {
                    attachments: self.list_attachments().await?,
                })
            }
            DocumentsRequestPayload::CheckBundleSchemaEligibility { project_id } => {
                Ok(DocumentsResponse::BundleSchemaEligibilityChecked {
                    issues: self.check_eligibility(project_id).await?,
                })
            }
            DocumentsRequestPayload::ListBundleSchemaTemplates {} => {
                Ok(DocumentsResponse::BundleSchemaTemplatesListed { templates: templates() })
            }
            DocumentsRequestPayload::SaveBundleSchema { id, name, slots } => {
                let schema = self.save_schema(id, name, slots).await?;
                let _ = self
                    .broadcasts
                    .send(DocumentsBroadcast::BundleSchemaCatalogChanged)
                    .await;
                Ok(DocumentsResponse::BundleSchemaSaved { schema })
            }
            DocumentsRequestPayload::ApplyBundleSchemaToProject { project_id, schema_id } => {
                let attachment = self.apply_schema(project_id, schema_id).await?;
                let _ = self
                    .broadcasts
                    .send(DocumentsBroadcast::BundleSchemaCatalogChanged)
                    .await;
                Ok(DocumentsResponse::BundleSchemaApplied { attachment })
            }
            DocumentsRequestPayload::DetachBundleSchema { project_id } => {
                self.detach_schema(project_id).await?;
                let _ = self
                    .broadcasts
                    .send(DocumentsBroadcast::BundleSchemaCatalogChanged)
                    .await;
                Ok(DocumentsResponse::BundleSchemaDetached {})
            }
            DocumentsRequestPayload::SetBundleSchemaArchived { schema_id, archived } => {
                let schema = self.set_schema_archived(schema_id, archived).await?;
                let _ = self
                    .broadcasts
                    .send(DocumentsBroadcast::BundleSchemaCatalogChanged)
                    .await;
                Ok(DocumentsResponse::BundleSchemaArchiveChanged { schema })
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
