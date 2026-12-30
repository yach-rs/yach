use std::{
    future::Future,
    io::Cursor,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use corv::DiscussSessionId;
use data_url::{DataUrl, DataUrlError, forgiving_base64::InvalidBase64};
use gif::{ColorOutput, DecodeOptions as GifDecodeOptions, DecodingError as GifDecodingError};
use gpui::{
    AnyElement, App, Asset, Bounds, Context, Div, EventEmitter, ImageCacheError, ImageSource, Img,
    InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement as _, Pixels, Point, Render, RenderImage, ScrollEvent, SharedString, SharedUri, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, canvas, div, img, point, px, size,
};
use gpui_kit::assets::IconName;
use gpui_kit::base::text::{TableData, TextView};
use gpui_kit::component::text::{InlineElement, MarkdownNode, MarkdownParseContext, MarkdownPlugin, markdown_ast};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, button::ButtonVariants as _};
use image::{
    AnimationDecoder, DynamicImage, Frame, Frames, ImageDecoder, ImageError, ImageFormat, ImageReader, Limits, Rgba,
    codecs::{gif::GifDecoder, webp::WebPDecoder},
};
use image_webp::{DecodingError as WebPDecodingError, WebPDecoder as WebPMetadataDecoder};
use thiserror::Error;
use url::Url;

use crate::chat::transcript::{TranscriptUiAction, TranscriptUiHandler};
use crate::components::fullscreen::{FullscreenEvent, FullscreenFrame};
use crate::components::project_store::ProjectStore;
use crate::components::ticket_link_row::{TicketLinkRow, ticket_link_row};
use hades::utils::ticket_link::YachLink;

use {
    crate::chat::transcript::TranscriptExpansion, crate::chat::transcript::TranscriptExpansionHandler,
    crate::chat::transcript::element_key, crate::chat::view_model::TurnIdentity,
    crate::chat::view_model::image_data_url, crate::chat::view_model::is_safe_image_source, crate::components::Button,
    crate::components::markdown, crate::labels::chat as labels,
};

/// The exact retained table or immutable image identity shared with inline rendering.
#[derive(Clone)]
pub(super) enum FullscreenContent {
    Table(TableData),
    Image(SharedUri),
    Diagram(Arc<RenderImage>),
}

#[derive(Clone)]
pub(super) struct SafeImageSource {
    uri: SharedUri,
    image: Arc<RenderImage>,
}

#[derive(Clone)]
pub(super) enum SafeImageAsset {}

impl Asset for SafeImageAsset {
    type Source = SharedUri;
    type Output = Result<SafeImageSource, Arc<ImageDecodeError>>;

    fn load(uri: Self::Source, _: &mut App) -> impl Future<Output = Self::Output> + Send + 'static {
        load_safe_image(uri)
    }
}

async fn load_safe_image(uri: SharedUri) -> Result<SafeImageSource, Arc<ImageDecodeError>> {
    try_safe_data_image_source(&uri, MAX_DECODED_IMAGE_BYTES)
        .map_err(Arc::new)?
        .ok_or_else(|| Arc::new(ImageDecodeError::InvalidData))
}

/// A local image file named in a reply, readable only inside its provider's image folder.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(super) struct ProviderImage {
    pub(super) path: PathBuf,
    pub(super) dir: PathBuf,
}

#[derive(Clone)]
pub(super) enum ProviderImageAsset {}

impl Asset for ProviderImageAsset {
    type Source = ProviderImage;
    type Output = Result<SafeImageSource, Arc<ImageDecodeError>>;

    fn load(source: Self::Source, _: &mut App) -> impl Future<Output = Self::Output> + Send + 'static {
        load_provider_image_asset(source)
    }
}

async fn load_provider_image_asset(source: ProviderImage) -> Result<SafeImageSource, Arc<ImageDecodeError>> {
    load_provider_image(&source).map_err(Arc::new)
}

const MAX_PROVIDER_IMAGE_FILE_BYTES: u64 = 20 * 1024 * 1024;

/// Reads an image file only after resolving it (links included) to a path inside the provider's folder.
fn load_provider_image(source: &ProviderImage) -> Result<SafeImageSource, ImageDecodeError> {
    let dir = std::fs::canonicalize(&source.dir).map_err(|_| ImageDecodeError::InvalidData)?;
    let path = std::fs::canonicalize(&source.path).map_err(|_| ImageDecodeError::InvalidData)?;
    if !path.starts_with(&dir) {
        return Err(ImageDecodeError::OutsideImageFolder);
    }
    let format = provider_image_format(&path).ok_or(ImageDecodeError::InvalidData)?;
    let size = std::fs::metadata(&path)
        .map_err(|_| ImageDecodeError::InvalidData)?
        .len();
    if size > MAX_PROVIDER_IMAGE_FILE_BYTES {
        return Err(ImageDecodeError::OutputLimit);
    }
    let bytes = std::fs::read(&path).map_err(|_| ImageDecodeError::InvalidData)?;
    let image = decode_render_image(&bytes, format, MAX_DECODED_IMAGE_BYTES)?;
    // A data URI lets the full-screen view open it like any other reply image.
    let mime = match format {
        ImageFormat::Png => "image/png",
        ImageFormat::Jpeg => "image/jpeg",
        ImageFormat::Gif => "image/gif",
        _ => "image/webp",
    };
    let uri = image_data_url(mime, &STANDARD.encode(&bytes)).ok_or(ImageDecodeError::OutputLimit)?;
    Ok(SafeImageSource {
        uri: SharedUri::from(uri),
        image,
    })
}

fn provider_image_format(path: &Path) -> Option<ImageFormat> {
    Some(match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => ImageFormat::Png,
        "jpg" | "jpeg" => ImageFormat::Jpeg,
        "gif" => ImageFormat::Gif,
        "webp" => ImageFormat::WebP,
        _ => return None,
    })
}

/// Resolve only payload-carried image data through GPUI's deduplicated asset cache.
pub(super) fn safe_image_asset(uri: SharedUri) -> Img {
    img(ImageSource::Custom(Arc::new(move |window, cx| {
        window.use_asset::<SafeImageAsset>(&uri, cx).map(|result| {
            result
                .map(|source| Arc::clone(&source.image))
                .map_err(|_| ImageCacheError::Asset(labels::INVALID_IMAGE_DATA.into()))
        })
    })))
}

impl SafeImageSource {
    /// Returns the decoded first frame's natural pixel dimensions.
    fn natural_size(&self) -> (f32, f32) {
        let size = self.image.size(0);
        (size.width.0 as f32, size.height.0 as f32)
    }

    /// Renders already-decoded GPUI-owned frames without resolving a URI.
    pub(super) fn render(&self) -> Img {
        img(ImageSource::Render(Arc::clone(&self.image)))
    }

    /// Return the original data URI used for the expansion action.
    pub(super) fn data_uri(&self) -> &SharedUri {
        &self.uri
    }
}

#[derive(IntoElement)]
pub(super) struct MessageImage {
    pub(super) id: String,
    pub(super) source: SharedUri,
    pub(super) column_width: Option<Pixels>,
    pub(super) open: Box<dyn Fn(&mut App)>,
}

