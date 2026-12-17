//! Ordered machine-local plugin registrations.

use aves::bus::BusRpcContext;
use aves::config::ConfigError;
use hades::utils::config::{PluginRegistration, PluginSettings, load_plugin_settings};

/// The latest Config snapshot, retaining the user's precedence order.
#[derive(Default)]
pub(super) struct Registry {
    registrations: Vec<PluginRegistration>,
}

impl Registry {
    pub(super) async fn load(requests: &BusRpcContext) -> Result<Self, ConfigError> {
        let settings = load_plugin_settings(requests).await?;
        Ok(Self::from_settings(settings))
    }

    pub(super) fn from_settings(settings: PluginSettings) -> Self {
        Self {
            registrations: settings.plugins,
        }
    }

    pub(super) fn replace(&mut self, settings: PluginSettings) {
        self.registrations = settings.plugins;
    }

    pub(super) fn registrations(&self) -> &[PluginRegistration] {
        &self.registrations
    }
}
