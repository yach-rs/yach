// Ported from gpui-rio 0.1.0 (src/adapter.rs), Apache-2.0:
// https://github.com/cachix/agentaps — modified for Yach.

use std::ops::Range;

use gpui::{
    App, Bounds, ClipboardItem, Context, ElementInputHandler, EntityInputHandler, EventEmitter, FocusHandle,
    InteractiveElement as _, IntoElement, KeyBinding, KeyDownEvent, Modifiers, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, NoAction, ParentElement as _, Pixels, Point, Render, ScrollEvent, Size, Styled as _,
    Subscription, Task, UTF16Selection, Window, canvas, div, point, px, size,
};
use rio_vt::{
    crosswords::{
        Mode,
        grid::Scroll,
        pos::{Column, Line, Pos, Side},
    },
    event::WindowSize,
    selection::{Selection, SelectionType},
};
use tokio::sync::{mpsc::UnboundedReceiver, watch};

use crate::application_runtime::TerminalSettings;
use crate::application_ui::theme::{terminal_font_override, terminal_style};

use super::{
    keys::{MouseReport, key_bytes, mouse_bytes},
    paint::{self, PaintCache},
    session::{SessionEvent, SessionReply, TerminalSession},
};

/// Key context of the terminal grid; keys it releases from application bindings reach the shell.
const KEY_CONTEXT: &str = "YachTerminal";

/// Releases Tab and Shift+Tab from Kit's focus navigation so completion and TUI selectors get them.
pub(super) fn bind_terminal_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("tab", NoAction, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-tab", NoAction, Some(KEY_CONTEXT)),
    ]);
}

/// Events emitted when the terminal child exits.
pub(super) enum TerminalViewEvent {
    /// The session's child process has exited.
    Exited,
}

/// The GPUI entity that owns input and presentation for one terminal session.
pub(super) struct TerminalView {
    pub(super) session: TerminalSession,
    pub(super) focus: FocusHandle,
    pub(super) bounds: Bounds<Pixels>,
    pub(super) grid_origin: Point<Pixels>,
    pub(super) cell: Size<Pixels>,
    pub(super) menu_frame: bool,
    pub(super) status_bar: bool,
    selecting: bool,
    scroll_delta: f32,
    mouse_button: Option<u8>,
    mouse_cell: Option<(usize, usize)>,
    pub(super) marked: String,
    pub(super) font_family: Option<String>,
    pub(super) font_size: Option<u16>,
    pub(super) paint_cache: PaintCache,
    _events: Task<()>,
    _focus_changes: Option<[Subscription; 2]>,
    _settings: Task<()>,
}

impl EventEmitter<TerminalViewEvent> for TerminalView {}

impl TerminalView {
    /// Creates the view and starts its event-driven session listener.
    pub(super) fn new(
        session: TerminalSession,
        mut events: UnboundedReceiver<SessionEvent>,
        initial: TerminalSettings,
        mut changes: watch::Receiver<Option<TerminalSettings>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let event_task = cx.spawn(async move |this, cx| {
            while let Some(event) = events.recv().await {
                let keep_running = this
                    .update(cx, |view, cx| match event {
                        SessionEvent::Wake => {
                            view.session.clear_dirty();
                            cx.notify();
                            true
                        }
                        SessionEvent::Reply(reply) => {
                            view.reply(reply, cx);
                            true
                        }
                        SessionEvent::Clipboard(text) => {
                            cx.write_to_clipboard(ClipboardItem::new_string(text));
                            true
                        }
                        SessionEvent::Exited => {
                            cx.emit(TerminalViewEvent::Exited);
                            cx.notify();
                            false
                        }
                    })
                    .unwrap_or(false);
                if !keep_running {
                    break;
                }
            }
        });

        let (font_family, font_size, menu_frame, status_bar) = {
            let current = changes.borrow_and_update();
            let settings = current.as_ref().unwrap_or(&initial);
            let (family, size) = Self::typography(settings, cx);
            (family, size, settings.allow_menu_flyover, settings.show_status_bar)
        };
        let settings_task = cx.spawn(async move |this, cx| {
            while changes.changed().await.is_ok() {
                let settings = changes.borrow_and_update().clone();
                if let Some(settings) = settings
                    && this
                        .update(cx, |view, cx| {
                            let (family, size) = Self::typography(&settings, cx);
                            if (
                                view.font_family.as_ref(),
                                view.font_size,
                                view.menu_frame,
                                view.status_bar,
                            ) != (
                                family.as_ref(),
                                size,
                                settings.allow_menu_flyover,
                                settings.show_status_bar,
                            ) {
                                view.font_family = family;
                                view.font_size = size;
                                view.menu_frame = settings.allow_menu_flyover;
                                view.status_bar = settings.show_status_bar;
                                cx.notify();
                            }
                        })
                        .is_err()
                {
                    break;
                }
            }
        });

        Self {
            session,
            focus: cx.focus_handle(),
            bounds: Bounds::default(),
            grid_origin: point(px(0.0), px(0.0)),
            cell: size(px(8.0), px(18.0)),
            menu_frame,
            status_bar,
            selecting: false,
            scroll_delta: 0.0,
            mouse_button: None,
            mouse_cell: None,
            marked: String::new(),
            font_family,
            font_size,
            paint_cache: PaintCache::default(),
            _events: event_task,
            _focus_changes: None,
            _settings: settings_task,
        }
    }

