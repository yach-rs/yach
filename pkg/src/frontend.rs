//! Native GPUI application window.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;

use gpui::{AnyWindowHandle, App, Bounds, Pixels, WindowBounds, WindowOptions, px, size};
use gpui_kit::assets::Assets;

use crate::application_runtime::{DesktopAction, Tray, set_notifications};
use crate::application_ui::{UserInterfaceInputs, YachUserInterface};
use crate::backend::YachBackend;
use crate::utils::error::YachError;

/// Inputs needed to run Yach's native window lifecycle.
pub(crate) struct WindowRunOptions {
    pub(crate) app: Arc<YachBackend>,
    pub(crate) ui_inputs: UserInterfaceInputs,
    pub(crate) shutdown: watch::Receiver<bool>,
    pub(crate) actions: mpsc::Sender<DesktopAction>,
    pub(crate) requests: mpsc::Receiver<DesktopAction>,
    pub(crate) enabled: watch::Receiver<bool>,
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
        headless,
    } = options;
    let failure = Rc::new(RefCell::new(None));
    let result = Rc::clone(&failure);
    gpui_platform::application()
        .with_assets(Assets)
        .run(move |cx: &mut App| {
            let tray = match Tray::new(actions, *enabled.borrow()) {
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
            let mut desired = *enabled.borrow();
            let mut queued = None;

            loop {
                tokio::select! {
                    biased;
                    _ = shutdown.wait_for(|requested| *requested) => break,

                    changed = enabled.changed() => {
                        if changed.is_err() { break; }
                        tray.set_notifications(*enabled.borrow_and_update());
                        if saves.is_empty() { desired = *enabled.borrow(); }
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

                        Some(DesktopAction::Quit) | None => break,
                    }
                }
            }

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
