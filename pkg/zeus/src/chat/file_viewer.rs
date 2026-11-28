//! The file viewer: a workbook file or a ticket document, shown in a panel on the right of Chat with the standard
//! code block's syntax highlighting. The page places it, resizes it from its left edge and remembers its width.

use std::path::{Path, PathBuf};

use gpui::{
    AppContext as _, Context, Div, Entity, EventEmitter, FocusHandle, InteractiveElement as _, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels, Render,
    SharedString, Styled as _, Subscription, Window, div, px,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, button::ButtonVariants as _, text::TextView};
use hades::documents::{DocumentId, ReadTicketDocumentVersionsInput, dispatch_read_ticket_document_versions};
use hades::project::{ResolveWorkbooksInput, dispatch_resolve_workbooks};
use hades::ticket::TicketId;
use hermes::Scope;
use uuid::Uuid;

use crate::application::shell::services::DomainServices;
use crate::application::theme::section_heading;
use crate::chat::tool_rail::scroll_panel;
use crate::chat::transcript::text_view;
use crate::chat::view_model::code_block_markdown;
use crate::components::rail::{rail_code_box, rail_empty, rail_failure};
use crate::components::{Button, Icon};
use crate::labels::{chat as labels, workshop as workshop_labels};
use crate::settings::store::AssistantReadingSettings;

/// Ticket documents and `.md` files are Markdown.
const MARKDOWN: &str = "markdown";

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
    },
}

impl FileSource {
    /// The file's path as shown and as its type is read from; a ticket document has none.
    fn path(&self) -> Option<&str> {
        match self {
            Self::Workbook { path, .. } | Self::Linked { path, .. } => Some(path),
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

/// Reads a linked file only when it resolves inside `root`: a relative link is joined to it, an absolute one must
/// already lie under it, and symlinks are followed before the check, so nothing outside the folder is read.
async fn read_confined(root: &Path, path: &str) -> Result<String, ()> {
    let root = tokio::fs::canonicalize(root).await.map_err(|_| ())?;
    let target = tokio::fs::canonicalize(root.join(path))
        .await
        .map_err(|_| ())?;
    if !target.starts_with(&root) {
        return Err(());
    }
    tokio::fs::read_to_string(target).await.map_err(|_| ())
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
        domains: DomainServices,
        cx: &mut Context<V>,
    ) {
        if let Some(viewer) = page.viewer_host().viewer.clone() {
            viewer.update(cx, |viewer, cx| viewer.show(source, reading, cx));
            return;
        }
        let viewer = cx.new(|cx| FileViewer::new(source, reading, domains, cx));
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
    /// The chat's reading settings, so Markdown reads as it does in a conversation.
    reading: AssistantReadingSettings,
    domains: DomainServices,
    generation: u64,
    focus: FocusHandle,
    /// Takes keyboard focus on the next render, so Escape closes the viewer at once.
    focus_pending: bool,
}

impl EventEmitter<FileViewerEvent> for FileViewer {}

impl FileViewer {
    pub(super) fn new(
        source: FileSource,
        reading: AssistantReadingSettings,
        domains: DomainServices,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut viewer = Self {
            source,
            text: None,
            reading,
            domains,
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
        let store = self.domains.store.clone();
        let source = self.source.clone();
        let task = self.domains.runtime.spawn(async move {
            match source {
                FileSource::Linked { root, path } => read_confined(&root, &path).await,
                FileSource::Workbook {
                    project,
                    workbook,
                    path,
                } => {
                    let key = ["workbook-text:", &workbook.to_string()].concat();
                    let output = store
                        .query(Scope::Project, &project, &key, |requests| {
                            let project_id = Some(project.clone());
                            async move {
                                dispatch_resolve_workbooks(
                                    &requests,
                                    ResolveWorkbooksInput {
                                        project_id,
                                        workbook_ids: vec![workbook.to_string()],
                                    },
                                )
                                .await
                            }
                        })
                        .await
                        .map_err(|_| ())?;
                    output
                        .resolved
                        .docs
                        .iter()
                        .chain(output.resolved.exemplars.iter())
                        .find(|text| text.file.path == path)
                        .map(|text| text.text.clone())
                        .ok_or(())
                }
                FileSource::Document {
                    ticket,
                    document,
                    version,
                    ..
                } => {
                    let key = ["document-text:", &document.0.to_string(), ":", &version.to_string()].concat();
                    store
                        .query(Scope::Ticket, &ticket.0, &key, |requests| {
                            let ticket_id = ticket.clone();
                            async move {
                                dispatch_read_ticket_document_versions(
                                    &requests,
                                    ReadTicketDocumentVersionsInput {
                                        ticket_id,
                                        document_id: document,
                                        version,
                                        compare_with: None,
                                    },
                                )
                                .await
                            }
                        })
                        .await
                        .map(|output| output.version.content.clone())
                        .map_err(|_| ())
                }
            }
        });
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
                        Button::new("chat-file-viewer-close")
                            .ghost()
                            .small()
                            .icon(Icon::new(IconName::Close))
                            .tooltip(labels::CLOSE_PANEL)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(FileViewerEvent::Close))),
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
                if self.source.is_markdown() {
                    rail_code_box(text_view(id, text.clone(), Some(&self.reading)), cx).into_any_element()
                } else {
                    TextView::markdown(id, code_block_markdown(Some(self.source.language()), text)).into_any_element()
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
            .child(scroll_panel("chat-file-viewer-scroll", body, window, cx))
    }
}
