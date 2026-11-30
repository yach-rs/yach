use aves::auth::AuthProjection;
use aves::bus::BusRpcContext;
use aves::runtime::ServiceReader;
use corv::DiscussIdentityService;
use tokio::sync::mpsc;

use super::messages::{DocumentsRequest, DocumentsRequestPayload};
use super::types::{DocumentsError, FilingAttribution};
use crate::utils::session_attribution::{SessionBindingError, StageResolver, resolve_session_binding};

/// Attribute only after both the verified identity and its stage have resolved.
pub(super) async fn attribute_filing(
    payload: DocumentsRequestPayload,
    projection: AuthProjection,
    identity: &ServiceReader<dyn DiscussIdentityService>,
    stages: &impl StageResolver,
) -> Result<DocumentsRequestPayload, DocumentsError> {
    let binding = resolve_session_binding(projection, identity, stages)
        .await
        .map_err(|error| match error {
            SessionBindingError::IdentityUnavailable => DocumentsError::ChannelReceive,
            SessionBindingError::IdentityResolution(error) => DocumentsError::IdentityResolution(error),
            SessionBindingError::Unresolved(class) => DocumentsError::StageUnresolved(class),
            SessionBindingError::Resolver(error) => DocumentsError::from(error),
        })?;
    Ok(DocumentsRequestPayload::AttributedFiling {
        payload: Box::new(payload),
        attribution: FilingAttribution {
            ticket_id: binding.ticket_id,
            stage_number: binding.stage_number,
            session_id: binding.session_id.to_string(),
            provider: binding.agent_provider,
            agent: binding.agent_name,
        },
    })
}

/// Resolve public filings outside the sequential documents actor.
pub(super) async fn forward(
    mut incoming: mpsc::Receiver<(DocumentsRequest, AuthProjection)>,
    forwarded: mpsc::Sender<(DocumentsRequest, AuthProjection)>,
    actor: mpsc::Sender<DocumentsRequest>,
    identity: ServiceReader<dyn DiscussIdentityService>,
    context: BusRpcContext,
) {
    while let Some((request, projection)) = incoming.recv().await {
        let expected = match &request.payload {
            DocumentsRequestPayload::FileTicketDocument { .. }
            | DocumentsRequestPayload::AddTicketGalleryImage { .. }
            | DocumentsRequestPayload::ReadTicketGalleryImage { .. }
            | DocumentsRequestPayload::ExportTicketGalleryImage { .. }
            | DocumentsRequestPayload::ExportTicketGallery { .. } => true,
            DocumentsRequestPayload::AttributedFiling { .. }
            | DocumentsRequestPayload::OpenTicketGalleryImage { .. }
            | DocumentsRequestPayload::ListDocsResources { .. }
            | DocumentsRequestPayload::ReadDocsResource { .. }
            | DocumentsRequestPayload::GetTicketBundle { .. }
            | DocumentsRequestPayload::GetTicketDocument { .. }
            | DocumentsRequestPayload::ReadTicketDocumentVersions { .. }
            | DocumentsRequestPayload::ListWorkbookSchemas { .. }
            | DocumentsRequestPayload::GetWorkbookSchema { .. }
            | DocumentsRequestPayload::ListWorkbookSchemaTemplates { .. }
            | DocumentsRequestPayload::SaveWorkbookSchema { .. }
            | DocumentsRequestPayload::DeleteWorkbookSchema { .. }
            | DocumentsRequestPayload::ResolveTicketWorkbook { .. } => false,
        };
        if !expected {
            if let Err(error) = forwarded.send((request, projection)).await {
                let _ = error.0.0.reply_to.send(Err(DocumentsError::ChannelSend));
            }
            continue;
        }
        let identity = identity.clone();
        let context = context.clone();
        let actor = actor.clone();
        tokio::spawn(async move {
            let payload = match attribute_filing(request.payload, projection, &identity, &context).await {
                Ok(payload) => payload,
                Err(error) => {
                    let _ = request.reply_to.send(Err(error));
                    return;
                }
            };
            let request = DocumentsRequest {
                payload,
                reply_to: request.reply_to,
            };
            if let Err(error) = actor.send(request).await {
                let _ = error.0.reply_to.send(Err(DocumentsError::ChannelSend));
            }
        });
    }
}
