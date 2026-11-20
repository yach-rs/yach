pub(crate) const TITLE: &str = "Keyboard Shortcuts";
pub(crate) const CLOSE_WITH_ESCAPE: &str = "Close · Esc";
pub(crate) const ACTION: &str = "Action";
pub(crate) const ARGUMENTS: &str = "Arguments";
pub(crate) const NO_ARGUMENTS: &str = "None";
pub(crate) const KEYSTROKES: &str = "Keystrokes";
pub(crate) const WORKSPACE: &str = "Workspace";
pub(crate) const SOURCE: &str = "Source";
pub(crate) const SEARCH_ACTIONS: &str = "Filter action names...";
pub(crate) const CREATE_BINDING: &str = "Create binding";
pub(crate) const EDIT_BINDING: &str = "Edit binding";
pub(crate) const KEYSTROKE: &str = "Keystroke";
pub(crate) const RECORD_KEYSTROKE: &str = "Press a key or key sequence";
pub(crate) const RECORDING_INSTRUCTIONS: &str =
    "Select the field to record. Press a combination or a sequence; select it again or press Escape to finish.";
pub(crate) const RECORDING: &str = "Recording…";
pub(crate) const SAVE: &str = "Save";
pub(crate) const RETRY: &str = "Retry";
pub(crate) const SAVING_BINDING: &str = "Saving binding…";
pub(crate) const CANCEL: &str = "Cancel";
pub(crate) const VIEW_MATCHES: &str = "View";
pub(crate) const MATCHING_BINDINGS: &str = "Matching bindings";
pub(crate) const NO_MATCHING_KEYSTROKES: &str = "No other bindings use these keystrokes.";
pub(crate) const NO_MATCHING_ACTIONS: &str = "No matching actions";
pub(crate) const INVALID_RECORDING: &str = "This keystroke cannot be used for a binding.";
pub(crate) const SAVE_FAILED: &str = "The binding could not be saved. Retry or cancel.";
pub(crate) const LOADING: &str = "Loading keyboard shortcuts…";
pub(crate) const LOAD_FAILED: &str = "Keyboard shortcuts could not be loaded.";
pub(crate) const CONFIG_UNAVAILABLE: &str =
    "Keyboard shortcuts could not be loaded because settings are unavailable. Retry when settings are available.";
pub(crate) const GLOBAL: &str = "Global";
pub(crate) const WORKSPACE_PROJECT: &str = "Project";
pub(crate) const WORKSPACE_TICKET: &str = "Ticket";
pub(crate) const DEFAULT_SOURCE: &str = "Default";
pub(crate) const USER_SOURCE: &str = "User";
pub(crate) const UNBOUND: &str = "Unbound";
pub(crate) const REMOVE_BINDING: &str = "Remove shortcut";
pub(crate) const CONFLICT_WARNING: &str = "This shortcut overlaps another command.";
pub(crate) const REPLACE_CONFLICTS: &str = "Replace conflicting shortcuts";
pub(crate) fn conflict_row(command: &str, workspace: &str) -> String {
    format!("{command} · {workspace}")
}
pub(crate) fn workspace_scope(workspaces: &[&str]) -> String {
    workspaces.join(", ")
}

pub(crate) fn binding_row_accessibility(action: &str, keystrokes: &str, workspace: &str, source: &str) -> String {
    format!("{action}, {NO_ARGUMENTS}, {keystrokes}, {workspace}, {source}")
}
