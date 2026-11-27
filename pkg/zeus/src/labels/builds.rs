//! Text for the Workshop Builds lens.

pub(crate) const BUILDS: &str = "Builds";
pub(crate) const NEW: &str = "New build";
pub(crate) const EMPTY: &str = "No builds yet.";
pub(crate) const SELECT: &str = "Choose a build, or create one.";
pub(crate) const LOADING: &str = "Loading builds…";
pub(crate) const LOAD_FAILED: &str = "Builds could not be loaded.";
pub(crate) const NO_MATCHES: &str = "No matching builds.";
pub(crate) const NAME: &str = "Name";
pub(crate) const NOT_LINKED: &str = "Not linked to a project";
pub(crate) const STEPS: &str = "Steps";
pub(crate) const ADD_STEP: &str = "Add step";
pub(crate) const INTERPRETER: &str = "Interpreter";
pub(crate) const COMMAND: &str = "Command";
pub(crate) const CWD: &str = "Working directory (relative, optional)";
pub(crate) const TIMEOUT: &str = "Timeout in seconds (optional)";
pub(crate) const TIMEOUT_INVALID: &str = "Enter a whole number of seconds.";
pub(crate) const UP: &str = "Move up";
pub(crate) const DOWN: &str = "Move down";
pub(crate) const REMOVE: &str = "Remove step";
pub(crate) const SAVE: &str = "Save";
pub(crate) const CANCEL: &str = "Cancel";
pub(crate) const SAVE_FAILED: &str = "Could not save the build.";
pub(crate) const ACTION_FAILED: &str = "Could not update the project link.";
pub(crate) const PROJECTS: &str = "Apply to projects";
pub(crate) const APPLY: &str = "Apply";
pub(crate) const UNLINK: &str = "Remove";
pub(crate) const NO_PROJECTS: &str = "No projects available.";
/// The projects a build is linked to, listed on its library card.
pub(crate) fn linked_projects(names: &[&str]) -> String {
    names.join(", ")
}
pub(crate) fn step(number: usize) -> String {
    format!("Step {number}")
}
