// Ported from gpui-rio 0.1.0 (src/adapter.rs), Apache-2.0:
// https://github.com/cachix/agentaps — modified for Yach.

use std::borrow::Cow;
use std::error::Error as StdError;
use std::io::Error as IoError;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use aves::config::ConfigError;
use rio_vt::ansi::CursorShape;
use rio_vt::config::colors::ColorRgb;
use rio_vt::corcovado::channel::Sender;
use rio_vt::crosswords::{Crosswords, CrosswordsSize};
use rio_vt::event::sync::FairMutex;
use rio_vt::event::{EventListener, Msg, RioEvent, WindowId, WindowSize};
use rio_vt::performer::Machine;
#[cfg(windows)]
use rio_vt::teletypewriter::create_pty;
#[cfg(not(windows))]
use rio_vt::teletypewriter::create_pty_with_spawn;
use thiserror::Error as ThisError;
use tokio::sync::mpsc::unbounded_channel;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

use crate::application_ui::labels::terminal as labels;

/// Owns the PTY-facing machine, terminal grid, and event listener for one shell.
pub(super) struct TerminalSession {
    grid: Arc<FairMutex<Crosswords<Listener>>>,
    sender: Sender<Msg>,
    dirty: Arc<AtomicBool>,
}

impl TerminalSession {
    /// Starts one shell session and returns its event stream.
    pub(super) fn spawn(
        program: &str,
        args: Vec<String>,
        working_directory: &Path,
    ) -> Result<(Self, UnboundedReceiver<SessionEvent>), TerminalError> {
        let working_directory = working_directory
            .to_str()
            .ok_or(TerminalError::WorkingDirectoryNotUtf8)?
            .to_owned();
        let (events, receiver) = unbounded_channel();
        let dirty = Arc::new(AtomicBool::new(false));
        let listener = Listener {
            dirty: Arc::clone(&dirty),
            events,
        };
        let grid = Arc::new(FairMutex::new(Crosswords::new(
            CrosswordsSize::new(80, 24),
            CursorShape::Block,
            listener.clone(),
            WindowId::from(0),
            0,
            10_000,
        )));
        let env = vec![
            ("TERM".to_owned(), "xterm-256color".to_owned()),
            ("COLORTERM".to_owned(), "truecolor".to_owned()),
        ];
        #[cfg(not(windows))]
        let pty = create_pty_with_spawn(Some(program), args, &Some(working_directory), Some(env), 80, 24, 0, 0)
            .map_err(|error| TerminalError::Pty(IoError::other(error)))?;
        #[cfg(windows)]
        let pty =
            create_pty(Some(program), args, &Some(working_directory), Some(env), 80, 24).map_err(TerminalError::Pty)?;
        let machine =
            Machine::new(grid.clone(), pty, listener, WindowId::from(0), 0).map_err(TerminalError::Machine)?;
        let sender = machine.channel();
        drop(machine.spawn());
        Ok((Self { grid, sender, dirty }, receiver))
    }

    /// Sends input bytes to the shell's PTY.
    pub(super) fn write(&self, bytes: impl Into<Cow<'static, [u8]>>) {
        let _ = self.sender.send(Msg::Input(bytes.into()));
    }

    /// Resizes the grid and PTY; the caller must not hold the grid lock.
    pub(super) fn resize(&self, size: WindowSize) {
        self.grid
            .lock()
            .resize(CrosswordsSize::new(usize::from(size.cols), usize::from(size.rows)));
        let _ = self.sender.send(Msg::Resize(size));
    }

    /// Provides the shared terminal grid for view and paint operations.
    pub(super) fn grid(&self) -> &Arc<FairMutex<Crosswords<Listener>>> {
        &self.grid
    }

    /// Clears the dirty signal after the grid has been consumed.
    pub(super) fn clear_dirty(&self) {
        self.dirty.store(false, Ordering::Release);
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        let _ = self.sender.send(Msg::Shutdown);
    }
}

/// Events delivered by the session to its view.
pub(super) enum SessionEvent {
    Wake,
    Reply(SessionReply),
    /// The program asked to place text on the system clipboard (OSC 52).
    Clipboard(String),
    Exited,
}

/// A terminal request that the view can answer by writing to the PTY.
pub(super) enum SessionReply {
    Text(String),
    Color {
        index: usize,
        format: Arc<dyn Fn(ColorRgb) -> String + Send + Sync>,
    },
    TextAreaSize {
        format: Arc<dyn Fn(WindowSize) -> String + Send + Sync>,
    },
}

/// Bridges Rio events to the view event stream and coalesces redraw wakeups.
#[derive(Clone)]
pub(super) struct Listener {
    dirty: Arc<AtomicBool>,
    events: UnboundedSender<SessionEvent>,
}

impl Listener {
    fn notify_dirty(&self) {
        if !self.dirty.swap(true, Ordering::AcqRel) {
            let _ = self.events.send(SessionEvent::Wake);
        }
    }
}

impl EventListener for Listener {
    fn send_event(&self, event: RioEvent, _: WindowId) {
        let reply = match event {
            RioEvent::PtyWrite(_, text) => Some(SessionEvent::Reply(SessionReply::Text(text))),
            RioEvent::ColorRequest(_, index, format) => {
                Some(SessionEvent::Reply(SessionReply::Color { index, format }))
            }
            RioEvent::TextAreaSizeRequest(_, format) => {
                Some(SessionEvent::Reply(SessionReply::TextAreaSize { format }))
            }
            RioEvent::ClipboardStore(_, text) => Some(SessionEvent::Clipboard(text)),
            RioEvent::ChildExited(_, _) => Some(SessionEvent::Exited),
            _ => None,
        };
        if let Some(reply) = reply {
            let _ = self.events.send(reply);
        }
        self.notify_dirty();
    }

    fn send_event_with_high_priority(&self, event: RioEvent, id: WindowId) {
        self.send_event(event, id);
    }

    fn send_redraw(&self, _: WindowId) {
        self.notify_dirty();
    }

    fn send_global_event(&self, _: RioEvent) {
        self.notify_dirty();
    }
}

/// Typed failures while constructing a terminal session.
#[derive(Debug, ThisError)]
pub(super) enum TerminalError {
    /// Terminal settings could not be read.
    #[error("{}", labels::settings_failed(&.0.to_string()))]
    Settings(#[source] ConfigError),
    /// The user's home directory could not be determined.
    #[error("{}", labels::HOME_UNAVAILABLE)]
    HomeUnavailable,
    /// The requested working directory is not UTF-8.
    #[error("{}", labels::WORKING_DIRECTORY_NOT_UTF8)]
    WorkingDirectoryNotUtf8,
    /// The operating system could not create the PTY.
    #[error("{}", labels::pty_failed(&.0.to_string()))]
    Pty(#[source] IoError),
    /// Rio could not start its terminal machine.
    #[error("{}", labels::machine_failed(&.0.to_string()))]
    Machine(#[source] Box<dyn StdError>),
}
