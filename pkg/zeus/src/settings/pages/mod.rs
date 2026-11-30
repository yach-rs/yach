mod accounts;
mod appearance;
mod desktop;
mod discuss;
pub(super) use discuss::view as build_provider_preferences;
mod discuss_provider;
mod flow;
mod knowledge;
mod notifications;
mod overlay;
mod terminal;
mod types;

pub(crate) use discuss_provider::{ProviderEditEvent, ProviderEditor, view as build_provider_editor};
pub(crate) use discuss_provider::{ProviderFailure, configured_providers, persist_discovered_providers};
pub(super) use flow::view as build_ticket_preferences;
pub(super) use knowledge::view as build_vault_preferences;
pub(crate) use overlay::ApplicationSettings;
pub(crate) use overlay::{SettingsInputs, build_application_settings};
