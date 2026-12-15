//! Native GPUI application window.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinSet;

use corv::{
    DiscussBroadcast, DiscussError, GetServerStatusInput, StartServerInput, StopServerInput,
    dispatch_get_server_status, dispatch_start_server, dispatch_stop_server,
};
use gpui::{
    AnyWindowHandle, App, AppContext as _, AsyncApp, Bounds, Entity, Global, Pixels, Task, WindowBounds, WindowOptions,
    px, size,
};
use gpui_kit::assets::Assets;

use hades::app::YachBackend;
use hades::utils::error::YachError;
use hades::utils::events::YachBroadcast;
use {
    crate::application::UserInterfaceInputs, crate::application::YachUserInterface, crate::application::open_target,
    crate::onboarding::LaunchRoot,
};
use {crate::settings::store::set_notifications, crate::settings::store::set_peer_connectivity_settings};
use {crate::utils::desktop_action::DesktopAction, crate::utils::desktop_action::MakeTray};

/// The started backend's handles the window needs, sent once startup finishes.
pub struct WindowServices {
    pub app: Arc<YachBackend>,
    pub ui_inputs: UserInterfaceInputs,
    pub enabled: watch::Receiver<bool>,
    pub peer_connectivity: watch::Receiver<bool>,
}

/// Inputs needed to run Yach's native window lifecycle.
pub struct WindowRunOptions {
    /// The backend's services, or the reason startup failed.
    pub ready: oneshot::Receiver<Result<WindowServices, String>>,
    pub shutdown: watch::Receiver<bool>,
    pub actions: mpsc::Sender<DesktopAction>,
    pub requests: mpsc::Receiver<DesktopAction>,
    pub headless: bool,
    /// Builds the desktop tray; the executable owns it.
    pub make_tray: MakeTray,
}