impl gpui::RenderOnce for MessageImage {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Some(width) = self.column_width.filter(|width| *width > px(0.0)) else {
            return div().child(labels::IMAGE_LOADING).into_any_element();
        };
        match window.use_asset::<SafeImageAsset>(&self.source, cx) {
            Some(Ok(source)) => image_thumbnail(self.id, &source, width, self.open, cx).into_any_element(),
            Some(Err(_)) => div().child(labels::UNAVAILABLE_IMAGE).into_any_element(),
            None => div().child(labels::IMAGE_LOADING).into_any_element(),
        }
    }
}

pub(super) fn thumbnail_size(source: &SafeImageSource, available_width: Pixels) -> (f32, f32) {
    let (width, height) = source.natural_size();
    let scale = (360.0 / width)
        .min(220.0 / height)
        .min(f32::from(available_width) / width)
        .min(1.0);
    (width * scale, height * scale)
}

/// An image as a thumbnail with a corner button that opens it across the whole viewport, like tables.
/// The button sits on a solid chip so it stays visible over light and busy images.
pub(super) fn image_thumbnail(
    id: String,
    source: &SafeImageSource,
    available_width: Pixels,
    open: impl Fn(&mut App) + 'static,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let (backing, border) = (theme.background, theme.border);
    let (width, height) = thumbnail_size(source, available_width);
    let mut button_id = id.clone();
    button_id.push_str("-expand");
    div()
        .id(SharedString::from(id))
        .aria_label(labels::IMAGE_ALT)
        .relative()
        .w(px(width))
        .h(px(height))
        .child(source.render().w(px(width)).h(px(height)))
        .child(
            div()
                .absolute()
                .top_1()
                .right_1()
                .rounded(px(2.0))
                .border_1()
                .border_color(border)
                .bg(backing)
                .child(
                    Button::new(SharedString::from(button_id))
                        .ghost()
                        .xsmall()
                        .icon(IconName::Maximize)
                        .tooltip(labels::VIEW_FULL_SCREEN)
                        .on_click(move |_, _, app| open(app)),
                ),
        )
}

#[derive(Clone)]
struct MarkdownImage {
    url: String,
    alt: String,
    source_offset: usize,
}

#[derive(Clone)]
struct MarkdownYachLink {
    link: YachLink,
    offset: usize,
}

/// Recognizes application destinations in ordinary Markdown links.
#[derive(Clone)]
pub(super) struct YachLinkPlugin {
    pub(super) on_action: TranscriptUiHandler,
}

impl MarkdownPlugin for YachLinkPlugin {
    fn name(&self) -> &str {
        "yach-destination"
    }

    fn parse(&self, node: &markdown_ast::Node, context: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let markdown_ast::Node::Link(link) = node else {
            return None;
        };
        let destination = link.url.parse::<YachLink>().ok()?;
        let offset = context
            .offset()
            .saturating_add(node.position()?.start.offset);
        Some(
            MarkdownNode::new(
                self.name(),
                MarkdownYachLink {
                    link: destination,
                    offset,
                },
            )
            .text(link.url.clone())
            .markdown(context.node_source(node)?.to_owned()),
        )
    }

    fn render_inline(
        &self,
        node: &MarkdownNode,
        _: &gpui_kit::component::text::InlineRenderContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Option<InlineElement> {
        let data = node.data::<MarkdownYachLink>()?;
        let store = ProjectStore::global(cx).and_then(|store| store.read(cx).shared());
        let (title, secondary, action, unavailable) = match &data.link {
            YachLink::WorkshopRoom(room) => (
                labels::LINK_WORKSHOP.to_owned(),
                match room {
                    hades::user::WorkshopRoom::Stages => labels::LINK_ROOM_STAGES,
                    hades::user::WorkshopRoom::Tasks => labels::LINK_ROOM_TASKS,
                    hades::user::WorkshopRoom::Build => labels::LINK_ROOM_BUILD,
                    hades::user::WorkshopRoom::Context => labels::LINK_ROOM_CONTEXT,
                    hades::user::WorkshopRoom::Terrain => labels::LINK_ROOM_TERRAIN,
                }
                .to_owned(),
                labels::LINK_OPEN_ROOM,
                (!store
                    .as_ref()
                    .and_then(|store| store.user_state())
                    .is_some_and(|state| state.is_ok_and(|state| state.workshop_visible() && state.tabs_unlocked())))
                .then_some(labels::LINK_ROOM_LOCKED),
            ),
            YachLink::Ticket(id) | YachLink::TicketConversation(id) => {
                let held = store.as_ref().and_then(|store| store.ticket(id));
                if held.is_none() {
                    let handler = Arc::clone(&self.on_action);
                    let id = id.clone();
                    cx.defer(move |cx| handler(TranscriptUiAction::LoadTicketLink(id), cx));
                }
                let chat = matches!(&data.link, YachLink::TicketConversation(_));
                let title = held
                    .as_ref()
                    .map_or_else(|| labels::LINK_TICKET.to_owned(), |held| held.view.ticket.title.clone());
                let secondary = held
                    .as_ref()
                    .and_then(|held| {
                        let ticket = &held.view.ticket;
                        ticket
                            .entries
                            .iter()
                            .find(|entry| entry.stage_number == ticket.current_stage)
                            .map(|entry| entry.definition.step_name(entry.stage_number))
                    })
                    .unwrap_or_default();
                let unavailable = match held {
                    None => Some(labels::LINK_UNAVAILABLE),
                    Some(held) if chat && !ticket_chat_ready(&held.view.ticket) => Some(labels::LINK_NO_SESSION),
                    Some(_) => None,
                };
                (
                    title,
                    secondary,
                    if chat {
                        labels::LINK_OPEN_CHAT
                    } else {
                        labels::LINK_OPEN_TICKET
                    },
                    unavailable,
                )
            }
        };
        let handler = Arc::clone(&self.on_action);
        let link = data.link.clone();
        let on_open =
            Rc::new(move |_: &mut Window, cx: &mut App| handler(TranscriptUiAction::OpenYachLink(link.clone()), cx));
        Some(InlineElement::new(ticket_link_row(
            ("yach-link", data.offset),
            TicketLinkRow {
                title,
                secondary,
                action,
                unavailable,
                on_open,
            },
            cx,
        )))
    }
}

pub(super) fn ticket_chat_ready(ticket: &hades::ticket::Ticket) -> bool {
    ticket.current_interactive_session().is_some()
        && ticket.entries.iter().any(|entry| {
            entry.stage_number == ticket.current_stage
                && matches!(entry.session_state, Some(hades::ticket::InteractiveSessionState::Ready))
        })
}

#[derive(Clone)]
pub(super) struct SafeImagePlugin {
    pub(super) session: DiscussSessionId,
    pub(super) turn: TurnIdentity,
    pub(super) part_index: usize,
    pub(super) on_expand: TranscriptExpansionHandler,
    pub(super) image_dir: Option<PathBuf>,
    pub(super) column_width: Option<Pixels>,
}

impl SafeImagePlugin {
    /// A reply image given as a local file path, shown when it lies inside the provider's image folder.
    fn render_local(&self, image: &MarkdownImage, window: &mut Window, cx: &mut App) -> Option<InlineElement> {
        let path = Path::new(image.url.strip_prefix("file://").unwrap_or(&image.url));
        if !path.is_absolute() {
            return None;
        }
        let Some(dir) = self.image_dir.clone() else {
            return Some(InlineElement::new(labels::UNAVAILABLE_IMAGE));
        };
        let source = ProviderImage {
            path: path.to_path_buf(),
            dir,
        };
        Some(match window.use_asset::<ProviderImageAsset>(&source, cx) {
            Some(Ok(source)) => self.thumbnail(image, &source, cx),
            Some(Err(error)) => InlineElement::new(error.to_string()),
            None => InlineElement::new(labels::IMAGE_LOADING),
        })
    }

