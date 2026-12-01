//! Project agent-load display text.

pub(crate) const TITLE: &str = "Agent load";
pub(crate) const INTRO: &str = "What an agent in this project loads, and from where.";
pub(crate) const SEPARATOR: &str = " · ";
pub(crate) const LIST_SEPARATOR: &str = ", ";

pub(crate) fn file_summary(path: &str, count: &str, size: &str) -> String {
    format!("{path} · {count} {size}")
}
pub(crate) const NEW: &str = "+ New";
pub(crate) const ALWAYS_READ: &str = "Always read";
pub(crate) const DOCS: &str = "Docs";
pub(crate) const EXEMPLARS: &str = "Exemplars";
pub(crate) const NO_WORKBOOKS_ON: &str = "Turn on a workbook to add its docs and exemplars.";
pub(crate) const EDIT: &str = "Edit";
pub(crate) const DELETE: &str = "Delete";
pub(crate) const SAVE: &str = "Save";
pub(crate) const CANCEL: &str = "Cancel";
pub(crate) const NAME: &str = "Name";
pub(crate) const DESCRIPTION: &str = "Description";
pub(crate) const ADD: &str = "Add";
pub(crate) const LOADING: &str = "Loading context…";
pub(crate) const FAILED: &str = "Context could not be loaded.";
pub(crate) const SAVE_FAILED: &str = "The workbook could not be saved.";
pub(crate) const RETRY: &str = "Retry";

/// How many active workbooks bring a document.
pub(crate) fn in_workbooks(count: usize) -> String {
    format!("in {count}")
}

/// The workbook deletion confirmation.
pub(crate) fn delete_confirmation(name: &str) -> String {
    format!("Delete {name}?")
}
