use aves::auth::AuthProjection;
use aves::runtime::ServiceReader;
use corv::{DiscussIdentityService, ResolveSessionIdentityInput};
use tokio::sync::mpsc;

use super::messages::{TaskRequest, TaskRequestPayload};
use super::types::{TaskCompleter, TaskError, TaskProgress};

/// Attributes completion requests before they enter the sequential actor mailbox.
pub(super) async fn forward(
    mut requests: mpsc::Receiver<(TaskRequest, AuthProjection)>,
    forwarded: mpsc::Sender<(TaskRequest, AuthProjection)>,
    actor: mpsc::Sender<TaskRequest>,
    identity: ServiceReader<dyn DiscussIdentityService>,
) {
    while let Some((request, projection)) = requests.recv().await {
        let TaskRequest { payload, reply_to } = request;
        if let TaskRequestPayload::SetTaskProgress {
            task_id,
            progress: TaskProgress::Completed,
            superseded_by,
        } = payload
        {
            let completer = if let Some(service) = identity.get() {
                service
                    .resolve_session_identity(ResolveSessionIdentityInput {
                        issuer: projection.issuer,
                        subject: projection.sub,
                        allow_provider_label: false,
                    })
                    .await
                    .ok()
                    .map(|resolved| TaskCompleter {
                        provider: resolved.agent_provider,
                        agent_name: resolved.agent_name,
                        session_id: resolved.discuss_session_id.to_string(),
                    })
            } else {
                None
            };
            let request = TaskRequest {
                payload: TaskRequestPayload::AttributedCompletion {
                    task_id,
                    superseded_by,
                    completer,
                },
                reply_to,
            };
            if let Err(error) = actor.send(request).await {
                let _ = error.0.reply_to.send(Err(TaskError::ChannelSend));
            }
        } else if let Err(error) = forwarded
            .send((TaskRequest { payload, reply_to }, projection))
            .await
        {
            let _ = error.0.0.reply_to.send(Err(TaskError::ChannelSend));
        }
    }
}