/// Opens Yach's initial native window on the first frame and runs the GPUI event loop; the splash shows
/// until the backend is ready. Returns whether a desktop action requested a restart.
pub fn run_yach_window(options: WindowRunOptions) -> Result<bool, YachError> {
    let WindowRunOptions {
        mut ready,
        mut shutdown,
        actions,
        mut requests,
        headless,
        make_tray,
    } = options;
    let failure = Rc::new(RefCell::new(None));
    let result = Rc::clone(&failure);
    let restart = Rc::new(Cell::new(false));
    let restart_requested = Rc::clone(&restart);
    gpui_platform::application()
        .with_assets(Assets)
        .run(move |cx: &mut App| {
            cx.set_global(DesktopActions(actions.clone()));
            #[cfg(feature = "profiler")]
            lag::start(cx);
            let launch = (!headless).then(|| open_launch_window(cx));

            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();

            cx.spawn(async move |cx| {
            let root = match launch {
                Some(launch) => match launch.await {
                    Ok(root) => Some(root),
                    Err(error) => {
                        *failure.borrow_mut() = Some(error);
                        cx.update(|cx| cx.quit());
                        return;
                    }
                },
                None => None,
            };
            // Until the backend is ready the splash shows; only Quit, Restart and Open are served.
            let mut startup_failed = false;
            let services = loop {
                tokio::select! {
                    biased;
                    _ = shutdown.wait_for(|requested| *requested) => {
                        cx.update(|cx| cx.quit());
                        return;
                    }
                    started = &mut ready, if !startup_failed => match started {
                        Ok(Ok(services)) => break services,
                        Ok(Err(reason)) => {
                            startup_failed = true;
                            match &root {
                                Some(root) => cx.update(|cx| root.update(cx, |root, cx| root.show_failure(reason, cx))),
                                None => {
                                    cx.update(|cx| cx.quit());
                                    return;
                                }
                            }
                        }
                        Err(_) => {
                            cx.update(|cx| cx.quit());
                            return;
                        }
                    },
                    request = requests.recv() => match request {
                        Some(DesktopAction::Open) => cx.update(|cx| {
                            if let Some(window) = cx.windows().first().copied() {
                                let _ = window.update(cx, |_, window, _| window.activate_window());
                            }
                        }),
                        Some(DesktopAction::Restart) => {
                            restart_requested.set(true);
                            cx.update(|cx| cx.quit());
                            return;
                        }
                        Some(DesktopAction::Quit) | None => {
                            cx.update(|cx| cx.quit());
                            return;
                        }
                        Some(_) => {}
                    },
                }
            };
            let WindowServices {
                app,
                ui_inputs,
                mut enabled,
                mut peer_connectivity,
            } = services;
            let tray = match make_tray(actions, *enabled.borrow(), *peer_connectivity.borrow()) {
                Ok(tray) => tray,
                Err(error) => {
                    *failure.borrow_mut() = Some(error);
                    cx.update(|cx| cx.quit());
                    return;
                }
            };
            if let Some(root) = &root {
                let shown = cx.update(|cx| {
                    let shell = YachUserInterface::new(ui_inputs.clone(), true, cx)?;
                    root.update(cx, |root, cx| root.show_shell(shell, cx));
                    Ok::<_, YachError>(())
                });
                if let Err(error) = shown {
                    *failure.borrow_mut() = Some(error);
                    cx.update(|cx| cx.quit());
                    return;
                }
            }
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
                        Some(DesktopAction::Open) => match show_window(ui_inputs.clone(), cx).await {
                            Ok(()) => {}
                            Err(error) => {
                                *failure.borrow_mut() = Some(error);
                                break;
                            }
                        },

                        Some(DesktopAction::OpenTarget(target)) => match show_window(ui_inputs.clone(), cx).await {
                            Ok(()) => cx.update(|cx| open_target(target, cx)),
                            Err(error) => {
                                *failure.borrow_mut() = Some(error);
                                break;
                            }
                        },

                        Some(DesktopAction::NewWindow) => {
                            let opened = cx.update(|cx| {
                                let bounds = Bounds::centered(None, size(px(800.0), px(600.0)), cx);
                                open_shell_window(ui_inputs.clone(), bounds, false, cx)
                            });
                            let result = match opened {
                                Ok(task) => task.await,
                                Err(error) => Err(error),
                            };
                            if let Err(error) = result {
                                tracing::error!(%error, "New window could not be opened");
                            }
                        }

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

                        Some(DesktopAction::Restart) => {
                            restart_requested.set(true);
                            break;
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
        None => Ok(restart.get()),
    }
}

struct DesktopActions(mpsc::Sender<DesktopAction>);

impl Global for DesktopActions {}

/// Queue an application command on the same path as the tray.
pub(crate) fn queue_desktop_action(action: DesktopAction, cx: &App) {
    if let Some(actions) = cx.try_global::<DesktopActions>()
        && let Err(error) = actions.0.try_send(action)
    {
        tracing::error!(%error, "Desktop action could not be queued");
    }
}

async fn show_window(inputs: UserInterfaceInputs, cx: &mut AsyncApp) -> Result<(), YachError> {
    let opened = cx.update(|cx| {
        if let Some(window) = cx.windows().first().copied() {
            window.update(cx, |_, window, _| window.activate_window())?;
            Ok::<_, YachError>(None)
        } else {
            let bounds = Bounds::centered(None, size(px(800.0), px(600.0)), cx);
            open_ui_window(inputs, bounds, cx).map(Some)
        }
    })?;
    if let Some(opened) = opened {
        opened.await?;
    }

    Ok(())
}

/// Opens the first window straight away with the launch splash as its Kit root.
fn open_launch_window(cx: &mut App) -> Task<Result<Entity<LaunchRoot>, YachError>> {
    crate::application::theme::boot(cx);
    let bounds = Bounds::centered(None, size(px(800.0), px(600.0)), cx);
    let root = cx.new(|_| LaunchRoot::new());
    let opening = gpui_kit::open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            app_id: Some(String::from(APP_ID)),
            ..Default::default()
        },
        cx,
        move |_, _| root,
    );
    cx.spawn(async move |_| Ok(opening.await?.1))
}

/// Window class the desktop matches to Yach's launcher entry; development builds get their own.
const APP_ID: &str = if cfg!(debug_assertions) {
    "me.yach.dev"
} else {
    "me.yach"
};

/// Opens Yach's shell in a new Kit-rooted window with the given bounds.
pub fn open_ui_window(
    inputs: UserInterfaceInputs,
    bounds: Bounds<Pixels>,
    cx: &mut App,
) -> Result<Task<Result<AnyWindowHandle, YachError>>, YachError> {
    open_shell_window(inputs, bounds, true, cx)
}

fn open_shell_window(
    inputs: UserInterfaceInputs,
    bounds: Bounds<Pixels>,
    restore_last_view: bool,
    cx: &mut App,
) -> Result<Task<Result<AnyWindowHandle, YachError>>, YachError> {
    let view = YachUserInterface::new(inputs, restore_last_view, cx)?;
    let opening = gpui_kit::open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            app_id: Some(String::from(APP_ID)),
            ..Default::default()
        },
        cx,
        move |_, _| view,
    );
    Ok(cx.spawn(async move |_| Ok(opening.await?.0)))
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

/// Dev-only lag tracking: every few seconds, logs where GPUI spent the foreground thread.
#[cfg(feature = "profiler")]
mod lag {
    use std::collections::HashMap;
    use std::thread;
    use std::time::Duration;

    use gpui::App;
    use gpui::profiler::journal::{ForegroundEvent, ForegroundJournalEntry};

    const INTERVAL: Duration = Duration::from_secs(5);
    const TOP_VIEWS: usize = 8;

    /// Spawns the reporting thread over the app's foreground journal.
    pub(super) fn start(cx: &App) {
        let mut collector = cx.foreground_journal().collector();
        thread::spawn(move || {
            loop {
                thread::sleep(INTERVAL);
                let drained = collector.collect_unseen();
                let (mut frames, mut draw, mut longest) = (0_u32, Duration::ZERO, Duration::ZERO);
                let mut views: HashMap<&'static str, (Duration, u32)> = HashMap::new();
                for entry in drained.entries {
                    match entry {
                        ForegroundJournalEntry::Event(ForegroundEvent::Draw(frame)) => {
                            let took = frame.draw_end.saturating_duration_since(frame.draw_start);
                            frames += 1;
                            draw += took;
                            longest = longest.max(took);
                        }
                        ForegroundJournalEntry::Event(ForegroundEvent::View(view)) => {
                            let slot = views.entry(view.name).or_default();
                            slot.0 += view.self_duration;
                            slot.1 += 1;
                        }
                        _ => {}
                    }
                }
                if frames == 0 {
                    continue;
                }
                tracing::info!(
                    target: "yach::lag",
                    frames,
                    draw_ms = draw.as_millis() as u64,
                    longest_ms = longest.as_millis() as u64,
                    lost = drained.lost,
                    "foreground draws in the last interval"
                );
                let mut ranked: Vec<_> = views.into_iter().collect();
                ranked.sort_by_key(|(_, (total, _))| std::cmp::Reverse(*total));
                for (view, (total, count)) in ranked.into_iter().take(TOP_VIEWS) {
                    tracing::info!(
                        target: "yach::lag",
                        view,
                        self_ms = total.as_millis() as u64,
                        renders = count,
                        "view render time"
                    );
                }
            }
        });
    }
}
