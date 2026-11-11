//! Approved typography pairings and their distinct font roles.

use std::{
    borrow::Cow,
    ops::Range,
    sync::{Arc, LazyLock},
};

use gpui::{
    App, Global, HighlightStyle, IntoElement, ParentElement as _, RenderOnce, SharedString, StyleRefinement, Styled,
    TextAlign, Window, div, px, relative, rems,
};
use gpui_kit::base::text::{CodeBlock, TextView as BaseTextView, TextViewStyle as BaseTextViewStyle};
use gpui_kit::component::{ActiveTheme as _, Theme};

use crate::application_runtime::{AssistantColorization, AssistantReadingSettings};

use super::super::labels::settings;

use super::apply::TypographyApplyError;

const BUNDLED_FONT_DATA: [&[u8]; 12] = [
    include_bytes!("../../../fonts/Lora-Variable.ttf"),
    include_bytes!("../../../fonts/Nunito-Variable.ttf"),
    include_bytes!("../../../fonts/Merriweather-Variable.ttf"),
    include_bytes!("../../../fonts/Roboto-Variable.ttf"),
    include_bytes!("../../../fonts/Prompt-Regular.ttf"),
    include_bytes!("../../../fonts/Prompt-SemiBold.ttf"),
    include_bytes!("../../../fonts/SourceSerif4-Variable.ttf"),
    include_bytes!("../../../fonts/Literata-Regular.ttf"),
    include_bytes!("../../../fonts/Geist-Variable.ttf"),
    include_bytes!("../../../fonts/GeistMono-Variable.ttf"),
    include_bytes!("../../../fonts/SourceCodePro-Variable.ttf"),
    include_bytes!("../../../fonts/FiraCode-Variable.ttf"),
];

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

#[derive(Clone, Copy)]
enum HeadingSize {
    Page,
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
        let family = active_pairing(cx).map_or(DEFAULT_HEADING_FAMILY, |pairing| pairing.heading_family);
        let heading = div().font_family(family);
        match self.size {
            HeadingSize::Page => heading.text_size(px(26.0)).child(self.text),
            HeadingSize::Ticket => heading.text_size(px(16.0)).child(self.text),
        }
    }
}

#[derive(Default)]
struct ActiveTypography {
    pairing: Option<&'static TypographyPairing>,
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
pub(crate) fn active_pairing(cx: &App) -> Option<&'static TypographyPairing> {
    cx.try_global::<ActiveTypography>()?.pairing
}

/// Renders a pairing sample using the font families owned by this appearance module.
#[expect(
    clippy::disallowed_methods,
    reason = "Only the appearance owner may select typography families"
)]
pub(crate) fn pairing_preview(
    cx: &App,
    pairing: &TypographyPairing,
    heading: &'static str,
    body: &'static str,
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
                .font_family(pairing.heading_family)
                .text_size(px(21.0))
                .child(heading),
        )
        .child(
            div()
                .font_family(pairing.reading_family)
                .text_size(rems(1.0))
                .child(body),
        )
}

impl TypographyPairing {
    /// Applies assistant-only typography and reading preferences to a rich-text view.
    pub(crate) fn assistant_content(view: BaseTextView, settings: &AssistantReadingSettings) -> impl IntoElement {
        AssistantContentView {
            view,
            settings: settings.clone(),
        }
    }
}

#[derive(IntoElement)]
struct AssistantContentView {
    view: BaseTextView,
    settings: AssistantReadingSettings,
}

impl RenderOnce for AssistantContentView {
    #[expect(
        clippy::disallowed_methods,
        reason = "Assistant-content appearance belongs to the typography owner"
    )]
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let Some(pairing) = assistant_pairing(&self.settings) else {
            return div().w_full().child(self.view);
        };
        let style = assistant_text_view_style(&self.settings, pairing, cx.theme());
        let view = self
            .view
            .style(style)
            .font_family(pairing.reading_family)
            .text_size(rems(self.settings.text_scale))
            .line_height(relative(self.settings.line_height))
            .max_w(relative(self.settings.content_width));
        let view = match self.settings.alignment {
            crate::application_runtime::AssistantTextAlignment::Left => view.text_align(TextAlign::Left),
            // The pinned GPUI text-layout API has no justification alignment.
            crate::application_runtime::AssistantTextAlignment::Justified => view,
        };
        let view = if self.settings.colorization == AssistantColorization::Mono {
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
    let link = if mono { foreground } else { theme.link };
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
                    .text_size(rems(text_scale * header_scale * assistant_heading_scale(level)))
                    .line_height(relative(line_height))
            }
        })
        .with_code_block(code_block)
        .with_table(table)
        .with_table_head(table_head)
        .with_table_cell(table_cell)
        .with_inline_code(HighlightStyle {
            color: mono.then_some(foreground),
            background_color: Some(theme.accent),
            ..Default::default()
        })
        .with_inline_code_style(StyleRefinement::default().font_family(pairing.code_family))
        .with_dark(theme.is_dark())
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

    use crate::application_runtime::{AssistantColorization, AssistantReadingSettings, AssistantTypography};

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
        let mut settings = AssistantReadingSettings::default();
        settings.typography = AssistantTypography::Technical;
        settings.text_scale = 1.2;
        settings.table_scale = 0.9;
        settings.header_scale = 1.1;
        settings.line_height = 1.7;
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
        let mut settings = AssistantReadingSettings::default();
        settings.colorization = AssistantColorization::Mono;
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
        let mut settings = AssistantReadingSettings::default();
        settings.colorization = AssistantColorization::Mono;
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
#[expect(
    clippy::disallowed_methods,
    reason = "The appearance owner updates Kit typography and refreshes affected windows"
)]
pub(crate) fn apply(cx: &mut App, id: &str) -> Result<&'static TypographyPairing, TypographyApplyError> {
    let pairing = PAIRINGS
        .iter()
        .find(|pairing| pairing.id == id)
        .ok_or(TypographyApplyError::UnknownPairing)?;
    let missing = missing_families(pairing, &available_families(cx));
    if !missing.is_empty() {
        return Err(TypographyApplyError::UnavailableFamilies(missing));
    }
    if active_pairing(cx).is_some_and(|active| active.id == pairing.id) {
        return Ok(pairing);
    }

    cx.set_global(ActiveTypography { pairing: Some(pairing) });
    Theme::update(cx, |theme| {
        theme.font_family = pairing.interface_family.into();
        theme.mono_font_family = pairing.code_family.into();
    });
    Ok(pairing)
}

#[cfg(test)]
mod test {
    use std::borrow::Cow;

    use gpui::TestAppContext;

    use super::{BUNDLED_FONT_DATA, available_families};

    #[gpui::test]
    #[expect(
        clippy::disallowed_methods,
        reason = "The diagnostic test exercises the appearance owner's font registration path"
    )]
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
