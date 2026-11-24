//! Images attached to the next message: pasted into the input or chosen with Attach.

use std::{path::Path, sync::Arc};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use corv::{DiscussImageAttachment, DiscussResourceLink};
use gpui::{
    ClipboardEntry, Context, Div, Image, ImageFormat, ObjectFit, ParentElement as _, PathPromptOptions, Window, div,
    img, prelude::*, px,
};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, button::ButtonVariants as _, input::Paste};

use super::Composer;
use {crate::components::Button, crate::labels::chat as labels};

/// One attached image: what is sent, and the decoded preview shown above the input.
#[derive(Clone)]
pub(super) enum ComposerImage {
    Image {
        attachment: DiscussImageAttachment,
        preview: Arc<Image>,
    },
    Resource(DiscussResourceLink),
}

impl ComposerImage {
    fn new(format: ImageFormat, bytes: Vec<u8>) -> Self {
        Self::Image {
            attachment: DiscussImageAttachment {
                mime_type: format.mime_type().to_owned(),
                data: STANDARD.encode(&bytes),
            },
            preview: Arc::new(Image::from_bytes(format, bytes)),
        }
    }
}

/// The image format a chosen file's extension names; other files are not attached.
fn format_for_path(path: &Path) -> Option<ImageFormat> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match extension.as_str() {
        "png" => ImageFormat::Png,
        "jpg" | "jpeg" => ImageFormat::Jpeg,
        "gif" => ImageFormat::Gif,
        "webp" => ImageFormat::Webp,
        _ => return None,
    })
}

impl Composer {
    /// Attaches clipboard images on paste; text pastes fall through to the input.
    pub(super) fn paste_images(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else {
            return;
        };
        let images: Vec<_> = item
            .entries()
            .iter()
            .filter_map(|entry| match entry {
                ClipboardEntry::Image(image) => Some(ComposerImage::new(image.format, image.bytes.clone())),
                _ => None,
            })
            .collect();
        if images.is_empty() {
            return;
        }
        self.attachments.extend(images);
        cx.stop_propagation();
        cx.notify();
    }

    /// Opens the file picker and attaches the chosen image files.
    pub(super) fn choose_images(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(labels::ATTACH_IMAGES.into()),
        });
        let runtime = self.runtime.clone();
        cx.spawn(async move |weak, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let read = runtime.spawn(async move {
                paths
                    .into_iter()
                    .filter_map(|path| {
                        if let Some(format) = format_for_path(&path) {
                            return std::fs::read(&path)
                                .ok()
                                .map(|bytes| ComposerImage::new(format, bytes));
                        }
                        let uri = url::Url::from_file_path(&path).ok()?.to_string();
                        let name = path.file_name()?.to_str()?.to_owned();
                        Some(ComposerImage::Resource(DiscussResourceLink {
                            uri,
                            name,
                            mime_type: None,
                        }))
                    })
                    .collect::<Vec<_>>()
            });
            let Ok(images) = read.await else {
                return;
            };
            let _ = weak.update(cx, |this, cx| {
                this.attachments.extend(images);
                cx.notify();
            });
        })
        .detach();
    }

    /// The attachment picker button.
    pub(super) fn render_attach_button(&self, cx: &mut Context<Self>) -> Button {
        Button::new("chat-attach-image")
            .outline()
            .map(|button| {
                if self.compact {
                    button.icon(IconName::Plus)
                } else {
                    button.label(labels::ATTACH)
                }
            })
            .accessibility_label(labels::ATTACH)
            .tooltip(labels::ATTACH_IMAGES)
            .on_click(cx.listener(|this, _, _, cx| this.choose_images(cx)))
    }

    /// Thumbnails of the attached images above the input, each with a remove control.
    pub(super) fn render_attachments(&self, cx: &mut Context<Self>) -> Option<Div> {
        if self.attachments.is_empty() {
            return None;
        }
        let border = cx.theme().border;
        let mut row = div().flex().flex_wrap().gap_2();
        for (index, image) in self.attachments.iter().enumerate() {
            let preview = match image {
                ComposerImage::Image { preview, .. } => div()
                    .size(px(96.0))
                    .border_1()
                    .border_color(border)
                    .overflow_hidden()
                    .child(
                        img(preview.clone())
                            .size_full()
                            .object_fit(ObjectFit::Cover),
                    ),
                ComposerImage::Resource(link) => div()
                    .border_1()
                    .border_color(border)
                    .child(link.name.clone()),
            };
            row = row.child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap_1()
                    .child(preview)
                    .child(
                        Button::new(("chat-remove-attachment", index))
                            .ghost()
                            .xsmall()
                            .icon(IconName::Close)
                            .tooltip(labels::REMOVE_ATTACHMENT)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if index < this.attachments.len() {
                                    this.attachments.remove(index);
                                }
                                cx.notify();
                            })),
                    ),
            );
        }
        Some(row)
    }
}
