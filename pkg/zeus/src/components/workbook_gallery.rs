use std::fmt::{self, Debug, Formatter};
use std::future::Future;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use gpui::{
    App, Asset, Context, Div, EventEmitter, Image, ImageCacheError, ImageFormat, ImageSource, Img,
    InteractiveElement as _, IntoElement, ObjectFit, ParentElement as _, Render, Styled as _, StyledImage as _, Window,
    div, img, px, rems,
};
use gpui_kit::component::{Sizable as _, scroll::ScrollableElement as _};
use hades::documents::{DocumentsSudoService, GalleryImage, OpenTicketGalleryImageInput};
use hades::ticket::TicketId;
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
}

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

pub(crate) struct GalleryFullscreen {
    frame: FullscreenFrame,
    selection: GallerySelection,
}

impl GalleryFullscreen {
    pub(crate) fn new(selection: GallerySelection, cx: &mut Context<Self>) -> Self {
        Self {
            frame: FullscreenFrame::new(cx),
            selection,
        }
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
        self.frame
            .render(Some(title), body.into_any_element(), None, window, cx)
    }
}

struct GalleryAsset;

impl Asset for GalleryAsset {
    type Source = Source;
    type Output = Option<Arc<Image>>;

    fn load(source: Source, _: &mut App) -> impl Future<Output = Self::Output> + Send + 'static {
        let Source { reader, ticket, id } = source;
        async move {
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
            Some(Arc::new(Image::from_bytes(ImageFormat::Png, output.png)))
        }
    }
}

impl GalleryReader {
    pub(crate) fn new(service: Arc<dyn DocumentsSudoService>, runtime: Handle) -> Self {
        Self { service, runtime }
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
