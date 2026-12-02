//! Shared file browsing and reading display text.

pub(crate) const FILES: &str = "Files";
pub(crate) const REPOSITORY: &str = "Repository";
pub(crate) const SEARCH: &str = "Search the vault";
pub(crate) const SEARCH_CLEAR: &str = "Clear search";
pub(crate) const SEARCH_LOADING: &str = "Searching the vault…";
pub(crate) const SEARCH_FAILED: &str = "Vault search failed.";
pub(crate) const SEARCH_EMPTY: &str = "No vault documents match.";
pub(crate) const VAULT_LOADING: &str = "Loading vault…";
pub(crate) const VAULT_UNAVAILABLE: &str = "This vault is unavailable.";
pub(crate) const VAULT_FAILED: &str = "The vault could not be loaded.";
pub(crate) const REPOSITORY_LOADING: &str = "Loading repository…";
pub(crate) const REPOSITORY_UNAVAILABLE: &str = "This repository is unavailable.";
pub(crate) const REPOSITORY_FAILED: &str = "The repository could not be loaded.";
pub(crate) const FOLDER_LOADING: &str = "Loading folder…";
pub(crate) const FOLDER_FAILED: &str = "Folder could not be loaded. Reopen to retry.";
pub(crate) const FOLDER_EMPTY: &str = "No files or folders.";
pub(crate) const FILE_LOADING: &str = "Loading file…";
pub(crate) const FILE_UNAVAILABLE: &str = "This file is unavailable.";
pub(crate) const FILE_FAILED: &str = "This file could not be read.";
pub(crate) const FILE_OVERSIZED: &str = "This file is too large to display.";
pub(crate) const RETRY: &str = "Retry";
pub(crate) const READING_SETTINGS: &str = "Reading settings";
pub(crate) const DISPLAY: &str = "Display";
pub(crate) const LAYOUT: &str = "Layout";
pub(crate) const LINE_NUMBERS: &str = "Line numbers";
pub(crate) const BLAME: &str = "Blame";
pub(crate) const CONTENT_WIDTH: &str = "Content width";
pub(crate) const SHOW: &str = "Show";
pub(crate) const HIDE: &str = "Hide";
pub(crate) const SETTINGS_SAVE_FAILED: &str = "Reading settings could not be saved.";
pub(crate) const BLAME_LOADING: &str = "Loading blame…";
pub(crate) const BLAME_FAILED: &str = "Blame could not be loaded.";
pub(crate) const BLAME_NOT_REPOSITORY: &str = "Blame is unavailable outside a supported Git repository.";
pub(crate) const BLAME_UNTRACKED: &str = "Blame is unavailable for an untracked file.";
pub(crate) const BLAME_BINARY: &str = "Blame is unavailable for a binary file.";
pub(crate) const BLAME_OVERSIZED: &str = "Blame is unavailable for a file this large.";
pub(crate) const NOT_COMMITTED: &str = "not committed yet";

/// The vault section heading, with a single trailing slash.
pub(crate) fn vault_root(root: &str) -> String {
    format!("Vault · {}/", root.trim_end_matches('/'))
}

/// The number of front-matter values not shown.
pub(crate) fn more(count: usize) -> String {
    format!("{count} more")
}
