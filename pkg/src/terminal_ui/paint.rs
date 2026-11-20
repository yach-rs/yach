// Ported from gpui-rio 0.1.0 (src/adapter.rs), Apache-2.0:
// https://github.com/cachix/agentaps — modified for Yach.

use gpui::{
    App, Bounds, Font, FontStyle, FontWeight, PathBuilder, Pixels, Point, ShapedLine, Size, StrikethroughStyle,
    TextAlign, TextRun, UnderlineStyle, Window, fill, point, px, size,
};
use rio_vt::{
    ansi::CursorShape,
    config::colors::{AnsiColor, ColorRgb},
    crosswords::{
        Crosswords, TermDamage,
        pos::{Column, CursorState, Line, Pos},
        square::Wide,
        style::StyleFlags,
    },
    event::WindowSize,
    selection::SelectionRange,
};

use crate::application_ui::theme::{TerminalStyle, terminal_font, terminal_paint, terminal_style};

use super::{session::Listener, view::TerminalView};

/// Paints the terminal grid into its full-size canvas.
pub(super) fn paint(view: &mut TerminalView, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    let style = terminal_style(cx);
    view.bounds = bounds;
    let font_size = normalized_font_size(view.font_size.map_or(style.font_size, f32::from));
    let base_font = terminal_font(&style, view.font_family.as_deref());
    view.cell = cell_metrics(&base_font, font_size, style.foreground, window);
    let (columns, rows) = grid_dimensions(bounds, view.cell);
    resize_grid(view, bounds, columns, rows);
    window.paint_quad(fill(bounds, terminal_paint(style.background)));
    view.grid_origin = bounds.origin + grid_offset(bounds, view.cell, columns, rows, view.menu_frame, view.status_bar);
    let grid_bounds = Bounds::new(view.grid_origin, bounds.size);

    let focused = view.focus.is_focused(window);
    let mut grid = view.session.grid().lock();
    let selection = grid
        .selection
        .as_ref()
        .and_then(|selection| selection.to_range(&grid));
    let cursor = grid.cursor();
    let offset = grid.display_offset() as i32;
    let frame = PaintFrame {
        selection: selection.as_ref(),
        cursor: &cursor,
        offset,
        rows,
        columns,
        focused,
        bounds: grid_bounds,
        cell: view.cell,
        style: &style,
        base_font: &base_font,
        font_size,
    };
    let key = PaintKey {
        style: style.clone(),
        font: base_font.clone(),
        font_size,
        cell: view.cell,
        columns,
        offset,
        selection,
    };
    let dirty = view.paint_cache.dirty_rows(&mut grid, &frame, key);
    for (row, row_paint) in view.paint_cache.rows.iter_mut().enumerate() {
        if dirty[row] {
            row_paint.collect(&grid, &frame, row);
        }
    }
    grid.reset_damage();
    grid.damage_event_in_flight = false;
    drop(grid);
    paint_cells(&mut view.paint_cache, &dirty, &frame, window, cx);

    if focused && !view.marked.is_empty() {
        paint_marked_text(view, &frame, window, cx);
    }
}

struct PaintFrame<'a> {
    selection: Option<&'a SelectionRange>,
    cursor: &'a CursorState,
    offset: i32,
    rows: usize,
    columns: usize,
    focused: bool,
    bounds: Bounds<Pixels>,
    cell: Size<Pixels>,
    style: &'a TerminalStyle,
    base_font: &'a Font,
    font_size: Pixels,
}

fn normalized_font_size(value: f32) -> Pixels {
    px(if value.is_finite() {
        value.clamp(1.0, 256.0)
    } else {
        13.0
    })
}