    fn typography(settings: &TerminalSettings, cx: &Context<Self>) -> (Option<String>, Option<u16>) {
        (
            terminal_font_override(settings.font_family.as_deref(), cx),
            settings.font_size.filter(|size| (1..=256).contains(size)),
        )
    }

    /// Focuses this terminal in the given window.
    pub(super) fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
    }

    fn reply(&self, reply: SessionReply, cx: &mut Context<Self>) {
        match reply {
            SessionReply::Text(text) => self.session.write(text.into_bytes()),
            SessionReply::Color { index, format } => {
                let colour = {
                    let grid = self.session.grid().lock();
                    paint::resolve_index(&grid, &terminal_style(cx), index)
                };
                self.session.write(format(colour).into_bytes());
            }
            SessionReply::TextAreaSize { format } => {
                let grid = self.session.grid().lock();
                let size = WindowSize {
                    rows: grid.screen_lines() as u16,
                    cols: grid.columns() as u16,
                    width: f32::from(self.bounds.size.width) as u16,
                    height: f32::from(self.bounds.size.height) as u16,
                };
                drop(grid);
                self.session.write(format(size).into_bytes());
            }
        }
    }

    fn input(&mut self, text: &str, paste: bool, cx: &mut Context<Self>) {
        let bracketed = {
            let mut grid = self.session.grid().lock();
            grid.scroll_display(Scroll::Bottom);
            grid.selection = None;
            paste && grid.mode().contains(Mode::BRACKETED_PASTE)
        };
        let mut bytes = if paste {
            let mut normalized = String::with_capacity(text.len());
            let mut chars = text.chars().peekable();
            while let Some(character) = chars.next() {
                match character {
                    '\u{1b}' => {}
                    '\r' if chars.peek() == Some(&'\n') => {
                        chars.next();
                        normalized.push('\r');
                    }
                    '\n' => normalized.push('\r'),
                    _ => normalized.push(character),
                }
            }
            normalized.into_bytes()
        } else {
            text.as_bytes().to_vec()
        };
        if bracketed {
            let mut wrapped = b"\x1b[200~".to_vec();
            wrapped.append(&mut bytes);
            wrapped.extend_from_slice(b"\x1b[201~");
            bytes = wrapped;
        }
        self.session.write(bytes);
        cx.notify();
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        let clipboard_modifier = if cfg!(target_os = "macos") {
            key.modifiers.platform
        } else {
            key.modifiers.control && key.modifiers.shift
        };
        if clipboard_modifier && key.key.eq_ignore_ascii_case("v") {
            if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                self.input(&text, true, cx);
            }
            cx.stop_propagation();
            return;
        }
        if clipboard_modifier && key.key.eq_ignore_ascii_case("c") {
            if let Some(text) = self.session.grid().lock().selection_to_string() {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
            cx.stop_propagation();
            return;
        }
        if key.modifiers.platform {
            return;
        }
        let mode = self.session.grid().lock().mode();
        if let Some(bytes) = key_bytes(key, mode) {
            self.session.grid().lock().scroll_display(Scroll::Bottom);
            self.session.write(bytes);
            cx.stop_propagation();
            cx.notify();
        }
    }

    /// The zero-based viewport cell under a window point, clamped to the grid.
    fn cell_at(&self, point: Point<Pixels>) -> (usize, usize) {
        let grid = self.session.grid().lock();
        let row = (f32::from(point.y - self.grid_origin.y) / f32::from(self.cell.height)).floor() as i32;
        let column = (f32::from(point.x - self.grid_origin.x) / f32::from(self.cell.width)).floor() as i32;
        (
            column.clamp(0, grid.columns().max(1) as i32 - 1) as usize,
            row.clamp(0, grid.screen_lines().max(1) as i32 - 1) as usize,
        )
    }

    fn position(&self, point: Point<Pixels>) -> Pos {
        let (column, row) = self.cell_at(point);
        let offset = self.session.grid().lock().display_offset() as i32;
        Pos::new(Line(row as i32 - offset), Column(column))
    }

    /// The link under a window point: an explicit terminal hyperlink, else a web address in the row.
    fn url_at(&self, point: Point<Pixels>) -> Option<String> {
        let pos = self.position(point);
        let grid = self.session.grid().lock();
        let link = grid.grid[pos]
            .extras_id_checked()
            .and_then(|id| grid.grid.extras_table.get(id))
            .and_then(|extras| extras.hyperlink.as_ref());
        if let Some(link) = link {
            return Some(link.uri().to_owned());
        }
        let row: Vec<char> = (0..grid.columns())
            .map(|column| grid.grid[Pos::new(pos.row, Column(column))].c())
            .collect();
        url_in_row(&row, pos.col.0)
    }

    /// Whether the running program asked for mouse events; Shift keeps the mouse for selection.
    fn mouse_mode(&self, modifiers: Modifiers) -> Option<Mode> {
        let mode = self.session.grid().lock().mode();
        (mode.intersects(Mode::MOUSE_MODE) && !modifiers.shift).then_some(mode)
    }

    fn report_mouse(&self, mode: Mode, code: u8, motion: bool, pressed: bool, event: (Point<Pixels>, Modifiers)) {
        let (column, row) = self.cell_at(event.0);
        let report = MouseReport {
            code,
            motion,
            pressed,
            column,
            row,
        };
        if let Some(bytes) = mouse_bytes(report, event.1, mode) {
            self.session.write(bytes);
        }
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus(window, cx);
        if event.button == MouseButton::Left
            && event.modifiers.secondary(cx)
            && let Some(url) = self.url_at(event.position)
        {
            cx.open_url(&url);
            return;
        }
        if let Some(mode) = self.mouse_mode(event.modifiers) {
            if let Some(code) = button_code(event.button) {
                self.mouse_button = Some(code);
                self.mouse_cell = Some(self.cell_at(event.position));
                self.report_mouse(mode, code, false, true, (event.position, event.modifiers));
            }
            return;
        }
        if event.button == MouseButton::Left {
            let position = self.position(event.position);
            let selection_type = if event.modifiers.shift && event.click_count == 2 {
                SelectionType::Semantic
            } else {
                SelectionType::Simple
            };
            self.session.grid().lock().selection = Some(Selection::new(selection_type, position, Side::Left));
            self.selecting = true;
            cx.notify();
        }
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.selecting = false;
        let Some(code) = self.mouse_button.take() else {
            return;
        };
        let mode = self.session.grid().lock().mode();
        if mode.intersects(Mode::MOUSE_MODE) && !mode.contains(Mode::MOUSE_REPORT_X10) {
            self.report_mouse(mode, code, false, false, (event.position, event.modifiers));
        }
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(mode) = self.mouse_mode(event.modifiers) {
            let wanted =
                mode.contains(Mode::MOUSE_MOTION) || (mode.contains(Mode::MOUSE_DRAG) && self.mouse_button.is_some());
            let cell = self.cell_at(event.position);
            if wanted && self.mouse_cell != Some(cell) {
                self.mouse_cell = Some(cell);
                let code = self.mouse_button.unwrap_or(3);
                self.report_mouse(mode, code, true, true, (event.position, event.modifiers));
            }
            return;
        }
        if self.selecting && event.pressed_button == Some(MouseButton::Left) {
            let position = self.position(event.position);
            if let Some(selection) = &mut self.session.grid().lock().selection {
                selection.update(position, Side::Right);
            }
            cx.notify();
        } else {
            self.selecting = false;
        }
    }

    fn scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let delta = event.delta.pixel_delta(self.cell.height).y;
        self.scroll_delta += f32::from(delta) / f32::from(self.cell.height);
        let lines = self.scroll_delta.trunc() as i32;
        self.scroll_delta -= lines as f32;
        cx.stop_propagation();
        if lines == 0 {
            return;
        }
        let mode = self.session.grid().lock().mode();
        if let Some(mode) = self.mouse_mode(event.modifiers) {
            let code = if lines > 0 { 64 } else { 65 };
            for _ in 0..lines.unsigned_abs() {
                self.report_mouse(mode, code, false, true, (event.position, event.modifiers));
            }
        } else if mode.contains(Mode::ALT_SCREEN | Mode::ALTERNATE_SCROLL) && !event.modifiers.shift {
            let prefix: &[u8] = if mode.contains(Mode::APP_CURSOR) {
                b"\x1bO"
            } else {
                b"\x1b["
            };
            let mut bytes = Vec::new();
            for _ in 0..lines.unsigned_abs() {
                bytes.extend_from_slice(prefix);
                bytes.push(if lines > 0 { b'A' } else { b'B' });
            }
            self.session.write(bytes);
        } else {
            self.session
                .grid()
                .lock()
                .scroll_display(Scroll::Delta(lines));
            cx.notify();
        }
    }
}

