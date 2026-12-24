//! Approved typography pairings and their distinct font roles.

use std::{
    borrow::Cow,
    ops::Range,
    sync::{Arc, LazyLock},
};

use ansi_to_tui::IntoText as _;
use gpui::{
    App, FontWeight, Global, HighlightStyle, IntoElement, ParentElement as _, RenderOnce, SharedString,
    StyleRefinement, Styled, StyledText, TextAlign, Window, div, px, relative, rems,
};
use gpui_kit::base::text::{CodeBlock, TextView as BaseTextView, TextViewStyle as BaseTextViewStyle};
use gpui_kit::component::{
    ActiveTheme as _, Theme,
    text::{MarkdownNode, MarkdownParseContext, MarkdownPlugin, markdown_ast},
};
use ratatui_core::style::{Color, Modifier};
use rio_vt::config::colors::ColorRgb;
use tokio::sync::watch;

use crate::settings::store::CustomTypography;
use {crate::settings::store::AssistantColorization, crate::settings::store::AssistantReadingSettings};

use crate::labels::settings;

use super::apply::TypographyApplyError;
use super::terminal::{TerminalStyle, terminal_paint, terminal_style};

/// Variable fonts render only their default instance on GPUI's Linux text system, so each
/// variable family also ships static Medium and Bold faces for weighted text, and families
/// whose default instance is lighter than 400 also ship a static Regular face.
const BUNDLED_FONT_DATA: [&[u8]; 36] = [
    include_bytes!("../../../../content/fonts/Lora-Variable.ttf"),
    include_bytes!("../../../../content/fonts/Nunito-Variable.ttf"),
    include_bytes!("../../../../content/fonts/Merriweather-Variable.ttf"),
    include_bytes!("../../../../content/fonts/Roboto-Variable.ttf"),
    include_bytes!("../../../../content/fonts/Prompt-Regular.ttf"),
    include_bytes!("../../../../content/fonts/Prompt-SemiBold.ttf"),
    include_bytes!("../../../../content/fonts/SourceSerif4-Variable.ttf"),
    include_bytes!("../../../../content/fonts/Literata-Regular.ttf"),
    include_bytes!("../../../../content/fonts/Geist-Variable.ttf"),
    include_bytes!("../../../../content/fonts/GeistMono-Variable.ttf"),
    include_bytes!("../../../../content/fonts/SourceCodePro-Variable.ttf"),
    include_bytes!("../../../../content/fonts/FiraCode-Variable.ttf"),
    include_bytes!("../../../../content/fonts/Lora-Medium.ttf"),
    include_bytes!("../../../../content/fonts/Lora-Bold.ttf"),
    include_bytes!("../../../../content/fonts/Nunito-Medium.ttf"),
    include_bytes!("../../../../content/fonts/Nunito-Bold.ttf"),
    include_bytes!("../../../../content/fonts/Merriweather-Medium.ttf"),
    include_bytes!("../../../../content/fonts/Merriweather-Bold.ttf"),
    include_bytes!("../../../../content/fonts/Roboto-Medium.ttf"),
    include_bytes!("../../../../content/fonts/Roboto-Bold.ttf"),
    include_bytes!("../../../../content/fonts/SourceSerif4-Medium.ttf"),
    include_bytes!("../../../../content/fonts/SourceSerif4-Bold.ttf"),
    include_bytes!("../../../../content/fonts/Literata-Medium.ttf"),
    include_bytes!("../../../../content/fonts/Literata-Bold.ttf"),
    include_bytes!("../../../../content/fonts/Geist-Medium.ttf"),
    include_bytes!("../../../../content/fonts/Geist-Bold.ttf"),
    include_bytes!("../../../../content/fonts/GeistMono-Medium.ttf"),
    include_bytes!("../../../../content/fonts/GeistMono-Bold.ttf"),
    include_bytes!("../../../../content/fonts/SourceCodePro-Medium.ttf"),
    include_bytes!("../../../../content/fonts/SourceCodePro-Bold.ttf"),
    include_bytes!("../../../../content/fonts/FiraCode-Medium.ttf"),
    include_bytes!("../../../../content/fonts/FiraCode-Bold.ttf"),
    include_bytes!("../../../../content/fonts/Nunito-Regular.ttf"),
    include_bytes!("../../../../content/fonts/Merriweather-Regular.ttf"),
    include_bytes!("../../../../content/fonts/SourceCodePro-Regular.ttf"),
    include_bytes!("../../../../content/fonts/FiraCode-Regular.ttf"),
];