fn cell_metrics(base_font: &Font, font_size: Pixels, foreground: ColorRgb, window: &mut Window) -> Size<Pixels> {
    let run = TextRun {
        len: 1,
        font: base_font.clone(),
        color: terminal_paint(foreground),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let measured = window
        .text_system()
        .shape_line("M".into(), font_size, &[run], None);
    size(measured.width.max(px(1.0)), (font_size * 1.35).ceil())
}

fn grid_dimensions(bounds: Bounds<Pixels>, cell: Size<Pixels>) -> (usize, usize) {
    let columns = (f32::from(bounds.size.width) / f32::from(cell.width))
        .floor()
        .clamp(2.0, 1000.0) as usize;
    let rows = (f32::from(bounds.size.height) / f32::from(cell.height))
        .floor()
        .clamp(1.0, 1000.0) as usize;
    (columns, rows)
}

/// Places whole cells within the canvas without changing the PTY dimensions.
fn grid_offset(
    bounds: Bounds<Pixels>,
    cell: Size<Pixels>,
    columns: usize,
    rows: usize,
    menu_frame: bool,
    status_bar: bool,
) -> Point<Pixels> {
    let horizontal = (bounds.size.width - cell.width * columns).max(px(0.0));
    let vertical = (bounds.size.height - cell.height * rows).max(px(0.0));
    if menu_frame {
        point(horizontal / 2.0, vertical / 2.0)
    } else if status_bar {
        point(px(0.0), vertical)
    } else {
        point(px(0.0), px(0.0))
    }
}

#[cfg(test)]
mod placement_tests {
    use gpui::{Bounds, point, px, size};

    use super::{grid_dimensions, grid_offset};

    #[test]
    fn bottom_anchors_without_menu_and_centers_with_menu() {
        let bounds = Bounds::new(point(px(20.0), px(30.0)), size(px(105.0), px(67.0)));
        let cell = size(px(10.0), px(20.0));
        let (columns, rows) = grid_dimensions(bounds, cell);
        assert_eq!((columns, rows), (10, 3));
        assert_eq!(
            grid_offset(bounds, cell, columns, rows, false, true),
            point(px(0.0), px(7.0))
        );
        assert_eq!(
            grid_offset(bounds, cell, columns, rows, true, false),
            point(px(2.5), px(3.5))
        );
        assert_eq!(
            grid_offset(bounds, cell, columns, rows, true, true),
            point(px(2.5), px(3.5))
        );
        assert_eq!(
            grid_offset(bounds, cell, columns, rows, false, false),
            point(px(0.0), px(0.0))
        );
    }

    #[test]
    fn undersized_canvas_does_not_produce_negative_offsets() {
        let bounds = Bounds::new(point(px(0.0), px(0.0)), size(px(5.0), px(5.0)));
        let cell = size(px(10.0), px(20.0));
        let (columns, rows) = grid_dimensions(bounds, cell);
        assert_eq!(
            grid_offset(bounds, cell, columns, rows, true, true),
            point(px(0.0), px(0.0))
        );
    }
}

fn resize_grid(view: &TerminalView, bounds: Bounds<Pixels>, columns: usize, rows: usize) {
    let needs_resize = {
        let grid = view.session.grid().lock();
        columns != grid.columns() || rows != grid.screen_lines()
    };
    if needs_resize {
        // TerminalSession::resize locks the grid, so this call must follow the short comparison lock.
        view.session.resize(WindowSize {
            rows: rows as u16,
            cols: columns as u16,
            width: f32::from(bounds.size.width) as u16,
            height: f32::from(bounds.size.height) as u16,
        });
    }
}

/// Everything a painted row depends on besides its own cells and the cursor.
#[derive(PartialEq)]
struct PaintKey {
    style: TerminalStyle,
    font: Font,
    font_size: Pixels,
    cell: Size<Pixels>,
    columns: usize,
    offset: i32,
    selection: Option<SelectionRange>,
}

/// Rows retained between frames, so only rows the terminal reports as changed are rebuilt.
#[derive(Default)]
pub(super) struct PaintCache {
    key: Option<PaintKey>,
    cursor: Option<(bool, Pos, CursorShape)>,
    rows: Vec<RowPaint>,
}

impl PaintCache {
    /// Marks the rows to rebuild: all of them when the key changed, else damaged and cursor rows.
    fn dirty_rows(&mut self, grid: &mut Crosswords<Listener>, frame: &PaintFrame<'_>, key: PaintKey) -> Vec<bool> {
        let reusable = self.key.as_ref() == Some(&key) && self.rows.len() == frame.rows;
        let mut dirty = vec![!reusable; frame.rows];
        if reusable {
            match grid.damage() {
                TermDamage::Full => dirty.fill(true),
                TermDamage::Partial(lines) => {
                    for line in lines {
                        if let Some(row) = dirty.get_mut(line.line) {
                            *row = true;
                        }
                    }
                }
            }
        }
        let cursor = Some((frame.focused, frame.cursor.pos, frame.cursor.content));
        if self.cursor != cursor {
            for (_, pos, _) in self.cursor.iter().chain(&cursor) {
                if let Some(row) = dirty.get_mut(pos.row.0 as usize) {
                    *row = true;
                }
            }
        }
        self.key = Some(key);
        self.cursor = cursor;
        self.rows.resize_with(frame.rows, RowPaint::default);
        dirty
    }
}

fn paint_cells(cache: &mut PaintCache, dirty: &[bool], frame: &PaintFrame<'_>, window: &mut Window, cx: &mut App) {
    for (row, row_paint) in cache.rows.iter_mut().enumerate() {
        if dirty[row] {
            row_paint.shape(frame, window);
        }
        row_paint.paint(frame, row, window, cx);
    }
}

/// One row's paint work, batched so a row costs a few shaped lines instead of one per cell.
#[derive(Default)]
pub(super) struct RowPaint {
    backgrounds: Vec<BackgroundRun>,
    texts: Vec<TextBatch>,
    lines: Vec<(usize, ShapedLine)>,
    /// Cells drawn as geometry sized to the cell (column, character, colour) instead of font glyphs.
    shapes: Vec<(usize, char, ColorRgb)>,
    /// Whether the last text batch can still take the next cell.
    open: bool,
    cursor: Option<(usize, usize)>,
}

struct BackgroundRun {
    column: usize,
    cells: usize,
    color: ColorRgb,
}

struct TextBatch {
    column: usize,
    text: String,
    /// Byte length up to the last visible character; trailing blanks are not shaped.
    visible: usize,
    flags: StyleFlags,
    foreground: ColorRgb,
    /// Single-cell characters are pinned to the grid; wide and combined cells shape freely.
    grid_aligned: bool,
}

impl RowPaint {
    fn collect(&mut self, grid: &Crosswords<Listener>, frame: &PaintFrame<'_>, row: usize) {
        self.backgrounds.clear();
        self.texts.clear();
        self.shapes.clear();
        self.open = false;
        self.cursor = None;
        for column in 0..frame.columns {
            self.collect_cell(grid, frame, row, column);
        }
    }

    fn collect_cell(&mut self, grid: &Crosswords<Listener>, frame: &PaintFrame<'_>, row: usize, column: usize) {
        let pos = Pos::new(Line(row as i32 - frame.offset), Column(column));
        let square = grid.grid[pos];
        if square.wide() == Wide::Spacer {
            return;
        }
        let cell_style = grid.grid.style_of(&square);
        let flags = cell_style.flags;
        let (foreground, background) = cell_colors(grid, frame.style, cell_style.fg, cell_style.bg, flags);
        let selected = frame
            .selection
            .is_some_and(|selection| selection.contains(pos));
        let cursor_here = frame.focused
            && frame.cursor.content != CursorShape::Hidden
            && frame.cursor.pos == Pos::new(Line(row as i32), Column(column))
            && frame.offset == 0;
        let (foreground, background) = if selected || (cursor_here && frame.cursor.content == CursorShape::Block) {
            (background, foreground)
        } else {
            (foreground, background)
        };
        let cells = if square.wide() == Wide::Wide { 2 } else { 1 };
        if cursor_here {
            self.cursor = Some((column, cells));
        }
        if background != frame.style.background {
            match self.backgrounds.last_mut() {
                Some(run) if run.color == background && run.column + run.cells == column => run.cells += cells,
                _ => self.backgrounds.push(BackgroundRun {
                    column,
                    cells,
                    color: background,
                }),
            }
        }
        self.collect_text(grid, pos, cells, flags, foreground);
    }

    fn collect_text(
        &mut self,
        grid: &Crosswords<Listener>,
        pos: Pos,
        cells: usize,
        flags: StyleFlags,
        foreground: ColorRgb,
    ) {
        let mut characters = grid.grid.cell_text(pos);
        let base = match characters.next() {
            Some('\0') | None => ' ',
            Some(_) if flags.contains(StyleFlags::HIDDEN) => ' ',
            Some(character) => character,
        };
        let flags = flags
            & (StyleFlags::BOLD
                | StyleFlags::ITALIC
                | StyleFlags::ALL_UNDERLINES
                | StyleFlags::UNDERCURL
                | StyleFlags::STRIKEOUT);
        let decorated = flags.intersects(StyleFlags::ALL_UNDERLINES | StyleFlags::STRIKEOUT);
        let mut marks = characters.peekable();
        if cells == 1 && marks.peek().is_none() {
            let shape = is_cell_shape(base);
            if shape {
                self.shapes.push((pos.col.0, base, foreground));
            }
            if shape || (base == ' ' && !decorated) {
                if self.open
                    && let Some(batch) = self.texts.last_mut()
                {
                    batch.text.push(' ');
                }
                return;
            }
            match self.texts.last_mut() {
                Some(batch) if self.open && batch.flags == flags && batch.foreground == foreground => {
                    batch.text.push(base);
                    batch.visible = batch.text.len();
                }
                _ => {
                    self.texts.push(TextBatch {
                        column: pos.col.0,
                        text: base.to_string(),
                        visible: base.len_utf8(),
                        flags,
                        foreground,
                        grid_aligned: true,
                    });
                    self.open = true;
                }
            }
            return;
        }
        let mut text = base.to_string();
        text.extend(marks);
        self.texts.push(TextBatch {
            column: pos.col.0,
            visible: text.len(),
            text,
            flags,
            foreground,
            grid_aligned: false,
        });
        self.open = false;
    }

    /// Shapes the collected text once; the result is reused until the row changes.
    fn shape(&mut self, frame: &PaintFrame<'_>, window: &mut Window) {
        self.lines.clear();
        for batch in &mut self.texts {
            batch.text.truncate(batch.visible);
            self.lines
                .push((batch.column, shape_text(frame, batch, window)));
        }
        self.texts.clear();
    }

    fn paint(&self, frame: &PaintFrame<'_>, row: usize, window: &mut Window, cx: &mut App) {
        let origin = |column: usize| frame.bounds.origin + point(frame.cell.width * column, frame.cell.height * row);
        for run in &self.backgrounds {
            window.paint_quad(fill(
                Bounds::new(
                    origin(run.column),
                    size(frame.cell.width * run.cells, frame.cell.height),
                ),
                terminal_paint(run.color),
            ));
        }
        for &(column, character, color) in &self.shapes {
            CellCanvas::new(window, origin(column), frame.cell, color).draw(character);
        }
        for (column, line) in &self.lines {
            let _ = line.paint(origin(*column), frame.cell.height, TextAlign::Left, None, window, cx);
        }
        if let Some((column, cells)) = self.cursor {
            paint_cursor(
                window,
                frame.cursor.content,
                origin(column),
                frame.cell.width * cells,
                frame.cell.height,
                frame.style.foreground,
            );
        }
    }
}

fn cell_colors(
    grid: &Crosswords<Listener>,
    style: &TerminalStyle,
    foreground: AnsiColor,
    background: AnsiColor,
    flags: StyleFlags,
) -> (ColorRgb, ColorRgb) {
    let mut foreground = resolve_color(grid, style, foreground);
    let mut background = resolve_color(grid, style, background);
    if flags.contains(StyleFlags::INVERSE) {
        std::mem::swap(&mut foreground, &mut background);
    }
    if flags.contains(StyleFlags::DIM) {
        foreground = foreground * 0.66;
    }
    (foreground, background)
}

fn shape_text(frame: &PaintFrame<'_>, batch: &mut TextBatch, window: &mut Window) -> ShapedLine {
    let mut font = frame.base_font.clone();
    if batch.flags.contains(StyleFlags::BOLD) {
        font.weight = FontWeight::BOLD;
    }
    if batch.flags.contains(StyleFlags::ITALIC) {
        font.style = FontStyle::Italic;
    }
    let color = terminal_paint(batch.foreground);
    let run = TextRun {
        len: batch.text.len(),
        font,
        color,
        background_color: None,
        underline: batch
            .flags
            .intersects(StyleFlags::ALL_UNDERLINES)
            .then_some(UnderlineStyle {
                color: Some(color),
                thickness: px(1.0),
                wavy: batch.flags.contains(StyleFlags::UNDERCURL),
            }),
        strikethrough: batch
            .flags
            .contains(StyleFlags::STRIKEOUT)
            .then_some(StrikethroughStyle {
                color: Some(color),
                thickness: px(1.0),
            }),
    };
    window.text_system().shape_line(
        std::mem::take(&mut batch.text).into(),
        frame.font_size,
        &[run],
        batch.grid_aligned.then_some(frame.cell.width),
    )
}

fn paint_cursor(
    window: &mut Window,
    shape: CursorShape,
    origin: Point<Pixels>,
    width: Pixels,
    height: Pixels,
    foreground: ColorRgb,
) {
    let rect = match shape {
        CursorShape::Beam => Bounds::new(origin, size(px(2.0), height)),
        CursorShape::Underline => Bounds::new(origin + point(px(0.0), height - px(2.0)), size(width, px(2.0))),
        _ => return,
    };
    window.paint_quad(fill(rect, terminal_paint(foreground)));
}

fn paint_marked_text(view: &TerminalView, frame: &PaintFrame<'_>, window: &mut Window, cx: &mut App) {
    let text = view.marked.replace(['\n', '\r'], " ");
    let foreground = terminal_paint(frame.style.foreground);
    let run = TextRun {
        len: text.len(),
        font: frame.base_font.clone(),
        color: foreground,
        background_color: Some(terminal_paint(frame.style.background)),
        underline: Some(UnderlineStyle {
            color: None,
            thickness: px(1.0),
            wavy: false,
        }),
        strikethrough: None,
    };
    let line = window
        .text_system()
        .shape_line(text.into(), frame.font_size, &[run], None);
    let origin = frame.bounds.origin
        + point(
            view.cell.width * frame.cursor.pos.col.0,
            view.cell.height * frame.cursor.pos.row.0 as f32,
        );
    let _ = line.paint(origin, view.cell.height, TextAlign::Left, None, window, cx);
}

fn resolve_color(grid: &Crosswords<Listener>, style: &TerminalStyle, color: AnsiColor) -> ColorRgb {
    match color {
        AnsiColor::Spec(color) => color,
        AnsiColor::Indexed(index) => resolve_index(grid, style, index as usize),
        AnsiColor::Named(color) => resolve_index(grid, style, color as usize),
    }
}

/// Resolves OSC overrides before using the active theme palette.
pub(super) fn resolve_index(grid: &Crosswords<Listener>, style: &TerminalStyle, index: usize) -> ColorRgb {
    if index < 269
        && let Some(color) = grid.colors()[index]
    {
        return ColorRgb::from_color_arr(color);
    }
    style.color(index)
}

/// Box drawing, block elements and Powerline separators must meet their neighbours exactly,
/// which font glyphs do not when the cell is taller or wider than the glyph.
fn is_cell_shape(character: char) -> bool {
    matches!(character, '\u{2500}'..='\u{259f}' | '\u{e0b0}'..='\u{e0bf}')
}

/// Arm weights of U+2500..U+257F as hex nibbles `up right down left`:
/// 0 none, 1 light, 2 heavy, 3 double. Dashes, arcs and diagonals are zero and drawn separately.
const BOX_ARMS: [u16; 128] = [
    0x0101, 0x0202, 0x1010, 0x2020, 0, 0, 0, 0, 0, 0, 0, 0, 0x0110, 0x0210, 0x0120, 0x0220, 0x0011, 0x0012, 0x0021,
    0x0022, 0x1100, 0x1200, 0x2100, 0x2200, 0x1001, 0x1002, 0x2001, 0x2002, 0x1110, 0x1210, 0x2110, 0x1120, 0x2120,
    0x2210, 0x1220, 0x2220, 0x1011, 0x1012, 0x2011, 0x1021, 0x2021, 0x2012, 0x1022, 0x2022, 0x0111, 0x0112, 0x0211,
    0x0212, 0x0121, 0x0122, 0x0221, 0x0222, 0x1101, 0x1102, 0x1201, 0x1202, 0x2101, 0x2102, 0x2201, 0x2202, 0x1111,
    0x1112, 0x1211, 0x1212, 0x2111, 0x1121, 0x2121, 0x2112, 0x2211, 0x1122, 0x1221, 0x2212, 0x1222, 0x2122, 0x2221,
    0x2222, 0, 0, 0, 0, 0x0303, 0x3030, 0x0310, 0x0130, 0x0330, 0x0013, 0x0031, 0x0033, 0x1300, 0x3100, 0x3300, 0x1003,
    0x3001, 0x3003, 0x1310, 0x3130, 0x3330, 0x1013, 0x3031, 0x3033, 0x0313, 0x0131, 0x0333, 0x1303, 0x3101, 0x3303,
    0x1313, 0x3131, 0x3333, 0, 0, 0, 0, 0, 0, 0, 0x0001, 0x1000, 0x0100, 0x0010, 0x0002, 0x2000, 0x0200, 0x0020,
    0x0201, 0x1020, 0x0102, 0x2010,
];

/// Draws one cell's shape on device-pixel boundaries so adjacent cells join without seams.
struct CellCanvas<'a> {
    window: &'a mut Window,
    color: ColorRgb,
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    /// Near edge of the three line-width tracks that run through the cell centre on each axis.
    track_x: f32,
    track_y: f32,
    line: f32,
}