    /// A decoded reply image as a thumbnail whose corner button opens it full screen.
    fn thumbnail(&self, image: &MarkdownImage, source: &SafeImageSource, cx: &App) -> InlineElement {
        let Some(width) = self.column_width.filter(|width| *width > px(0.0)) else {
            return InlineElement::new(labels::IMAGE_LOADING);
        };
        let alt = if image.alt.is_empty() {
            labels::IMAGE_ALT.to_owned()
        } else {
            image.alt.clone()
        };
        let expanded_source = source.data_uri().as_ref().to_owned();
        let on_expand = Arc::clone(&self.on_expand);
        let session = self.session;
        let mut element_id = element_key("chat-inline-image", &self.turn, self.part_index);
        element_id.push('-');
        element_id.push_str(image.source_offset.to_string().as_str());
        // Let Kit derive the baseline from layout: the scaled height can exceed its rounded bounds.
        InlineElement::new(image_thumbnail(
            element_id,
            source,
            width,
            move |app| {
                on_expand(
                    TranscriptExpansion::Image {
                        session,
                        source: expanded_source.clone(),
                        alt: alt.clone(),
                    },
                    app,
                )
            },
            cx,
        ))
    }
}

impl MarkdownPlugin for SafeImagePlugin {
    fn name(&self) -> &str {
        "yach-safe-chat-image"
    }

    fn parse(&self, node: &markdown_ast::Node, context: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let markdown_ast::Node::Image(image) = node else {
            return None;
        };
        let source_offset = context
            .offset()
            .saturating_add(node.position()?.start.offset);
        let source = context.node_source(node)?.to_owned();
        let alt = image.alt.clone();
        Some(
            MarkdownNode::new(
                self.name(),
                MarkdownImage {
                    url: image.url.clone(),
                    alt: alt.clone(),
                    source_offset,
                },
            )
            .text(if alt.is_empty() { labels::IMAGE_ALT } else { &alt })
            .markdown(source),
        )
    }