/// The bundled font files, for in-memory font databases.
pub(crate) fn bundled_font_data() -> &'static [&'static [u8]] {
    &BUNDLED_FONT_DATA
}

type AssistantHighlighter = dyn Fn(&CodeBlock) -> Vec<(Range<usize>, HighlightStyle)> + Send + Sync;

static MONOCHROME_HIGHLIGHTER: LazyLock<Arc<AssistantHighlighter>> = LazyLock::new(|| Arc::new(|_| Vec::new()));

pub(crate) const PAIRINGS: [TypographyPairing; 5] = [
    TypographyPairing {
        id: "default",
        label: settings::TYPOGRAPHY_DEFAULT,
        heading_family: "Literata",
        reading_family: "Geist",
        interface_family: "Geist",
        code_family: "Geist Mono",
    },
    TypographyPairing {
        id: "readable",
        label: settings::TYPOGRAPHY_READABLE,
        heading_family: "Lora",
        reading_family: "Nunito",
        interface_family: "Nunito",
        code_family: "Source Code Pro",
    },
    TypographyPairing {
        id: "geist",
        label: settings::TYPOGRAPHY_GEIST,
        heading_family: "Geist",
        reading_family: "Geist",
        interface_family: "Geist",
        code_family: "Geist Mono",
    },
    TypographyPairing {
        id: "warm",
        label: settings::TYPOGRAPHY_WARM,
        heading_family: "Merriweather",
        reading_family: "Roboto",
        interface_family: "Roboto",
        code_family: "Source Code Pro",
    },
    TypographyPairing {
        id: "technical",
        label: settings::TYPOGRAPHY_TECHNICAL,
        heading_family: "Prompt",
        reading_family: "Source Serif 4",
        interface_family: "Prompt",
        code_family: "Fira Code",
    },
];

/// A stable choice mapping each typography role to its family.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct TypographyPairing {
    pub(crate) id: &'static str,
    pub(crate) label: &'static str,
    pub(crate) heading_family: &'static str,
    pub(crate) reading_family: &'static str,
    pub(crate) interface_family: &'static str,
    pub(crate) code_family: &'static str,
}

impl TypographyPairing {
    pub(crate) fn families(&self) -> [&'static str; 3] {
        [self.heading_family, self.interface_family, self.code_family]
    }
}

#[derive(Clone, Copy)]
enum HeadingSize {
    Page,
    Section,
    Ticket,
}

#[derive(Clone, IntoElement)]
struct HeadingText {
    text: SharedString,
    size: HeadingSize,
}

const DEFAULT_HEADING_FAMILY: &str = "Lora";

/// Renders a page title using the active pairing's heading role.
pub(crate) fn page_heading(text: impl Into<SharedString>) -> impl IntoElement {
    HeadingText {
        text: text.into(),
        size: HeadingSize::Page,
    }
}

/// Renders a section heading (20px) using the active pairing's heading role.
pub(crate) fn section_heading(text: impl Into<SharedString>) -> impl IntoElement {
    HeadingText {
        text: text.into(),
        size: HeadingSize::Section,
    }
}

/// Renders a delivery title using the active pairing's heading role.
pub(crate) fn ticket_heading(text: impl Into<SharedString>) -> impl IntoElement {
    HeadingText {
        text: text.into(),
        size: HeadingSize::Ticket,
    }
}

/// Renders literal code using Kit's current monospace role.
pub(crate) fn code_text(text: impl Into<SharedString>) -> impl IntoElement {
    CodeText { text: text.into() }
}

