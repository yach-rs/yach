//! Images attached to the next message: pasted into the input or chosen with Attach.

use std::{fmt::Write as _, path::Path, sync::Arc};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use corv::{DiscussImageAttachment, DiscussResourceLink};
use gpui::{
    ClipboardEntry, ClipboardItem, Context, Div, Image, ImageFormat, ObjectFit, ParentElement as _, PathPromptOptions,
    Window, div, img, prelude::*, px,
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
        number: u64,
    },
    Resource(DiscussResourceLink),
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext as _, ClipboardItem, Image, ImageFormat, TestAppContext, VisualContext as _};

    use super::{Composer, ComposerImage};
    use crate::settings::store::AssistantReadingSettings;

    #[gpui::test]
    fn paste_and_attach_keep_session_numbers_and_removal_leaves_text(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let bridge = hermes::DiscussBridge::new(None, None);
        let session = corv::DiscussSessionId::new();
        cx.update(gpui_kit::init);
        let (composer, visual) = cx.add_window_view({
            let bridge = bridge.clone();
            let handle = runtime.handle().clone();
            move |window, cx| {
                Composer::new(
                    session,
                    bridge,
                    handle,
                    vec![],
                    AssistantReadingSettings::default(),
                    window,
                    cx,
                )
            }
        });
        visual.update_window_entity(&composer, |composer, window, cx| {
            composer.input.update(cx, |input, cx| {
                input.set_value("before after".to_owned(), window, cx);
                input.set_selected_range(7..7, cx);
            });
            let image = Image::from_bytes(ImageFormat::Png, vec![1, 2, 3]);
            assert!(composer.attach_clipboard_images(&ClipboardItem::new_image(&image), window, cx));
            assert_eq!(composer.input.read(cx).value(), "before (image 1)after");
            assert!(!composer.attach_clipboard_images(&ClipboardItem::new_string("text".into()), window, cx));
            assert_eq!(composer.input.read(cx).value(), "before (image 1)after");

            let mut chosen = vec![ComposerImage::new(ImageFormat::Png, vec![4])];
            assert_eq!(composer.number_images(&mut chosen, false), "");
            composer.attachments.extend(chosen);
            composer.remove_attachment(0);
            assert_eq!(composer.input.read(cx).value(), "before (image 1)after");
            assert_eq!(composer.removed_image_numbers, vec![1]);
            assert!(matches!(
                &composer.attachments[0],
                ComposerImage::Image { number: 2, .. }
            ));
            assert_eq!(bridge.next_image_number(session), 3);
            assert_eq!(bridge.next_image_number(corv::DiscussSessionId::new()), 1);
        });
    }
}

impl ComposerImage {
    fn new(format: ImageFormat, bytes: Vec<u8>) -> Self {
        Self::Image {
            attachment: DiscussImageAttachment {
                mime_type: format.mime_type().to_owned(),
                data: STANDARD.encode(&bytes),
            },
            preview: Arc::new(Image::from_bytes(format, bytes)),
            number: 0,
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
    pub(super) fn paste_images(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else {
            return;
        };
        if self.attach_clipboard_images(&item, window, cx) {
            cx.stop_propagation();
        }
    }

    fn attach_clipboard_images(&mut self, item: &ClipboardItem, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let mut images: Vec<_> = item
            .entries()
            .iter()
            .filter_map(|entry| match entry {
                ClipboardEntry::Image(image) => Some(ComposerImage::new(image.format, image.bytes.clone())),
                _ => None,
            })
            .collect();
        if images.is_empty() {
            return false;
        }
        let markers = self.number_images(&mut images, true);
        self.input
            .update(cx, |input, cx| input.replace(markers, window, cx));
        self.attachments.extend(images);
        cx.notify();
        true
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
            let Ok(mut images) = read.await else {
                return;
            };
            let _ = weak.update(cx, |this, cx| {
                this.number_images(&mut images, false);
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
                ComposerImage::Image { preview, number, .. } => div()
                    .flex()
                    .flex_col()
                    .child(labels::image_number(*number))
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
                                this.remove_attachment(index);
                                cx.notify();
                            })),
                    ),
            );
        }
        Some(row)
    }

    fn remove_attachment(&mut self, index: usize) {
        if index < self.attachments.len()
            && let ComposerImage::Image { number, .. } = self.attachments.remove(index)
        {
            self.removed_image_numbers.push(number);
        }
    }

    fn number_images(&self, images: &mut [ComposerImage], pasted: bool) -> String {
        let mut markers = String::new();
        for image in images {
            if let ComposerImage::Image { number, .. } = image {
                *number = self.bridge.next_image_number(self.session_id);
                if pasted {
                    let _ = write!(markers, "(image {number})");
                }
            }
        }
        markers
    }
}
