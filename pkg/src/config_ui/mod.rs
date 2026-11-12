//! Native configuration presentation.

mod edit;
mod settings;
mod shortcuts;

pub(crate) use settings::{ApplicationSettings, SettingsInputs, build_application_settings};
pub(crate) use settings::{ProviderEditEvent, ProviderEditor, build_provider_editor};
pub(crate) use settings::{ProviderFailure, configured_providers, persist_discovered_providers};
pub(super) use shortcuts::KeyboardShortcuts;
