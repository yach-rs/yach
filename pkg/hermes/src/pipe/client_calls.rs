//! The client's end of the pipe's calls: sends each call to the selected host and settles
//! it with the host's reply.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aves::auth::{AuthSudoService, MachineIssuerId, PairingOwner};
use aves::bus::BusRpcContext;
use aves::machine::MachinePeerServices;
use corv::DiscussSessionId;
use hades::ticket::TicketId;
use tokio::sync::{broadcast, mpsc, oneshot};
use uuid::Uuid;

use crate::errors::{CallError, PipeError};

use super::client_feeds::{ConnectionPhase, Following, HostSelection, ProvenPipe};
use super::host_calls::ChatWorkspaceFiles;
use super::transport::{ApplicationFrame, PipeBridge};
use super::types::{
    Call, CallReply, CallRequest, CallResult, CallSuccess, FeedMessage, HostBinding, NotificationSignal,
};

const MAX_IN_FLIGHT: usize = 64;
const REPLY_WAIT: Duration = Duration::from_secs(30);

async fn dispatch_bound<F, Fut>(
    current: Option<HostBinding>,
    binding: &HostBinding,
    send: F,
) -> Result<CallSuccess, CallError>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<CallSuccess, CallError>>,
{
    if current.as_ref() != Some(binding) {
        return Err(CallError::StaleGeneration);
    }
    send().await
}

/// A pipe call awaiting its reply from the host it was sent to.
struct PendingCall {
    generation: u64,
    host: MachineIssuerId,
    reply: oneshot::Sender<Result<CallSuccess, CallError>>,
}

/// The client's end of the pipe to its selected and proven host.
#[derive(Clone)]
pub struct PipeClient {
    pub(super) state: HostSelection,
    pub(super) pipe: PipeBridge,
    pub(super) machine: MachinePeerServices,
    pub(super) pairing_owner: PairingOwner,
    pub(super) auth: Arc<dyn AuthSudoService>,
    /// This machine's own bus, which the following store is built over.
    pub(super) requests: BusRpcContext,
    pending: Arc<Mutex<HashMap<Uuid, PendingCall>>>,
    pub(super) active: Arc<Mutex<ProvenPipe>>,
    pub(super) following: Arc<Mutex<Option<Following>>>,
    pub(super) notifications: broadcast::Sender<(u64, NotificationSignal)>,
}

impl PipeClient {
    /// List the selected conversation's host-local workspace files.
    pub async fn list_chat_files(
        &self,
        session: DiscussSessionId,
        project_id: Option<String>,
        ticket_id: Option<TicketId>,
        stage: Option<u32>,
    ) -> Result<ChatWorkspaceFiles, CallError> {
        match self
            .request(Call::ListChatFiles {
                session,
                project_id,
                ticket_id,
                stage,
            })
            .await?
        {
            CallSuccess::ChatFiles { files } => Ok(files),
            _ => Err(CallError::Host),
        }
    }

    /// Construct a client using the existing machine pipe.
    pub fn new(
        state: HostSelection,
        pipe: PipeBridge,
        machine: MachinePeerServices,
        pairing_owner: PairingOwner,
        auth: Arc<dyn AuthSudoService>,
        requests: BusRpcContext,
    ) -> Self {
        Self {
            state,
            pipe,
            machine,
            pairing_owner,
            auth,
            requests,
            pending: Arc::default(),
            active: Arc::default(),
            following: Arc::default(),
            notifications: broadcast::channel(256).0,
        }
    }

    /// Install the single client-side pipe consumer: replies settle their calls and feed
    /// messages go to what the client follows.
    pub fn install_consumer(&self) -> Result<(), PipeError> {
        let (sender, mut receiver) = mpsc::channel(64);
        self.pipe.install_consumer(sender)?;
        let client = self.clone();
        tokio::spawn(async move {
            while let Some((host, frame)) = receiver.recv().await {
                match frame {
                    ApplicationFrame::Reply(reply) => client.receive_reply(&host, reply),
                    ApplicationFrame::Feed(FeedMessage::Refused {
                        subscription, refusal, ..
                    }) => client.refuse_followed(subscription, refusal),
                    ApplicationFrame::Feed(FeedMessage::Update {
                        generation,
                        subscription,
                        update,
                    }) => client.receive_followed(&host, generation, subscription, &update),
                    _ => {}
                }
            }
            client.connection_lost();
        });
        Ok(())
    }

    /// The selected host and its selection generation, while its proof stands.
    pub(super) fn proven(&self) -> Option<(u64, MachineIssuerId)> {
        let (generation, host, _) = self.active.lock().ok()?.clone()?;
        let snapshot = self.state.snapshot();
        let selected = snapshot
            .selected_host
            .is_some_and(|selected| selected.id == host);
        (selected && snapshot.generation == generation && snapshot.connection == ConnectionPhase::ConnectedProof)
            .then_some((generation, host))
    }