impl<'a> CellCanvas<'a> {
    fn new(window: &'a mut Window, origin: Point<Pixels>, cell: Size<Pixels>, color: ColorRgb) -> Self {
        let scale = window.scale_factor();
        let snap = |value: f32| (value * scale).round() / scale;
        let (x, y) = (f32::from(origin.x), f32::from(origin.y));
        let (left, top) = (snap(x), snap(y));
        let (right, bottom) = (snap(x + f32::from(cell.width)), snap(y + f32::from(cell.height)));
        let line = (f32::from(cell.width) / 8.0 * scale).round().max(1.0) / scale;
        Self {
            window,
            color,
            left,
            top,
            right,
            bottom,
            track_x: snap((left + right) / 2.0 - 1.5 * line),
            track_y: snap((top + bottom) / 2.0 - 1.5 * line),
            line,
        }
    }

    fn draw(&mut self, character: char) {
        let code = character as u32;
        match character {
            '\u{2500}'..='\u{257f}' => self.box_drawing((code - 0x2500) as usize),
            '\u{2580}'..='\u{259f}' => self.block(code - 0x2580),
            _ => self.powerline(code - 0xe0b0),
        }
    }

    fn rect(&mut self, left: f32, top: f32, right: f32, bottom: f32) {
        self.rect_with_opacity(left, top, right, bottom, 1.0);
    }

