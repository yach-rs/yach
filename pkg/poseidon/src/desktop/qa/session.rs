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
use hades::utils::error::{QaError, YachError};
use log::{LevelFilter, set_max_level};
use zeus::app::open_ui_window;

use super::super::LaunchKind;
use super::super::LoggingConfig;
use super::super::application::{YachApplication, run_application};
use super::client::SessionPaths;
use super::profiles::Profile;
use super::protocol::{Reply, Request};
use super::recorder::{CLICK_PULSE_FRAMES, Recorder};

/// Simulated time each input step advances; exceeds the longest UI transition (450 ms).
const INPUT_SETTLE: Duration = Duration::from_millis(500);
/// Settling steps; each also yields briefly so Tokio-side work can reach the UI.
const SETTLE_STEPS: u32 = 10;
const SETTLE_YIELD: Duration = Duration::from_millis(5);
const IDLE_POLL: Duration = Duration::from_millis(16);
/// Frames used to glide the pointer across the window while recording.
const GLIDE_FRAMES: u32 = 10;
/// Characters typed per video frame while recording (~48 chars/s at 24 fps).
const CHARS_PER_FRAME: usize = 2;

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
    let mut session = Session {
        cx,
        window,
        logical_size: window_size,
        cursor: None,
        click_pulse: 0,
        recorder: None,
    };
    session.settle(INPUT_SETTLE)?;

    let requests = listen(&paths.socket)?;
    let shutdown = runtime.shutdown_signal();
    loop {
        if *shutdown.borrow() {
            session.abort_recording();
            return Ok(());
        }
        match requests.recv_timeout(IDLE_POLL) {
            Ok((Request::Stop, reply)) => {
                session.abort_recording();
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
            Err(RecvTimeoutError::Disconnected) => {
                session.abort_recording();
                return Ok(());
            }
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
    logical_size: Size<Pixels>,
    cursor: Option<Point<Pixels>>,
    click_pulse: u32,
    recorder: Option<Recorder>,
}

impl Session {
    fn handle(&mut self, request: Request) -> Result<Reply, YachError> {
        match request {
            Request::Ping | Request::Stop => return Ok(Reply::Done),
            Request::Move { x, y } => {
                let target = point(px(x), px(y));
                if self.recorder.is_some() {
                    self.glide_to(target)?;
                } else {
                    self.cursor = Some(target);
                    self.dispatch(vec![mouse_move(target)])?;
                }
            }
            Request::Click { x, y, button } => {
                let position = point(px(x), px(y));
                let button = MouseButton::from(button);
                if self.recorder.is_some() {
                    self.glide_to(position)?;
                    self.click_pulse = CLICK_PULSE_FRAMES;
                } else {
                    self.cursor = Some(position);
                }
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
                if self.recorder.is_some() {
                    self.type_recorded(&text)?;
                } else {
                    for character in text.chars() {
                        self.keystroke(typed(character))?;
                    }
                }
            }
            Request::Wait { ms } => {
                self.wait(ms)?;
                return Ok(Reply::Done);
            }
            Request::Capture { path, delay_ms } => return self.capture(&path, delay_ms),
            Request::RecordStart { path, fps } => {
                self.start_recording(path, fps)?;
                return Ok(Reply::Done);
            }
            Request::RecordStop => return self.stop_recording(),
        }
        self.settle(INPUT_SETTLE)?;
        Ok(Reply::Done)
    }

    fn start_recording(&mut self, path: std::path::PathBuf, fps: u32) -> Result<(), YachError> {
        if self.recorder.is_some() {
            return Err(QaError::Session("a recording is already in progress".to_owned()).into());
        }
        self.draw()?;
        let initial = self.cx.capture_screenshot(self.window)?;
        let mut recorder = Recorder::start(path, initial.width(), initial.height(), fps)?;
        let (scale, cursor) = self.physical_cursor(initial.width());
        recorder.write_frame(initial, cursor, scale, self.click_pulse)?;
        self.recorder = Some(recorder);
        Ok(())
    }

    fn stop_recording(&mut self) -> Result<Reply, YachError> {
        let recorder = self
            .recorder
            .take()
            .ok_or_else(|| QaError::Session("no recording is in progress".to_owned()))?;
        let (path, frames) = recorder.finish()?;
        Ok(Reply::Recorded { path, frames })
    }

    fn abort_recording(&mut self) {
        if let Some(mut recorder) = self.recorder.take() {
            recorder.abort();
        }
    }

    /// Glides the pointer smoothly to `target` so hover transitions and eye-tracking read cleanly.
    fn glide_to(&mut self, target: Point<Pixels>) -> Result<(), YachError> {
        let start = self.cursor.unwrap_or_else(|| {
            point(
                px(self.logical_size.width.as_f32() * 0.5),
                px(self.logical_size.height.as_f32() * 0.5),
            )
        });
        let dx = target.x.as_f32() - start.x.as_f32();
        let dy = target.y.as_f32() - start.y.as_f32();
        let distance = (dx * dx + dy * dy).sqrt();
        let steps = if distance < 12.0 { 1 } else { GLIDE_FRAMES };
        let frame_dt = self.frame_interval();

        for step in 1..=steps {
            let t = step as f32 / steps as f32;
            let eased = t * t * (3.0 - 2.0 * t);
            let current = point(px(start.x.as_f32() + dx * eased), px(start.y.as_f32() + dy * eased));
            self.cursor = Some(current);
            self.dispatch(vec![mouse_move(current)])?;
            self.cx.advance_clock(frame_dt);
            self.draw()?;
            self.emit_frame()?;
        }
        Ok(())
    }

    /// Types characters at a readable pace while recording video frames.
    fn type_recorded(&mut self, text: &str) -> Result<(), YachError> {
        let chars: Vec<char> = text.chars().collect();
        let frame_dt = self.frame_interval();
        for group in chars.chunks(CHARS_PER_FRAME) {
            for &character in group {
                self.keystroke(typed(character))?;
            }
            self.cx.advance_clock(frame_dt);
            self.draw()?;
            self.emit_frame()?;
        }
        Ok(())
    }

    /// Advances real and simulated time so background ACP turns and animations stream smoothly.
    fn wait(&mut self, ms: u64) -> Result<(), YachError> {
        if self.recorder.is_none() {
            return self.settle(Duration::from_millis(ms));
        }
        let frame_dt = self.frame_interval();
        let step_ms = frame_dt.as_millis().max(1) as u64;
        let frames = ms.div_ceil(step_ms).max(1);
        for _ in 0..frames {
            thread::sleep(frame_dt);
            self.cx.run_until_parked();
            self.cx.advance_clock(frame_dt);
            self.draw()?;
            self.emit_frame()?;
        }
        Ok(())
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
            if self.recorder.is_some() {
                self.emit_frame()?;
            }
        }
        self.cx.run_until_parked();
        self.draw()
    }

    fn emit_frame(&mut self) -> Result<(), YachError> {
        if self.recorder.is_none() {
            return Ok(());
        }
        let image = self.cx.capture_screenshot(self.window)?;
        let (scale, cursor) = self.physical_cursor(image.width());
        let pulse = self.click_pulse;
        self.click_pulse = self.click_pulse.saturating_sub(1);
        if let Some(recorder) = self.recorder.as_mut() {
            recorder.write_frame(image, cursor, scale, pulse)?;
        }
        Ok(())
    }

    fn physical_cursor(&self, physical_width: u32) -> (f32, Option<(f32, f32)>) {
        let logical_width = self.logical_size.width.as_f32().max(1.0);
        let scale = physical_width as f32 / logical_width;
        let cursor = self
            .cursor
            .map(|position| (position.x.as_f32() * scale, position.y.as_f32() * scale));
        (scale, cursor)
    }

    fn frame_interval(&self) -> Duration {
        let fps = self.recorder.as_ref().map_or(24, Recorder::fps).max(1);
        Duration::from_micros(1_000_000 / u64::from(fps))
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
