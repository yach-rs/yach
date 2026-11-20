//! In-process bus subscriptions and Discuss stream ownership.

mod discuss;
mod errors;
mod notifications;

pub use discuss::DiscussBridge;
pub(crate) use discuss::{SessionPhase, SessionSnapshot};
pub use errors::BridgeError;

use std::sync::Arc;

use gpui::{Context, Task};
use tokio::runtime::Runtime;
use tokio::sync::{broadcast::error::RecvError, mpsc, watch};
use tokio::task::JoinHandle;

use corv::DiscussStreamEvent;

use crate::backend::YachBackend;
use crate::utils::events::YachBroadcast;

pub(super) struct Bridges {
    discuss_bridge: DiscussBridge,
    discuss_stream: JoinHandle<()>,
    notifications: JoinHandle<()>,
    shutdown: watch::Sender<bool>,
}

impl Bridges {
    pub(super) fn new(
        app: Arc<YachBackend>,
        executor: &Runtime,
        notifications_enabled: watch::Receiver<bool>,
        discuss_stream: mpsc::Receiver<DiscussStreamEvent>,
    ) -> Self {
        let connection = app.harness_connection();
        let broadcasts = connection.bus_broadcasts;

        let discuss_bridge = DiscussBridge::new(Some(app.discuss_streaming_service()), Some(connection.bus_requests))
            .with_ticket_service(app.ticket_sudo_service());
        let discuss_router = discuss_bridge.clone();
        let (shutdown, receiver) = watch::channel(false);
        let discuss_stream = executor.spawn(async move {
            discuss_router
                .start_discuss_bridge_until(discuss_stream, broadcasts, receiver)
                .await
        });

        let notifications = executor.spawn(notifications::start_notification_bridge(app, notifications_enabled));
        Self {
            discuss_bridge,
            discuss_stream,
            notifications,
            shutdown,
        }
    }

    pub(super) fn discuss(&self) -> DiscussBridge {
        self.discuss_bridge.clone()
    }

    pub(super) async fn shutdown(self) {
        let _ = self.shutdown.send(true);
        let _ = self.discuss_stream.await;
        self.notifications.abort();
    }
}

pub(crate) enum BusUpdate {
    Event(Box<YachBroadcast>),
    Lagged(u64),
    Closed,
}

pub(crate) fn watch_bus<View: 'static>(
    app: &YachBackend,
    cx: &mut Context<View>,
    on_event: impl Fn(&mut View, BusUpdate) + 'static,
) -> Task<()> {
    let mut broadcasts = app.subscribe_broadcasts();
    cx.spawn(async move |view, cx| {
        loop {
            let event = match broadcasts.recv().await {
                Ok(event) => BusUpdate::Event(Box::new(event)),
                Err(RecvError::Lagged(count)) => BusUpdate::Lagged(count),
                Err(RecvError::Closed) => {
                    let _ = view.update(cx, |view, cx| {
                        on_event(view, BusUpdate::Closed);
                        cx.notify();
                    });
                    break;
                }
            };
            if view
                .update(cx, |view, cx| {
                    on_event(view, event);
                    cx.notify();
                })
                .is_err()
            {
                break;
            }
        }
    })
}
