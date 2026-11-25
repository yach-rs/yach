//! Project Context display text.

pub(crate) const DOCS: &str = "Docs";
pub(crate) const WORKBOOKS: &str = "Workbooks";
pub(crate) const INSTRUCTIONS: &str = "Instructions";
pub(crate) const CONTEXT_LOADING: &str = "Loading context…";
pub(crate) const CONTEXT_UNAVAILABLE: &str = "Context is unavailable without a local project root.";
pub(crate) const INSTRUCTIONS_EMPTY: &str = "No rule files found.";
pub(crate) const CONTEXT_FAILED: &str = "Context could not be loaded.";
pub(crate) const TRUNCATED: &str = "Some content is not shown.";
pub(crate) const RULE_FILES: &str = "Rule files";
pub(crate) const RULE_FILES_DESCRIPTION: &str = "Rule files are distinct from pullable vault documents.";
pub(crate) const PREVIEW: &str = "Preview — files that apply to this folder (estimate)";
pub(crate) const PREVIEW_BUTTON: &str = "Preview folder";
pub(crate) const SHOW_INVENTORY: &str = "Show rule-file inventory";
pub(crate) const FOLDER_HINT: &str = "Project-relative folder";

pub(crate) fn estimate(bytes: u64, tokens: usize) -> String {
    format!("{bytes} bytes · ~{tokens} tokens")
}

pub(crate) fn total_estimate(tokens: usize) -> String {
    format!("~{tokens} tokens (estimate)")
}
pub(crate) const PROJECT_VAULT: &str = "Project";
pub(crate) const PERSONAL_VAULT: &str = "Personal";
pub(crate) const SEARCH_PROJECT: &str = "Searching Project vault";
pub(crate) const SEARCH_PERSONAL: &str = "Searching Personal vault";
pub(crate) const SIMILARITY: &str = "Similarity";
pub(crate) const SIMILARITY_DESCRIPTION: &str = "Term similarity";
pub(crate) const FRONT_MATTER: &str = "Front matter";
pub(crate) const FRONT_MATTER_DESCRIPTION: &str = "Exact front-matter match";
pub(crate) const FULL_TEXT: &str = "Full text";
pub(crate) const FULL_TEXT_DESCRIPTION: &str = "Word-level full text with typo tolerance";
pub(crate) const LOADING: &str = "Loading documents…";
pub(crate) const UNAVAILABLE: &str = "This vault is unavailable.";
pub(crate) const EMPTY: &str = "This vault has no documents.";
pub(crate) const READ_FAILED: &str = "This document could not be read.";
pub(crate) const ASK_SONYA: &str = "Ask Sonya to update";
pub(crate) const SEARCH: &str = "Search";
pub(crate) const SEARCH_HINT: &str = "Search documents";
pub(crate) const FRONT_MATTER_HINT: &str = "key=value";
pub(crate) const SEARCH_FAILED: &str = "Search failed.";
pub(crate) const SEARCH_EMPTY: &str = "No matching documents.";
pub(crate) const SELECT_DOCUMENT: &str = "Select a document to read it.";
pub(crate) const INSPECTOR: &str = "Document inspector";
pub(crate) const INSERTED: &str = "Inserted";
pub(crate) const PULLABLE: &str = "Pullable";
pub(crate) const REFERENCES: &str = "References";
pub(crate) const REFERENCES_TRUNCATED: &str = "Some references are not shown.";
pub(crate) const INSPECT_FAILED: &str = "Document inspection is unavailable.";
pub(crate) const START_HERE: &str = "Start here";
pub(crate) const REMOTE_UNAVAILABLE: &str = "Context is unavailable for a shared project on another machine.";

pub(crate) fn ask_update(path: &str) -> String {
    format!("Please update the document {path}.")
}

pub(crate) const WORKBOOKS_NOTE: &str = "A workbook gathers the docs and exemplars a task needs. Tasks name workbooks; the agent that reads the task gets their full text.";
pub(crate) const WORKBOOKS_GLOBAL_NOTE: &str = "Global workbooks gather the docs and exemplars for how you want agents to work anywhere. Phases attach them to every task; list and dynamic tasks name them.";
pub(crate) const WORKBOOKS_EMPTY: &str = "No workbooks yet.";
pub(crate) const WORKBOOKS_LOADING: &str = "Loading workbooks…";
pub(crate) const WORKBOOKS_FAILED: &str = "Workbooks could not be loaded.";
pub(crate) const WORKBOOK_NEW: &str = "New workbook";
pub(crate) const WORKBOOK_SELECT: &str = "Select a workbook, or create one.";
pub(crate) const WORKBOOK_NAME: &str = "Name";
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
pub(crate) const WORKBOOK_REMOVE: &str = "Remove";
pub(crate) const WORKBOOK_EDIT: &str = "Edit";
pub(crate) const WORKBOOK_SAVE: &str = "Save";
pub(crate) const WORKBOOK_CANCEL: &str = "Cancel";
pub(crate) const WORKBOOK_DELETE: &str = "Delete";
pub(crate) const WORKBOOK_CONFIRM_DELETE: &str = "Delete workbook";
pub(crate) const WORKBOOK_PICK_DOC: &str = "Choose docs from a vault";
pub(crate) const WORKBOOK_PICK_EXEMPLAR: &str = "Choose exemplars from a project's folder";
pub(crate) const WORKBOOK_SAVE_FAILED: &str = "The workbook could not be saved.";
pub(crate) const ADD_TO_WORKBOOKS: &str = "Add to workbooks";
pub(crate) const ADD_TO_WORKBOOKS_NONE: &str = "No workbooks to add to.";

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

pub(crate) fn workbook_summary(docs: usize, exemplars: usize, bytes: u64, tokens: usize) -> String {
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
    format!("{docs} · {exemplars} · {}", estimate(bytes, tokens))
}

pub(crate) fn add_to_workbooks_count(count: usize) -> String {
    match count {
        0 => ADD_TO_WORKBOOKS.to_owned(),
        count => format!("{ADD_TO_WORKBOOKS} · {count}"),
    }
}