/// Renders identifiers inline in Kit's monospace role, without the code block's box.
pub(crate) fn mono_text(text: impl Into<SharedString>) -> impl IntoElement {
    MonoText { text: text.into() }
}

#[expect(
    clippy::disallowed_methods,
    reason = "The appearance owner applies Kit's monospace role"
)]
pub(crate) fn highlighted_line(text: String, spans: Vec<(Range<usize>, HighlightStyle)>, cx: &App) -> impl IntoElement {
    div()
        .font_family(cx.theme().mono_font_family.clone())
        .child(StyledText::new(text).with_highlights(spans))
}

/// Renders ANSI-styled output as inert monospace text in its own colours, mapped through the terminal palette.
#[expect(
    clippy::disallowed_methods,
    reason = "The appearance owner applies Kit's monospace role"
)]
pub(crate) fn ansi_log_text(bytes: &[u8], cx: &App) -> impl IntoElement {
    let source = String::from_utf8_lossy(bytes);
    let mut text = String::with_capacity(source.len());
    let mut highlights = Vec::new();
    if let Ok(parsed) = source.as_bytes().into_text() {
        let palette = terminal_style(cx);
        for (index, line) in parsed.lines.into_iter().enumerate() {
            if index != 0 {
                text.push('\n');
            }
            for span in line.spans {
                let start = text.len();
                text.push_str(&span.content);
                let style = HighlightStyle {
                    color: span
                        .style
                        .fg
                        .and_then(|color| ansi_rgb(color, &palette))
                        .map(terminal_paint),
                    background_color: span
                        .style
                        .bg
                        .and_then(|color| ansi_rgb(color, &palette))
                        .map(terminal_paint),
                    font_weight: span
                        .style
                        .add_modifier
                        .contains(Modifier::BOLD)
                        .then_some(FontWeight::BOLD),
                    ..Default::default()
                };
                if start != text.len() && style != HighlightStyle::default() {
                    highlights.push((start..text.len(), style));
                }
            }
        }
    } else {
        text.extend(
            source
                .chars()
                .filter(|ch| !ch.is_control() || matches!(ch, '\n' | '\t')),
        );
    }
    div()
        .font_family(cx.theme().mono_font_family.clone())
        .child(StyledText::new(text).with_highlights(highlights))
}

fn ansi_rgb(color: Color, palette: &TerminalStyle) -> Option<ColorRgb> {
    let index = match color {
        Color::Reset => return None,
        Color::Rgb(r, g, b) => return Some(ColorRgb { r, g, b }),
        Color::Black => 0,
        Color::Red => 1,
        Color::Green => 2,
        Color::Yellow => 3,
        Color::Blue => 4,
        Color::Magenta => 5,
        Color::Cyan => 6,
        Color::Gray => 7,
        Color::DarkGray => 8,
        Color::LightRed => 9,
        Color::LightGreen => 10,
        Color::LightYellow => 11,
        Color::LightBlue => 12,
        Color::LightMagenta => 13,
        Color::LightCyan => 14,
        Color::White => 15,
        Color::Indexed(index) => usize::from(index),
    };
    Some(palette.color(index))
}

#[derive(IntoElement)]
struct MonoText {
    text: SharedString,
}

impl RenderOnce for MonoText {
    #[expect(
        clippy::disallowed_methods,
        reason = "The appearance owner applies Kit's monospace role"
    )]
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        div()
            .font_family(cx.theme().mono_font_family.clone())
            .child(self.text)
    }
}

#[derive(IntoElement)]
struct CodeText {
    text: SharedString,
}

impl RenderOnce for CodeText {
    #[expect(
        clippy::disallowed_methods,
        reason = "The appearance owner applies Kit's monospace role"
    )]
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .font_family(theme.mono_font_family.clone())
            .bg(theme.muted)
            .p_2()
            .child(self.text)
    }
}

