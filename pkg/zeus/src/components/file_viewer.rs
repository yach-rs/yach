//! The file viewer: a workbook file or a ticket document, shown in a panel on the right of Chat with the standard
//! code block's syntax highlighting. The page places it, resizes it from its left edge and remembers its width.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Once;

use gpui::{
    App, AppContext as _, Context, Div, Entity, EventEmitter, FocusHandle, InteractiveElement as _, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels, Render,
    SharedString, Styled as _, Subscription, Window, div, px, relative,
};
use gpui_kit::assets::IconName;
use gpui_kit::base::input::{RangeDecoration, RangeDecorationStyle};
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::ButtonVariants as _,
    highlighter::{GrammarConfig, LanguageRegistry},
    input::{Editor, EditorState},
};
use hades::documents::DocumentId;
use hades::project::{LandedLineAttribution, LandedSnapshotBinding};
use hades::tasks::TaskId;
use hades::ticket::TicketId;
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::application::theme::section_heading;
use crate::components::markdown::text_view;
use crate::components::rail::scroll_panel;
use crate::components::rail::{rail_code_box, rail_empty, rail_failure};
use crate::components::reading_settings::{BlameAvailability, ReaderKind, ReadingSettings, ReadingSettingsInputs};
use crate::components::{Button, Icon};
use crate::labels::files_reading as reading_labels;
use crate::labels::{chat as labels, workshop as workshop_labels};
use crate::settings::store::AssistantReadingSettings;

/// Ticket documents and `.md` files are Markdown.
const MARKDOWN: &str = "markdown";

pub(crate) type OpenFile = Rc<dyn Fn(FileSource, &mut App)>;

/// Render a schema-defined file list using the host's confined file viewer.
pub(crate) fn task_file_list(value: &serde_json::Value, ticket: &TicketId, stage: u32, open: &OpenFile) -> Div {
    div().flex().flex_col().items_start().children(
        value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|path| path.as_str())
            .enumerate()
            .map(|(index, path)| {
                let open = open.clone();
                let source = FileSource::phase(ticket.clone(), stage, path);
                Button::new(("task-file", index))
                    .link()
                    .small()
                    .label(path.to_owned())
                    .on_click(move |_, _, cx| open(source.clone(), cx))
            }),
    )
}

/// What the viewer shows: one file of a workbook, the current version of a document filed in a ticket, or a file
/// an agent linked to in a conversation, confined to the conversation's project folder.
#[derive(Clone)]
pub(crate) enum FileSource {
    Workbook {
        project: String,
        workbook: Uuid,
        path: String,
    },
    Document {
        ticket: TicketId,
        document: DocumentId,
        version: i64,
        title: String,
    },
    Linked {
        root: PathBuf,
        path: String,
        line: Option<SourceLines>,
    },
    Phase {
        ticket: TicketId,
        stage: u32,
        path: String,
        line: Option<SourceLines>,
    },
    Received {
        project: String,
        change: Uuid,
        path: String,
        entry: ReceivedEntry,
    },
    Archived {
        ticket: TicketId,
        path: String,
        entry: ArchivedEntry,
    },
}

/// Identifies a private archive entry without using its display name as identity.
#[derive(Clone)]
pub(crate) enum ArchivedEntry {
    Document { id: String, version: i64 },
    BuildStdout { id: String },
    BuildStderr { id: String },
    Chat { id: String },
}

/// Identifies one entry in a decoded collaborator artifact without relying on display paths.
#[derive(Clone)]
pub(crate) enum ReceivedEntry {
    Patch { stage: u32, index: usize },
    TreeFile(String),
    Document(String),
}

/// Stable synthetic filename for a received patch within its stage.
pub(crate) fn received_patch_path(stage: u32, index: usize) -> String {
    let number = (index + 1).to_string();
    [
        stage.to_string(),
        "/".to_owned(),
        "0".repeat(4usize.saturating_sub(number.len())),
        number,
        ".patch".to_owned(),
    ]
    .concat()
}

impl FileSource {
    pub(crate) fn phase(ticket: TicketId, stage: u32, reference: &str) -> Self {
        let (path, line) = linked_location(reference);
        Self::Phase {
            ticket,
            stage,
            path: path.to_owned(),
            line,
        }
    }

