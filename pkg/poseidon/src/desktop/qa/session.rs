//! The QA session process: Yach's runtime and UI in GPUI's headless app context.

use std::fs::{self, Permissions};
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::Duration;

use anyhow::Error as AnyError;
use futures_util::FutureExt;
use gpui::{
    AnyWindowHandle, Bounds, HeadlessAppContext, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, PlatformInput, Point, Size, point, px, size,
};
use gpui_kit::assets::Assets;
use gpui_platform::{current_headless_renderer, current_platform};
use log::{LevelFilter, set_max_level};

use zeus::app::open_ui_window;

use super::super::LaunchKind;
use super::super::LoggingConfig;
use super::super::application::{YachApplication, run_application};
use hades::utils::error::YachError;

use super::client::SessionPaths;
use super::profiles::Profile;
use super::protocol::{Reply, Request};
use hades::utils::error::QaError;

/// Simulated time each input step advances; exceeds the longest UI transition (450 ms).
const INPUT_SETTLE: Duration = Duration::from_millis(500);
/// Settling steps; each also yields briefly so Tokio-side work can reach the UI.
const SETTLE_STEPS: u32 = 10;
const SETTLE_YIELD: Duration = Duration::from_millis(5);
const IDLE_POLL: Duration = Duration::from_millis(16);

type Pending = (Request, Sender<Reply>);

/// Runs the session until `Stop`, a shutdown signal, or a failure; always removes the socket.
pub(super) fn run(
    paths: &SessionPaths,
    width: u32,
    height: u32,
    profile: Option<Profile>,
    verbose: bool,
) -> Result<(), YachError> {
    let result = run_application(
        Some(paths.config.clone()),
        Some(paths.data.clone()),
        LaunchKind::Command,
        LoggingConfig::from_startup(verbose, false),
        |runtime, _, _| {
            if let Some(profile) = profile {
                runtime.executor.block_on(profile.seed(
                    paths.name(),
                    &paths.data,
                    &runtime.bus_requests(),
                    runtime.backend(),
                ))?;
            }
            serve(runtime, paths, size(px(width as f32), px(height as f32)))
        },
    );
    match fs::remove_file(&paths.socket) {
        Err(error) if error.kind() != ErrorKind::NotFound => tracing::warn!(%error, "QA socket was not removed"),
        _ => {}
    }
    result
}

fn serve(runtime: &YachApplication, paths: &SessionPaths, window_size: Size<Pixels>) -> Result<(), YachError> {
    let result = serve_requests(runtime, paths, window_size);
    // The headless renderer's EGL driver reports through `log` while the process tears down,
    // after the tracing bridge's thread-local buffer is gone; that panic aborts the process
    // and holds it alive in a core dump. The session is over, so `log` output is no longer needed.
    set_max_level(LevelFilter::Off);
    result
}

fn serve_requests(runtime: &YachApplication, paths: &SessionPaths, window_size: Size<Pixels>) -> Result<(), YachError> {
    let text_system = current_platform(true).text_system();
    let mut cx = HeadlessAppContext::with_platform(text_system, Arc::new(Assets), current_headless_renderer);
    cx.allow_parking();
    let bounds = Bounds::new(point(px(0.0), px(0.0)), window_size);
    let opening = cx.update(|cx| open_ui_window(runtime.ui_inputs(), bounds, cx))?;
    // Blocking on a task of this session never polls it; run the session's tasks instead.
    cx.run_until_parked();
    let window = opening
        .now_or_never()
        .ok_or_else(|| QaError::Session("the QA window did not open".to_owned()))??;
    cx.update_window(window, |_, window, _| window.activate_window())?;
    let mut session = Session { cx, window };
    session.settle(INPUT_SETTLE)?;

    let requests = listen(&paths.socket)?;
    let shutdown = runtime.shutdown_signal();
    loop {
        if *shutdown.borrow() {
            return Ok(());
        }
        match requests.recv_timeout(IDLE_POLL) {
            Ok((Request::Stop, reply)) => {
                let _ = reply.send(Reply::Done);
                return Ok(());
            }
            Ok((request, reply)) => {
                let answer = session
                    .handle(request)
                    .unwrap_or_else(|error| Reply::Failed(error.to_string()));
                let _ = reply.send(answer);
            }
            Err(RecvTimeoutError::Timeout) => session.cx.run_until_parked(),
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        }
    }
}

/// Accepts one JSON-line request per connection on a background thread.
fn listen(socket: &Path) -> Result<Receiver<Pending>, YachError> {
    let listener = UnixListener::bind(socket)?;
    fs::set_permissions(socket, Permissions::from_mode(0o600))?;
    let (requests, received) = mpsc::channel();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let served = stream
                .map_err(YachError::from)
                .and_then(|stream| answer(&stream, &requests));
            match served {
                Ok(true) => {}
                Ok(false) => break,
                Err(error) => tracing::warn!(%error, "QA connection failed"),
            }
        }
    });
    Ok(received)
}

