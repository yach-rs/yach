//! Headless API: `TerminalMechanism::{spawn, write, resize, snapshot, grid, clear_dirty}`,
//! `SessionEvent::Exited`, and `named_key_bytes`.
// Ported from gpui-rio 0.1.0 (src/adapter.rs), Apache-2.0:
// https://github.com/cachix/agentaps — modified for Yach.

use std::borrow::Cow;
use std::error::Error as StdError;
use std::io::Error as IoError;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rio_vt::ansi::CursorShape;
use rio_vt::config::colors::{AnsiColor, ColorRgb};
use rio_vt::corcovado::channel::Sender;
use rio_vt::crosswords::{
    Crosswords, CrosswordsSize, Mode,
    pos::{Column, Line, Pos},
    square::Wide,
    style::StyleFlags,
};
use rio_vt::event::sync::TerminalLock;
use rio_vt::event::{EventListener, Msg, RioEvent, WindowId, WindowSize};
use rio_vt::performer::Machine;
#[cfg(windows)]
use rio_vt::teletypewriter::create_pty;
#[cfg(not(windows))]
use rio_vt::teletypewriter::create_pty_with_spawn;
use tokio::sync::mpsc::unbounded_channel;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

/// Owns the PTY-facing machine, terminal grid, and event listener for one shell.
pub(super) struct TerminalMechanism {
    grid: Arc<TerminalLock<Crosswords<Listener>>>,
    sender: Sender<Msg>,
    dirty: Arc<AtomicBool>,
}

