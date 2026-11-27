use std::sync::Arc;

use gpui::{App, ClickEvent, ImageSource, MouseButton, SharedString, SharedUri, Window};
use url::Url;

/// Prevents Markdown images from resolving any source.
pub(super) fn safe_image_source(_uri: &SharedUri) -> ImageSource {
    ImageSource::Custom(Arc::new(|_, _| None))
}

/// Opens only web links on an explicit activation gesture.
pub(super) fn open_web_link(url: &SharedString, event: &ClickEvent, _: &mut Window, cx: &mut App) {
    let activate = match event {
        ClickEvent::Mouse(click) => matches!(click.up.button, MouseButton::Left | MouseButton::Middle),
        ClickEvent::Keyboard(_) => true,
        ClickEvent::Touch(click) => !click.long_press,
    };
    if activate
        && let Ok(url) = Url::parse(url)
        && matches!(url.scheme(), "http" | "https")
    {
        cx.open_url(url.as_str());
    }
}
