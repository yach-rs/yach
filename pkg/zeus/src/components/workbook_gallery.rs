use std::fmt::{self, Debug, Formatter};
use std::future::Future;
use std::hash::{Hash, Hasher};
use std::io::ErrorKind;
use std::path::Path;
use std::sync::Arc;

use gpui::{
    App, Asset, ClipboardItem, Context, Div, EventEmitter, Image, ImageCacheError, ImageFormat, ImageSource, Img,
    InteractiveElement as _, IntoElement, ObjectFit, ParentElement as _, Render, Styled as _, StyledImage as _, Window,
    div, img, px, rems,
};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, scroll::ScrollableElement as _};
use hades::documents::{DocumentsSudoService, GalleryImage, OpenTicketGalleryImageInput};
use hades::ticket::TicketId;
use hermes::Store;
use tokio::fs::OpenOptions;
use tokio::io::AsyncWriteExt as _;
use tokio::runtime::Handle;
use uuid::Uuid;

use crate::application::theme::section_heading;
use crate::components::Button;
use crate::components::fullscreen::{FullscreenEvent, FullscreenFrame};
use crate::components::rail::{rail_empty, rail_section};
use crate::labels::context as labels;

#[derive(Clone)]
pub(crate) struct GalleryReader {
    service: Arc<dyn DocumentsSudoService>,
    runtime: Handle,
    store: Store,
}

const DOWNLOAD: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" fill="currentColor"><path d="M224,144v64a8,8,0,0,1-8,8H40a8,8,0,0,1-8-8V144a8,8,0,0,1,16,0v56H208V144a8,8,0,0,1,16,0Zm-101.66,5.66a8,8,0,0,0,11.32,0l40-40a8,8,0,0,0-11.32-11.32L136,124.69V32a8,8,0,0,0-16,0v92.69L93.66,98.34a8,8,0,0,0-11.32,11.32Z"/></svg>"#;

#[derive(Clone)]
struct Source {
    reader: GalleryReader,
    ticket: TicketId,
    id: Uuid,
}

impl Hash for Source {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.ticket.hash(state);
        self.id.hash(state);
    }
}

impl Source {
    async fn png(self) -> Option<Vec<u8>> {
        let Source { reader, ticket, id } = self;
        let output = reader
            .runtime
            .spawn(async move {
                reader
                    .service
                    .open_ticket_gallery_image(OpenTicketGalleryImageInput {
                        ticket_id: ticket,
                        image_id: id,
                    })
                    .await
            })
            .await
            .ok()?
            .ok()?;
        Some(output.png)
    }

    /// Writes the image into the project's working directory root and returns the new file's name.
    async fn save(self, label: String) -> Option<String> {
        let store = self.reader.store.clone();
        let detail = store.ticket_detail(&self.ticket).await.ok()?;
        let root = store
            .project(&detail.view.ticket.project_id.0)
            .await
            .ok()?
            .local_binding
            .and_then(|binding| binding.root)?;
        let png = self.png().await?;
        write_new(&root, &label, &png).await
    }

    async fn load_image(self) -> Option<Arc<Image>> {
        Some(Arc::new(Image::from_bytes(ImageFormat::Png, self.png().await?)))
    }

    fn image(self) -> Img {
        img(ImageSource::Custom(Arc::new(move |window, cx| {
            match window.use_asset::<GalleryAsset>(&self, cx) {
                Some(Some(image)) => image.use_render_image(window, cx).map(Ok),
                Some(None) => Some(Err(ImageCacheError::Asset(labels::GALLERY_IMAGE_UNAVAILABLE.into()))),
                None => None,
            }
        })))
    }
}

#[derive(Clone)]
pub(crate) struct GallerySelection {
    source: Source,
    title: String,
    caption: String,
}

impl Debug for GallerySelection {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("GallerySelection")
            .field("id", &self.source.id)
            .finish_non_exhaustive()
    }
}

impl PartialEq for GallerySelection {
    fn eq(&self, other: &Self) -> bool {
        self.source.ticket == other.source.ticket && self.source.id == other.source.id
    }
}

/// A gallery tile asks its own window to present the selected image.
#[derive(Clone, Debug, Default, PartialEq, gpui::Action)]
#[action(namespace = yach, no_json)]
pub(crate) struct OpenGalleryImage(pub(crate) Option<GallerySelection>);

/// Creates `<label>.png` in `root`, numbering the name instead of replacing or following an existing entry.
async fn write_new(root: &Path, label: &str, png: &[u8]) -> Option<String> {
    let stem: String = label
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let stem = if stem.is_empty() { "image" } else { stem.as_str() };
    for attempt in 0..100u32 {
        let name = if attempt == 0 {
            [stem, ".png"].concat()
        } else {
            [stem, "-", &attempt.to_string(), ".png"].concat()
        };
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(root.join(&name))
            .await
        {
            Ok(mut file) => {
                file.write_all(png).await.ok()?;
                file.flush().await.ok()?;
                return Some(name);
            }
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(_) => return None,
        }
    }
    None
}

