mod apply;
mod fonts;
mod terminal;
mod themes;

/// Total inset from the inner window edge for full-page content.
pub(crate) const PAGE_GUTTER: f32 = 48.0;

pub(crate) use apply::{init, workspace_switcher_style};
pub(crate) use fonts::{
    PAIRINGS as TYPOGRAPHY_PAIRINGS, TypographyPairing, active_pairing as active_typography, available_families,
    code_text, missing_families, mono_text, page_heading, pairing_preview, section_heading, ticket_heading,
};
pub(crate) use terminal::{TerminalStyle, terminal_font, terminal_font_override, terminal_paint, terminal_style};
pub(crate) use themes::{CATALOG as THEME_CHOICES, active_choice as active_theme_choice};
