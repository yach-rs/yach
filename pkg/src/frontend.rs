//! Native GPUI application window.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;

use corv::{
    DiscussBroadcast, DiscussError, GetServerStatusInput, StartServerInput, StopServerInput,
    dispatch_get_server_status, dispatch_start_server, dispatch_stop_server,
};
use gpui::{AnyWindowHandle, App, Bounds, Pixels, WindowBounds, WindowOptions, px, size};
use gpui_kit::assets::Assets;

use crate::application_runtime::{DesktopAction, Tray, set_notifications, set_peer_connectivity_settings};
use crate::application_ui::{UserInterfaceInputs, YachUserInterface};
use crate::backend::YachBackend;
use crate::utils::error::YachError;
use crate::utils::events::YachBroadcast;

/// Inputs needed to run Yach's native window lifecycle.
pub(crate) struct WindowRunOptions {
    pub(crate) app: Arc<YachBackend>,
    pub(crate) ui_inputs: UserInterfaceInputs,
    pub(crate) shutdown: watch::Receiver<bool>,
    pub(crate) actions: mpsc::Sender<DesktopAction>,
    pub(crate) requests: mpsc::Receiver<DesktopAction>,
    pub(crate) enabled: watch::Receiver<bool>,
    pub(crate) peer_connectivity: watch::Receiver<bool>,
    pub(crate) headless: bool,
}

/// Opens Yach's initial native window and runs the GPUI event loop.
pub(crate) fn run_yach_window(options: WindowRunOptions) -> Result<(), YachError> {
    let WindowRunOptions {
        app,
        ui_inputs,
        mut shutdown,
        actions,
        mut requests,
        mut enabled,
        mut peer_connectivity,
        headless,
    } = options;
    let failure = Rc::new(RefCell::new(None));
    let result = Rc::clone(&failure);
    gpui_platform::application()
        .with_assets(Assets)
        .run(move |cx: &mut App| {
            let tray = match Tray::new(actions, *enabled.borrow(), *peer_connectivity.borrow()) {
                Ok(tray) => tray,
                Err(error) => {
                    *failure.borrow_mut() = Some(error);
                    cx.quit();
                    return;
                }
            };

            if !headless && let Err(error) = show_window(ui_inputs.clone(), cx) {
                *failure.borrow_mut() = Some(error);
                cx.quit();
                return;
            }

            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();

            cx.spawn(async move |cx| {
            let mut saves = JoinSet::new();
            let mut peer_saves = JoinSet::new();
            let mut agents_saves = JoinSet::new();
            let mut desired = *enabled.borrow();
            let mut desired_peer = *peer_connectivity.borrow();
            let mut confirmed_agents = false;
            let mut agents_ready = false;
            let mut agent_updates_open = true;
            let mut queued = None;
            let (agent_tx, mut agent_rx) = mpsc::channel(8);
            let agent_tracker = tokio::spawn(track_agent_server(Arc::clone(&app), agent_tx));
            tray.set_peer_connectivity(desired_peer);
            tray.set_peer_connectivity_available(true);
            tray.set_agents_available(false);

            loop {
                tokio::select! {
                    biased;
                    _ = shutdown.wait_for(|requested| *requested) => break,

                    changed = enabled.changed() => {
                        if changed.is_err() { break; }
                        tray.set_notifications(*enabled.borrow_and_update());
                        if saves.is_empty() { desired = *enabled.borrow(); }
                    }

                    changed = peer_connectivity.changed() => {
                        if changed.is_err() { break; }
                        let checked = *peer_connectivity.borrow_and_update();
                        tray.set_peer_connectivity(checked);
                        if peer_saves.is_empty() { desired_peer = checked; }
                    }

                    saved = saves.join_next(), if !saves.is_empty() => {
                        match saved {
                            Some(Ok(Ok(()))) => {},
                            Some(Ok(Err(error))) => tracing::error!(%error, "Notification preference was not saved"),
                            Some(Err(error)) => tracing::error!(%error, "Notification preference task failed"),
                            None => {},
                        }
                        let persisted = *enabled.borrow();
                        tray.set_notifications(persisted);
                        if let Some(requested) = queued.take() && requested != persisted {
                            save_notifications(&app, requested, &mut saves);
                        } else {
                            desired = persisted;
                        }
                    }

                    saved = peer_saves.join_next(), if !peer_saves.is_empty() => {
                        match saved {
                            Some(Ok(Ok(()))) => {},
                            Some(Ok(Err(error))) => tracing::error!(%error, "Peer connectivity preference was not saved"),
                            Some(Err(error)) => tracing::error!(%error, "Peer connectivity task failed"),
                            None => {},
                        }
                        let persisted = *peer_connectivity.borrow();
                        tray.set_peer_connectivity(persisted);
                        tray.set_peer_connectivity_available(true);
                        desired_peer = persisted;
                    }

                    state = agent_rx.recv(), if agent_updates_open => match state {
                        Some(Some(running)) => {
                            confirmed_agents = running;
                            agents_ready = true;
                            tray.set_agents_available(agents_saves.is_empty());
                            tray.set_agents(running);
                        }
                        Some(None) => {
                            agents_ready = false;
                            tray.set_agents_available(false);
                        }
                        None => {
                            agent_updates_open = false;
                            agents_ready = false;
                            tray.set_agents_available(false);
                        }
                    },

                    saved = agents_saves.join_next(), if !agents_saves.is_empty() => {
                        match saved {
                            Some(Ok(Ok(running))) => {
                                confirmed_agents = running;
                                tray.set_agents_available(agents_ready);
                                tray.set_agents(running);
                            }
                            Some(Ok(Err(error))) => {
                                tracing::error!(%error, "Agents Connections service request failed");
                                tray.set_agents_available(agents_ready);
                                tray.set_agents(confirmed_agents);
                            }
                            Some(Err(error)) => {
                                tracing::error!(%error, "Agents Connections task failed");
                                tray.set_agents_available(agents_ready);
                                tray.set_agents(confirmed_agents);
                            }
                            None => {}
                        }
                    }

                    request = requests.recv() => match request {
                        Some(DesktopAction::Open) => match cx.update(|cx| show_window(ui_inputs.clone(), cx)) {
                            Ok(()) => {}
                            Err(error) => {
                                *failure.borrow_mut() = Some(error);
                                break;
                            }
                        },

                        Some(DesktopAction::ToggleNotifications) => {
                            desired = !desired;
                            if saves.is_empty() {
                                save_notifications(&app, desired, &mut saves);
                            } else {
                                queued = Some(desired);
                            }
                            tray.set_notifications(*enabled.borrow());
                        }

                        Some(DesktopAction::TogglePeerConnectivity) => {
                            if !peer_saves.is_empty() {
                                tray.set_peer_connectivity(desired_peer);
                                continue;
                            }
                            desired_peer = !desired_peer;
                            tray.set_peer_connectivity(desired_peer);
                            tray.set_peer_connectivity_available(false);
                            save_peer_connectivity(&app, desired_peer, &mut peer_saves);
                        }

                        Some(DesktopAction::ToggleDiscussServer) => {
                            if !agents_ready || !agents_saves.is_empty() {
                                tray.set_agents(confirmed_agents);
                                continue;
                            }
                            let requested = !confirmed_agents;
                            tray.set_agents(requested);
                            tray.set_agents_available(false);
                            save_agents(&app, requested, &mut agents_saves);
                        }

                        Some(DesktopAction::Quit) | None => break,
                    }
                }
            }

            saves.abort_all();
            agents_saves.abort_all();
            peer_saves.abort_all();
            agent_tracker.abort();

            cx.update(|cx| cx.quit());
        })
        .detach();
        });

    match result.take() {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

fn show_window(inputs: UserInterfaceInputs, cx: &mut App) -> Result<(), YachError> {
    if let Some(window) = cx.windows().first().copied() {
        window.update(cx, |_, window, _| window.activate_window())?;
    } else {
        let bounds = Bounds::centered(None, size(px(800.0), px(600.0)), cx);
        open_ui_window(inputs, bounds, cx)?;
    }

    Ok(())
}

/// Window class the desktop matches to Yach's launcher entry; development builds get their own.
const APP_ID: &str = if cfg!(debug_assertions) {
    "me.yach.dev"
} else {
    "me.yach"
};

/// Opens Yach's shell in a new Kit-rooted window with the given bounds.
pub(crate) fn open_ui_window(
    inputs: UserInterfaceInputs,
    bounds: Bounds<Pixels>,
    cx: &mut App,
) -> Result<AnyWindowHandle, YachError> {
    let view = YachUserInterface::new(inputs, cx)?;
    let (window, _) = gpui_kit::open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            app_id: Some(String::from(APP_ID)),
            ..Default::default()
        },
        cx,
        move |_, _| view,
    )?;
    Ok(window)
}