/// Finds the `http(s)` address that covers `column`, without trailing sentence punctuation.
fn url_in_row(row: &[char], column: usize) -> Option<String> {
    let part = |character: &char| {
        !character.is_whitespace()
            && !matches!(
                character,
                '\0' | '"' | '<' | '>' | '\'' | '`' | '{' | '}' | '|' | '\\' | '^' | '\u{2500}'..='\u{259f}'
            )
    };
    if !row.get(column).is_some_and(part) {
        return None;
    }
    let start = row[..column]
        .iter()
        .rposition(|character| !part(character))
        .map_or(0, |index| index + 1);
    let end = row[column..]
        .iter()
        .position(|character| !part(character))
        .map_or(row.len(), |index| column + index);
    let token: String = row[start..end].iter().collect();
    let scheme = token.find("https://").or_else(|| token.find("http://"))?;
    if token[..scheme].chars().count() > column - start {
        return None;
    }
    let url = token[scheme..].trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']']);
    (url.len() > "https://".len()).then(|| url.to_owned())
}

fn button_code(button: MouseButton) -> Option<u8> {
    match button {
        MouseButton::Left => Some(0),
        MouseButton::Middle => Some(1),
        MouseButton::Right => Some(2),
        MouseButton::Navigate(_) => None,
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self._focus_changes.is_none() {
            // The painted cursor depends on focus, and a cached view repaints only when notified.
            self._focus_changes = Some([
                cx.on_focus(&self.focus, window, |_, _, cx| cx.notify()),
                cx.on_blur(&self.focus, window, |_, _, cx| cx.notify()),
            ]);
        }
        let entity = cx.entity();
        let paint_entity = entity.clone();
        let focus = self.focus.clone();
        div()
            .id("terminal-view")
            .key_context(KEY_CONTEXT)
            .size_full()
            .overflow_hidden()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .on_any_mouse_down(cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_scroll(cx.listener(Self::scroll))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        window.handle_input(&focus, ElementInputHandler::new(bounds, entity.clone()), cx);
                        paint_entity.update(cx, |view, cx| paint::paint(view, bounds, window, cx));
                    },
                )
                .size_full(),
            )
    }
}

impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let utf16: Vec<_> = self.marked.encode_utf16().collect();
        let slice = utf16.get(range.clone())?;
        *actual = Some(range);
        Some(String::from_utf16_lossy(slice))
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let end = self.marked.encode_utf16().count();
        Some(UTF16Selection {
            range: end..end,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        (!self.marked.is_empty()).then(|| 0..self.marked.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked.clear();
        cx.notify();
    }

    fn replace_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        self.marked.clear();
        self.input(text, false, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = text.to_owned();
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let cursor = self.session.grid().lock().cursor();
        Some(Bounds::new(
            self.grid_origin
                + point(
                    self.cell.width * cursor.pos.col.0,
                    self.cell.height * cursor.pos.row.0 as f32,
                ),
            self.cell,
        ))
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}
