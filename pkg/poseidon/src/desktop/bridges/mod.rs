//! In-process bus subscriptions and Discuss stream ownership.

mod notifications;

use std::sync::Arc;

use tokio::runtime::Handle;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

use corv::{DebateStreamEvent, DiscussStreamEvent};

use hades::app::YachBackend;
use hades::utils::config::PluginSettings;
use hermes::plugins::PluginService;
use hermes::{DiscussBridge, Store};
use zeus::settings::NotificationRouteSettings;
use zeus::utils::desktop_action::DesktopAction;

use notifications::NotificationInputs;

pub(super) struct Bridges {
    discuss_bridge: DiscussBridge,
    plugins: PluginService,
    /// The one Hermes store, shared by the notifier and every window.
    store: Store,
    discuss_stream: JoinHandle<()>,
    debate_stream: JoinHandle<()>,
    notifications: JoinHandle<()>,
    shutdown: watch::Sender<bool>,
}

impl Bridges {
    pub(super) fn new(
        app: Arc<YachBackend>,
        executor: &Handle,
        notifications: NotificationWatches,
        plugins: watch::Receiver<PluginSettings>,
        discuss_stream: mpsc::Receiver<DiscussStreamEvent>,
        debate_stream: mpsc::Receiver<DebateStreamEvent>,
    ) -> Self {
        let connection = app.harness_connection();
        let broadcasts = connection.bus_broadcasts;
        let store = Store::start(
            connection.bus_requests.clone(),
            executor.clone(),
            app.subscribe_broadcasts(),
            Some(app.ticket_sudo_service()),
        );
        store.bind_debate_source(app.debate_sudo_service());
        let debate_stream = hermes::start_debate_feed(debate_stream, store.clone(), executor.clone());

        let requests = connection.bus_requests.clone();
        let discuss_bridge = DiscussBridge::new(Some(app.discuss_streaming_service()), Some(connection.bus_requests))
            .with_ticket_service(app.ticket_sudo_service())
            .with_project_service(app.project_sudo_service());
        let plugins = PluginService::start(
            discuss_bridge.clone(),
            store.clone(),
            requests,
            plugins,
            executor.clone(),
        );
        discuss_bridge.bind_plugins(plugins.clone());
        app.session_enqueue_handle()
            .bind(Arc::new(discuss_bridge.clone()));
        store.bind_recipient_source(
            Arc::new(discuss_bridge.clone()),
            discuss_bridge.subscribe_recipient_eligibility(),
        );
        let discuss_router = discuss_bridge.clone();
        let (shutdown, receiver) = watch::channel(false);
        let discuss_stream = executor.spawn(async move {
            discuss_router
                .start_discuss_bridge_until(discuss_stream, broadcasts, receiver)
                .await
        });

        let notifications = executor.spawn(notifications::start_notification_bridge(NotificationInputs {
            app,
            discuss: discuss_bridge.clone(),
            store: store.clone(),
            plugins: plugins.subscribe_notifications(),
            enabled: notifications.enabled,
            routes: notifications.routes,
            actions: notifications.actions,
        }));
        Self {
            discuss_bridge,
            plugins,
            store,
            discuss_stream,
            debate_stream,
            notifications,
            shutdown,
        }
    }

    pub(super) fn discuss(&self) -> DiscussBridge {
        self.discuss_bridge.clone()
    }

    pub(super) fn store(&self) -> Store {
        self.store.clone()
    }

    pub(super) async fn shutdown(self) {
        let _ = self.shutdown.send(true);
        self.plugins.stop().await;
        let _ = self.discuss_stream.await;
        // Backend construction retains sender clones, so stream closure is not a shutdown signal.
        self.debate_stream.abort();
        let _ = self.debate_stream.await;
        self.notifications.abort();
    }
}

/// The settings and window queue the desktop notifier follows.
pub(super) struct NotificationWatches {
    pub(super) enabled: watch::Receiver<bool>,
    pub(super) routes: watch::Receiver<NotificationRouteSettings>,
    pub(super) actions: Option<mpsc::Sender<DesktopAction>>,
}
