//! Drives GPUI views from the backend's bus broadcasts and the Discuss bridge's change ticks.

use gpui::{Context, Task};
use tokio::sync::broadcast::error::RecvError;

use hades::app::YachBackend;
use hades::utils::events::YachBroadcast;
use hermes::DiscussBridge;

pub(crate) enum BusUpdate {
    Event(Box<YachBroadcast>),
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
                Ok(event) => BusUpdate::Event(Box::new(event)),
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
            if view.update(cx, |view, cx| on_changed(view, cx)).is_err() {
                break;
            }
        }
    })
}
