//! Text for the Workshop Builds lens.

use hades::ticket::BuildChoice;

const TARGET_DEFAULT: &str = "Default";
const TARGET_LOCAL: &str = "Local";

pub(crate) fn target_default() -> &'static str {
    TARGET_DEFAULT
}

pub(crate) fn target_local() -> &'static str {
    TARGET_LOCAL
}

pub(crate) fn target_label(choice: &BuildChoice, name: &str) -> String {
    match choice {
        BuildChoice::Default | BuildChoice::Legacy => target_default().to_owned(),
        BuildChoice::Local => target_local().to_owned(),
        BuildChoice::Machine { .. } => name.to_owned(),
    }
}

pub(crate) const BUILDS: &str = "Builds";
pub(crate) const NEW: &str = "New build";
pub(crate) const EMPTY: &str = "No builds yet.";
pub(crate) const SELECT: &str = "Choose a build, or create one.";
pub(crate) const LOADING: &str = "Loading builds…";
pub(crate) const LOAD_FAILED: &str = "Builds could not be loaded.";
pub(crate) const NO_MATCHES: &str = "No matching builds.";
pub(crate) const NOT_LINKED: &str = "Not linked to a project";
pub(crate) const STEPS: &str = "Steps";
pub(crate) const ADD_STEP: &str = "Add step";
pub(crate) const INTERPRETER: &str = "Interpreter";
pub(crate) const COMMAND: &str = "Command";
pub(crate) const CWD: &str = "Working directory (absolute or workspace-relative, optional)";
pub(crate) const TIMEOUT: &str = "Timeout in seconds (optional)";
pub(crate) const TIMEOUT_INVALID: &str = "Enter a whole number of seconds.";
pub(crate) const UP: &str = "Move up";
pub(crate) const DOWN: &str = "Move down";
pub(crate) const SAVE: &str = "Save";
pub(crate) const CANCEL: &str = "Cancel";
pub(crate) const SAVE_FAILED: &str = "Could not save the build.";
pub(crate) const REMOVE_FAILED: &str = "Could not remove the build.";
pub(crate) const ACTION_FAILED: &str = "Could not update the project link.";
/// The projects a build is linked to, listed on its library card.
pub(crate) fn linked_projects(names: &[&str]) -> String {
    names.join(", ")
}
pub(crate) fn step(number: usize) -> String {
    format!("Step {number}")
}