    fn render_inline(
        &self,
        node: &MarkdownNode,
        _: &gpui_kit::component::text::InlineRenderContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<InlineElement> {
        let image = node.data::<MarkdownImage>()?;
        if let Some(local) = self.render_local(image, window, cx) {
            return Some(local);
        }
        let uri = SharedUri::from(image.url.clone());
        match window.use_asset::<SafeImageAsset>(&uri, cx) {
            Some(Ok(source)) => Some(self.thumbnail(image, &source, cx)),
            Some(Err(_)) => Some(InlineElement::new(labels::UNAVAILABLE_IMAGE)),
            None => Some(InlineElement::new(labels::IMAGE_LOADING)),
        }
    }
}

pub(super) fn safe_image_source(_uri: &SharedUri) -> ImageSource {
    ImageSource::Custom(Arc::new(|_, _| None))
}

#[derive(Debug, Error)]
pub(super) enum ImageDecodeError {
    /// The decoded RGBA frame output exceeds the configured budget.
    #[error("{}", labels::IMAGE_DECODE_OUTPUT_LIMIT)]
    OutputLimit,
    /// A raster decoder rejected the image payload.
    #[error(transparent)]
    Decode(#[from] ImageError),
    /// The data URL metadata is invalid.
    #[error("{}", labels::INVALID_IMAGE_DATA)]
    DataUrl(#[from] DataUrlError),
    /// The base64 image payload is invalid.
    #[error("{}", labels::INVALID_IMAGE_DATA)]
    Base64(#[from] InvalidBase64),
    /// The GIF decoder rejected the frame stream.
    #[error(transparent)]
    Gif(#[from] GifDecodingError),
    /// The WebP decoder rejected the frame stream.
    #[error(transparent)]
    WebP(#[from] WebPDecodingError),
    /// An embedded lossy frame's dimensions disagree with its animation header.
    #[error("{}", labels::INVALID_IMAGE_DATA)]
    WebPFrameDimensions,
    /// The payload contains no valid image frames.
    #[error("{}", labels::INVALID_IMAGE_DATA)]
    InvalidData,
    /// A local image path resolves outside its provider's image folder.
    #[error("{}", labels::IMAGE_OUTSIDE_FOLDER)]
    OutsideImageFolder,
}

const MAX_DECODED_IMAGE_BYTES: usize = 100 * 1024 * 1024;

/// Synchronous decoder adapter retained for focused unit coverage.
#[cfg(test)]
fn safe_data_image_source(uri: &SharedUri) -> Option<SafeImageSource> {
    match try_safe_data_image_source(uri, MAX_DECODED_IMAGE_BYTES) {
        Ok(source) => source,
        Err(_) => {
            tracing::debug!("Chat image decoding rejected the payload");
            None
        }
    }
}

fn try_safe_data_image_source(
    uri: &SharedUri,
    max_decoded_bytes: usize,
) -> Result<Option<SafeImageSource>, ImageDecodeError> {
    const PREFIXES: [&str; 4] = [
        "data:image/png;base64,",
        "data:image/jpeg;base64,",
        "data:image/gif;base64,",
        "data:image/webp;base64,",
    ];

    let value = uri.as_ref();
    if !is_safe_image_source(value) {
        return Ok(None);
    }
    let Some((prefix, format)) = PREFIXES.iter().find_map(|prefix| {
        value.strip_prefix(*prefix).map(|_| {
            let format = match *prefix {
                "data:image/png;base64," => ImageFormat::Png,
                "data:image/jpeg;base64," => ImageFormat::Jpeg,
                "data:image/gif;base64," => ImageFormat::Gif,
                _ => ImageFormat::WebP,
            };
            (*prefix, format)
        })
    }) else {
        return Ok(None);
    };
    let encoded = &value[prefix.len()..];
    if encoded.is_empty() || encoded.len() % 4 != 0 {
        return Ok(None);
    }
    let mut padding = 0;
    for (index, byte) in encoded.bytes().enumerate() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'+' | b'/' if padding == 0 => {}
            b'=' if index >= encoded.len().saturating_sub(2) => padding += 1,
            _ => return Ok(None),
        }
    }
    if padding > 2 {
        return Ok(None);
    }
    let parsed = DataUrl::process(value)?;
    let (bytes, _) = parsed.decode_to_vec()?;
    let image = decode_render_image(&bytes, format, max_decoded_bytes)?;
    Ok(Some(SafeImageSource {
        uri: uri.clone(),
        image,
    }))
}

fn bounded_limits(max_bytes: usize) -> Limits {
    let mut limits = Limits::no_limits();
    limits.max_alloc = Some(max_bytes as u64);
    limits
}

/// Decode supported raster bytes into the BGRA frames consumed by GPUI.
fn decode_render_image(
    bytes: &[u8],
    format: ImageFormat,
    max_bytes: usize,
) -> Result<Arc<RenderImage>, ImageDecodeError> {
    let mut frames = Vec::new();
    let mut used = 0usize;
    match format {
        ImageFormat::Gif => {
            preflight_gif_output(bytes, max_bytes)?;
            let mut decoder = GifDecoder::new(Cursor::new(bytes))?;
            ensure_rgba_dimensions_fit(decoder.dimensions(), max_bytes)?;
            // The decoder may transiently hold the prior canvas, raw frame, and composition.
            decoder.set_limits(bounded_limits(max_bytes.saturating_mul(3)))?;
            collect_bounded_frames(decoder.into_frames(), &mut frames, &mut used, max_bytes)?;
        }
        ImageFormat::WebP => {
            preflight_webp_output(bytes, max_bytes)?;
            let mut decoder = WebPDecoder::new(Cursor::new(bytes))?;
            ensure_rgba_dimensions_fit(decoder.dimensions(), max_bytes)?;
            if decoder.has_animation() {
                decoder.set_background_color(Rgba([0, 0, 0, 0]))?;
                collect_bounded_frames(decoder.into_frames(), &mut frames, &mut used, max_bytes)?;
            } else {
                let frame = decode_static(decoder, max_bytes)?;
                append_frame(frame, &mut frames, &mut used, max_bytes)?;
            }
        }
        _ => {
            let reader = ImageReader::with_format(Cursor::new(bytes), format);
            let mut decoder = reader.into_decoder()?;
            ensure_rgba_dimensions_fit(decoder.dimensions(), max_bytes)?;
            decoder.set_limits(bounded_limits(max_bytes))?;
            let frame = Frame::new(DynamicImage::from_decoder(decoder)?.into_rgba8());
            append_frame(frame, &mut frames, &mut used, max_bytes)?;
        }
    }
    if frames.is_empty() {
        return Err(ImageDecodeError::InvalidData);
    }
    for frame in &mut frames {
        for pixel in frame.buffer_mut().as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
    }
    Ok(Arc::new(RenderImage::new(frames)))
}

/// Preflight all GIF frame headers before the image decoder allocates any raster output.
fn preflight_gif_output(bytes: &[u8], max_bytes: usize) -> Result<usize, ImageDecodeError> {
    let mut options = GifDecodeOptions::new();
    options.set_color_output(ColorOutput::RGBA);
    options.skip_frame_decoding(true);
    let mut decoder = options.read_info(Cursor::new(bytes))?;
    let (width, height) = (usize::from(decoder.width()), usize::from(decoder.height()));
    if width == 0 || height == 0 {
        return Err(ImageDecodeError::InvalidData);
    }
    let frame_bytes = width
        .checked_mul(height)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or(ImageDecodeError::OutputLimit)?;
    if frame_bytes > max_bytes {
        return Err(ImageDecodeError::OutputLimit);
    }
    let mut output_bytes = 0usize;
    while let Some(frame) = decoder.next_frame_info()? {
        let source_frame_bytes = usize::from(frame.width)
            .checked_mul(usize::from(frame.height))
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or(ImageDecodeError::OutputLimit)?;
        if source_frame_bytes > max_bytes {
            return Err(ImageDecodeError::OutputLimit);
        }
        output_bytes = output_bytes
            .checked_add(frame_bytes)
            .ok_or(ImageDecodeError::OutputLimit)?;
        if output_bytes > max_bytes {
            return Err(ImageDecodeError::OutputLimit);
        }
    }
    if output_bytes == 0 {
        return Err(ImageDecodeError::InvalidData);
    }
    Ok(output_bytes)
}

/// Check parsed WebP animation metadata before decoding any frame pixels.
fn preflight_webp_output(bytes: &[u8], max_bytes: usize) -> Result<usize, ImageDecodeError> {
    validate_webp_alpha_frame_dimensions(bytes)?;
    let decoder = WebPMetadataDecoder::new(Cursor::new(bytes))?;
    let (width, height) = decoder.dimensions();
    let frame_bytes = (width as usize)
        .checked_mul(height as usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or(ImageDecodeError::OutputLimit)?;
    if frame_bytes == 0 {
        return Err(ImageDecodeError::InvalidData);
    }
    let frame_count = if decoder.is_animated() {
        usize::try_from(decoder.num_frames()).map_err(|_| ImageDecodeError::OutputLimit)?
    } else {
        1
    };
    if frame_count == 0 {
        return Err(ImageDecodeError::InvalidData);
    }
    let output_bytes = frame_bytes
        .checked_mul(frame_count)
        .ok_or(ImageDecodeError::OutputLimit)?;
    if output_bytes > max_bytes {
        return Err(ImageDecodeError::OutputLimit);
    }
    Ok(output_bytes)
}

/// Validate ALPH+VP8 frame dimensions before image-webp's vulnerable frame fill.
fn validate_webp_alpha_frame_dimensions(bytes: &[u8]) -> Result<(), ImageDecodeError> {
    let riff_end = webp_riff_end(bytes).ok_or(ImageDecodeError::InvalidData)?;
    let mut position = 12usize;
    while position < riff_end {
        let (kind, data_start, data_end, next) =
            webp_chunk(bytes, position, riff_end).ok_or(ImageDecodeError::InvalidData)?;
        if kind == b"ANMF" {
            validate_webp_anmf(bytes, data_start, data_end)?;
        }
        position = next;
    }
    Ok(())
}

fn webp_riff_end(bytes: &[u8]) -> Option<usize> {
    if bytes.get(..4)? != b"RIFF" || bytes.get(8..12)? != b"WEBP" {
        return None;
    }
    let riff_size = u32::from_le_bytes(bytes.get(4..8)?.try_into().ok()?) as usize;
    let end = riff_size.checked_add(8)?;
    (end == bytes.len() && end >= 12).then_some(end)
}

fn webp_chunk(bytes: &[u8], position: usize, parent_end: usize) -> Option<(&[u8], usize, usize, usize)> {
    let header_end = position.checked_add(8)?;
    if header_end > parent_end {
        return None;
    }
    let kind = bytes.get(position..position + 4)?;
    let size = u32::from_le_bytes(bytes.get(position + 4..header_end)?.try_into().ok()?) as usize;
    let data_end = header_end.checked_add(size)?;
    let next = data_end.checked_add(size & 1)?;
    (next <= parent_end).then_some((kind, header_end, data_end, next))
}

fn validate_webp_anmf(bytes: &[u8], data_start: usize, data_end: usize) -> Result<(), ImageDecodeError> {
    let header_end = data_start
        .checked_add(16)
        .ok_or(ImageDecodeError::InvalidData)?;
    if header_end > data_end {
        return Err(ImageDecodeError::InvalidData);
    }
    let declared_width = webp_u24(bytes, data_start + 6)
        .and_then(|width| width.checked_add(1))
        .ok_or(ImageDecodeError::InvalidData)?;
    let declared_height = webp_u24(bytes, data_start + 9)
        .and_then(|height| height.checked_add(1))
        .ok_or(ImageDecodeError::InvalidData)?;
    let (first_kind, _, _, next_position) =
        webp_chunk(bytes, header_end, data_end).ok_or(ImageDecodeError::InvalidData)?;
    if first_kind != b"ALPH" {
        if (first_kind == b"VP8 " || first_kind == b"VP8L") && next_position == data_end {
            return Ok(());
        }
        return Err(ImageDecodeError::InvalidData);
    }
    let (vp8_kind, vp8_start, vp8_end, vp8_next) =
        webp_chunk(bytes, next_position, data_end).ok_or(ImageDecodeError::InvalidData)?;
    if vp8_kind != b"VP8 " || vp8_next != data_end {
        return Err(ImageDecodeError::InvalidData);
    }
    let dimensions_end = vp8_start
        .checked_add(10)
        .ok_or(ImageDecodeError::InvalidData)?;
    if dimensions_end > vp8_end
        || bytes[vp8_start] & 1 != 0
        || bytes.get(vp8_start + 3..vp8_start + 6) != Some(&[0x9d, 0x01, 0x2a][..])
    {
        return Err(ImageDecodeError::InvalidData);
    }
    let actual_width = u16::from_le_bytes([bytes[vp8_start + 6], bytes[vp8_start + 7]]) & 0x3fff;
    let actual_height = u16::from_le_bytes([bytes[vp8_start + 8], bytes[vp8_start + 9]]) & 0x3fff;
    if actual_width == 0 || actual_height == 0 {
        return Err(ImageDecodeError::InvalidData);
    }
    if u32::from(actual_width) != declared_width || u32::from(actual_height) != declared_height {
        return Err(ImageDecodeError::WebPFrameDimensions);
    }
    Ok(())
}

fn webp_u24(bytes: &[u8], offset: usize) -> Option<u32> {
    let value = bytes.get(offset..offset.checked_add(3)?)?;
    Some(u32::from(value[0]) | (u32::from(value[1]) << 8) | (u32::from(value[2]) << 16))
}

fn decode_static<D: ImageDecoder>(decoder: D, max_bytes: usize) -> Result<Frame, ImageDecodeError> {
    ensure_rgba_dimensions_fit(decoder.dimensions(), max_bytes)?;
    Ok(Frame::new(DynamicImage::from_decoder(decoder)?.into_rgba8()))
}

/// Reject a raster canvas before asking a decoder to allocate its output.
fn ensure_rgba_dimensions_fit((width, height): (u32, u32), max_bytes: usize) -> Result<(), ImageDecodeError> {
    let decoded_bytes = (width as usize)
        .checked_mul(height as usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or(ImageDecodeError::OutputLimit)?;
    if decoded_bytes > max_bytes {
        return Err(ImageDecodeError::OutputLimit);
    }
    Ok(())
}

fn collect_bounded_frames<'a>(
    frames_iter: Frames<'a>,
    frames: &mut Vec<Frame>,
    used: &mut usize,
    max_bytes: usize,
) -> Result<(), ImageDecodeError> {
    for frame in frames_iter {
        append_frame(frame?, frames, used, max_bytes)?;
    }
    Ok(())
}

/// Retain a decoded frame only while the aggregate output remains within budget.
fn append_frame(
    frame: Frame,
    frames: &mut Vec<Frame>,
    used: &mut usize,
    max_bytes: usize,
) -> Result<(), ImageDecodeError> {
    let frame_bytes = frame.buffer().as_raw().len();
    let next = used
        .checked_add(frame_bytes)
        .ok_or(ImageDecodeError::OutputLimit)?;
    if next > max_bytes {
        return Err(ImageDecodeError::OutputLimit);
    }
    *used = next;
    frames.push(frame);
    Ok(())
}

#[derive(Clone)]
struct TableImageNode {
    url: String,
}

#[derive(Clone)]
struct FullscreenTableImagePlugin;

impl MarkdownPlugin for FullscreenTableImagePlugin {
    fn name(&self) -> &str {
        "chat-fullscreen-table-image-policy"
    }

    fn parse(&self, node: &markdown_ast::Node, _: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let markdown_ast::Node::Image(image) = node else {
            return None;
        };
        let alt = if image.alt.is_empty() {
            labels::IMAGE_ALT
        } else {
            image.alt.as_str()
        };
        let accessible_label = if is_safe_image_source(&image.url) {
            alt
        } else {
            labels::UNAVAILABLE_IMAGE
        };
        let markdown_node = MarkdownNode::new(self.name(), TableImageNode { url: image.url.clone() })
            .text(alt)
            .accessibility_label(accessible_label);
        Some(markdown_node)
    }

    fn render_inline(
        &self,
        node: &MarkdownNode,
        _: &gpui_kit::component::text::InlineRenderContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<InlineElement> {
        let image = node.data::<TableImageNode>()?;
        let url = SharedUri::from(image.url.clone());
        let content = match window.use_asset::<SafeImageAsset>(&url, cx) {
            Some(Ok(source)) => source.render().into_any_element(),
            Some(Err(_)) => div().child(labels::UNAVAILABLE_IMAGE).into_any_element(),
            None => div().child(labels::IMAGE_LOADING).into_any_element(),
        };
        Some(InlineElement::new(content))
    }
}

fn deny_table_image_resolution(_: &SharedUri) -> ImageSource {
    ImageSource::Custom(Arc::new(|_, _| None))
}

/// The file a Markdown link points at: a `file:` URL, or a path with no scheme. Web and other URLs, in-page
/// anchors and empty targets are not files; Git-style line fragments are retained.
pub(super) fn file_link(url: &str) -> Option<String> {
    match Url::parse(url) {
        Ok(parsed) if parsed.scheme() == "file" => parsed.to_file_path().ok().map(|path| {
            let mut path = path.to_string_lossy().into_owned();
            if let Some(fragment) = parsed
                .fragment()
                .filter(|fragment| fragment.starts_with('L'))
            {
                path.push('#');
                path.push_str(fragment);
            }
            path
        }),
        Ok(_)
            if crate::components::file_viewer::linked_location(url)
                .1
                .is_some()
                && url.split(':').next().is_some_and(|path| path.contains('.')) =>
        {
            Some(url.to_owned())
        }
        Ok(_) => None,
        Err(_) => {
            let path = if crate::components::file_viewer::linked_location(url)
                .1
                .is_some()
            {
                url.trim()
            } else {
                url.split('#').next().unwrap_or_default().trim()
            };
            (!path.is_empty()).then(|| path.to_owned())
        }
    }
}

fn render_table(table: &TableData) -> AnyElement {
    markdown::styled(
        TextView::markdown("chat-fullscreen-table", table.markdown.clone())
            .on_link_click(markdown::open_web_link)
            .image_source(deny_table_image_resolution)
            .plugin(FullscreenTableImagePlugin),
        None,
    )
}

const MIN_DIAGRAM_ZOOM: f32 = 0.25;
const MAX_DIAGRAM_ZOOM: f32 = 8.0;
const DIAGRAM_ZOOM_STEP: f32 = 1.25;

/// Instance-local camera over the already-screened raster, never over Markdown source.
struct DiagramViewport {
    zoom: f32,
    pan: Point<Pixels>,
    drag: Option<Point<Pixels>>,
}

impl Default for DiagramViewport {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            pan: point(px(0.0), px(0.0)),
            drag: None,
        }
    }
}

impl DiagramViewport {
    fn zoom_by(&mut self, factor: f32) {
        let zoom = (self.zoom * factor).clamp(MIN_DIAGRAM_ZOOM, MAX_DIAGRAM_ZOOM);
        self.pan *= zoom / self.zoom;
        self.pan_by(point(px(0.0), px(0.0)));
        self.zoom = zoom;
        self.drag = None;
    }

    fn pan_by(&mut self, delta: Point<Pixels>) {
        // Camera limits do not affect the raster allocation or trigger another layout.
        self.pan.x = px(f32::from(self.pan.x + delta.x).clamp(-32_768.0, 32_768.0));
        self.pan.y = px(f32::from(self.pan.y + delta.y).clamp(-32_768.0, 32_768.0));
    }

    fn image_bounds(&self, viewport: Bounds<Pixels>, image: &RenderImage) -> Bounds<Pixels> {
        let natural = image.size(0);
        let width = (natural.width.0 as f32).max(1.0);
        let height = (natural.height.0 as f32).max(1.0);
        let fit = (f32::from(viewport.size.width) / width).min(f32::from(viewport.size.height) / height);
        let scaled = size(px(width * fit * self.zoom), px(height * fit * self.zoom));
        Bounds::new(
            viewport.origin
                + point(
                    (viewport.size.width - scaled.width) / 2.0,
                    (viewport.size.height - scaled.height) / 2.0,
                )
                + self.pan,
            scaled,
        )
    }
}

/// Retained full-window presentation; closing requests return to the owner,
/// which retains and restores the chat page and its focus target.
pub(super) struct FullscreenView {
    content: FullscreenContent,
    frame: FullscreenFrame,
    diagram: DiagramViewport,
}

impl FullscreenView {
    pub(super) fn new(content: FullscreenContent, cx: &mut Context<Self>) -> Self {
        Self {
            content,
            frame: FullscreenFrame::new(cx),
            diagram: DiagramViewport::default(),
        }
    }

    /// Keyboard camera controls stay inside this viewer and leave Tab to native Kit controls.
    fn diagram_key(&mut self, key: &str) -> bool {
        if !matches!(self.content, FullscreenContent::Diagram(_)) {
            return false;
        }
        match key {
            "+" | "=" => self.diagram.zoom_by(DIAGRAM_ZOOM_STEP),
            "-" => self.diagram.zoom_by(1.0 / DIAGRAM_ZOOM_STEP),
            "0" => self.diagram = DiagramViewport::default(),
            "left" => self.diagram.pan_by(point(px(-40.0), px(0.0))),
            "right" => self.diagram.pan_by(point(px(40.0), px(0.0))),
            "up" => self.diagram.pan_by(point(px(0.0), px(-40.0))),
            "down" => self.diagram.pan_by(point(px(0.0), px(40.0))),
            _ => return false,
        }
        true
    }

    fn diagram_controls(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                Button::new("chat-diagram-zoom-out")
                    .label(labels::DIAGRAM_ZOOM_OUT)
                    .tooltip(labels::DIAGRAM_ZOOM_OUT_HINT)
                    .disabled(self.diagram.zoom <= MIN_DIAGRAM_ZOOM)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.diagram.zoom_by(1.0 / DIAGRAM_ZOOM_STEP);
                        cx.notify();
                    })),
            )
            .child(labels::diagram_zoom(self.diagram.zoom))
            .child(
                Button::new("chat-diagram-zoom-in")
                    .label(labels::DIAGRAM_ZOOM_IN)
                    .tooltip(labels::DIAGRAM_ZOOM_IN_HINT)
                    .disabled(self.diagram.zoom >= MAX_DIAGRAM_ZOOM)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.diagram.zoom_by(DIAGRAM_ZOOM_STEP);
                        cx.notify();
                    })),
            )
            .child(
                Button::new("chat-diagram-fit")
                    .label(labels::DIAGRAM_FIT)
                    .tooltip(labels::DIAGRAM_FIT_HINT)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.diagram = DiagramViewport::default();
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    fn render_diagram(&self, image: Arc<RenderImage>, cx: &mut Context<Self>) -> AnyElement {
        let zoom = self.diagram.zoom;
        let pan = self.diagram.pan;
        let paint_image = Arc::clone(&image);
        let drawing = canvas(
            move |bounds, _, _| DiagramViewport { zoom, pan, drag: None }.image_bounds(bounds, &image),
            move |bounds, image_bounds, window, _| {
                if let Err(error) = window.paint_image(
                    bounds,
                    image_bounds,
                    Default::default(),
                    Arc::clone(&paint_image),
                    0,
                    false,
                ) {
                    tracing::debug!(%error, "Could not paint fullscreen diagram");
                }
            },
        )
        .size_full();
        div()
            .id("chat-diagram-viewport")
            .relative()
            .size_full()
            .overflow_hidden()
            .cursor_grab()
            .aria_label(labels::DIAGRAM_PAN_HINT)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.frame.focus().focus(window, cx);
                    this.diagram.drag = Some(event.position);
                    cx.stop_propagation();
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if !event.dragging() {
                    this.diagram.drag = None;
                    return;
                }
                if let Some(previous) = this.diagram.drag {
                    this.diagram.drag = Some(event.position);
                    this.diagram.pan_by(event.position - previous);
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, _| this.diagram.drag = None),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, _| this.diagram.drag = None),
            )
            .on_scroll(cx.listener(|this, event: &ScrollEvent, window, cx| {
                let vertical = event.delta.pixel_delta(window.line_height()).y;
                if vertical == px(0.0) {
                    return;
                }
                let steps = (f32::from(vertical) / f32::from(window.line_height())).clamp(-3.0, 3.0);
                this.diagram.zoom_by(DIAGRAM_ZOOM_STEP.powf(steps));
                cx.stop_propagation();
                cx.notify();
            }))
            .child(drawing)
            .into_any_element()
    }

    fn render_content(&self, cx: &mut Context<Self>) -> AnyElement {
        match &self.content {
            FullscreenContent::Table(table) => render_table(table),
            FullscreenContent::Image(uri) => safe_image_asset(uri.clone()).into_any_element(),
            FullscreenContent::Diagram(image) => self.render_diagram(Arc::clone(image), cx),
        }
    }
}

