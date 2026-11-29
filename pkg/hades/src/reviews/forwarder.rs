use aves::auth::AuthProjection;
use aves::runtime::ServiceReader;
use corv::DiscussIdentityService;
use tokio::sync::mpsc;

use super::messages::{ReviewRequest, ReviewRequestPayload};
use super::types::{ReviewActor, ReviewBinding, ReviewError};
use crate::utils::session_attribution::{SessionBindingError, StageResolver, resolve_session_binding};

/// Resolve agent writes outside the sequential actor.
pub(super) async fn forward(
    mut incoming: mpsc::Receiver<(ReviewRequest, AuthProjection)>,
    forwarded: mpsc::Sender<(ReviewRequest, AuthProjection)>,
    actor: mpsc::Sender<ReviewRequest>,
    identity: ServiceReader<dyn DiscussIdentityService>,
    stages: impl StageResolver + Clone + 'static,
) {
    while let Some((request, projection)) = incoming.recv().await {
        let attributed = match &request.payload {
            ReviewRequestPayload::CreateReview { .. }
            | ReviewRequestPayload::UpdateReview { .. }
            | ReviewRequestPayload::AddFindings { .. }
            | ReviewRequestPayload::DecideFinding { .. }
            | ReviewRequestPayload::ReviseFinding { .. }
            | ReviewRequestPayload::LinkRemediationTask { .. }
            | ReviewRequestPayload::VerifyFixFinding { .. }
            | ReviewRequestPayload::AdoptFinding { .. }
            | ReviewRequestPayload::AdoptTask { .. }
            | ReviewRequestPayload::FinalizeReview { .. } => true,
            ReviewRequestPayload::ListReviews { .. }
            | ReviewRequestPayload::ListReviewSchemas
            | ReviewRequestPayload::SaveReviewSchema { .. }
            | ReviewRequestPayload::DeleteReviewSchema { .. }
            | ReviewRequestPayload::CreateReviewAsUser { .. }
            | ReviewRequestPayload::ReadReview { .. }
            | ReviewRequestPayload::DecideFindingAsUser { .. }
            | ReviewRequestPayload::FinalizeReviewAsUser { .. }
            | ReviewRequestPayload::AttributedWrite { .. } => false,
        };
        if !attributed {
            if let Err(error) = forwarded.send((request, projection)).await {
                let _ = error.0.0.reply_to.send(Err(ReviewError::ChannelSend));
            }
            continue;
        }
        let identity = identity.clone();
        let stages = stages.clone();
        let actor = actor.clone();
        tokio::spawn(async move {
            let binding = match resolve_session_binding(projection, &identity, &stages).await {
                Ok(binding) => binding,
                Err(error) => {
                    let error = match error {
                        SessionBindingError::IdentityUnavailable => ReviewError::ChannelReceive,
                        SessionBindingError::IdentityResolution(error) => ReviewError::IdentityResolution(error),
                        SessionBindingError::Unresolved(class) => ReviewError::SessionUnresolved(class),
                        SessionBindingError::Resolver(error) => ReviewError::from(error),
                    };
                    let _ = request.reply_to.send(Err(error));
                    return;
                }
            };
            let request = ReviewRequest {
                payload: ReviewRequestPayload::AttributedWrite {
                    payload: Box::new(request.payload),
                    binding: ReviewBinding {
                        ticket_id: binding.ticket_id,
                        stage_number: binding.stage_number,
                        actor: ReviewActor::Agent {
                            provider: binding.agent_provider,
                            name: binding.agent_name,
                            session_id: binding.session_id.to_string(),
                        },
                    },
                },
                reply_to: request.reply_to,
            };
            if let Err(error) = actor.send(request).await {
                let _ = error.0.reply_to.send(Err(ReviewError::ChannelSend));
            }
        });
    }
}