impl TerminalMechanism {
    /// Starts one shell session and returns its event stream.
    pub(super) fn spawn(
        program: &str,
        args: Vec<String>,
        working_directory: &Path,
        size: WindowSize,
    ) -> Result<(Self, UnboundedReceiver<SessionEvent>), MechanismError> {
        let working_directory = working_directory
            .to_str()
            .ok_or(MechanismError::WorkingDirectoryNotUtf8)?
            .to_owned();
        let (events, receiver) = unbounded_channel();
        let dirty = Arc::new(AtomicBool::new(false));
        let listener = Listener {
            dirty: Arc::clone(&dirty),
            events,
        };
        let grid = Arc::new(TerminalLock::new(Crosswords::new(
            CrosswordsSize::new(usize::from(size.cols), usize::from(size.rows)),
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
        let pty = create_pty_with_spawn(
            Some(program),
            args,
            &Some(working_directory),
            Some(env),
            size.cols,
            size.rows,
            0,
            0,
        )
        .map_err(|error| MechanismError::Pty(IoError::other(error)))?;
        #[cfg(windows)]
        let pty = create_pty(
            Some(program),
            args,
            &Some(working_directory),
            Some(env),
            size.cols.into(),
            size.rows.into(),
        )
        .map_err(MechanismError::Pty)?;
        let machine =
            Machine::new(grid.clone(), pty, listener, WindowId::from(0), 0).map_err(MechanismError::Machine)?;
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
    pub(super) fn grid(&self) -> &Arc<TerminalLock<Crosswords<Listener>>> {
        &self.grid
    }

    /// Clears the dirty signal after the grid has been consumed.
    pub(super) fn clear_dirty(&self) {
        self.dirty.store(false, Ordering::Release);
    }

    /// Copies the visible grid into styled runs without presentation-specific colors.
    pub(super) fn snapshot(&self) -> ScreenSnapshot {
        let mut grid = self.grid.lock();
        let columns = grid.columns();
        let rows = grid.screen_lines();
        let offset = grid.display_offset() as i32;
        let mut lines = Vec::with_capacity(rows);
        for row in 0..rows {
            let mut runs = Vec::with_capacity(columns);
            for column in 0..columns {
                let pos = Pos::new(Line(row as i32 - offset), Column(column));
                let square = grid.grid[pos];
                if square.wide() == Wide::Spacer {
                    continue;
                }
                let style = grid.grid.style_of(&square);
                let flags = style.flags;
                let mut text: String = grid
                    .grid
                    .cell_text(pos)
                    .map(|c| if c == '\0' { ' ' } else { c })
                    .collect();
                if text.is_empty() || flags.contains(StyleFlags::HIDDEN) {
                    text = " ".to_owned();
                }
                runs.push(StyledRun {
                    text,
                    foreground: basic_color(style.fg),
                    background: basic_color(style.bg),
                    bold: flags.contains(StyleFlags::BOLD),
                    italic: flags.contains(StyleFlags::ITALIC),
                    underline: flags.intersects(StyleFlags::ALL_UNDERLINES),
                    inverse: flags.contains(StyleFlags::INVERSE),
                    dim: flags.contains(StyleFlags::DIM),
                });
            }
            lines.push(runs);
        }
        // Like desktop paint, acknowledge this frame so the next PTY write wakes the feed.
        grid.reset_damage();
        grid.damage_event_in_flight = false;
        let cursor = grid.cursor();
        ScreenSnapshot {
            columns,
            rows,
            lines,
            cursor_row: cursor.pos.row.0,
            cursor_column: cursor.pos.col.0,
            cursor_shown: offset == 0 && cursor.content != CursorShape::Hidden,
            cursor_shape: cursor.content,
        }
    }
}

/// A visible grid and cursor, independent of any presentation toolkit.
pub(super) struct ScreenSnapshot {
    pub(super) columns: usize,
    pub(super) rows: usize,
    pub(super) lines: Vec<Vec<StyledRun>>,
    pub(super) cursor_row: i32,
    pub(super) cursor_column: usize,
    pub(super) cursor_shown: bool,
    pub(super) cursor_shape: CursorShape,
}

/// One grid cell's text and terminal style; colors are basic palette indices.
pub(super) struct StyledRun {
    pub(super) text: String,
    pub(super) foreground: Option<u8>,
    pub(super) background: Option<u8>,
    pub(super) bold: bool,
    pub(super) italic: bool,
    pub(super) underline: bool,
    pub(super) inverse: bool,
    pub(super) dim: bool,
}

fn basic_color(color: AnsiColor) -> Option<u8> {
    let index = match color {
        AnsiColor::Named(color) => color as usize,
        AnsiColor::Indexed(index) => usize::from(index),
        AnsiColor::Spec(_) => return None,
    };
    (index < 16).then_some(index as u8)
}

impl Drop for TerminalMechanism {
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

/// Typed failures while constructing a terminal mechanism.
#[derive(Debug)]
pub(super) enum MechanismError {
    /// The requested working directory is not UTF-8.
    WorkingDirectoryNotUtf8,
    /// The operating system could not create the PTY.
    Pty(IoError),
    /// Rio could not start its terminal machine.
    Machine(Box<dyn StdError>),
}

/// Encodes a named key using terminal modifier and cursor modes.
pub(super) fn named_key_bytes(key: &str, shift: bool, alt: bool, control: bool, mode: Mode) -> Option<Vec<u8>> {
    let modifier = 1 + usize::from(shift) + 2 * usize::from(alt) + 4 * usize::from(control);
    let cursor = match key {
        "up" => Some(b'A'),
        "down" => Some(b'B'),
        "right" => Some(b'C'),
        "left" => Some(b'D'),
        "home" => Some(b'H'),
        "end" => Some(b'F'),
        _ => None,
    };
    let function = match key {
        "f1" => Some(b'P'),
        "f2" => Some(b'Q'),
        "f3" => Some(b'R'),
        "f4" => Some(b'S'),
        _ => None,
    };
    if let Some(final_byte) = cursor.or(function) {
        let mut bytes = if modifier > 1 {
            let mut bytes = b"\x1b[1;".to_vec();
            push_decimal(&mut bytes, modifier);
            bytes
        } else if function.is_some() || mode.contains(Mode::APP_CURSOR) {
            b"\x1bO".to_vec()
        } else {
            b"\x1b[".to_vec()
        };
        bytes.push(final_byte);
        return Some(bytes);
    }
    let number = match key {
        "insert" => Some(2),
        "delete" => Some(3),
        "pageup" => Some(5),
        "pagedown" => Some(6),
        "f5" => Some(15),
        "f6" => Some(17),
        "f7" => Some(18),
        "f8" => Some(19),
        "f9" => Some(20),
        "f10" => Some(21),
        "f11" => Some(23),
        "f12" => Some(24),
        _ => None,
    };
    if let Some(number) = number {
        let mut bytes = b"\x1b[".to_vec();
        push_decimal(&mut bytes, number);
        if modifier > 1 {
            bytes.push(b';');
            push_decimal(&mut bytes, modifier);
        }
        bytes.push(b'~');
        return Some(bytes);
    }
    match key {
        "enter" if modifier > 1 && mode.intersects(Mode::KITTY_KEYBOARD_PROTOCOL) => {
            let mut bytes = b"\x1b[13;".to_vec();
            push_decimal(&mut bytes, modifier);
            bytes.push(b'u');
            Some(bytes)
        }
        "enter" if shift || alt => Some(vec![27, b'\r']),
        "enter" => Some(vec![b'\r']),
        "backspace" if alt => Some(vec![27, 127]),
        "backspace" => Some(vec![127]),
        "escape" => Some(vec![27]),
        "tab" if shift => Some(b"\x1b[Z".to_vec()),
        "tab" => Some(vec![b'\t']),
        _ if control => control_byte(key).map(|byte| if alt { vec![27, byte] } else { vec![byte] }),
        _ => None,
    }
}

fn control_byte(key: &str) -> Option<u8> {
    match key {
        "space" | "@" | "2" => Some(0),
        "[" => Some(27),
        "\\" => Some(28),
        "]" => Some(29),
        "^" | "6" => Some(30),
        "_" | "-" => Some(31),
        key if key.len() == 1 && key.as_bytes()[0].is_ascii_alphabetic() => {
            Some(key.as_bytes()[0].to_ascii_uppercase() & 0x1f)
        }
        _ => None,
    }
}

fn push_decimal(bytes: &mut Vec<u8>, number: usize) {
    if number >= 10 {
        push_decimal(bytes, number / 10);
    }
    bytes.push(b'0' + (number % 10) as u8);
}

#[cfg(test)]
mod tests {
    use super::super::keys::key_bytes;
    use rio_vt::crosswords::Mode;

    fn key(source: &'static str) -> gpui::Keystroke {
        gpui::Keystroke::parse(source).expect("valid test keystroke")
    }

    #[test]
    fn cursor_keys_cover_normal_application_and_modified_forms() {
        for (name, normal, application) in [
            ("up", b"\x1b[A".as_slice(), b"\x1bOA".as_slice()),
            ("down", b"\x1b[B", b"\x1bOB"),
            ("right", b"\x1b[C", b"\x1bOC"),
            ("left", b"\x1b[D", b"\x1bOD"),
            ("home", b"\x1b[H", b"\x1bOH"),
            ("end", b"\x1b[F", b"\x1bOF"),
        ] {
            assert_eq!(key_bytes(&key(name), Mode::empty()).as_deref(), Some(normal));
            assert_eq!(key_bytes(&key(name), Mode::APP_CURSOR).as_deref(), Some(application));
        }
        assert_eq!(key_bytes(&key("shift-up"), Mode::empty()), Some(b"\x1b[1;2A".to_vec()));
        assert_eq!(
            key_bytes(&key("ctrl-alt-up"), Mode::APP_CURSOR),
            Some(b"\x1b[1;7A".to_vec())
        );
    }

    #[test]
    fn numbered_keys_encode_plain_and_modified_sequences() {
        for (name, expected) in [
            ("insert", b"\x1b[2~".as_slice()),
            ("delete", b"\x1b[3~"),
            ("pageup", b"\x1b[5~"),
            ("pagedown", b"\x1b[6~"),
            ("f5", b"\x1b[15~"),
            ("f6", b"\x1b[17~"),
            ("f7", b"\x1b[18~"),
            ("f8", b"\x1b[19~"),
            ("f9", b"\x1b[20~"),
            ("f10", b"\x1b[21~"),
            ("f11", b"\x1b[23~"),
            ("f12", b"\x1b[24~"),
        ] {
            assert_eq!(key_bytes(&key(name), Mode::empty()).as_deref(), Some(expected));
        }
        assert_eq!(
            key_bytes(&key("ctrl-delete"), Mode::empty()),
            Some(b"\x1b[3;5~".to_vec())
        );
    }

    #[test]
    fn function_keys_one_through_four_encode_plain_and_modified_forms() {
        for (name, expected) in [
            ("f1", b"\x1bOP".as_slice()),
            ("f2", b"\x1bOQ"),
            ("f3", b"\x1bOR"),
            ("f4", b"\x1bOS"),
        ] {
            assert_eq!(key_bytes(&key(name), Mode::empty()).as_deref(), Some(expected));
        }
        assert_eq!(key_bytes(&key("alt-f1"), Mode::empty()), Some(b"\x1b[1;3P".to_vec()));
    }

    #[test]
    fn basic_keys_and_tab_shift_are_encoded() {
        for (name, expected) in [
            ("enter", b"\r".as_slice()),
            ("backspace", b"\x7f"),
            ("alt-backspace", b"\x1b\x7f"),
            ("escape", b"\x1b"),
            ("tab", b"\t"),
            ("shift-tab", b"\x1b[Z"),
        ] {
            assert_eq!(key_bytes(&key(name), Mode::empty()).as_deref(), Some(expected));
        }
    }

    #[test]
    fn control_combinations_map_to_control_bytes() {
        for (name, expected) in [
            ("ctrl-space", b"\0".as_slice()),
            ("ctrl-@", b"\0"),
            ("ctrl-2", b"\0"),
            ("ctrl-[", b"\x1b"),
            ("ctrl-\\", b"\x1c"),
            ("ctrl-]", b"\x1d"),
            ("ctrl-^", b"\x1e"),
            ("ctrl-6", b"\x1e"),
            ("ctrl-_", b"\x1f"),
            ("ctrl--", b"\x1f"),
            ("ctrl-a", b"\x01"),
            ("ctrl-f", b"\x06"),
            ("ctrl-z", b"\x1a"),
        ] {
            assert_eq!(key_bytes(&key(name), Mode::empty()).as_deref(), Some(expected));
        }
        assert_eq!(key_bytes(&key("ctrl-alt-a"), Mode::empty()), Some(b"\x1b\x01".to_vec()));
        assert_eq!(key_bytes(&key("ctrl-1"), Mode::empty()), None);
    }

    #[test]
    fn modified_enter_is_distinct_from_plain_enter() {
        assert_eq!(key_bytes(&key("shift-enter"), Mode::empty()), Some(b"\x1b\r".to_vec()));
        assert_eq!(key_bytes(&key("alt-enter"), Mode::empty()), Some(b"\x1b\r".to_vec()));
        assert_eq!(
            key_bytes(&key("shift-enter"), Mode::DISAMBIGUATE_ESC_CODES),
            Some(b"\x1b[13;2u".to_vec())
        );
        assert_eq!(
            key_bytes(&key("enter"), Mode::DISAMBIGUATE_ESC_CODES),
            Some(b"\r".to_vec())
        );
    }

    #[test]
    fn alt_prefix_uses_key_char_and_plain_letters_are_unhandled() {
        assert_eq!(
            key_bytes(&key("alt-a->á"), Mode::empty()),
            Some(b"\x1b\xc3\xa1".to_vec())
        );
        let mut no_character = key("alt-a");
        no_character.key_char = None;
        assert_eq!(key_bytes(&no_character, Mode::empty()), None);
        assert_eq!(key_bytes(&key("a"), Mode::empty()), None);
    }
}
