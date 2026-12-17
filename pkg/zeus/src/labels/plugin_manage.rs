//! Plugin management display text.

pub(crate) const PLUGINS_TITLE: &str = "Plugins";
pub(crate) const PLUGINS_DESCRIPTION: &str = "Add sidebars and commands to chats on the harnesses they support.";
pub(crate) const ADD_PLUGIN: &str = "+ Add plugin";
pub(crate) const NEW_PLUGIN: &str = "New plugin";
pub(crate) const EXECUTABLE: &str = "Executable";
pub(crate) const CHOOSE_FILE: &str = "Choose file";
pub(crate) const SUPPORTS: &str = "Supports";
pub(crate) const COMMANDS: &str = "Commands";
pub(crate) const SIDEBAR: &str = "Sidebar";
pub(crate) const CHATS: &str = "Chats";
pub(crate) const REPLACES_HARNESS_COMMAND: &str = "Replaces the harness command";
pub(crate) const MOVE_UP: &str = "Move up";
pub(crate) const MOVE_DOWN: &str = "Move down";
pub(crate) const REMOVE: &str = "Remove";
pub(crate) const ADD: &str = "Add";
pub(crate) const CANCEL: &str = "Cancel";
pub(crate) const RETRY: &str = "Retry";
pub(crate) const SAVE: &str = "Save";
pub(crate) const NOT_YET_KNOWN: &str = "Not yet known";
pub(crate) const NONE: &str = "None";
pub(crate) const SIDEBAR_AVAILABLE: &str = "Available";
pub(crate) const CLAIM_ACTIVE: &str = "Active";
pub(crate) const CLAIM_INACTIVE: &str = "Inactive";
pub(crate) const OFF: &str = "Off";
pub(crate) const STARTING: &str = "Starting";
pub(crate) const RUNNING: &str = "Running";
pub(crate) const FAILED: &str = "Failed";
pub(crate) const LOAD_FAILED: &str = "Plugins could not be loaded.";
pub(crate) const SAVE_FAILED: &str = "Plugin changes could not be saved.";
pub(crate) const ACTIONS: &str = "Plugin actions";
pub(crate) const REORDER: &str = "Reorder plugin";
pub(crate) const DETAILS: &str = "Plugin details";

pub(crate) fn remove_confirm(name: &str) -> String {
    format!("Remove {name}? Chats lose its sidebar and commands. The file stays on disk.")
}

pub(crate) fn supports(harnesses: &str, state: &str) -> String {
    format!("Supports {harnesses} · {state}")
}

pub(crate) fn open_in_chats(n: usize) -> String {
    format!("Open in {n} chats")
}

pub(crate) fn protocol_error(plugin: u32) -> String {
    format!("Could not start: protocol {plugin} is not supported")
}