enum Outcome {
    Done(String),
    Failed(&'static str),
}

pub(crate) struct GalleryFullscreen {
    frame: FullscreenFrame,
    selection: GallerySelection,
    outcome: Option<Outcome>,
}

impl GalleryFullscreen {
    pub(crate) fn new(selection: GallerySelection, cx: &mut Context<Self>) -> Self {
        Self {
            frame: FullscreenFrame::new(cx),
            selection,
            outcome: None,
        }
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        let source = self.selection.source.clone();
        cx.spawn(async move |view, cx| {
            let png = source.png().await;
            let _ = view.update(cx, |view, cx| {
                view.outcome = Some(match png {
                    Some(png) => {
                        cx.write_to_clipboard(ClipboardItem::new_image(&Image::from_bytes(ImageFormat::Png, png)));
                        Outcome::Done(labels::GALLERY_COPIED.to_owned())
                    }
                    None => Outcome::Failed(labels::GALLERY_COPY_FAILED),
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn download(&mut self, cx: &mut Context<Self>) {
        let source = self.selection.source.clone();
        let runtime = source.reader.runtime.clone();
        let saved = runtime.spawn(source.save(self.selection.title.clone()));
        cx.spawn(async move |view, cx| {
            let saved = saved.await.ok().flatten();
            let _ = view.update(cx, |view, cx| {
                view.outcome = Some(match saved {
                    Some(name) => Outcome::Done(labels::gallery_saved(&name)),
                    None => Outcome::Failed(labels::GALLERY_DOWNLOAD_FAILED),
                });
                cx.notify();
            });
        })
        .detach();
    }
}

impl EventEmitter<FullscreenEvent> for GalleryFullscreen {}

impl Render for GalleryFullscreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = section_heading(self.selection.title.clone()).into_any_element();
        let image = self
            .selection
            .source
            .clone()
            .image()
            .size_full()
            .object_fit(ObjectFit::Contain);
        let mut body = div()
            .size_full()
            .flex()
            .gap_4()
            .child(div().flex_1().min_w_0().h_full().child(image));
        if !self.selection.caption.trim().is_empty() {
            body = body.child(
                div()
                    .id("fullscreen-gallery-caption")
                    .flex_none()
                    .w(rems(15.0))
                    .h_full()
                    .overflow_y_scrollbar()
                    .child(div().pr_2().child(self.selection.caption.clone())),
            );
        }
        let outcome = self.outcome.as_ref().map(|outcome| match outcome {
            Outcome::Done(text) => div()
                .text_color(cx.theme().muted_foreground)
                .child(text.clone()),
            Outcome::Failed(text) => div().text_color(cx.theme().danger).child(*text),
        });
        let actions = div()
            .flex()
            .items_center()
            .gap_2()
            .children(outcome)
            .child(
                Button::new("gallery-copy")
                    .icon(IconName::Copy)
                    .label(labels::GALLERY_COPY)
                    .on_click(cx.listener(|view, _, _, cx| view.copy(cx))),
            )
            .child(
                Button::new("gallery-download")
                    .icon(Icon::default().data(DOWNLOAD))
                    .label(labels::GALLERY_DOWNLOAD)
                    .on_click(cx.listener(|view, _, _, cx| view.download(cx))),
            )
            .into_any_element();
        self.frame
            .render(Some(title), Some(actions), body.into_any_element(), None, window, cx)
    }
}

struct GalleryAsset;

impl Asset for GalleryAsset {
    type Source = Source;
    type Output = Option<Arc<Image>>;

    fn load(source: Source, _: &mut App) -> impl Future<Output = Self::Output> + Send + 'static {
        source.load_image()
    }
}

impl GalleryReader {
    pub(crate) fn new(service: Arc<dyn DocumentsSudoService>, runtime: Handle, store: Store) -> Self {
        Self {
            service,
            runtime,
            store,
        }
    }

    pub(crate) fn image(&self, ticket: &TicketId, id: Uuid) -> Img {
        Source {
            reader: self.clone(),
            ticket: ticket.clone(),
            id,
        }
        .image()
    }

    pub(crate) fn list(&self, ticket: &TicketId, images: &[GalleryImage], cx: &App) -> Div {
        let view = div()
            .flex()
            .flex_col()
            .child(rail_section(labels::GALLERY_TITLE, cx));
        if images.is_empty() {
            return view.child(rail_empty(labels::GALLERY_EMPTY, cx));
        }
        let tiles = images.iter().map(|entry| {
            let id = entry.id;
            let title = entry.label.clone();
            let selection = GallerySelection {
                source: Source {
                    reader: self.clone(),
                    ticket: ticket.clone(),
                    id,
                },
                title: title.clone(),
                caption: entry.caption.clone(),
            };
            Button::new(id.to_string())
                .outline()
                .small()
                .w_full()
                .h(px(112.0))
                .min_w_0()
                .accessibility_label(title.clone())
                .tooltip(title.clone())
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            self.image(ticket, id)
                                .w_full()
                                .h(px(80.0))
                                .object_fit(ObjectFit::Contain),
                        )
                        .child(div().text_xs().truncate().child(title.clone())),
                )
                .on_click(move |_, window, cx| {
                    window.dispatch_action(Box::new(OpenGalleryImage(Some(selection.clone()))), cx);
                })
        });
        let mut tiles = tiles;
        let mut grid = div().flex().flex_col().gap_2().pt_2();
        while let Some(first) = tiles.next() {
            let second = tiles.next();
            let cell = |tile: Option<_>| div().flex_1().min_w_0().overflow_hidden().children(tile);
            grid = grid.child(
                div()
                    .flex()
                    .gap_2()
                    .w_full()
                    .child(cell(Some(first)))
                    .child(cell(second)),
            );
        }
        view.child(grid)
    }
}
