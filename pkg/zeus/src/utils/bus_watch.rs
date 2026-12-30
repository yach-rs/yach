//! Drives GPUI views from backend and cache changes.

use std::sync::Arc;
#[cfg(feature = "profiler")]
use std::time::{Duration, Instant};

use gpui::{Context, Task};
use tokio::sync::broadcast::error::RecvError;

use hades::app::YachBackend;
use hades::utils::acp_registry::{Registry, watch_registry};
use hermes::DiscussBridge;

/// Redraws a retained harness surface when the ACP registry cache changes.
pub(crate) fn follow_acp_registry<V: 'static>(
    cx: &mut Context<V>,
    mut apply: impl FnMut(&mut V, Arc<Registry>) + Send + 'static,
) -> Task<()> {
    let mut revisions = watch_registry();
    cx.spawn(async move |weak, cx| {
        loop {
            let registry = revisions.borrow_and_update().clone();
            if let Some(registry) = registry
                && weak
                    .update(cx, |view, cx| {
                        apply(view, registry);
                        cx.notify();
                    })
                    .is_err()
            {
                break;
            }
            if revisions.changed().await.is_err() {
                break;
            }
        }
    })
}

/// What the shell reports about the broadcast stream itself; the store follows the broadcasts.
pub(crate) enum BusUpdate {
    Lagged(u64),
    Closed,
}

pub(crate) fn watch_bus<View: 'static>(
    app: &YachBackend,
    cx: &mut Context<View>,
    on_event: impl Fn(&mut View, BusUpdate, &mut Context<View>) + 'static,
) -> Task<()> {
    let mut broadcasts = app.subscribe_broadcasts();
    cx.spawn(async move |view, cx| {
        loop {
            let event = match broadcasts.recv().await {
                Ok(_) => continue,
                Err(RecvError::Lagged(count)) => BusUpdate::Lagged(count),
                Err(RecvError::Closed) => {
                    let _ = view.update(cx, |view, cx| {
                        on_event(view, BusUpdate::Closed, cx);
                    });
                    break;
                }
            };
            if view
                .update(cx, |view, cx| {
                    on_event(view, event, cx);
                })
                .is_err()
            {
                break;
            }
        }
    })
}

/// Re-renders the view on every retained bridge-state change.
pub(crate) fn watch_bridge<View: 'static>(bridge: &DiscussBridge, cx: &mut Context<View>) -> Task<()> {
    watch_bridge_with(bridge, cx, |_, cx| cx.notify())
}

/// Runs a foreground projection callback for each retained bridge-state change. The callback
/// notifies only when its view changed, so streamed chunks do not redraw unrelated views.
pub(crate) fn watch_bridge_with<View: 'static>(
    bridge: &DiscussBridge,
    cx: &mut Context<View>,
    mut on_changed: impl FnMut(&mut View, &mut Context<View>) + Send + 'static,
) -> Task<()> {
    let mut changed = bridge.subscribe_changes();
    cx.spawn(async move |view, cx| {
        while changed.changed().await.is_ok() {
            #[cfg(feature = "profiler")]
            let started = Instant::now();
            if view.update(cx, |view, cx| on_changed(view, cx)).is_err() {
                break;
            }
            // Every follower shares this spawn site, so the lag journal cannot name the slow one.
            #[cfg(feature = "profiler")]
            if started.elapsed() >= Duration::from_millis(100) {
                tracing::info!(
                    target: "yach::lag",
                    view = std::any::type_name::<View>(),
                    ms = started.elapsed().as_millis(),
                    "slow chat-state follower"
                );
            }
        }
    })
}