    /// Sends one pipe call to the proven host and waits for its reply. The caller names the
    /// session, ticket or run it acts on; an uncertain send is never retried.
    pub async fn request(&self, call: Call) -> Result<CallSuccess, CallError> {
        let (generation, host) = self.proven().ok_or(CallError::NotReady)?;
        self.request_on(generation, host, call).await
    }

    /// Captures the currently proven host for a later bound operation.
    pub fn proven_binding(&self) -> Option<HostBinding> {
        let (generation, host) = self.proven()?;
        Some(HostBinding { generation, host })
    }

    /// Sends only if the captured host and generation are still proven.
    pub async fn request_bound(&self, binding: &HostBinding, call: Call) -> Result<CallSuccess, CallError> {
        dispatch_bound(self.proven_binding(), binding, || {
            self.request_on(binding.generation, binding.host.clone(), call)
        })
        .await
    }

    async fn request_on(&self, generation: u64, host: MachineIssuerId, call: Call) -> Result<CallSuccess, CallError> {
        let correlation_id = Uuid::new_v4();
        let (reply, receiver) = oneshot::channel();
        {
            let mut pending = self.pending.lock().map_err(|_| CallError::NotReady)?;
            if pending.len() >= MAX_IN_FLIGHT {
                return Err(CallError::Capacity);
            }
            pending.insert(
                correlation_id,
                PendingCall {
                    generation,
                    host: host.clone(),
                    reply,
                },
            );
        }
        let forget = || {
            if let Ok(mut pending) = self.pending.lock() {
                pending.remove(&correlation_id);
            }
        };
        let request = CallRequest {
            correlation_id,
            generation,
            call,
        };
        if self
            .pipe
            .send_application(&host, ApplicationFrame::Call(request))
            .await
            .is_err()
        {
            forget();
            return Err(CallError::TransportUnavailable);
        }
        match tokio::time::timeout(REPLY_WAIT, receiver).await {
            Ok(Ok(outcome)) => outcome,
            Ok(Err(_)) => Err(CallError::StaleGeneration),
            Err(_) => {
                forget();
                Err(CallError::OutcomeUnknown)
            }
        }
    }

    /// Settles a call with its reply, once, and only while its host is still the proven one.
    fn receive_reply(&self, host: &MachineIssuerId, reply: CallReply) {
        let entry = {
            let Ok(mut pending) = self.pending.lock() else { return };
            let known = pending
                .get(&reply.correlation_id)
                .is_some_and(|entry| &entry.host == host && entry.generation == reply.generation);
            if !known {
                return;
            }
            pending.remove(&reply.correlation_id)
        };
        let Some(entry) = entry else { return };
        if self.proven() != Some((entry.generation, entry.host)) {
            return;
        }
        let result = match reply.result {
            CallResult::Success(value) => Ok(*value),
            CallResult::NotAuthorized => Err(CallError::NotAuthorized),
            CallResult::HostError => Err(CallError::Host),
        };
        let _ = entry.reply.send(result);
    }

    /// Releases every waiting call after the connection is lost; a sent call may have completed.
    pub(super) fn connection_lost(&self) {
        if let Ok(mut pending) = self.pending.lock() {
            for (_, entry) in pending.drain() {
                let _ = entry.reply.send(Err(CallError::OutcomeUnknown));
            }
        }
        if let Ok(mut active) = self.active.lock() {
            *active = None;
        }
    }

    /// Drops the calls waiting on any host but the one just proven.
    pub(super) fn keep_calls_of(&self, generation: u64, host: &MachineIssuerId) {
        if let Ok(mut pending) = self.pending.lock() {
            pending.retain(|_, entry| entry.generation == generation && &entry.host == host);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn host(key: &str) -> MachineIssuerId {
        key.parse().expect("valid machine key")
    }

    #[tokio::test]
    async fn bound_call_does_not_send_after_generation_or_proven_host_changes() {
        let first = host("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a");
        let second = host("3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c");
        let binding = HostBinding {
            generation: 1,
            host: first.clone(),
        };
        for current in [
            HostBinding {
                generation: 2,
                host: first,
            },
            HostBinding {
                generation: 1,
                host: second,
            },
        ] {
            let sent = Cell::new(false);
            let result = dispatch_bound(Some(current), &binding, || async {
                sent.set(true);
                Ok(CallSuccess::TurnSent)
            })
            .await;
            assert!(matches!(result, Err(CallError::StaleGeneration)));
            assert!(!sent.get());
        }
    }
}