    fn rect_with_opacity(&mut self, left: f32, top: f32, right: f32, bottom: f32, opacity: f32) {
        if right > left && bottom > top {
            self.window.paint_quad(fill(
                Bounds::new(point(px(left), px(top)), size(px(right - left), px(bottom - top))),
                terminal_paint(self.color).opacity(opacity),
            ));
        }
    }

    fn polygon(&mut self, points: &[(f32, f32)]) {
        let mut path = PathBuilder::fill();
        self.trace(&mut path, points);
        path.close();
        self.finish(path);
    }

    fn stroke(&mut self, points: &[(f32, f32)]) {
        let mut path = PathBuilder::stroke(px(self.line));
        self.trace(&mut path, points);
        self.finish(path);
    }

    fn trace(&self, path: &mut PathBuilder, points: &[(f32, f32)]) {
        for (index, &(x, y)) in points.iter().enumerate() {
            if index == 0 {
                path.move_to(point(px(x), px(y)));
            } else {
                path.line_to(point(px(x), px(y)));
            }
        }
    }

    fn finish(&mut self, path: PathBuilder) {
        if let Ok(path) = path.build() {
            self.window.paint_path(path, terminal_paint(self.color));
        }
    }

    fn box_drawing(&mut self, index: usize) {
        match index {
            0x04..=0x0b | 0x4c..=0x4f => self.dashes(index),
            0x6d..=0x70 => self.arc(index),
            0x71..=0x73 => {
                let (left, top, right, bottom) = (self.left, self.top, self.right, self.bottom);
                if index != 0x72 {
                    self.stroke(&[(left, bottom), (right, top)]);
                }
                if index != 0x71 {
                    self.stroke(&[(left, top), (right, bottom)]);
                }
            }
            _ => self.arms(BOX_ARMS[index]),
        }
    }