    pub(crate) fn linked(root: PathBuf, reference: &str) -> Self {
        let (path, line) = linked_location(reference);
        Self::Linked {
            root,
            path: path.to_owned(),
            line,
        }
    }

    fn line(&self) -> Option<SourceLines> {
        match self {
            Self::Linked { line, .. } | Self::Phase { line, .. } => *line,
            _ => None,
        }
    }

    fn shows_source(&self) -> bool {
        !self.is_markdown() || self.line().is_some()
    }
    /// The file's path as shown and as its type is read from; a ticket document has none.
    fn path(&self) -> Option<&str> {
        match self {
            Self::Workbook { path, .. }
            | Self::Linked { path, .. }
            | Self::Phase { path, .. }
            | Self::Received { path, .. }
            | Self::Archived { path, .. } => Some(path),
            Self::Document { .. } => None,
        }
    }

    fn title(&self) -> SharedString {
        match (self, self.path()) {
            (Self::Document { title, .. }, _) => title.clone().into(),
            (_, Some(path)) => Path::new(path)
                .file_name()
                .map_or_else(|| path.to_owned(), |name| name.to_string_lossy().into_owned())
                .into(),
            (_, None) => SharedString::default(),
        }
    }

    /// Markdown is read as Markdown, as in a conversation; every other file is shown as highlighted source.
    fn is_markdown(&self) -> bool {
        self.language() == MARKDOWN
    }

    fn subtitle(&self) -> Option<SharedString> {
        self.path().map(|path| SharedString::from(path.to_owned()))
    }

    /// The code-block language from the file's extension, so the theme highlights it as the tools do.
    fn language(&self) -> &str {
        let Some(path) = self.path() else {
            return MARKDOWN;
        };
        language(path)
    }
}

/// The syntax language associated with a file's extension.
pub(crate) fn language(path: &str) -> &'static str {
    let language = match Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
    {
        "rs" => "rust",
        "md" => MARKDOWN,
        "ts" => "typescript",
        "tsx" => "tsx",
        "js" => "javascript",
        "py" => "python",
        "sh" => "bash",
        "yml" | "yaml" => "yaml",
        "toml" => "toml",
        "json" | "jsonc" => "json",
        "sql" => "sql",
        "java" => "java",
        "go" => "go",
        "c" | "h" => "c",
        "C" | "H" | "cc" | "cpp" | "cxx" | "hh" | "hpp" | "hxx" => "cpp",
        "html" | "htm" => "html",
        "css" => "css",
        "xml" => "xml",
        "slint" => "slint",
        _ => "text",
    };
    if matches!(language, "xml" | "slint") {
        register_file_grammars();
    }
    language
}

/// GPUI Kit does not bundle these two grammars.
fn register_file_grammars() {
    static REGISTER: Once = Once::new();
    REGISTER.call_once(|| {
        let registry = LanguageRegistry::singleton();
        let xml = GrammarConfig::new(
            "xml",
            tree_sitter_xml::LANGUAGE_XML.into(),
            Vec::new(),
            tree_sitter_xml::XML_HIGHLIGHT_QUERY,
            "",
            "",
        );
        // The Slint grammar ships without a highlight query.
        let slint = GrammarConfig::new(
            "slint",
            tree_sitter_slint::LANGUAGE.into(),
            Vec::new(),
            r#"
            (comment) @comment
            (string_value) @string
            (escape_sequence) @string.escape
            (color_value) @constant
            (bool_value) @boolean
            [(int_value) (float_value) (length_value) (duration_value)] @number
            [(builtin_type_identifier) (user_type_identifier)] @type
            (property_visibility) @keyword.modifier
            (export) @keyword
            ["import" "component" "inherits" "property" "callback" "global"
             "struct" "enum" "function" "if" "else" "for" "in" "animate" "states"] @keyword
            "#,
            "",
            "",
        );
        registry.register("xml", &xml);
        registry.register("slint", &slint);
    });
}

/// Inclusive, one-based source lines in a file reference.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SourceLines {
    first: u32,
    last: u32,
}

