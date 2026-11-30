//! The file viewer: a workbook file or a ticket document, shown in a panel on the right of Chat with the standard
//! code block's syntax highlighting. The page places it, resizes it from its left edge and remembers its width.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Div, Entity, EventEmitter, FocusHandle, InteractiveElement as _, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels, Render,
    SharedString, Styled as _, Subscription, Window, div, px,
};
use gpui_kit::assets::IconName;
use gpui_kit::base::input::{RangeDecoration, RangeDecorationStyle};
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::ButtonVariants as _,
    input::{Editor, EditorState},
};
use hades::documents::DocumentId;
use hades::ticket::TicketId;
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::application::theme::section_heading;
use crate::components::markdown::text_view;
use crate::components::rail::scroll_panel;
use crate::components::rail::{rail_code_box, rail_empty, rail_failure};
use crate::components::{Button, Icon};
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
            Self::Workbook { path, .. } | Self::Linked { path, .. } | Self::Phase { path, .. } => Some(path),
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
        match Path::new(path)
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
            "json" => "json",
            "sql" => "sql",
            _ => "text",
        }
    }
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

pub(crate) type FileLoad = Rc<dyn Fn(FileSource) -> JoinHandle<Result<String, ()>>>;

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
        load: FileLoad,
        cx: &mut Context<V>,
    ) {
        if let Some(viewer) = page.viewer_host().viewer.clone() {
            viewer.update(cx, |viewer, cx| viewer.show(source, reading, cx));
            return;
        }
        let viewer = cx.new(|cx| FileViewer::new(source, reading, load, cx));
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
    editor: Option<Entity<EditorState>>,
    line_numbers: bool,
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
        let Some(Ok(text)) = self.text.take() else { return };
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
        self.editor = Some(editor.clone());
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
        load: FileLoad,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut viewer = Self {
            source,
            text: None,
            editor: None,
            line_numbers: true,
            reading,
            load,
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
        self.focus_pending = true;
        self.load(cx);
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.text = None;
        self.editor = None;
        let source = self.source.clone();
        let task = (self.load)(source);
        cx.spawn(async move |weak, cx| {
            let text = task.await.unwrap_or(Err(()));
            let _ = weak.update(cx, |viewer, cx| {
                if viewer.generation == generation {
                    viewer.text = Some(text);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for FileViewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.source.shows_source() && self.editor.is_none() && matches!(&self.text, Some(Ok(_))) {
            let generation = self.generation;
            cx.on_next_frame(window, move |viewer, window, cx| {
                if viewer.generation == generation && viewer.editor.is_none() {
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
                            .children(self.editor.as_ref().map(|editor| {
                                let editor = editor.clone();
                                Button::new("file-viewer-line-numbers")
                                    .outline()
                                    .small()
                                    .label(if self.line_numbers {
                                        labels::HIDE_LINE_NUMBERS
                                    } else {
                                        labels::SHOW_LINE_NUMBERS
                                    })
                                    .on_click(cx.listener(move |viewer, _, window, cx| {
                                        viewer.line_numbers = !viewer.line_numbers;
                                        editor.update(cx, |state, cx| {
                                            state.set_line_number(viewer.line_numbers, window, cx)
                                        });
                                        cx.notify();
                                    }))
                            }))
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
                if !self.source.shows_source() {
                    rail_code_box(text_view(id, text.clone(), Some(&self.reading)), cx).into_any_element()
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
                    .child(Editor::new(editor).readonly(true).size_full())
                    .into_any_element()
            } else {
                scroll_panel("chat-file-viewer-scroll", body, window, cx).into_any_element()
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{SourceLines, linked_location, source_target};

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
}