    fn arms(&mut self, packed: u16) {
        let arms = [12, 8, 4, 0].map(|shift| (packed >> shift) & 0xf);
        for (direction, &weight) in arms.iter().enumerate() {
            let [near, far] = if direction < 2 {
                [arms[(direction + 3) % 4], arms[(direction + 1) % 4]]
            } else {
                [arms[(direction + 1) % 4], arms[(direction + 3) % 4]]
            };
            let through = if arms[(direction + 2) % 4] == 0 { 1.5 } else { 2.0 };
            let joined = |arm: u16| if arm == 1 { 2.0 } else { 3.0 };
            let side = |same: u16, opposite: u16| match (same, opposite) {
                (3, _) => 1.0,
                (0, 0) => through,
                (0, arm) | (arm, _) => joined(arm),
            };
            match weight {
                0 => {}
                3 => {
                    self.arm(direction, 0.0, 1.0, side(near, far));
                    self.arm(direction, 2.0, 3.0, side(far, near));
                }
                _ => {
                    let depth = match near.max(far) {
                        0 => through,
                        arm => joined(arm),
                    };
                    let (from, to) = if weight == 1 { (1.0, 2.0) } else { (0.0, 3.0) };
                    self.arm(direction, from, to, depth);
                }
            }
        }
    }

