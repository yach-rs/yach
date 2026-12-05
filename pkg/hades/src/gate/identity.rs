use aves::auth::AuthProjection;
use aves::runtime::ServiceReader;
use corv::{DiscussIdentityService, ResolveSessionIdentityInput};
use tokio::sync::mpsc;

use super::messages::{GateRequest, GateRequestPayload};
use super::types::{GateError, VoteAttribution};

/// Route public votes through identity resolution without blocking other requests.
pub(super) async fn forward(
    mut requests: mpsc::Receiver<(GateRequest, AuthProjection)>,
    forwarded: mpsc::Sender<(GateRequest, AuthProjection)>,
    actor: mpsc::Sender<GateRequest>,
    identity: ServiceReader<dyn DiscussIdentityService>,
) {
    while let Some((request, projection)) = requests.recv().await {
        let GateRequest { payload, reply_to } = request;
        match payload {
            GateRequestPayload::CastAgentVote {
                ticket_id,
                stage_number,
                execution_id,
                decision,
                reason,
            } => {
                let identity = identity.clone();
                let actor = actor.clone();
                tokio::spawn(async move {
                    let resolved = match identity.get() {
                        Some(service) => match service
                            .resolve_session_identity(ResolveSessionIdentityInput {
                                issuer: projection.issuer,
                                subject: projection.sub,
                                allow_provider_label: false,
                            })
                            .await
                        {
                            Ok(resolved) => resolved,
                            Err(error) => {
                                let _ = reply_to.send(Err(GateError::IdentityResolution(error)));
                                return;
                            }
                        },
                        None => {
                            let _ = reply_to.send(Err(GateError::IdentityServiceUnavailable));
                            return;
                        }
                    };
                    let request = GateRequest {
                        payload: GateRequestPayload::AttributedAgentVote {
                            ticket_id,
                            stage_number,
                            execution_id,
                            decision,
                            reason,
                            attribution: VoteAttribution {
                                discuss_session_id: resolved.discuss_session_id.to_string(),
                                agent_provider: resolved.agent_provider,
                                agent_name: resolved.agent_name,
                                node_execution_id: resolved.node_execution_id.map(|id| id.to_string()),
                            },
                        },
                        reply_to,
                    };
                    if let Err(error) = actor.send(request).await {
                        let _ = error.0.reply_to.send(Err(GateError::ChannelSend));
                    }
                });
            }
            payload => {
                let request = GateRequest { payload, reply_to };
                if let Err(error) = forwarded.send((request, projection)).await {
                    let _ = error.0.0.reply_to.send(Err(GateError::ChannelSend));
                }
            }
        }
    }
}
