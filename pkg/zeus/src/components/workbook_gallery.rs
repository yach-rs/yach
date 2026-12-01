use std::future::Future;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use gpui::{
    App, Asset, Div, Image, ImageCacheError, ImageFormat, ImageSource, Img, ParentElement as _, Styled as _, div, img,
};
use gpui_kit::component::{Sizable as _, WindowExt as _, button::ButtonVariants as _};
use hades::documents::{DocumentsSudoService, GalleryImage, OpenTicketGalleryImageInput};
use hades::ticket::TicketId;
use tokio::runtime::Handle;
use uuid::Uuid;

use crate::components::Button;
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

struct GalleryAsset;

impl Asset for GalleryAsset {
    type Source = Source;
    type Output = Option<Arc<Image>>;

    #[expect(
        clippy::manual_async_fn,
        reason = "Asset requires a Send + 'static future that does not capture App"
    )]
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
        let source = Source {
            reader: self.clone(),
            ticket: ticket.clone(),
            id,
        };
        img(ImageSource::Custom(Arc::new(move |window, cx| {
            match window.use_asset::<GalleryAsset>(&source, cx) {
                Some(Some(image)) => image.use_render_image(window, cx).map(Ok),
                Some(None) => Some(Err(ImageCacheError::Asset(labels::GALLERY_IMAGE_UNAVAILABLE.into()))),
                None => None,
            }
        })))
    }

    pub(crate) fn list(&self, ticket: &TicketId, images: &[GalleryImage], cx: &App) -> Div {
        let mut view = div()
            .flex()
            .flex_col()
            .child(rail_section(labels::GALLERY_TITLE, cx));
        if images.is_empty() {
            return view.child(rail_empty(labels::GALLERY_EMPTY, cx));
        }
        for entry in images {
            let reader = self.clone();
            let ticket = ticket.clone();
            let id = entry.id;
            let title = entry.label.clone();
            let caption = entry.caption.clone();
            view = view.child(
                Button::new(id.to_string())
                    .link()
                    .small()
                    .label(entry.label.clone())
                    .on_click(move |_, window, cx| {
                        let reader = reader.clone();
                        let ticket = ticket.clone();
                        let title = title.clone();
                        let caption = caption.clone();
                        window.open_dialog(cx, move |dialog, _, _| {
                            dialog.title(title.clone()).child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_2()
                                    .child(reader.image(&ticket, id).max_w_full())
                                    .child(caption.clone()),
                            )
                        });
                    }),
            );
        }
        view
    }
}