    /// Draws one line of an arm: `from..to` are track offsets across it, `depth` how far into
    /// the centre tracks it reaches, both in line widths.
    fn arm(&mut self, direction: usize, from: f32, to: f32, depth: f32) {
        let line = self.line;
        let (x, y) = (self.track_x, self.track_y);
        match direction {
            0 => self.rect(x + from * line, self.top, x + to * line, y + depth * line),
            1 => self.rect(x + (3.0 - depth) * line, y + from * line, self.right, y + to * line),
            2 => self.rect(x + from * line, y + (3.0 - depth) * line, x + to * line, self.bottom),
            _ => self.rect(self.left, y + from * line, x + depth * line, y + to * line),
        }
    }

    fn dashes(&mut self, index: usize) {
        let count = match index {
            0x04..=0x07 => 3,
            0x08..=0x0b => 4,
            _ => 2,
        };
        let (from, to) = if index.is_multiple_of(2) {
            (1.0, 2.0)
        } else {
            (0.0, 3.0)
        };
        let vertical = index & 2 != 0;
        let (start, length) = if vertical {
            (self.top, self.bottom - self.top)
        } else {
            (self.left, self.right - self.left)
        };
        let step = length / count as f32;
        for dash in 0..count {
            let near = start + step * (dash as f32 + 0.25);
            let far = near + step * 0.5;
            if vertical {
                let x = self.track_x;
                self.rect(x + from * self.line, near, x + to * self.line, far);
            } else {
                let y = self.track_y;
                self.rect(near, y + from * self.line, far, y + to * self.line);
            }
        }
    }