/// Split a file reference from its one-based source line or inclusive range.
pub(crate) fn linked_location(reference: &str) -> (&str, Option<SourceLines>) {
    let reference = reference.trim().trim_matches('`');
    for (path, suffix) in reference
        .rsplit_once("#L")
        .into_iter()
        .chain(reference.rsplit_once(':'))
    {
        let mut bounds = suffix.split(['-', '–']);
        let positive = |value: &str| {
            value
                .trim_start_matches('L')
                .parse::<u32>()
                .ok()
                .filter(|line| *line > 0)
        };
        if let Some(first) = bounds.next().and_then(positive)
            && let Some(last) = bounds.next().map_or(Some(first), positive)
            && last >= first
            && bounds.next().is_none()
            && !path.is_empty()
        {
            return (path, Some(SourceLines { first, last }));
        }
    }
    (reference, None)
}

/// Clamp stale line references and map the inclusive range to UTF-8 byte offsets.
fn source_target(text: &str, lines: SourceLines) -> (usize, Range<usize>) {
    let first = (lines.first as usize - 1).min(text.lines().count().saturating_sub(1));
    let mut rows = text.split_inclusive('\n');
    let start = rows.by_ref().take(first).map(str::len).sum::<usize>();
    let end = start
        + rows
            .take(lines.last as usize - first)
            .map(str::len)
            .sum::<usize>();
    (first, start..end)
}

/// A loaded file and the immutable landing that supplied it, when available.
pub(crate) struct FileSnapshot {
    pub(crate) content: String,
    pub(crate) binding: Option<LandedSnapshotBinding>,
}

pub(crate) type FileLoad = Rc<dyn Fn(FileSource) -> JoinHandle<Result<FileSnapshot, ()>>>;
pub(crate) type AttributionLoad =
    Rc<dyn Fn(FileSource, String, LandedSnapshotBinding) -> JoinHandle<Result<Vec<LandedLineAttribution>, ()>>>;
/// Opens an existing task from a line attributed to it.
pub(crate) type OpenAttributedTask = Rc<dyn Fn(u32, TaskId, &mut App)>;

pub(crate) struct ViewerInputs {
    pub(crate) load: FileLoad,
    pub(crate) attribution: Option<AttributionLoad>,
    pub(crate) open_task: Option<OpenAttributedTask>,
    pub(crate) settings: ReadingSettingsInputs,
}

#[derive(Debug, PartialEq, Eq)]
struct AttributedRange {
    first: usize,
    last: usize,
    stage: u32,
    task: TaskId,
}

/// Coalesce consecutive lines only when they point to the same valid task.
fn attributed_ranges(lines: &[LandedLineAttribution]) -> Vec<AttributedRange> {
    let mut ranges: Vec<AttributedRange> = Vec::new();
    for line in lines {
        let Some(task) = line
            .task_id
            .as_deref()
            .and_then(|id| Uuid::parse_str(id).ok())
            .map(TaskId)
        else {
            continue;
        };
        if let Some(previous) = ranges.last_mut()
            && previous.last.checked_add(1) == Some(line.line)
            && previous.stage == line.stage_number
            && previous.task == task
        {
            previous.last = line.line;
        } else {
            ranges.push(AttributedRange {
                first: line.line,
                last: line.line,
                stage: line.stage_number,
                task,
            });
        }
    }
    ranges
}

/// Asks the page to close the viewer.
pub(super) enum FileViewerEvent {
    Close,
}

/// The file viewer is never narrower than this.
const VIEWER_MIN_WIDTH: f32 = 320.0;
/// However wide the file viewer is dragged, this much of the window stays visible beside it.
const VIEWER_KEEP_VISIBLE: f32 = 160.0;

/// The one file viewer overlay as a page hosts it: the open viewer, the width dragged to and the drag in
/// progress. Chat and a project's Context tab both place the same viewer through it.
#[derive(Default)]
pub(crate) struct ViewerHost {
    viewer: Option<Entity<FileViewer>>,
    _events: Option<Subscription>,
    drag: Option<(Pixels, f32)>,
    width: Option<f32>,
}

/// A page that lays the file viewer over its right edge and remembers the width the user drags it to.
pub(crate) trait HostsFileViewer: Sized + 'static {
    fn viewer_host(&mut self) -> &mut ViewerHost;
    fn viewer_host_ref(&self) -> &ViewerHost;
    /// The width remembered from an earlier drag.
    fn saved_viewer_width(&self) -> f32;
    /// Persists the width the user let go at.
    fn save_viewer_width(&mut self, width: f32, cx: &mut Context<Self>);
}

