pub(crate) const LOADING: &str = "Loading Knowledge settings…";
pub(crate) const LOAD_FAILED: &str = "Knowledge settings could not be loaded.";
pub(crate) const ROOT: &str = "Knowledge folder";
pub(crate) const ROOT_NO_MOVE: &str = "Changing this folder does not move existing documents.";
pub(crate) const CHOOSE_ROOT: &str = "Choose folder";
pub(crate) const TRASH_PATH: &str = "Trash folder name";
pub(crate) const EXCLUDED_PATHS: &str = "Excluded paths";
pub(crate) const EXCLUDED_PATHS_HINT: &str = "Add paths relative to the Knowledge folder.";
pub(crate) const ALLOWED_EXTENSIONS: &str = "Allowed extensions";
pub(crate) const ALLOWED_EXTENSIONS_HINT: &str = "Add extensions without leading dots.";
pub(crate) const ADD_ENTRY: &str = "Add entry";
pub(crate) const REMOVE_ENTRY: &str = "Remove";
pub(crate) const LIST_ENCODING_INVALID: &str = "Knowledge list edit state could not be decoded.";
pub(crate) const RETRY: &str = "Retry";
pub(crate) const SAVING: &str = "Saving…";
pub(crate) const SAVED: &str = "Saved.";

pub(crate) fn root_default_hint(path: &str) -> String {
    format!("Default folder: {path}")
}

pub(crate) fn save_failed(error: &str) -> String {
    format!("Knowledge setting could not be saved: {error}")
}