    fn arc(&mut self, index: usize) {
        let (x, y) = (self.track_x + 1.5 * self.line, self.track_y + 1.5 * self.line);
        let radius = (self.right - self.left).min(self.bottom - self.top) / 2.0;
        // 0x6d and 0x6e open downwards; 0x6d and 0x70 open to the right.
        let (edge_y, toward_y) = if index <= 0x6e {
            (self.bottom, radius)
        } else {
            (self.top, -radius)
        };
        let (edge_x, toward_x) = if index == 0x6d || index == 0x70 {
            (self.right, radius)
        } else {
            (self.left, -radius)
        };
        let mut path = PathBuilder::stroke(px(self.line));
        path.move_to(point(px(x), px(edge_y)));
        path.line_to(point(px(x), px(y + toward_y)));
        path.curve_to(point(px(x + toward_x), px(y)), point(px(x), px(y)));
        path.line_to(point(px(edge_x), px(y)));
        self.finish(path);
    }

    fn block(&mut self, index: u32) {
        let (left, top, right, bottom) = (self.left, self.top, self.right, self.bottom);
        let scale = self.window.scale_factor();
        let snap = |value: f32| (value * scale).round() / scale;
        let middle_x = snap((left + right) / 2.0);
        let middle_y = snap((top + bottom) / 2.0);
        let eighth_x = |eighths: u32| snap(left + (right - left) * eighths as f32 / 8.0);
        let eighth_y = |eighths: u32| snap(top + (bottom - top) * eighths as f32 / 8.0);
        match index {
            0x00 => self.rect(left, top, right, middle_y),
            0x01..=0x08 => self.rect(left, eighth_y(8 - index), right, bottom),
            0x09..=0x0f => self.rect(left, top, eighth_x(0x10 - index), bottom),
            0x10 => self.rect(middle_x, top, right, bottom),
            0x11..=0x13 => self.rect_with_opacity(left, top, right, bottom, (index - 0x10) as f32 * 0.25),
            0x14 => self.rect(left, top, right, eighth_y(1)),
            0x15 => self.rect(eighth_x(7), top, right, bottom),
            _ => {
                // Quadrant bits: 1 upper left, 2 upper right, 4 lower left, 8 lower right.
                let quadrants = [4, 8, 1, 4 | 8 | 1, 1 | 8, 1 | 2 | 4, 1 | 2 | 8, 2, 2 | 4, 2 | 4 | 8];
                let bits: u32 = quadrants[(index - 0x16) as usize];
                if bits & 1 != 0 {
                    self.rect(left, top, middle_x, middle_y);
                }
                if bits & 2 != 0 {
                    self.rect(middle_x, top, right, middle_y);
                }
                if bits & 4 != 0 {
                    self.rect(left, middle_y, middle_x, bottom);
                }
                if bits & 8 != 0 {
                    self.rect(middle_x, middle_y, right, bottom);
                }
            }
        }
    }