impl RenderOnce for HeadingText {
    #[expect(
        clippy::disallowed_methods,
        reason = "Heading family selection belongs to the appearance owner"
    )]
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let family = cx
            .try_global::<ActiveTypography>()
            .and_then(|typography| typography.families.as_ref())
            .map_or_else(|| DEFAULT_HEADING_FAMILY.into(), |families| families[0].clone());
        let heading = div().font_family(family);
        match self.size {
            HeadingSize::Page => heading.text_size(px(26.0)).child(self.text),
            HeadingSize::Section => heading.text_size(px(20.0)).child(self.text),
            HeadingSize::Ticket => heading.text_size(px(16.0)).child(self.text),
        }
    }
}

#[derive(Default)]
struct ActiveTypography {
    id: Option<&'static str>,
    families: Option<[SharedString; 3]>,
}

impl Global for ActiveTypography {}

/// Returns the font family names visible to GPUI, including registered assets.
pub(crate) fn available_families(cx: &App) -> Vec<String> {
    cx.text_system().all_font_names()
}

/// Returns each distinct family required by a pairing but unavailable to GPUI.
pub(crate) fn missing_families(pairing: &TypographyPairing, available_families: &[String]) -> Vec<&'static str> {
    let requested = [
        pairing.heading_family,
        pairing.reading_family,
        pairing.interface_family,
        pairing.code_family,
    ];
    let mut missing = Vec::with_capacity(requested.len());
    for (index, family) in requested.iter().copied().enumerate() {
        if requested[..index].contains(&family)
            || available_families
                .iter()
                .any(|available| available == family)
        {
            continue;
        }
        missing.push(family);
    }
    missing
}

/// Registers bundled TTF files before Kit or a window can measure text.
pub(super) fn register(cx: &mut App) {
    cx.set_global(ActiveTypography::default());
    let fonts = BUNDLED_FONT_DATA
        .iter()
        .copied()
        .map(Cow::Borrowed)
        .collect();
    if let Err(error) = cx.text_system().add_fonts(fonts) {
        tracing::error!("Failed to register bundled typography fonts: {error}");
    }

    let available = available_families(cx);
    for pairing in PAIRINGS {
        let missing = missing_families(&pairing, &available);
        if !missing.is_empty() {
            tracing::warn!(
                "Typography pairing contains unavailable families: {} ({})",
                pairing.id,
                missing.join(", ")
            );
        }
    }
}

/// Returns the active role mapping, if an available pairing has been applied.
pub(crate) fn active_typography(cx: &App) -> Option<&'static str> {
    cx.try_global::<ActiveTypography>()?.id
}

/// Renders a pairing sample using the font families owned by this appearance module.
#[expect(
    clippy::disallowed_methods,
    reason = "Only the appearance owner may select typography families"
)]
pub(crate) fn pairing_preview(
    cx: &App,
    [header_font, body_font, code_font]: [&str; 3],
    heading: &'static str,
    body: &'static str,
    code: &'static str,
) -> impl IntoElement {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .p(px(16.0))
        .bg(cx.theme().muted)
        .border_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .font_family(header_font.to_owned())
                .text_size(px(21.0))
                .child(heading),
        )
        .child(
            div()
                .font_family(body_font.to_owned())
                .text_size(px(13.0))
                .child(body),
        )
        .child(
            div()
                .font_family(code_font.to_owned())
                .text_size(px(13.0))
                .child(code),
        )
}

/// The user's reading settings as every Markdown text follows them, kept current by Config.
struct ReadingSettings(watch::Receiver<AssistantReadingSettings>);

impl Global for ReadingSettings {}

/// Makes the user's reading settings available to every Markdown text; set once before any window opens.
pub(crate) fn install_reading_settings(settings: watch::Receiver<AssistantReadingSettings>, cx: &mut App) {
    cx.set_global(ReadingSettings(settings));
}

impl TypographyPairing {
    /// Applies the reading typography, its colours and the reading preferences to a rich-text view: `settings`
    /// when the caller follows its own copy, otherwise the user's current ones.
    pub(crate) fn assistant_content(
        view: BaseTextView,
        settings: Option<&AssistantReadingSettings>,
    ) -> impl IntoElement {
        AssistantContentView {
            view,
            settings: settings.cloned(),
            code_header: false,
        }
    }