impl EventEmitter<FullscreenEvent> for FullscreenView {}

impl Render for FullscreenView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let diagram = matches!(self.content, FullscreenContent::Diagram(_));
        let controls = diagram.then(|| self.diagram_controls(cx));
        let content = self.render_content(cx);
        let footer = diagram.then(|| {
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(labels::DIAGRAM_PAN_HINT)
                .into_any_element()
        });
        self.frame
            .render(controls, None, content, footer, window, cx)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if !event.keystroke.modifiers.control
                    && !event.keystroke.modifiers.alt
                    && !event.keystroke.modifiers.platform
                    && this.diagram_key(&event.keystroke.key)
                {
                    cx.notify();
                    cx.stop_propagation();
                }
            }))
    }
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    use gif::{Encoder as GifEncoder, Frame as GifFrame};
    use gpui::{
        AppContext as _, Entity, ImageSource, Render, Subscription, TestAppContext, VisualContext as _,
        VisualTestContext,
    };
    use image::{ImageBuffer, Rgba, codecs::gif::GifEncoder as ImageGifEncoder};

    use super::*;

    fn write_png(path: &Path) {
        ImageBuffer::from_pixel(2, 2, Rgba([255u8, 0, 0, 255]))
            .save_with_format(path, ImageFormat::Png)
            .unwrap();
    }

    #[test]
    fn provider_images_load_only_from_inside_the_image_folder() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("images");
        std::fs::create_dir(&folder).unwrap();
        let inside = folder.join("shot.png");
        let outside = root.path().join("elsewhere.png");
        write_png(&inside);
        write_png(&outside);
        let request = |path: &Path| ProviderImage {
            path: path.to_path_buf(),
            dir: folder.clone(),
        };

        assert!(load_provider_image(&request(&inside)).is_ok());
        assert!(matches!(
            load_provider_image(&request(&outside)),
            Err(ImageDecodeError::OutsideImageFolder)
        ));
        let escape = folder.join("..").join("elsewhere.png");
        assert!(matches!(
            load_provider_image(&request(&escape)),
            Err(ImageDecodeError::OutsideImageFolder)
        ));
    }

    /// Normalize the decoder's data/URI pair without interpreting provider JSON.
    fn image_source_from_message(
        mime_type: Option<&str>,
        data: Option<&str>,
        uri: Option<&str>,
    ) -> Option<SafeImageSource> {
        if let Some(data) = data {
            let mime_type = mime_type?;
            let prefix = match mime_type {
                "image/png" => "data:image/png;base64,",
                "image/jpeg" => "data:image/jpeg;base64,",
                "image/gif" => "data:image/gif;base64,",
                "image/webp" => "data:image/webp;base64,",
                _ => return None,
            };
            let mut data_uri = String::from(prefix);
            data_uri.push_str(data);
            return safe_data_image_source(&SharedUri::from(data_uri));
        }
        let uri = SharedUri::from(uri?.to_owned());
        safe_data_image_source(&uri)
    }

    struct ImageTestRoot {
        uri: SharedUri,
        fullscreen: Entity<FullscreenView>,
    }

    impl Render for ImageTestRoot {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .child(safe_image_asset(self.uri.clone()))
                .child(self.fullscreen.clone())
        }
    }

    struct FullscreenTestHost {
        view: Entity<FullscreenView>,
        _events: Subscription,
    }

    impl FullscreenTestHost {
        fn new(content: FullscreenContent, closed: Arc<AtomicBool>, cx: &mut Context<Self>) -> Self {
            let view = cx.new(|cx| FullscreenView::new(content, cx));
            let events = cx.subscribe(&view, move |_, _, event, _| {
                if *event == FullscreenEvent::Close {
                    closed.store(true, Ordering::SeqCst);
                }
            });
            Self { view, _events: events }
        }
    }

    impl Render for FullscreenTestHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.view.clone()
        }
    }

    #[test]
    fn fullscreen_table_uses_the_kit_table_snapshot_verbatim() {
        let table = TableData {
            headers: vec!["Evidence".to_owned(), "Finding".to_owned()],
            rows: vec![vec![
                "retention.rs:42–43".to_owned(),
                "Seconds divided by 86,400".to_owned(),
            ]],
            markdown: "| Evidence | Finding |\n| --- | --- |\n| retention.rs:42–43 | Seconds divided by 86,400 |"
                .to_owned(),
            span: None,
        };
        let FullscreenContent::Table(content) = FullscreenContent::Table(table.clone()) else {
            unreachable!();
        };
        assert_eq!(content, table);
    }

    #[test]
    fn unsupported_image_schemes_are_not_loaded() {
        let remote = SharedUri::from("https://example.invalid/image.png");
        let local = SharedUri::from("file:///private/image.png");
        assert!(safe_data_image_source(&remote).is_none());
        assert!(safe_data_image_source(&local).is_none());
    }

    #[test]
    fn table_image_resolution_never_uses_uri_fetching() {
        for uri in [
            "https://provider.invalid/image.png",
            "file:///private/image.png",
            "data:image/png;base64,AQID",
        ] {
            assert!(matches!(
                deny_table_image_resolution(&SharedUri::from(uri)),
                ImageSource::Custom(_)
            ));
        }
    }

    #[gpui::test]
    fn fullscreen_focus_receives_escape_and_retains_the_exact_table(cx: &mut TestAppContext) {
        let table = TableData {
            headers: vec!["Evidence".to_owned(), "Finding".to_owned()],
            rows: vec![vec!["retention.rs:42–43".to_owned(), "Seconds divided by 86,400".to_owned()]],
            markdown: "| Evidence | Finding |\n| --- | --- |\n| ![provider image](https://provider.invalid/image.png) | [source](file:///private/source) |".to_owned(),
            span: None,
        };
        let expected_table = table.clone();
        let closed = Arc::new(AtomicBool::new(false));
        cx.update(gpui_kit::init);
        let (host, visual) = cx.add_window_view({
            let closed = Arc::clone(&closed);
            move |_, cx| FullscreenTestHost::new(FullscreenContent::Table(table), closed, cx)
        });
        visual.update(|window, app| window.draw(app).clear(app));
        visual.run_until_parked();

        assert!(
            visual.update(|window, app| window.simulate_next_frame(app)) > 0,
            "the fullscreen render must schedule its initial focus callback",
        );
        visual.run_until_parked();

        let window = visual.windows()[0];
        visual.update_window_entity(&host, |host, window, app| {
            let view = host.view.read(app);
            assert!(view.frame.focus().is_focused(window));
            let FullscreenContent::Table(content) = &view.content else {
                panic!("fullscreen table content changed kind");
            };
            assert_eq!(content, &expected_table);
        });
        visual.dispatch_keystroke(window, gpui::Keystroke::parse("escape").expect("valid dismissal key"));
        visual.run_until_parked();

        assert!(closed.load(Ordering::SeqCst));
    }

    #[test]
    fn explicit_image_data_uses_the_same_safe_source_contract() {
        let uri = SharedUri::from(
            "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==",
        );
        assert!(try_safe_data_image_source(&uri, 4).unwrap().is_some());
        assert!(matches!(
            try_safe_data_image_source(&uri, 3),
            Err(ImageDecodeError::OutputLimit)
        ));
        let source = safe_data_image_source(&uri).unwrap();
        assert_eq!(source.data_uri().as_ref(), uri.as_ref());
        let inline_source = source.clone();
        let fullscreen_source = source.clone();
        assert!(Arc::ptr_eq(&inline_source.image, &fullscreen_source.image));
        let from_message = image_source_from_message(
            Some("image/png"),
            Some("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg=="),
            Some("https://example.invalid/a.png"),
        )
        .unwrap();
        assert_eq!(from_message.data_uri().as_ref(), uri.as_ref());
        assert!(image_source_from_message(Some("image/svg+xml"), Some("PHN2Zz4="), None).is_none());
        assert!(image_source_from_message(Some("image/png"), None, Some("https://example.invalid/a.png")).is_none());
    }

    #[gpui::test]
    fn safe_data_image_is_decoded_into_shared_gpui_render_frames(cx: &mut TestAppContext) {
        const PNG_DATA: &str =
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==";
        cx.update(gpui_kit::init);
        let mut data_uri = String::from("data:image/png;base64,");
        data_uri.push_str(PNG_DATA);
        let uri = SharedUri::from(data_uri);
        let (root, cx) = cx.add_window_view(move |_, cx| {
            let fullscreen = cx.new(|cx| FullscreenView::new(FullscreenContent::Image(uri.clone()), cx));
            ImageTestRoot { uri, fullscreen }
        });
        let cx: &mut VisualTestContext = cx;
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
        cx.update_window_entity(&root, |root, _, app| {
            let FullscreenContent::Image(uri) = &root.fullscreen.read(app).content else {
                panic!("fullscreen content changed kind");
            };
            assert_eq!(uri, &root.uri);
            let loaded = app
                .fetch_asset::<SafeImageAsset>(&root.uri)
                .unwrap()
                .unwrap();
            let reused = app
                .fetch_asset::<SafeImageAsset>(&root.uri)
                .unwrap()
                .unwrap();
            assert!(Arc::ptr_eq(&loaded.image, &reused.image));
            assert_eq!(loaded.data_uri(), &root.uri);
            assert_eq!(loaded.image.frame_count(), 1);
            assert_eq!(loaded.image.as_bytes(0), Some(&[0, 0, 255, 255][..]));
        });
    }

    #[test]
    fn animated_gif_output_budget_is_preflighted_before_frame_decoding() {
        let mut bytes = Vec::new();
        {
            let mut encoder = ImageGifEncoder::new(&mut bytes);
            encoder
                .encode_frames([
                    Frame::new(ImageBuffer::from_pixel(1, 1, Rgba([255, 0, 0, 255]))),
                    Frame::new(ImageBuffer::from_pixel(1, 1, Rgba([0, 255, 0, 255]))),
                ])
                .unwrap();
        }

        assert!(matches!(
            decode_render_image(&bytes, ImageFormat::Gif, 4),
            Err(ImageDecodeError::OutputLimit)
        ));
        assert_eq!(preflight_gif_output(&bytes, 8).unwrap(), 8);
        let rendered = decode_render_image(&bytes, ImageFormat::Gif, 8).unwrap();
        assert_eq!(rendered.frame_count(), 2);
        assert_eq!(rendered.as_bytes(0), Some(&[0, 0, 255, 255][..]));
        assert_eq!(rendered.as_bytes(1), Some(&[0, 255, 0, 255][..]));
    }

    #[test]
    fn malicious_gif_canvas_is_rejected_before_decoder_allocation() {
        let mut bytes = Vec::new();
        let palette = [255, 0, 0, 0, 0, 0];
        let pixels = [0];
        {
            let mut encoder = GifEncoder::new(&mut bytes, u16::MAX, u16::MAX, &palette).unwrap();
            let frame = GifFrame {
                width: 1,
                height: 1,
                buffer: Cow::Borrowed(&pixels),
                ..GifFrame::default()
            };
            encoder.write_frame(&frame).unwrap();
        }
        assert!(matches!(
            decode_render_image(&bytes, ImageFormat::Gif, 16),
            Err(ImageDecodeError::OutputLimit)
        ));
    }

    #[test]
    fn animated_webp_alpha_vp8_dimension_mismatch_is_rejected_before_decode() {
        fn chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
            let mut chunk = kind.to_vec();
            chunk.extend_from_slice(&(data.len() as u32).to_le_bytes());
            chunk.extend_from_slice(data);
            if !data.len().is_multiple_of(2) {
                chunk.push(0);
            }
            chunk
        }
        fn animated_frame(encoded_width: u16, payload_type: &[u8; 4], riff_adjustment: i32) -> Vec<u8> {
            let mut extended = [0u8; 10];
            extended[0] = 0x02;
            let vp8x = chunk(b"VP8X", &extended);
            let animation = chunk(b"ANIM", &[0; 6]);
            let alpha = chunk(b"ALPH", &[0]);
            let mut vp8 = vec![0; 10];
            vp8[3..6].copy_from_slice(&[0x9d, 0x01, 0x2a]);
            vp8[6..8].copy_from_slice(&encoded_width.to_le_bytes());
            vp8[8..10].copy_from_slice(&1u16.to_le_bytes());
            let encoded = chunk(payload_type, &vp8);
            let mut frame = vec![0; 16];
            frame.extend_from_slice(&alpha);
            frame.extend_from_slice(&encoded);
            let anmf = chunk(b"ANMF", &frame);
            let riff_size = (4 + vp8x.len() + animation.len() + anmf.len()) as i32 + riff_adjustment;
            let mut bytes = b"RIFF".to_vec();
            bytes.extend_from_slice(&(riff_size as u32).to_le_bytes());
            bytes.extend_from_slice(b"WEBP");
            bytes.extend_from_slice(&vp8x);
            bytes.extend_from_slice(&animation);
            bytes.extend_from_slice(&anmf);
            bytes
        }

        assert!(matches!(
            decode_render_image(&animated_frame(2, b"VP8 ", 0), ImageFormat::WebP, 4),
            Err(ImageDecodeError::WebPFrameDimensions)
        ));
        assert!(matches!(
            validate_webp_alpha_frame_dimensions(&animated_frame(1, b"JUNK", 0)),
            Err(ImageDecodeError::InvalidData)
        ));
        let mut invalid_header = animated_frame(1, b"VP8 ", 0);
        let vp8_chunk = invalid_header
            .windows(4)
            .position(|window| window == b"VP8 ")
            .expect("fixture contains VP8 chunk");
        invalid_header[vp8_chunk + 11] = 0;
        assert!(matches!(
            validate_webp_alpha_frame_dimensions(&invalid_header),
            Err(ImageDecodeError::InvalidData)
        ));
        assert!(matches!(
            validate_webp_alpha_frame_dimensions(&animated_frame(2, b"VP8 ", 1)),
            Err(ImageDecodeError::InvalidData)
        ));
        assert!(matches!(
            validate_webp_alpha_frame_dimensions(&animated_frame(1, b"VP8 ", -1)),
            Err(ImageDecodeError::InvalidData)
        ));
        assert_eq!(preflight_webp_output(&animated_frame(1, b"VP8 ", 0), 4).unwrap(), 4);
    }
}