fn save_notifications(app: &Arc<YachBackend>, requested: bool, saves: &mut JoinSet<Result<(), YachError>>) {
    let app = Arc::clone(app);
    saves.spawn(async move {
        set_notifications(&app, requested).await?;
        Ok(())
    });
}

fn save_peer_connectivity(app: &Arc<YachBackend>, requested: bool, saves: &mut JoinSet<Result<(), YachError>>) {
    let app = Arc::clone(app);
    saves.spawn(async move {
        set_peer_connectivity_settings(&app, requested).await?;
        Ok(())
    });
}

fn save_agents(app: &Arc<YachBackend>, requested: bool, saves: &mut JoinSet<Result<bool, DiscussError>>) {
    let context = app.harness_connection().bus_requests;
    saves.spawn(async move {
        if requested {
            dispatch_start_server(&context, StartServerInput {}).await?;
        } else {
            dispatch_stop_server(&context, StopServerInput {}).await?;
        }
        Ok(requested)
    });
}

async fn track_agent_server(app: Arc<YachBackend>, updates: mpsc::Sender<Option<bool>>) {
    let mut broadcasts = app.subscribe_broadcasts();
    if let Err(error) = refresh_agent_server(&app, &updates).await {
        tracing::error!(%error, "Failed to query Agents Connections status");
    }
    loop {
        match broadcasts.recv().await {
            Ok(YachBroadcast::Discuss(DiscussBroadcast::ServerStarted)) => {
                if updates.send(Some(true)).await.is_err() {
                    break;
                }
            }
            Ok(YachBroadcast::Discuss(DiscussBroadcast::ServerStopped)) => {
                if updates.send(Some(false)).await.is_err() {
                    break;
                }
            }
            Ok(_) => {}
            Err(RecvError::Lagged(_)) => {
                if let Err(error) = refresh_agent_server(&app, &updates).await {
                    tracing::error!(%error, "Failed to resync Agents Connections status after broadcast lag");
                }
            }
            Err(RecvError::Closed) => break,
        }
    }
}

async fn refresh_agent_server(app: &YachBackend, updates: &mpsc::Sender<Option<bool>>) -> Result<(), DiscussError> {
    let result = dispatch_get_server_status(&app.harness_connection().bus_requests, GetServerStatusInput {}).await;
    match result {
        Ok(status) => {
            let _ = updates.send(Some(status.running)).await;
            Ok(())
        }
        Err(error) => {
            let _ = updates.send(None).await;
            Err(error)
        }
    }
}
