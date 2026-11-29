use std::sync::Arc;

use gpui::{ImageSource, SharedUri};

/// Prevents Markdown images from resolving any source.
pub(super) fn safe_image_source(_uri: &SharedUri) -> ImageSource {
    ImageSource::Custom(Arc::new(|_, _| None))
}
