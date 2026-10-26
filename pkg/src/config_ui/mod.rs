//! Native configuration presentation.

mod edit;
mod settings;
mod shortcuts;

pub(crate) use settings::{ApplicationSettings, SettingsInputs, build_application_settings};
pub(super) use shortcuts::KeyboardShortcuts;