    /// Styles a native code block with space inside its top edge for a header.
    pub(crate) fn assistant_code_with_header(
        view: BaseTextView,
        settings: Option<&AssistantReadingSettings>,
    ) -> impl IntoElement {
        AssistantContentView {
            view: view.code_block_actions(|_, _, _| div()),
            settings: settings.cloned(),
            code_header: true,
        }
    }
}

#[derive(IntoElement)]
struct AssistantContentView {
    view: BaseTextView,
    settings: Option<AssistantReadingSettings>,
    code_header: bool,
}

impl RenderOnce for AssistantContentView {
    #[expect(
        clippy::disallowed_methods,
        reason = "Assistant-content appearance belongs to the typography owner"
    )]
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let settings = self
            .settings
            .or_else(|| {
                cx.try_global::<ReadingSettings>()
                    .map(|settings| settings.0.borrow().clone())
            })
            .unwrap_or_default();
        let Some(pairing) = assistant_pairing(&settings) else {
            let mut view = self.view;
            if self.code_header {
                view = view.style(BaseTextViewStyle::default().with_code_block(StyleRefinement::default().pt_10()));
            }
            return div().w_full().child(view);
        };
        let mut style = assistant_text_view_style(&settings, pairing, cx.theme());
        if self.code_header {
            let code_block = style.code_block().clone().pt_10();
            style = style.with_code_block(code_block);
        }
        let view = self
            .view
            .plugin(StrongPlugin {
                mono: settings.colorization == AssistantColorization::Mono,
            })
            .style(style)
            .font_family(pairing.reading_family)
            .text_size(rems(settings.text_scale))
            .line_height(relative(settings.line_height));
        let view = match settings.alignment {
            crate::settings::store::AssistantTextAlignment::Left => view.text_align(TextAlign::Left),
            // The pinned GPUI text-layout API has no justification alignment.
            crate::settings::store::AssistantTextAlignment::Justified => view,
        };
        let view = if settings.colorization == AssistantColorization::Mono {
            // A stable callback avoids invalidating retained TextView highlights on each redraw.
            view.shared_code_block_highlighter(MONOCHROME_HIGHLIGHTER.clone())
        } else {
            view
        };
        div().w_full().child(view)
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "Assistant-content appearance belongs to the typography owner"
)]
fn assistant_text_view_style(
    settings: &AssistantReadingSettings,
    pairing: &TypographyPairing,
    theme: &Theme,
) -> BaseTextViewStyle {
    let mono = settings.colorization == AssistantColorization::Mono;
    let foreground = theme.foreground;
    let secondary = if mono { foreground } else { theme.muted_foreground };
    let role = |name: &str| {
        theme
            .highlight_theme
            .style
            .syntax
            .style(name)
            .and_then(|style| style.color)
    };
    let pick = |name: &str| {
        if mono {
            foreground
        } else {
            role(name).unwrap_or(foreground)
        }
    };
    let link = if mono {
        foreground
    } else {
        role("link_text").unwrap_or(theme.link)
    };
    let title = pick("title");
    let marker = pick("punctuation.list_marker");
    let code_span = pick("text.code.span");
    let quote = if mono {
        foreground
    } else {
        role("comment").unwrap_or(secondary)
    };
    let table_head_foreground = if mono { foreground } else { theme.table_head_foreground };
    let radius = theme.semantic_tokens().radius.md;
    let mut table = StyleRefinement::default();
    table.corner_radii.top_left = Some(radius.into());
    table.corner_radii.top_right = Some(radius.into());
    table.corner_radii.bottom_left = Some(radius.into());
    table.corner_radii.bottom_right = Some(radius.into());

    let table_size = rems(settings.text_scale * settings.table_scale);
    let mut code_block = StyleRefinement {
        corner_radii: table.corner_radii.clone(),
        ..Default::default()
    };
    code_block.text.font_family = Some(pairing.code_family.into());
    code_block = code_block
        .text_size(theme.mono_font_size * settings.text_scale)
        .line_height(relative(settings.line_height));

    let mut table_cell = StyleRefinement::default();
    table_cell.text.font_family = Some(pairing.reading_family.into());
    table_cell = table_cell
        .text_size(table_size)
        .line_height(relative(settings.line_height));

    let mut table_head = StyleRefinement::default()
        .bg(theme.table_head)
        .text_color(table_head_foreground);
    table_head.text.font_family = Some(pairing.heading_family.into());
    table_head = table_head
        .text_size(table_size)
        .line_height(relative(settings.line_height));

    BaseTextViewStyle::default()
        .with_foreground(foreground)
        .with_muted_foreground(secondary)
        .with_link(link)
        .with_selection(theme.selection)
        .with_code_background(theme.muted)
        .with_border(theme.border)
        // Preserve GPUI Base's existing heading hierarchy while scaling each level.
        .with_heading({
            let heading_family = pairing.heading_family;
            let header_scale = settings.header_scale;
            let text_scale = settings.text_scale;
            let line_height = settings.line_height;
            move |level| {
                StyleRefinement::default()
                    .font_family(heading_family)
                    .text_color(title)
                    .text_size(rems(text_scale * header_scale * assistant_heading_scale(level)))
                    .line_height(relative(line_height))
            }
        })
        .with_code_block(code_block)
        .with_table(table)
        .with_table_head(table_head)
        .with_table_cell(table_cell)
        .with_list_style(StyleRefinement::default().text_color(marker))
        .with_blockquote_style(
            StyleRefinement::default()
                .text_color(quote)
                .italic()
                .border_l_2()
                .border_color(quote),
        )
        .with_inline_code(HighlightStyle {
            color: Some(code_span),
            background_color: Some(theme.background),
            ..Default::default()
        })
        .with_inline_code_style(
            StyleRefinement::default()
                .font_family(pairing.code_family)
                .text_color(code_span)
                .bg(theme.background)
                .px(px(0.0)),
        )
        .with_dark(theme.is_dark())
}

