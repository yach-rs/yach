//! Shared native presentation; substantive pages belong in peer feature UI modules.

mod adapters;
pub(crate) mod commands;
mod overlays;
pub(crate) mod shell;
pub(crate) mod theme;

pub(crate) mod components;
#[expect(
    clippy::disallowed_macros,
    reason = "User-facing text formatting is centralized in application_ui/labels"
)]
pub(crate) mod labels;

pub(crate) use adapters::keyboard::{BindingSource, EffectiveBinding, EffectiveBindingProvider, intercept_recording};
pub(crate) use commands::{CommandContext, CommandScope, registered_command};
pub(crate) use shell::{UserInterfaceInputs, YachUserInterface};
pub(crate) use theme::{
    THEME_CHOICES, TYPOGRAPHY_PAIRINGS, TypographyPairing, active_theme_choice, active_typography, available_families,
    code_text, missing_families, page_heading, pairing_preview, ticket_heading,
};
