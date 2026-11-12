pub(crate) const CHECKING: &str = "Checking your setup…";
pub(crate) const LOAD_FAILED: &str = "Couldn't load your setup. Try again.";
pub(crate) const CHANGE_PROVIDER: &str = "Choose another provider";
pub(crate) const PROVIDER_PENDING: &str = "Provider setup is not available yet.";
pub(crate) const WELCOME_PENDING: &str = "Welcome is not available yet.";
pub(crate) const NUDGE_WELCOME: &str = "Welcome";
pub(crate) const NUDGE_SHAPE: &str = "Shape";
pub(crate) const NUDGE_CONNECT: &str = "Connect";
pub(crate) const NUDGE_RECALL: &str = "Recall";
pub(crate) const NUDGE_EVERYTHING: &str = "Turn Everything On";
pub(crate) const PROVIDER_TITLE: &str = "Choose a provider";
pub(crate) const PROVIDER_DISCOVERING: &str = "Looking for available providers…";
pub(crate) const PROVIDER_DISCOVERY_FAILED: &str = "Couldn't complete provider discovery. Try again.";
pub(crate) const PROVIDER_OFFLINE: &str =
    "The provider registry couldn't be reached. Showing the bundled catalog instead.";
pub(crate) const PROVIDER_NONE: &str = "No available providers were found.";
pub(crate) const PROVIDER_CANDIDATES: &str =
    "These providers can be launched with tools on your PATH. Availability and sign-in are checked when connecting.";
pub(crate) const PROVIDER_SAVING: &str = "Saving your provider…";
pub(crate) const PROVIDER_SAVE_FAILED: &str = "Couldn't save your provider. Choose a provider to try again.";
pub(crate) const PROVIDER_SELECTED: &str = "Selected provider:";
pub(crate) fn provider_failed(name: &str, reason: &str) -> String {
    format!("{name} couldn't start: {reason}")
}