/// Longest bold span restyled as one inline object; longer spans keep normal wrapping.
const STRONG_SPAN_LIMIT: usize = 60;

/// Colours short plain bold spans in assistant prose with the theme's strong role.
#[derive(Clone)]
struct StrongPlugin {
    mono: bool,
}

impl MarkdownPlugin for StrongPlugin {
    fn name(&self) -> &str {
        "yach-strong"
    }

    fn parse(&self, node: &markdown_ast::Node, context: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let markdown_ast::Node::Strong(strong) = node else {
            return None;
        };
        let mut text = String::new();
        for child in &strong.children {
            let markdown_ast::Node::Text(value) = child else {
                return None;
            };
            text.push_str(&value.value);
        }
        if text.is_empty() || text.len() > STRONG_SPAN_LIMIT {
            return None;
        }
        Some(
            MarkdownNode::new(self.name().to_owned(), ())
                .text(text)
                .markdown(context.node_source(node)?.to_owned()),
        )
    }

    fn render(&self, node: &MarkdownNode, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let color = if self.mono {
            theme.foreground
        } else {
            theme
                .highlight_theme
                .style
                .syntax
                .style("emphasis.strong")
                .and_then(|style| style.color)
                .unwrap_or(theme.foreground)
        };
        div()
            .font_weight(FontWeight::BOLD)
            .text_color(color)
            .child(node.as_text().to_owned())
    }
}

fn assistant_pairing(settings: &AssistantReadingSettings) -> Option<&'static TypographyPairing> {
    PAIRINGS
        .iter()
        .find(|pairing| pairing.id == settings.typography.pairing_id())
}

fn assistant_heading_scale(level: u8) -> f32 {
    match level {
        1 => 1.8,
        2 => 4. / 3.,
        3 => 17. / 15.,
        4 => 1.0,
        5 => 14. / 15.,
        _ => 13. / 15.,
    }
}