/// Forwards one request to the UI thread and writes its reply; `false` once the session ended.
fn answer(stream: &UnixStream, requests: &Sender<Pending>) -> Result<bool, YachError> {
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line)?;
    let (reply, open) = match serde_json::from_str::<Request>(&line) {
        Ok(request) => {
            let (sender, receiver) = mpsc::channel();
            let open = requests.send((request, sender)).is_ok();
            let reply = receiver
                .recv()
                .unwrap_or_else(|_| Reply::Failed("QA session stopped".to_owned()));
            (reply, open)
        }
        Err(error) => (Reply::Failed(error.to_string()), true),
    };
    let mut encoded = serde_json::to_string(&reply).map_err(QaError::from)?;
    encoded.push('\n');
    let mut writer = stream;
    writer.write_all(encoded.as_bytes())?;
    Ok(open)
}

struct Session {
    cx: HeadlessAppContext,
    window: AnyWindowHandle,
}

impl Session {
    fn handle(&mut self, request: Request) -> Result<Reply, YachError> {
        match request {
            Request::Ping | Request::Stop => return Ok(Reply::Done),
            Request::Move { x, y } => self.dispatch(vec![mouse_move(point(px(x), px(y)))])?,
            Request::Click { x, y, button } => {
                let position = point(px(x), px(y));
                let button = MouseButton::from(button);
                self.dispatch(vec![
                    mouse_move(position),
                    mouse_down(position, button),
                    mouse_up(position, button),
                ])?;
            }
            Request::Key { keys } => {
                let os = self.cx.update(|cx| cx.platform_info().os);
                for key in keys.split_whitespace() {
                    let keystroke = Keystroke::parse_with_os(key, os).map_err(AnyError::from)?;
                    self.keystroke(keystroke)?;
                }
            }
            Request::Type { text } => {
                for character in text.chars() {
                    self.keystroke(typed(character))?;
                }
            }
            Request::Capture { path, delay_ms } => return self.capture(&path, delay_ms),
        }
        self.settle(INPUT_SETTLE)?;
        Ok(Reply::Done)
    }

    fn dispatch(&mut self, events: Vec<PlatformInput>) -> Result<(), YachError> {
        for event in events {
            self.cx
                .update_window(self.window, |_, window, cx| window.dispatch_event(event, cx))?;
            self.cx.run_until_parked();
        }
        Ok(())
    }

    fn keystroke(&mut self, keystroke: Keystroke) -> Result<(), YachError> {
        self.cx
            .update_window(self.window, |_, window, cx| window.dispatch_keystroke(keystroke, cx))?;
        self.cx.run_until_parked();
        Ok(())
    }

    fn capture(&mut self, path: &Path, delay_ms: u64) -> Result<Reply, YachError> {
        self.settle(Duration::from_millis(delay_ms))?;
        let image = self.cx.capture_screenshot(self.window)?;
        image.save(path)?;
        Ok(Reply::Captured {
            path: path.to_path_buf(),
            width: image.width(),
            height: image.height(),
        })
    }

    /// Advances simulated time while letting backend work arrive, then draws a fresh frame.
    fn settle(&mut self, simulated: Duration) -> Result<(), YachError> {
        for _ in 0..SETTLE_STEPS {
            self.cx.run_until_parked();
            self.cx.advance_clock(simulated / SETTLE_STEPS);
            self.draw()?;
            thread::sleep(SETTLE_YIELD);
        }
        self.cx.run_until_parked();
        self.draw()
    }

    fn draw(&mut self) -> Result<(), YachError> {
        self.cx.update_window(self.window, |_, window, cx| {
            window.draw(cx).clear(cx);
            window.simulate_next_frame(cx);
        })?;
        Ok(())
    }
}

fn mouse_move(position: Point<Pixels>) -> PlatformInput {
    PlatformInput::MouseMove(MouseMoveEvent {
        position,
        modifiers: Modifiers::default(),
        pressed_button: None,
    })
}

fn mouse_down(position: Point<Pixels>, button: MouseButton) -> PlatformInput {
    PlatformInput::MouseDown(MouseDownEvent {
        position,
        button,
        modifiers: Modifiers::default(),
        click_count: 1,
        first_mouse: false,
    })
}

fn mouse_up(position: Point<Pixels>, button: MouseButton) -> PlatformInput {
    PlatformInput::MouseUp(MouseUpEvent {
        position,
        button,
        modifiers: Modifiers::default(),
        click_count: 1,
    })
}

/// A keystroke that types `character` into the focused input.
fn typed(character: char) -> Keystroke {
    let key = match character {
        ' ' => "space".to_owned(),
        _ => character.to_lowercase().collect(),
    };
    Keystroke {
        modifiers: Modifiers {
            shift: character.is_uppercase(),
            ..Modifiers::default()
        },
        key,
        key_char: Some(character.to_string()),
    }
}
