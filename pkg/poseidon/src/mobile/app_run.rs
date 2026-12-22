//! Identity and graceful terminal cleanup for one phone application launch.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use hermes::{PipeClient, TerminalAppRun};

#[derive(Clone)]
pub(super) struct AppRun {
    identity: TerminalAppRun,
    client: Arc<Mutex<Option<PipeClient>>>,
}

impl AppRun {
    pub(super) fn new() -> Self {
        Self {
            identity: TerminalAppRun::new(),
            client: Arc::default(),
        }
    }

    pub(super) fn identity(&self) -> TerminalAppRun {
        self.identity.clone()
    }

    pub(super) fn set_client(&self, client: Option<PipeClient>) {
        if let Ok(mut slot) = self.client.lock() {
            *slot = client;
        }
    }

    /// Closing is best effort: an unreachable host must not block application exit.
    pub(super) async fn close(&self) {
        let client = self.client.lock().ok().and_then(|mut slot| slot.take());
        if let Some(client) = client {
            let _ = tokio::time::timeout(Duration::from_secs(2), client.close_terminal()).await;
        }
    }
}