#[cfg(test)]
mod assistant_content_style_tests {
    use gpui::{StyleRefinement, Styled as _, rems};
    use gpui_kit::component::Theme;

    use {
        crate::settings::store::AssistantColorization, crate::settings::store::AssistantReadingSettings,
        crate::settings::store::AssistantTypography,
    };

    use super::{PAIRINGS, assistant_pairing, assistant_text_view_style};

    #[test]
    fn assistant_settings_resolve_every_stable_typography_choice() {
        for (typography, expected_id) in [
            (AssistantTypography::Default, "default"),
            (AssistantTypography::Readable, "readable"),
            (AssistantTypography::Geist, "geist"),
            (AssistantTypography::Warm, "warm"),
            (AssistantTypography::Technical, "technical"),
        ] {
            let settings = AssistantReadingSettings {
                typography,
                ..AssistantReadingSettings::default()
            };
            assert_eq!(
                assistant_pairing(&settings).map(|pairing| pairing.id),
                Some(expected_id)
            );
        }
    }

    #[test]
    fn assistant_style_uses_each_pairing_role_and_independent_scales() {
        let settings = AssistantReadingSettings {
            typography: AssistantTypography::Technical,
            text_scale: 1.2,
            table_scale: 0.9,
            header_scale: 1.1,
            line_height: 1.7,
            ..AssistantReadingSettings::default()
        };
        let pairing = assistant_pairing(&settings).expect("typed choices match the catalog");
        let theme = Theme::default();
        let style = assistant_text_view_style(&settings, pairing, &theme);

        assert_eq!(style.heading(1).text.font_family.as_deref(), Some("Prompt"));
        assert_eq!(style.code_block().text.font_family.as_deref(), Some("Fira Code"));
        assert_eq!(style.inline_code_style().text.font_family.as_deref(), Some("Fira Code"));
        assert_eq!(style.table_cell().text.font_family.as_deref(), Some("Source Serif 4"));
        assert_eq!(style.table_head().text.font_family.as_deref(), Some("Prompt"));
        assert_eq!(
            style.heading(1).text.font_size,
            StyleRefinement::default()
                .text_size(rems(1.2 * 1.1 * 1.8))
                .text
                .font_size
        );
        assert_eq!(
            style.table_cell().text.font_size,
            StyleRefinement::default()
                .text_size(rems(1.2 * 0.9))
                .text
                .font_size
        );
    }

    #[test]
    fn assistant_inline_code_uses_each_pairing_without_changing_global_theme_roles() {
        let theme = Theme::default();
        let interface_family = theme.font_family.clone();
        let mono_family = theme.mono_font_family.clone();

        for pairing in PAIRINGS {
            let settings = AssistantReadingSettings {
                typography: AssistantTypography::from_pairing_id(pairing.id)
                    .expect("every catalog id has a typed setting"),
                ..AssistantReadingSettings::default()
            };
            let style = assistant_text_view_style(&settings, &pairing, &theme);
            assert_eq!(
                style.inline_code_style().text.font_family.as_deref(),
                Some(pairing.code_family),
                "{} inline code family",
                pairing.id
            );
        }

        assert_eq!(theme.font_family, interface_family);
        assert_eq!(theme.mono_font_family, mono_family);
    }

    #[test]
    fn mono_content_uses_semantic_foreground_for_text_and_links() {
        let settings = AssistantReadingSettings {
            colorization: AssistantColorization::Mono,
            ..AssistantReadingSettings::default()
        };
        let pairing = &PAIRINGS[1];
        let theme = Theme::default();
        let style = assistant_text_view_style(&settings, pairing, &theme);

        assert_eq!(style.foreground(), theme.foreground);
        assert_eq!(style.muted_foreground(), theme.foreground);
        assert_eq!(style.link(), theme.foreground);
        assert_eq!(style.table_head().text.color, Some(theme.foreground));
        assert_eq!(style.inline_code().color, Some(theme.foreground));
    }

