use std::sync::{Arc, RwLock};

use aves::bus::BusRpcContext;
use corv::{DiscussError, DiscussSessionId, NewSessionInput, send_new_session};

/// Current live and admission facts for a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionEligibility {
    /// Whether the session has a ready connection.
    pub ready: bool,
    /// Whether the session admits user turns.
    pub admitted: bool,
    /// Whether a turn is currently in progress.
    pub busy: bool,
}

impl SessionEligibility {
    /// Busy sessions remain eligible when ready and admitted.
    pub fn eligible(&self) -> bool {
        self.ready && self.admitted
    }
}

/// Reasons a session cannot accept a queued turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnqueueRefusal {
    /// The session is not connected and ready.
    NotReady,
    /// The session does not admit turns.
    NotAdmitted,
    /// The associated ticket is no longer active.
    TicketInactive,
    /// The session is controlled by its harness.
    HarnessDriven,
}

/// Result of attempting to queue a session turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnqueueOutcome {
    /// The queue accepted the turn; delivery is not guaranteed.
    Queued,
    /// The queue did not accept the turn.
    Refused(EnqueueRefusal),
}

/// Host-owned access to live-session eligibility and queue insertion.
#[async_trait::async_trait]
pub trait SessionEnqueue: Send + Sync {
    /// Reads current session eligibility without changing the queue.
    fn eligibility(&self, session: DiscussSessionId) -> SessionEligibility;

    /// Attempts to queue text for the specified session.
    async fn enqueue(&self, session: DiscussSessionId, text: String) -> EnqueueOutcome;

    /// Starts or reconnects a session through the host's bounded startup slots.
    async fn start_session(&self, bus: &BusRpcContext, input: NewSessionInput) -> Result<(), DiscussError> {
        let jwt = bus.jwt().map_err(DiscussError::from)?;
        let sender = bus.bus_sender().map_err(DiscussError::from)?;
        send_new_session(jwt, &sender, input)
            .await
            .map(|_| ())
            .map_err(DiscussError::from)
    }
}

/// Per-backend late-bound handle to the host's enqueue implementation.
#[derive(Clone, Default)]
pub struct SessionEnqueueHandle(Arc<RwLock<Option<Arc<dyn SessionEnqueue>>>>);

impl SessionEnqueueHandle {
    /// Binds the host implementation for all clones of this handle.
    pub fn bind(&self, enqueue: Arc<dyn SessionEnqueue>) {
        *self
            .0
            .write()
            .expect("session enqueue handle lock poisoned") = Some(enqueue);
    }

    /// Returns the bound implementation, or none before binding.
    pub fn get(&self) -> Option<Arc<dyn SessionEnqueue>> {
        self.0
            .read()
            .expect("session enqueue handle lock poisoned")
            .clone()
    }

    /// Starts or reconnects a session through Hermes when bound, falling back to a direct bus start.
    pub async fn start_session(&self, bus: &BusRpcContext, input: NewSessionInput) -> Result<(), DiscussError> {
        if let Some(enqueue) = self.get() {
            return enqueue.start_session(bus, input).await;
        }
        let jwt = bus.jwt().map_err(DiscussError::from)?;
        let sender = bus.bus_sender().map_err(DiscussError::from)?;
        send_new_session(jwt, &sender, input)
            .await
            .map(|_| ())
            .map_err(DiscussError::from)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use corv::DiscussSessionId;

    use super::{EnqueueOutcome, SessionEligibility, SessionEnqueue, SessionEnqueueHandle};

    struct Enqueue;

    #[async_trait::async_trait]
    impl SessionEnqueue for Enqueue {
        fn eligibility(&self, _session: DiscussSessionId) -> SessionEligibility {
            SessionEligibility {
                ready: true,
                admitted: true,
                busy: false,
            }
        }

        async fn enqueue(&self, _session: DiscussSessionId, _text: String) -> EnqueueOutcome {
            EnqueueOutcome::Queued
        }
    }

    #[test]
    fn eligibility_requires_ready_and_admitted_regardless_of_busy() {
        for (ready, admitted, busy, expected) in [
            (false, false, false, false),
            (false, false, true, false),
            (false, true, false, false),
            (false, true, true, false),
            (true, false, false, false),
            (true, false, true, false),
            (true, true, false, true),
            (true, true, true, true),
        ] {
            assert_eq!(SessionEligibility { ready, admitted, busy }.eligible(), expected);
        }
    }

    #[test]
    fn binding_is_visible_through_cloned_handle() {
        let handle = SessionEnqueueHandle::default();
        let clone = handle.clone();
        assert!(handle.get().is_none());
        let enqueue: Arc<dyn SessionEnqueue> = Arc::new(Enqueue);
        clone.bind(enqueue.clone());
        assert!(Arc::ptr_eq(&handle.get().unwrap(), &enqueue));
    }
}
