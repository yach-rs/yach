use aves::auth::AuthProjection;
use aves::bus::BusRpcContext;
use aves::runtime::ServiceReader;
use corv::{DiscussIdentityService, DiscussSessionId, ResolveSessionIdentityInput};
use tokio::sync::mpsc;

use super::messages::{DocumentsRequest, DocumentsRequestPayload};
use super::types::{DocumentsError, FilingAttribution, UnresolvedSessionClass};
use crate::ticket::{
    ListTicketsInput, ResolveSessionStageInput, SessionStageResolution, dispatch_list_tickets,
    dispatch_resolve_session_stage,
};

pub(super) fn reject_flow_node(is_flow_node: bool) -> Result<(), DocumentsError> {
    if is_flow_node {
        Err(DocumentsError::StageUnresolved(
            UnresolvedSessionClass::ReviewerFlowAgent,
        ))
    } else {
        Ok(())
    }
}

/// Resolves a verified session without depending on Ticket's implementation.
#[async_trait::async_trait]
pub(super) trait StageResolver: Send + Sync {
    async fn resolve_stage(&self, session_id: DiscussSessionId) -> Result<SessionStageResolution, DocumentsError>;
}

#[async_trait::async_trait]
impl StageResolver for BusRpcContext {
    async fn resolve_stage(&self, session_id: DiscussSessionId) -> Result<SessionStageResolution, DocumentsError> {
        Ok(
            dispatch_resolve_session_stage(self, ResolveSessionStageInput { session_id })
                .await
                .map_err(DocumentsError::from)?
                .resolution,
        )
    }
}

/// Attribute only after both the verified identity and its stage have resolved.
pub(super) async fn attribute_filing(
    payload: DocumentsRequestPayload,
    projection: AuthProjection,
    identity: &ServiceReader<dyn DiscussIdentityService>,
    stages: &impl StageResolver,
) -> Result<DocumentsRequestPayload, DocumentsError> {
    let service = identity.get().ok_or(DocumentsError::ChannelReceive)?;
    let resolved = service
        .resolve_session_identity(ResolveSessionIdentityInput {
            issuer: projection.issuer,
            subject: projection.sub,
        })
        .await
        .map_err(DocumentsError::IdentityResolution)?;
    reject_flow_node(resolved.node_execution_id.is_some())?;
    let session_id = resolved.discuss_session_id;
    let (ticket_id, stage_number) = match stages.resolve_stage(session_id).await? {
        SessionStageResolution::Resolved {
            ticket_id,
            stage_number,
        } => (ticket_id, stage_number),
        SessionStageResolution::Absent { class } => return Err(DocumentsError::StageUnresolved(class)),
    };
    Ok(DocumentsRequestPayload::AttributedFiling {
        payload: Box::new(payload),
        attribution: FilingAttribution {
            ticket_id,
            stage_number,
            session_id: session_id.to_string(),
            provider: resolved.agent_provider,
            agent: resolved.agent_name,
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
        if let DocumentsRequestPayload::GetProjectBundleMatrix { project_id } = &request.payload {
            let project_id = project_id.0.clone();
            let context = context.clone();
            let actor = actor.clone();
            tokio::spawn(async move {
                let tickets = match dispatch_list_tickets(
                    &context,
                    ListTicketsInput {
                        project_id: Some(project_id),
                    },
                )
                .await
                {
                    Ok(result) => result
                        .tickets
                        .into_iter()
                        .map(|ticket| (ticket.id, ticket.title))
                        .collect(),
                    Err(error) => {
                        let _ = request.reply_to.send(Err(DocumentsError::from(error)));
                        return;
                    }
                };
                let request = DocumentsRequest {
                    payload: DocumentsRequestPayload::ResolvedProjectBundleMatrix { tickets },
                    reply_to: request.reply_to,
                };
                if let Err(error) = actor.send(request).await {
                    let _ = error.0.reply_to.send(Err(DocumentsError::ChannelSend));
                }
            });
            continue;
        }
        let expected = match &request.payload {
            DocumentsRequestPayload::FileTicketDocument { .. } => true,
            DocumentsRequestPayload::AttributedFiling { .. }
            | DocumentsRequestPayload::GetTicketBundle { .. }
            | DocumentsRequestPayload::GetTicketDocument { .. }
            | DocumentsRequestPayload::ReadTicketDocumentVersions { .. }
            | DocumentsRequestPayload::GetProjectBundleMatrix { .. }
            | DocumentsRequestPayload::ResolvedProjectBundleMatrix { .. }
            | DocumentsRequestPayload::ListBundleSchemas { .. }
            | DocumentsRequestPayload::GetBundleSchema { .. }
            | DocumentsRequestPayload::ListBundleSchemaAttachments { .. }
            | DocumentsRequestPayload::CheckBundleSchemaEligibility { .. }
            | DocumentsRequestPayload::ListBundleSchemaTemplates { .. }
            | DocumentsRequestPayload::SaveBundleSchema { .. }
            | DocumentsRequestPayload::ApplyBundleSchemaToProject { .. }
            | DocumentsRequestPayload::DetachBundleSchema { .. }
            | DocumentsRequestPayload::SetBundleSchemaArchived { .. } => false,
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
