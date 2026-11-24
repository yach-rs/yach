use tokio::sync::{broadcast, mpsc};

use crate::gate::GateBroadcast;
use crate::utils::events::YachBroadcast;

use super::completion::SequenceEvent;

/// Forward Gate's outbound decisions without calling back into Gate or Ticket.
pub(super) async fn listen(mut broadcasts: broadcast::Receiver<YachBroadcast>, sender: mpsc::Sender<SequenceEvent>) {
    loop {
        match broadcasts.recv().await {
            Ok(YachBroadcast::Gate(GateBroadcast::DecisionRecorded {
                ticket_id,
                stage_number,
                ..
            }))
            | Ok(YachBroadcast::Gate(GateBroadcast::VoteRecorded {
                ticket_id,
                stage_number,
                ..
            }))
            | Ok(YachBroadcast::Gate(GateBroadcast::EvaluationChanged {
                ticket_id,
                stage_number,
                ..
            })) => {
                if sender
                    .send(SequenceEvent::Decision {
                        ticket_id,
                        stage_number,
                    })
                    .await
                    .is_err()
                {
                    break;
                }
            }
            Ok(_) => {}
            Err(broadcast::error::RecvError::Lagged(skipped)) => {
                tracing::warn!(skipped, "Ticket decision listener lagged; reconciling durable history");
                if sender.send(SequenceEvent::Reconcile).await.is_err() {
                    break;
                }
            }
            Err(broadcast::error::RecvError::Closed) => break,
        }
    }
}
