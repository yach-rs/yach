//! The one Markdown renderer. Every Markdown text in Yach renders as Chat renders a reply: the reading typography,
//! its colours and the user's reading settings, so bold, links, headings and code read the same everywhere.

use std::sync::Arc;

use gpui::{AnyElement, App, ClickEvent, ElementId, IntoElement, MouseButton, RenderImage, SharedString, Window};
use gpui_kit::base::text::TextView;
use url::Url;

use crate::application::theme::TypographyPairing;
use crate::settings::store::AssistantReadingSettings;

/// Markdown text in the shared styling; its web links open in the browser and nothing else is followed.
pub(crate) fn markdown(id: impl Into<ElementId>, text: String) -> AnyElement {
    styled(TextView::markdown(id, text).on_link_click(open_web_link), None)
}

pub(crate) fn text_view(id: String, markdown: String, settings: Option<&AssistantReadingSettings>) -> AnyElement {
    styled(TextView::markdown(id, markdown).on_link_click(open_web_link), settings)
}

pub(crate) fn code_block_markdown(language: Option<&str>, source: &str) -> String {
    let backticks = longest_run(source, '`');
    let tildes = longest_run(source, '~');
    let marker = if backticks <= tildes { '`' } else { '~' };
    let longest = if marker == '`' { backticks } else { tildes };
    let fence_len = longest.saturating_add(1).max(3);
    let fence = std::iter::repeat_n(marker, fence_len).collect::<String>();
    let mut markdown = fence.clone();
    if let Some(language) = language {
        markdown.extend(
            language
                .chars()
                .filter(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '+')),
        );
    }
    markdown.push('\n');
    markdown.push_str(source);
    markdown.push('\n');
    markdown.push_str(&fence);
    markdown
}

fn longest_run(source: &str, marker: char) -> usize {
    source
        .split(|character| character != marker)
        .map(str::len)
        .max()
        .unwrap_or_default()
}

/// A Markdown view the caller has configured (its own links, images or blocks) in the shared styling: `settings`
/// when the surface keeps its own copy of the reading settings, otherwise the user's current ones.
pub(crate) fn styled(view: TextView, settings: Option<&AssistantReadingSettings>) -> AnyElement {
    styled_with_diagram_expansion(view, settings, None, MarkdownState::Complete)
}

pub(crate) type DiagramExpansion = Arc<dyn Fn(Arc<RenderImage>, &mut App) + Send + Sync>;

/// Whether the caller can still append content to this Markdown document.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MarkdownState {
    Streaming,
    Complete,
}

/// Applies shared Markdown rendering and lets the host open a diagram in its fullscreen surface.
pub(crate) fn styled_with_diagram_expansion(
    view: TextView,
    settings: Option<&AssistantReadingSettings>,
    expand: Option<DiagramExpansion>,
    state: MarkdownState,
) -> AnyElement {
    styled_source(super::mermaid::with_diagrams(view, settings, expand, state), settings)
}

pub(super) fn styled_source(view: TextView, settings: Option<&AssistantReadingSettings>) -> AnyElement {
    TypographyPairing::assistant_content(view, settings).into_any_element()
}

/// Whether a click on a link is a deliberate activation: a left or middle click, a key, or a tap.
pub(crate) fn link_activates(event: &ClickEvent) -> bool {
    match event {
        ClickEvent::Mouse(click) => matches!(click.up.button, MouseButton::Left | MouseButton::Middle),
        ClickEvent::Keyboard(_) => true,
        ClickEvent::Touch(click) => !click.long_press,
    }
}

/// Opens only web links, and only on a deliberate activation.
pub(crate) fn open_web_link(url: &SharedString, event: &ClickEvent, _: &mut Window, cx: &mut App) {
    if link_activates(event)
        && let Ok(url) = Url::parse(url)
        && matches!(url.scheme(), "http" | "https")
    {
        cx.open_url(url.as_str());
    }
}
