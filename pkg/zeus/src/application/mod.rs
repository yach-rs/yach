//! Shared native presentation; substantive pages belong in peer feature UI modules.

pub(crate) mod overlays;
pub(crate) mod shell;
pub(crate) mod theme;

pub use shell::UserInterfaceInputs;
pub(crate) use shell::{YachUserInterface, open_target};
pub(crate) use theme::{
    THEME_CHOICES, TYPOGRAPHY_PAIRINGS, TypographyPairing, active_theme_choice, active_typography, available_families,
    code_text, missing_families, page_heading, pairing_preview, ticket_heading,
};
