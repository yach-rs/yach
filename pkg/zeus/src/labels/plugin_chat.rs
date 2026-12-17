//! Plugin chat display text.

pub(crate) const BACK: &str = "Back";
pub(crate) const INVOKE_FAILED: &str = "The plugin command failed.";
pub(crate) const STALE: &str = "The options changed. Choose again.";

pub(crate) fn space_button(name: &str) -> String {
    name.to_owned()
}
