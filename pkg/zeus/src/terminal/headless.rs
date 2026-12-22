use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex, Weak};

use aves::bus::BusRpcContext;
use hermes::{
    MAX_TERMINAL_CELL_BYTES, TerminalCursor, TerminalCursorShape, TerminalEvent, TerminalFactory, TerminalInputItem,
    TerminalNamedKey, TerminalOpenFailure, TerminalRow, TerminalRun, TerminalSession, TerminalSize, TerminalSnapshot,
    TerminalStyle,
};
use rio_vt::ansi::CursorShape;
use rio_vt::config::colors::ColorRgb;
use rio_vt::event::WindowSize;
use tokio::runtime::Handle;
use tokio::sync::{broadcast, mpsc::UnboundedReceiver};

use crate::settings::store::load_terminal_settings;

use super::launch::{HostOs, resolve_launch};
use super::mechanism::{ScreenSnapshot, SessionEvent, SessionReply, TerminalMechanism, named_key_bytes};

/// Creates the host's headless terminal factory using its bus and existing runtime.
pub fn headless_terminal_factory(requests: BusRpcContext, runtime: Handle) -> Arc<dyn TerminalFactory> {
    Arc::new(HeadlessFactory { requests, runtime })
}

struct HeadlessFactory {
    requests: BusRpcContext,
    runtime: Handle,
}

impl TerminalFactory for HeadlessFactory {
    fn start(
        &self,
        working_directory: &Path,
        size: TerminalSize,
    ) -> Result<Box<dyn TerminalSession>, TerminalOpenFailure> {
        // Registry opens run on the blocking pool, outside Tokio's async workers.
        let settings = self
            .runtime
            .block_on(load_terminal_settings(&self.requests))
            .map_err(|error| {
                tracing::error!(%error, "Failed to read terminal settings");
                TerminalOpenFailure
            })?;
        let mut settings = settings;
        settings.initial_command.clear();
        let launch = resolve_launch(&settings, HostOs::current(), std::env::var("SHELL").ok().as_deref());
        let (mechanism, receiver) =
            TerminalMechanism::spawn(&launch.program, launch.args, working_directory, window_size(size)).map_err(
                |error| {
                    tracing::error!(?error, "Failed to start headless terminal");
                    TerminalOpenFailure
                },
            )?;
        let mechanism = Arc::new(Mutex::new(Some(mechanism)));
        let (events, initial_events) = broadcast::channel(64);
        let worker_events = events.clone();
        let weak = Arc::downgrade(&mechanism);
        std::thread::spawn(move || process_events(weak, receiver, worker_events));
        Ok(Box::new(HeadlessSession {
            mechanism,
            events,
            initial_events: Mutex::new(Some(initial_events)),
        }))
    }
}

struct HeadlessSession {
    mechanism: Arc<Mutex<Option<TerminalMechanism>>>,
    events: broadcast::Sender<TerminalEvent>,
    initial_events: Mutex<Option<broadcast::Receiver<TerminalEvent>>>,
}

impl TerminalSession for HeadlessSession {
    fn write(&self, items: &[TerminalInputItem]) -> io::Result<()> {
        let guard = self
            .mechanism
            .lock()
            .map_err(|_| io::Error::other("terminal lock poisoned"))?;
        let terminal = guard
            .as_ref()
            .ok_or_else(|| io::Error::other("terminal closed"))?;
        for item in items {
            match item {
                TerminalInputItem::Text(text) => terminal.write(text.as_bytes().to_vec()),
                TerminalInputItem::Key(key) => {
                    let mode = terminal.grid().lock().mode();
                    if let Some(bytes) = named_key_bytes(key_name(*key), false, false, false, mode) {
                        terminal.write(bytes);
                    }
                }
            }
        }
        Ok(())
    }

    fn resize(&self, size: TerminalSize) -> io::Result<()> {
        let guard = self
            .mechanism
            .lock()
            .map_err(|_| io::Error::other("terminal lock poisoned"))?;
        let terminal = guard
            .as_ref()
            .ok_or_else(|| io::Error::other("terminal closed"))?;
        terminal.resize(window_size(size));
        Ok(())
    }

    fn screen(&self) -> TerminalSnapshot {
        let guard = self
            .mechanism
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        match guard.as_ref() {
            Some(terminal) => convert_snapshot(terminal.snapshot()),
            None => TerminalSnapshot {
                size: TerminalSize { columns: 0, rows: 0 },
                rows: Vec::new(),
                cursor: TerminalCursor {
                    row: 0,
                    column: 0,
                    shown: false,
                    shape: TerminalCursorShape::Block,
                },
            },
        }
    }

    fn subscribe(&self) -> broadcast::Receiver<TerminalEvent> {
        self.initial_events
            .lock()
            .ok()
            .and_then(|mut receiver| receiver.take())
            .unwrap_or_else(|| self.events.subscribe())
    }

    fn close(&self) {
        if let Ok(mut guard) = self.mechanism.lock() {
            guard.take();
        }
    }
}

