//! The user's preferences: their saved Config sections, and the Settings and Keyboard Shortcuts sheets that edit them.

pub(crate) mod application_settings;
mod edit;
pub(crate) mod keyboard_shortcuts;
mod pages;
mod shortcuts;
pub mod store;

pub(crate) use pages::{ApplicationSettings, SettingsInputs, build_application_settings};

pub(crate) fn provider_preferences(
    cx: &mut gpui::App,
    domains: &crate::application::shell::services::DomainServices,
    bridge: &hermes::DiscussBridge,
) -> gpui::AnyView {
    pages::build_provider_preferences(cx, domains, bridge)
}

pub(crate) fn ticket_preferences(
    cx: &mut gpui::App,
    domains: &crate::application::shell::services::DomainServices,
) -> gpui::AnyView {
    pages::build_ticket_preferences(
        cx,
        &domains.runtime,
        domains.requests.clone(),
        domains.roots.data_dir(),
        domains.project.clone(),
    )
}

pub(crate) fn vault_preferences(
    cx: &mut gpui::App,
    domains: &crate::application::shell::services::DomainServices,
) -> gpui::AnyView {
    pages::build_vault_preferences(
        cx,
        &domains.runtime,
        domains.requests.clone(),
        domains.roots.data_dir().to_path_buf(),
        domains.subscribe(),
    )
}
pub(crate) use pages::build_provider_editor_with_services;
pub(crate) use pages::{ProviderEditEvent, ProviderEditor, build_provider_editor};
pub(crate) use pages::{ProviderFailure, configured_providers, persist_discovered_providers};
pub(crate) use shortcuts::KeyboardShortcuts;
pub use store::{ConfigWatches, NotificationRouteSettings, load_config, register};