    fn powerline(&mut self, index: u32) {
        let (left, top, right, bottom) = (self.left, self.top, self.right, self.bottom);
        let middle = (top + bottom) / 2.0;
        match index {
            0x0 => self.polygon(&[(left, top), (right, middle), (left, bottom)]),
            0x1 => self.stroke(&[(left, top), (right, middle), (left, bottom)]),
            0x2 => self.polygon(&[(right, top), (left, middle), (right, bottom)]),
            0x3 => self.stroke(&[(right, top), (left, middle), (right, bottom)]),
            0x4..=0x7 => {
                let (flat, bulge) = if index < 0x6 { (left, right) } else { (right, left) };
                // A cubic whose control points sit 4/3 of the width out peaks exactly at the far edge.
                let control = flat + (bulge - flat) * 4.0 / 3.0;
                let mut path = if index.is_multiple_of(2) {
                    PathBuilder::fill()
                } else {
                    PathBuilder::stroke(px(self.line))
                };
                path.move_to(point(px(flat), px(top)));
                path.cubic_bezier_to(
                    point(px(flat), px(bottom)),
                    point(px(control), px(top)),
                    point(px(control), px(bottom)),
                );
                self.finish(path);
            }
            0x8 => self.polygon(&[(left, top), (left, bottom), (right, bottom)]),
            0xa => self.polygon(&[(left, bottom), (right, bottom), (right, top)]),
            0xc => self.polygon(&[(left, top), (right, top), (left, bottom)]),
            0xe => self.polygon(&[(left, top), (right, top), (right, bottom)]),
            0x9 | 0xf => self.stroke(&[(left, top), (right, bottom)]),
            _ => self.stroke(&[(left, bottom), (right, top)]),
        }
    }
}
