//! The user's preferences: their saved Config sections, and the Settings and Keyboard Shortcuts sheets that edit them.

pub(crate) mod application_settings;
mod edit;
pub(crate) mod keyboard_shortcuts;
mod pages;
mod shortcuts;
pub mod store;

pub(crate) use pages::{ApplicationSettings, SettingsInputs, build_application_settings};
pub(crate) use pages::{ProviderEditEvent, ProviderEditor, build_provider_editor};
pub(crate) use pages::{ProviderFailure, configured_providers, persist_discovered_providers};
pub(crate) use shortcuts::KeyboardShortcuts;
pub use store::{ConfigWatches, NotificationRouteSettings, load_config, register};
