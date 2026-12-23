//! Project Context display text.

pub(crate) const PERSONAL_VAULT: &str = "Personal";

pub(crate) const WORKBOOKS_NOTE: &str = "A workbook gathers the docs and exemplars a task needs. Tasks name workbooks; the agent that reads the task gets their full text.";
pub(crate) const WORKBOOKS_GLOBAL_NOTE: &str = "Global workbooks gather the docs and exemplars for how you want agents to work anywhere. Phases attach them to every task; list and dynamic tasks name them.";
pub(crate) const WORKBOOKS_EMPTY: &str = "No workbooks yet.";
pub(crate) const WORKBOOKS_LOADING: &str = "Loading workbooks…";
pub(crate) const WORKBOOKS_FAILED: &str = "Workbooks could not be loaded.";
pub(crate) const WORKBOOK_NEW: &str = "New workbook";
pub(crate) const WORKBOOK_SELECT: &str = "Select a workbook, or create one.";
pub(crate) const WORKBOOK_DESCRIPTION: &str = "Description";
pub(crate) const WORKBOOK_DOCS: &str = "Docs";
pub(crate) const WORKBOOK_EXEMPLARS: &str = "Exemplars";
pub(crate) const WORKBOOK_DOCS_NOTE: &str = "Standards and references from any vault Yach knows.";
pub(crate) const WORKBOOK_EXEMPLARS_NOTE: &str =
    "Files in this project's repository shaped the way the work should be.";
pub(crate) const WORKBOOK_EXEMPLARS_GLOBAL_NOTE: &str =
    "Files in any project's folder shaped the way the work should be.";
pub(crate) const WORKBOOK_ADD_DOC: &str = "Add doc";
pub(crate) const WORKBOOK_ADD_EXEMPLAR: &str = "Add exemplar";
pub(crate) const WORKBOOK_NO_FILES: &str = "None yet.";
pub(crate) const WORKBOOK_BROKEN: &str = "Missing";
pub(crate) const WORKBOOK_CANCEL: &str = "Cancel";
pub(crate) const WORKBOOK_CONFIRM_DELETE: &str = "Delete workbook";
pub(crate) const WORKBOOK_PICK_DOC: &str = "Choose docs from a vault";
pub(crate) const WORKBOOK_PICK_EXEMPLAR: &str = "Choose exemplars from a project's folder";
pub(crate) const WORKBOOK_SAVE_FAILED: &str = "The workbook could not be saved.";

pub(crate) fn workbook_doc_vault(vault: Option<&str>, project: Option<&str>) -> String {
    match (vault, project) {
        (None, _) => PERSONAL_VAULT.to_owned(),
        (Some(_), Some(name)) => name.to_owned(),
        (Some(id), None) => id.to_owned(),
    }
}

pub(crate) fn workbook_references(count: u64) -> String {
    match count {
        0 => "No task on an active ticket names this workbook.".to_owned(),
        1 => "1 task on an active ticket names this workbook and will arrive without its files.".to_owned(),
        count => format!("{count} tasks on active tickets name this workbook and will arrive without its files."),
    }
}

pub(crate) fn workbook_summary(docs: usize, exemplars: usize, tokens: usize) -> String {
    let docs = if docs == 1 {
        "1 doc".to_owned()
    } else {
        format!("{docs} docs")
    };
    let exemplars = if exemplars == 1 {
        "1 exemplar".to_owned()
    } else {
        format!("{exemplars} exemplars")
    };
    format!(
        "{docs} · {exemplars} · {}",
        crate::labels::workshop::workbook_tokens(tokens)
    )
}

pub(crate) const GALLERY_TITLE: &str = "Gallery";
pub(crate) const GALLERY_EMPTY: &str = "No images filed yet.";
pub(crate) const GALLERY_IMAGE_UNAVAILABLE: &str = "Gallery image unavailable.";
pub(crate) const GALLERY_COPY: &str = "Copy";
pub(crate) const GALLERY_DOWNLOAD: &str = "Download";
pub(crate) const GALLERY_COPIED: &str = "Copied";
pub(crate) const GALLERY_COPY_FAILED: &str = "The image could not be copied.";
pub(crate) const GALLERY_DOWNLOAD_FAILED: &str = "The image could not be saved to the project folder.";

pub(crate) fn gallery_saved(name: &str) -> String {
    format!("Saved {name}")
}