fn process_events(
    terminal: Weak<Mutex<Option<TerminalMechanism>>>,
    mut receiver: UnboundedReceiver<SessionEvent>,
    events: broadcast::Sender<TerminalEvent>,
) {
    while let Some(event) = receiver.blocking_recv() {
        let Some(terminal) = terminal.upgrade() else { break };
        let Ok(guard) = terminal.lock() else { break };
        let Some(terminal) = guard.as_ref() else { break };
        match event {
            SessionEvent::Wake => {
                terminal.clear_dirty();
                let _ = events.send(TerminalEvent::Output);
            }
            SessionEvent::Reply(reply) => {
                let text = match reply {
                    SessionReply::Text(text) => text,
                    SessionReply::Color { index: _, format } => format(ColorRgb { r: 0, g: 0, b: 0 }),
                    SessionReply::TextAreaSize { format } => {
                        let grid = terminal.grid().lock();
                        format(WindowSize {
                            cols: grid.columns() as u16,
                            rows: grid.screen_lines() as u16,
                            width: 0,
                            height: 0,
                        })
                    }
                };
                terminal.write(text.into_bytes());
            }
            SessionEvent::Clipboard(_) => {}
            SessionEvent::Exited => {
                let _ = events.send(TerminalEvent::Exited);
                break;
            }
        }
    }
}

fn window_size(size: TerminalSize) -> WindowSize {
    WindowSize {
        cols: size.columns,
        rows: size.rows,
        width: 0,
        height: 0,
    }
}

fn key_name(key: TerminalNamedKey) -> &'static str {
    match key {
        TerminalNamedKey::Return | TerminalNamedKey::Enter => "enter",
        TerminalNamedKey::Escape => "escape",
        TerminalNamedKey::Backspace => "backspace",
        TerminalNamedKey::Tab => "tab",
        TerminalNamedKey::Up => "up",
        TerminalNamedKey::Down => "down",
        TerminalNamedKey::Left => "left",
        TerminalNamedKey::Right => "right",
        TerminalNamedKey::Home => "home",
        TerminalNamedKey::End => "end",
        TerminalNamedKey::PageUp => "pageup",
        TerminalNamedKey::PageDown => "pagedown",
        TerminalNamedKey::Delete => "delete",
        TerminalNamedKey::Insert => "insert",
    }
}

fn convert_snapshot(snapshot: ScreenSnapshot) -> TerminalSnapshot {
    let rows = snapshot
        .lines
        .into_iter()
        .map(|line| {
            let mut runs: Vec<TerminalRun> = Vec::new();
            for cell in line {
                let style = TerminalStyle {
                    foreground: cell.foreground,
                    background: cell.background,
                    bold: cell.bold,
                    italic: cell.italic,
                    underline: cell.underline,
                    inverse: cell.inverse,
                    dim: cell.dim,
                };
                let text: String = cell
                    .text
                    .chars()
                    .scan(0, |bytes, c| {
                        *bytes += c.len_utf8();
                        (*bytes <= MAX_TERMINAL_CELL_BYTES).then_some(c)
                    })
                    .collect();
                if let Some(last) = runs.last_mut().filter(|run| run.style == style) {
                    last.text.push_str(&text);
                } else {
                    runs.push(TerminalRun { text, style });
                }
            }
            TerminalRow { runs }
        })
        .collect();
    TerminalSnapshot {
        size: TerminalSize {
            columns: snapshot.columns as u16,
            rows: snapshot.rows as u16,
        },
        rows,
        cursor: TerminalCursor {
            row: snapshot.cursor_row.max(0) as u16,
            column: snapshot.cursor_column as u16,
            shown: snapshot.cursor_shown,
            shape: match snapshot.cursor_shape {
                CursorShape::Beam => TerminalCursorShape::Bar,
                CursorShape::Underline => TerminalCursorShape::Underline,
                _ => TerminalCursorShape::Block,
            },
        },
    }
}

#[cfg(test)]
mod tests {
    use rio_vt::ansi::CursorShape;

    use super::{ScreenSnapshot, TerminalCursorShape, convert_snapshot};
    use crate::terminal::mechanism::StyledRun;

    #[test]
    fn snapshot_merges_styles_and_preserves_cursor() {
        let cell = || StyledRun {
            text: "x".to_owned(),
            foreground: Some(2),
            background: None,
            bold: true,
            italic: false,
            underline: false,
            inverse: false,
            dim: false,
        };
        let snapshot = convert_snapshot(ScreenSnapshot {
            columns: 2,
            rows: 1,
            lines: vec![vec![cell(), cell()]],
            cursor_row: 0,
            cursor_column: 1,
            cursor_shown: true,
            cursor_shape: CursorShape::Beam,
        });
        assert_eq!(snapshot.rows[0].runs.len(), 1);
        assert_eq!(snapshot.rows[0].runs[0].text, "xx");
        assert_eq!(snapshot.cursor.column, 1);
        assert_eq!(snapshot.cursor.shape, TerminalCursorShape::Bar);
        assert!(snapshot.cursor.shown);
    }
}
