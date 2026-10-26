//! In-process bus subscriptions and Discuss stream ownership.

mod discuss;
mod errors;
mod notifications;

pub use discuss::DiscussBridge;
pub use errors::BridgeError;

use std::sync::Arc;

use gpui::{Context, Task};
use tokio::runtime::Runtime;
use tokio::sync::{broadcast::error::RecvError, mpsc, watch};
use tokio::task::JoinHandle;

use corv::DiscussStreamEvent;

use crate::backend::YachBackend;

pub(super) struct Bridges {
    discuss_bridge: DiscussBridge,
    discuss_stream: JoinHandle<()>,
    notifications: JoinHandle<()>,
}

impl Bridges {
    pub(super) fn new(
        app: Arc<YachBackend>,
        executor: &Runtime,
        notifications_enabled: watch::Receiver<bool>,
        discuss_stream: mpsc::Receiver<DiscussStreamEvent>,
    ) -> Self {
        let broadcasts = app.harness_connection().bus_broadcasts;

        let discuss_bridge = DiscussBridge::new(Some(app.discuss_streaming_service()));
        let discuss_router = discuss_bridge.clone();
        let discuss_stream = executor.spawn(async move {
            discuss_router
                .start_discuss_bridge(discuss_stream, broadcasts)
                .await
        });

        let notifications = executor.spawn(notifications::start_notification_bridge(app, notifications_enabled));
        Self {
            discuss_bridge,
            discuss_stream,
            notifications,
        }
    }

    pub(super) fn discuss(&self) -> DiscussBridge {
        self.discuss_bridge.clone()
    }

    pub(super) fn shutdown(self) {
        self.discuss_stream.abort();
        self.notifications.abort();
    }
}

pub(super) fn watch_bus<View: 'static>(app: &YachBackend, cx: &mut Context<View>) -> Task<()> {
    let mut broadcasts = app.subscribe_broadcasts();
    cx.spawn(async move |view, cx| {
        while let Ok(_) | Err(RecvError::Lagged(_)) = broadcasts.recv().await {
            if view.update(cx, |_, cx| cx.notify()).is_err() {
                break;
            }
        }
    })
}