impl ViewerHost {
    /// Closes the viewer; whether one was open.
    pub(crate) fn close(&mut self) -> bool {
        self._events = None;
        self.viewer.take().is_some()
    }

    /// Opens `source` in the page's viewer, reusing the open one.
    pub(crate) fn open<V: HostsFileViewer>(
        page: &mut V,
        source: FileSource,
        reading: AssistantReadingSettings,
        inputs: ViewerInputs,
        cx: &mut Context<V>,
    ) {
        if let Some(viewer) = page.viewer_host().viewer.clone() {
            viewer.update(cx, |viewer, cx| {
                viewer.load = inputs.load;
                viewer.attribution_load = inputs.attribution;
                viewer.open_task = inputs.open_task;
                viewer.show(source, reading, cx);
            });
            return;
        }
        let viewer = cx.new(|cx| FileViewer::new(source, reading, inputs, cx));
        let events = cx.subscribe(&viewer, |page: &mut V, _, event: &FileViewerEvent, cx| match event {
            FileViewerEvent::Close => {
                page.viewer_host().close();
                cx.notify();
            }
        });
        let host = page.viewer_host();
        host.viewer = Some(viewer);
        host._events = Some(events);
        cx.notify();
    }

    /// Lays the open viewer over the right of `root`, resizable from its left edge; the width is remembered.
    pub(crate) fn overlay<V: HostsFileViewer>(page: &V, root: Div, window: &Window, cx: &mut Context<V>) -> Div {
        let host = page.viewer_host_ref();
        let Some(viewer) = host.viewer.clone() else {
            return root;
        };
        let theme = cx.theme();
        let (background, border, hover) = (theme.background, theme.border, theme.primary);
        let limit = (window.bounds().size.width.as_f32() - VIEWER_KEEP_VISIBLE).max(VIEWER_MIN_WIDTH);
        let width = host
            .width
            .unwrap_or(page.saved_viewer_width())
            .clamp(VIEWER_MIN_WIDTH, limit);
        let handle = div()
            .id("file-viewer-resize")
            .flex_none()
            .w(px(6.0))
            .h_full()
            .cursor_col_resize()
            .hover(move |edge| edge.bg(hover))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |page: &mut V, event: &MouseDownEvent, _, cx| {
                    page.viewer_host().drag = Some((event.position.x, width));
                    cx.stop_propagation();
                }),
            );
        let finish = |page: &mut V, cx: &mut Context<V>| {
            let host = page.viewer_host();
            if host.drag.take().is_some()
                && let Some(width) = host.width
            {
                page.save_viewer_width(width, cx);
            }
        };
        root.relative()
            .on_mouse_move(cx.listener(move |page: &mut V, event: &MouseMoveEvent, _, cx| {
                let host = page.viewer_host();
                if let Some((start, from)) = host.drag {
                    host.width = Some((from + (start - event.position.x).as_f32()).clamp(VIEWER_MIN_WIDTH, limit));
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |page: &mut V, _: &MouseUpEvent, _, cx| finish(page, cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(move |page: &mut V, _: &MouseUpEvent, _, cx| finish(page, cx)),
            )
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right_0()
                    .w(px(width))
                    .flex()
                    .occlude()
                    .bg(background)
                    .border_l_1()
                    .border_color(border)
                    .child(handle)
                    .child(div().flex_1().min_w_0().h_full().p_3().child(viewer)),
            )
    }
}

pub(super) struct FileViewer {
    source: FileSource,
    text: Option<Result<String, ()>>,
    binding: Option<LandedSnapshotBinding>,
    attribution_load: Option<AttributionLoad>,
    attribution: Vec<AttributedRange>,
    open_task: Option<OpenAttributedTask>,
    blame: bool,
    attribution_generation: u64,
    editor: Option<Entity<EditorState>>,
    editor_watch: Option<Subscription>,
    line_numbers: bool,
    settings: Entity<ReadingSettings>,
    _settings_watch: Subscription,
    /// The chat's reading settings, so Markdown reads as it does in a conversation.
    reading: AssistantReadingSettings,
    load: FileLoad,
    generation: u64,
    focus: FocusHandle,
    /// Takes keyboard focus on the next render, so Escape closes the viewer at once.
    focus_pending: bool,
}

impl EventEmitter<FileViewerEvent> for FileViewer {}

impl FileViewer {
    fn prepare_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Ok(text)) = self.text.as_ref().cloned() else {
            return;
        };
        let target = self.source.line().map(|lines| source_target(&text, lines));
        let language = self.source.language().to_owned();
        let editor = cx.new(|cx| {
            let mut state = EditorState::new(window, cx)
                .language(language)
                .line_number(self.line_numbers)
                .default_value(text);
            if let Some((_, range)) = &target {
                state.create_range_decorations_collection(
                    vec![RangeDecoration::new(range.clone()).with_style(RangeDecorationStyle::Fill)],
                    cx,
                );
            }
            state
        });
        self.editor_watch = Some(cx.observe(&editor, |_, _, cx| cx.notify()));
        self.editor = Some(editor.clone());
        cx.on_next_frame(window, |_, _, cx| cx.notify());
        if let Some((line, _)) = target {
            let generation = self.generation;
            cx.on_next_frame(window, move |viewer, _, cx| {
                if viewer.generation == generation {
                    editor.update(cx, |state, cx| {
                        let (Some(line_height), Some(bounds)) = (state.line_height(), state.text_bounds()) else {
                            return;
                        };
                        let height = f64::from(f32::from(bounds.size.height));
                        let line_height = f64::from(f32::from(line_height));
                        let row = state.display_map().buffer_line_to_display_row(line);
                        let center = (row as f64 + 0.5) * line_height;
                        let max = (state.content_height_f64() - height).max(0.0);
                        state.set_scroll_y_f64(-(center - height / 2.0).clamp(0.0, max), cx);
                    });
                }
            });
        }
        cx.notify();
    }

    pub(super) fn new(
        source: FileSource,
        reading: AssistantReadingSettings,
        inputs: ViewerInputs,
        cx: &mut Context<Self>,
    ) -> Self {
        let (kind, blame) = Self::reader_options(&source, inputs.attribution.is_some());
        let settings = cx.new(|cx| ReadingSettings::new(inputs.settings, kind, blame, cx));
        let line_numbers = settings.read(cx).settings().show_line_numbers;
        let settings_watch = cx.observe(&settings, |viewer: &mut Self, settings, cx| {
            let values = settings.read(cx).settings().clone();
            if viewer.line_numbers != values.show_line_numbers {
                viewer.line_numbers = values.show_line_numbers;
                viewer.editor = None;
                viewer.editor_watch = None;
            }
            let blame = values.show_blame
                && matches!(viewer.source, FileSource::Phase { .. })
                && viewer.attribution_load.is_some()
                && matches!(viewer.text, Some(Ok(_)));
            if viewer.blame != blame {
                viewer.toggle_blame(cx);
            }
            cx.notify();
        });
        let mut viewer = Self {
            source,
            text: None,
            binding: None,
            attribution_load: inputs.attribution,
            attribution: Vec::new(),
            open_task: inputs.open_task,
            blame: false,
            attribution_generation: 0,
            editor: None,
            editor_watch: None,
            line_numbers,
            settings,
            _settings_watch: settings_watch,
            reading,
            load: inputs.load,
            generation: 0,
            focus: cx.focus_handle(),
            focus_pending: true,
        };
        viewer.load(cx);
        viewer
    }

    /// Shows another file in the same viewer.
    pub(super) fn show(&mut self, source: FileSource, reading: AssistantReadingSettings, cx: &mut Context<Self>) {
        self.source = source;
        self.reading = reading;
        let (kind, blame) = Self::reader_options(&self.source, self.attribution_load.is_some());
        self.settings
            .update(cx, |settings, cx| settings.set_reader(kind, blame, cx));
        self.focus_pending = true;
        self.load(cx);
    }

    fn reader_options(source: &FileSource, attribution_available: bool) -> (ReaderKind, BlameAvailability) {
        let available = matches!(source, FileSource::Phase { .. }) && attribution_available;
        let kind = if source.shows_source() || available {
            ReaderKind::Source
        } else {
            ReaderKind::Markdown
        };
        let blame = if available {
            BlameAvailability::Available
        } else {
            BlameAvailability::Unavailable(reading_labels::BLAME_NOT_REPOSITORY.to_owned())
        };
        (kind, blame)
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.text = None;
        self.binding = None;
        self.attribution_generation = self.attribution_generation.wrapping_add(1);
        self.attribution.clear();
        self.blame = false;
        self.editor = None;
        self.editor_watch = None;
        let source = self.source.clone();
        let task = (self.load)(source);
        cx.spawn(async move |weak, cx| {
            let text = task.await.unwrap_or(Err(()));
            let _ = weak.update(cx, |viewer, cx| {
                if viewer.generation == generation {
                    viewer.text = Some(text.map(|snapshot| {
                        viewer.binding = snapshot.binding;
                        snapshot.content
                    }));
                    if viewer.settings.read(cx).settings().show_blame
                        && matches!(viewer.source, FileSource::Phase { .. })
                        && viewer.attribution_load.is_some()
                        && matches!(viewer.text, Some(Ok(_)))
                    {
                        viewer.toggle_blame(cx);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn toggle_blame(&mut self, cx: &mut Context<Self>) {
        self.blame = !self.blame;
        if !self.blame && !self.source.shows_source() {
            self.editor = None;
            self.editor_watch = None;
        }
        self.attribution_generation = self.attribution_generation.wrapping_add(1);
        let generation = self.attribution_generation;
        self.attribution.clear();
        if self.blame
            && let (Some(load), Some(Ok(text)), Some(binding)) = (&self.attribution_load, &self.text, &self.binding)
        {
            let task = load(self.source.clone(), text.clone(), binding.clone());
            cx.spawn(async move |weak, cx| {
                let result = task.await;
                let _ = weak.update(cx, |viewer, cx| {
                    if viewer.attribution_generation == generation && viewer.blame {
                        viewer.attribution = attributed_ranges(&result.ok().and_then(Result::ok).unwrap_or_default());
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        cx.notify();
    }

    /// Controls occupy a separate column, so the editor keeps its own mouse handling.
    fn attribution_gutter(&self, editor: &Entity<EditorState>, cx: &Context<Self>) -> Div {
        let state = editor.read(cx);
        let mut gutter = div()
            .relative()
            .flex_none()
            .w(px(24.0))
            .h_full()
            .overflow_hidden();
        let (Some(line_height), Some(text_bounds)) = (state.line_height(), state.text_bounds()) else {
            return gutter;
        };
        let input_bounds = state.input_bounds();
        let height = f64::from(f32::from(input_bounds.size.height));
        let line_height = f64::from(f32::from(line_height));
        let offset = f64::from(f32::from(text_bounds.origin.y - input_bounds.origin.y));
        for (index, range) in self.attribution.iter().enumerate() {
            let map = state.display_map();
            let mut visible = (range.first..=range.last).filter_map(|line| map.buffer_line_to_display_row_range(line));
            let Some(first) = visible.next() else { continue };
            let last = visible.next_back().unwrap_or_else(|| first.clone());
            let top = offset + first.start as f64 * line_height + state.scroll_y_f64();
            let bottom = offset + last.end as f64 * line_height + state.scroll_y_f64();
            if bottom <= 0.0 || top >= height {
                continue;
            }
            let clipped_top = top.max(0.0);
            let clipped_bottom = bottom.min(height);
            let stage = range.stage;
            let task = range.task;
            let open = self.open_task.clone();
            gutter = gutter.child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(clipped_top as f32))
                    .h(px((clipped_bottom - clipped_top) as f32))
                    .border_l_1()
                    .border_color(cx.theme().border)
                    .child(
                        Button::new(("file-blame-task", index))
                            .ghost()
                            .small()
                            .w_full()
                            .h(px((clipped_bottom - clipped_top) as f32))
                            .icon(Icon::new(IconName::FileText))
                            .accessibility_label(labels::OPEN_BLAME_TASK)
                            .tooltip(labels::OPEN_BLAME_TASK)
                            .on_click(move |_, _, cx| {
                                if let Some(open) = &open {
                                    open(stage, task, cx);
                                }
                            }),
                    ),
            );
        }
        gutter
    }
}

impl Render for FileViewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if (self.source.shows_source() || self.blame) && self.editor.is_none() && matches!(&self.text, Some(Ok(_))) {
            let generation = self.generation;
            cx.on_next_frame(window, move |viewer, window, cx| {
                if viewer.generation == generation
                    && viewer.editor.is_none()
                    && (viewer.source.shows_source() || viewer.blame)
                {
                    viewer.prepare_editor(window, cx);
                }
            });
        }
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let header = div()
            .flex()
            .flex_col()
            .gap_1()
            .flex_shrink_0()
            .pb(px(12.0))
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(section_heading(self.source.title())),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap_2()
                            .child(self.settings.clone())
                            .child(
                                Button::new("chat-file-viewer-close")
                                    .ghost()
                                    .small()
                                    .icon(Icon::new(IconName::Close))
                                    .tooltip(labels::CLOSE_PANEL)
                                    .on_click(cx.listener(|_, _, _, cx| cx.emit(FileViewerEvent::Close))),
                            ),
                    ),
            )
            .children(self.source.subtitle().map(|path| {
                div()
                    .text_size(px(12.0))
                    .text_color(muted)
                    .truncate()
                    .child(path)
            }));
        let body = match &self.text {
            None => rail_empty(workshop_labels::WORKBOOK_RAIL_FILE_LOADING, cx).into_any_element(),
            Some(Err(())) => rail_failure(
                "chat-file-viewer-retry",
                workshop_labels::WORKBOOK_RAIL_FILE_UNAVAILABLE,
                cx.listener(|viewer, _, _, cx| viewer.load(cx)),
                cx,
            )
            .into_any_element(),
            Some(Ok(text)) => {
                let id = ["chat-file-viewer-", &self.generation.to_string()].concat();
                if !self.source.shows_source() && !self.blame {
                    let mut reading = self.reading.clone();
                    reading.content_width = f32::from(self.settings.read(cx).settings().content_width_percent) / 100.0;
                    rail_code_box(text_view(id, text.clone(), Some(&reading)), cx).into_any_element()
                } else {
                    rail_empty(workshop_labels::WORKBOOK_RAIL_FILE_LOADING, cx).into_any_element()
                }
            }
        };
        if self.focus_pending {
            self.focus_pending = false;
            window.focus(&self.focus, cx);
        }
        div()
            .track_focus(&self.focus)
            .on_mouse_move(cx.listener(|viewer, _: &MouseMoveEvent, _, cx| {
                // The editor scrollbar notifies its current view rather than the editor state.
                if viewer.blame {
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(|_, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && !event.keystroke.modifiers.modified() {
                    cx.emit(FileViewerEvent::Close);
                    cx.stop_propagation();
                }
            }))
            .flex()
            .flex_col()
            .gap_2()
            .size_full()
            .min_h_0()
            .child(header)
            .child(if let Some(editor) = &self.editor {
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .w(relative(
                        f32::from(self.settings.read(cx).settings().content_width_percent) / 100.0,
                    ))
                    .children(self.blame.then(|| self.attribution_gutter(editor, cx)))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(Editor::new(editor).readonly(true).size_full()),
                    )
                    .into_any_element()
            } else {
                scroll_panel("chat-file-viewer-scroll", body, window, cx).into_any_element()
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{SourceLines, attributed_ranges, linked_location, source_target};
    use hades::project::LandedLineAttribution;

    #[test]
    fn linked_ranges_keep_both_endpoints() {
        let expected = ("src/actor.rs", Some(SourceLines { first: 131, last: 146 }));
        assert_eq!(linked_location("src/actor.rs:131–146"), expected);
        assert_eq!(linked_location("src/actor.rs#L131-L146"), expected);
        assert_eq!(linked_location("src/actor.rs"), ("src/actor.rs", None));
    }

    #[test]
    fn source_target_covers_the_inclusive_range_in_bytes() {
        assert_eq!(
            source_target("é\nb\nc\nd", SourceLines { first: 2, last: 3 }),
            (1, 3..7)
        );
        assert_eq!(source_target("é\nb", SourceLines { first: 9, last: 10 }), (1, 3..4));
    }

    #[test]
    fn attribution_groups_only_adjacent_lines_from_the_same_task() {
        let task = uuid::Uuid::new_v4().to_string();
        let line = |line, task_id: Option<String>| LandedLineAttribution {
            line,
            stage_number: 2,
            task_id,
        };
        let ranges = attributed_ranges(&[
            line(0, Some(task.clone())),
            line(1, Some(task.clone())),
            line(2, None),
            line(3, Some(task)),
            line(4, Some("invalid".into())),
        ]);
        assert_eq!(ranges.len(), 2);
        assert_eq!((ranges[0].first, ranges[0].last), (0, 1));
        assert_eq!((ranges[1].first, ranges[1].last), (3, 3));
    }
}