    #[test]
    fn monochrome_style_uses_one_semantic_foreground() {
        let settings = AssistantReadingSettings {
            colorization: AssistantColorization::Mono,
            ..AssistantReadingSettings::default()
        };
        let pairing = assistant_pairing(&settings).expect("typed choices match the catalog");
        let theme = Theme::default();
        let style = assistant_text_view_style(&settings, pairing, &theme);

        assert_eq!(style.foreground(), theme.foreground);
        assert_eq!(style.muted_foreground(), theme.foreground);
        assert_eq!(style.link(), theme.foreground);
        assert_eq!(style.inline_code().color, Some(theme.foreground));
    }
}

/// Applies an available pairing to Kit's interface role and Yach's text roles.
pub(super) fn apply(cx: &mut App, id: &str, custom: Option<&CustomTypography>) -> Result<(), TypographyApplyError> {
    if id == CustomTypography::ID {
        let families = custom
            .ok_or(TypographyApplyError::UnknownPairing)?
            .families();
        let available = available_families(cx);
        let missing: Vec<_> = families
            .into_iter()
            .filter(|family| {
                !available
                    .iter()
                    .any(|available| available.as_str() == *family)
            })
            .map(str::to_owned)
            .collect();
        if !missing.is_empty() {
            return Err(TypographyApplyError::UnavailableFamilies(missing));
        }
        set_typography(cx, CustomTypography::ID, families);
        return Ok(());
    }
    let pairing = PAIRINGS
        .iter()
        .find(|pairing| pairing.id == id)
        .ok_or(TypographyApplyError::UnknownPairing)?;
    let missing = missing_families(pairing, &available_families(cx));
    if !missing.is_empty() {
        return Err(TypographyApplyError::UnavailableFamilies(
            missing.into_iter().map(str::to_owned).collect(),
        ));
    }
    set_typography(cx, pairing.id, pairing.families());
    Ok(())
}

#[expect(clippy::disallowed_methods, reason = "The appearance owner updates Kit typography")]
fn set_typography(cx: &mut App, id: &'static str, families: [&str; 3]) {
    let families = families.map(|family| SharedString::from(family.to_owned()));
    if cx
        .try_global::<ActiveTypography>()
        .is_some_and(|active| active.id == Some(id) && active.families.as_ref() == Some(&families))
    {
        return;
    }
    let [_, body, code] = families.clone();
    cx.set_global(ActiveTypography {
        id: Some(id),
        families: Some(families),
    });
    Theme::update(cx, |theme| {
        theme.font_family = body;
        theme.mono_font_family = code;
    });
}

#[cfg(test)]
mod test {
    use std::borrow::Cow;

    use gpui::TestAppContext;

    use super::{BUNDLED_FONT_DATA, available_families};

    #[gpui::test]
    async fn test_app_context_reports_mock_registration_behavior() {
        let individual_app = TestAppContext::single();
        individual_app.update(|cx| {
            for (index, bytes) in BUNDLED_FONT_DATA.iter().enumerate() {
                let result = cx.text_system().add_fonts(vec![Cow::Borrowed(*bytes)]);
                let names = available_families(cx);
                tracing::info!(
                    index,
                    ?result,
                    ?names,
                    "Mock-platform individual font registration diagnostic"
                );
                assert!(result.is_ok(), "mock-platform individual registration error: {result:?}");
                assert!(names.is_empty(), "TestAppContext does not enumerate registered font names");
            }
            tracing::info!("TestAppContext uses a no-op text system; individual registration does not validate native font availability");
        });

        let batch_app = TestAppContext::single();
        batch_app.update(|cx| {
            let result = cx.text_system().add_fonts(
                BUNDLED_FONT_DATA
                    .iter()
                    .map(|bytes| Cow::Borrowed(*bytes))
                    .collect(),
            );
            let names = available_families(cx);
            tracing::info!(?result, ?names, "Mock-platform batched font registration diagnostic");
            assert!(result.is_ok(), "mock-platform batched registration error: {result:?}");
            assert!(
                names.is_empty(),
                "TestAppContext does not enumerate registered font names"
            );
        });
    }
}
