//! The one Markdown renderer. Every Markdown text in Yach renders as Chat renders a reply: the reading typography,
//! its colours and the user's reading settings, so bold, links, headings and code read the same everywhere.

use std::{borrow::Cow, sync::Arc};

use gpui::{AnyElement, App, ClickEvent, ElementId, IntoElement, MouseButton, RenderImage, SharedString, Window};
use gpui_kit::base::text::TextView;
use markdown::{ParseOptions, mdast::Node, to_mdast};
use url::Url;

use super::front_matter;
use crate::application::theme::TypographyPairing;
use crate::settings::store::AssistantReadingSettings;

/// Markdown text in the shared styling; its web links open in the browser and nothing else is followed.
pub(crate) fn markdown(id: impl Into<ElementId>, text: String) -> AnyElement {
    let (map, body) = front_matter::split(&text).map_or((None, text.as_str()), |(map, body)| (Some(map), body));
    front_matter::with_table(
        map,
        None,
        styled(
            TextView::markdown(id, body.to_owned()).on_link_click(open_web_link),
            None,
        ),
    )
}

/// Markdown for compact detail rows, retaining the author's line breaks.
pub(super) fn compact_markdown(id: impl Into<ElementId>, text: String) -> AnyElement {
    let settings = AssistantReadingSettings {
        text_scale: 13.0 / 16.0,
        ..AssistantReadingSettings::default()
    };
    let (map, body) = front_matter::split(&text).map_or((None, text.as_str()), |(map, body)| (Some(map), body));
    let view = TextView::markdown(id, preserve_line_breaks(body).into_owned()).on_link_click(open_web_link);
    front_matter::with_table(map, None, styled(view, Some(&settings)))
}

/// Make soft breaks visible in the display copy without changing Markdown syntax.
pub(crate) fn preserve_line_breaks(source: &str) -> Cow<'_, str> {
    if !source.contains(['\r', '\n']) {
        return Cow::Borrowed(source);
    }
    let Ok(root) = to_mdast(source, &ParseOptions::gfm()) else {
        return Cow::Borrowed(source);
    };
    let mut breaks = Vec::new();
    collect_soft_breaks(&root, source, &mut breaks);
    if breaks.is_empty() {
        return Cow::Borrowed(source);
    }
    let mut output = String::with_capacity(source.len() + 2 * breaks.len());
    let mut start = 0;
    for offset in breaks {
        output.push_str(&source[start..offset]);
        output.push_str("  ");
        start = offset;
    }
    output.push_str(&source[start..]);
    Cow::Owned(output)
}

fn collect_soft_breaks(node: &Node, source: &str, breaks: &mut Vec<usize>) {
    match node {
        Node::Text(text) => {
            if let Some(pos) = &text.position
                && let Some(span) = source.get(pos.start.offset..pos.end.offset)
            {
                for (index, newline) in span.match_indices(['\r', '\n']) {
                    let offset = pos.start.offset + index;
                    if newline != "\n" || offset == 0 || source.as_bytes()[offset - 1] != b'\r' {
                        breaks.push(offset);
                    }
                }
            }
        }
        Node::Table(_) => {}
        _ => {
            if let Some(children) = node.children() {
                for child in children {
                    collect_soft_breaks(child, source, breaks);
                }
            }
        }
    }
}

pub(crate) fn text_view(id: String, markdown: String, settings: Option<&AssistantReadingSettings>) -> AnyElement {
    let (map, body) = front_matter::split(&markdown).map_or((None, markdown.as_str()), |(map, body)| (Some(map), body));
    front_matter::with_table(
        map,
        None,
        styled(
            TextView::markdown(id, body.to_owned()).on_link_click(open_web_link),
            settings,
        ),
    )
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
