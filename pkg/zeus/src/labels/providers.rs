pub(crate) const CLAUDE: &str = "Claude Agent";
pub(crate) const CODEX: &str = "Codex";
pub(crate) const ANTIGRAVITY: &str = "Google Antigravity";
pub(crate) const GROK: &str = "Grok Build";
pub(crate) const OPENCODE: &str = "OpenCode";

/// Resolve a provider key for display, retaining the key only when it is unknown.
pub(crate) fn registry_name(id: &str) -> String {
    hades::utils::acp_registry::display_name(id).map_or_else(|| id.to_owned(), provider_name)
}

/// Word a provider identity or preserve the registry's own name.
pub(crate) fn provider_name(name: hades::utils::acp_registry::ProviderName) -> String {
    use hades::utils::acp_registry::{ProviderName, WellKnownProvider};
    match name {
        ProviderName::Registry(name) => name,
        ProviderName::WellKnown(identity) => match identity {
            WellKnownProvider::Claude => CLAUDE,
            WellKnownProvider::Codex => CODEX,
            WellKnownProvider::Antigravity => ANTIGRAVITY,
            WellKnownProvider::Grok => GROK,
            WellKnownProvider::OpenCode => OPENCODE,
        }
        .to_owned(),
    }
}

pub(crate) const CHOOSER_LEDE: &str =
    "Sonya and your flows run on the agent you choose. You can add others later in Settings.";
pub(crate) const ALL_AGENTS: &str = "All agents";
pub(crate) const SEARCH: &str = "Search agents";
pub(crate) const NO_MATCHES: &str = "No agents match your search.";
pub(crate) const REGISTRY_LOADING: &str = "Reading the ACP registry…";
pub(crate) const REGISTRY_UNAVAILABLE: &str =
    "The ACP registry couldn't be reached. Only your configured providers are shown.";
pub(crate) const REGISTRY_RETRY: &str = "Try the registry again";

pub(crate) const STATE_READY: &str = "Ready";
pub(crate) const STATE_INSTALLED: &str = "Installed";
pub(crate) const STATE_NPX: &str = "Runs via npx";
pub(crate) const STATE_UVX: &str = "Runs via uvx";
pub(crate) const STATE_NEEDS_NPX: &str = "Needs npx on your PATH";
pub(crate) const STATE_NEEDS_UVX: &str = "Needs uvx on your PATH";
pub(crate) const STATE_NOT_INSTALLED: &str = "Not installed";
pub(crate) const STATE_UNKNOWN: &str = "Registry unavailable";
pub(crate) const HOW_TO_INSTALL: &str = "How to install";
pub(crate) const STATE_SEPARATOR: &str = "·";
pub(crate) const AUTH_SIGNED_IN: &str = "Signed in";
pub(crate) const AUTH_SIGN_IN_NEEDED: &str = "Sign-in needed";
pub(crate) const AUTH_NOT_REQUIRED: &str = "No sign-in needed";
pub(crate) const AUTH_UNKNOWN: &str = "Unknown";

pub(crate) fn all_agents_count(count: usize) -> String {
    format!("· {count} in the ACP registry")
}

pub(crate) fn agent_control_id(scope: &str, id: &str) -> String {
    format!("{scope}-provider-{id}")
}
