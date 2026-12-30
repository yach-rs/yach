mod apply;
mod fonts;
mod terminal;
mod themes;

pub(crate) use apply::{boot, init};
pub(crate) use fonts::{
    PAIRINGS as TYPOGRAPHY_PAIRINGS, TypographyPairing, active_typography, ansi_log_text, available_families,
    bundled_font_data, code_text, highlighted_line, install_reading_settings, missing_families, mono_text,
    page_heading, pairing_preview, section_heading, ticket_heading,
};
pub(crate) use terminal::{TerminalStyle, terminal_font, terminal_font_override, terminal_paint, terminal_style};
pub(crate) use themes::{CATALOG as THEME_CHOICES, active_choice as active_theme_choice, apply as apply_theme};

/// QR codes need fixed, high-contrast colours regardless of the active theme.
#[expect(
    clippy::disallowed_types,
    reason = "QR rendering requires fixed high-contrast colours"
)]
pub(crate) fn qr_colors() -> (gpui::Hsla, gpui::Hsla) {
    (gpui::black(), gpui::white())
}
