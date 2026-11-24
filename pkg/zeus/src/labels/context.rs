//! Project Context display text.
use chrono::{Local, TimeZone as _};

pub(crate) const DOCS: &str = "Docs";
pub(crate) const OVERVIEW: &str = "Overview";
pub(crate) const BUNDLES: &str = "Bundles";
pub(crate) const GAPS_SECTION: &str = "Gaps";
pub(crate) const EDIT_WORKSHOP: &str = "Edit in Workshop";
pub(crate) const REFRESH: &str = "Refresh";
pub(crate) const STALE_REFERENCES: &str = "Stale references";
pub(crate) const UNREFERENCED_CODE: &str = "Unreferenced code";
pub(crate) const ASK_FIX: &str = "Ask Sonya to fix";
pub(crate) const DISMISS: &str = "Dismiss";
pub(crate) const GAP_FILES_TRUNCATED: &str = "The tracked file scan was truncated.";
pub(crate) const GAP_HISTORY_TRUNCATED: &str = "The history scan was truncated.";
pub(crate) const GAP_DOCS_TRUNCATED: &str = "The document scan was truncated.";
pub(crate) const FIGURE_UNAVAILABLE: &str = "Unavailable";
pub(crate) fn gap_counts(dismissed: usize, missing: usize) -> String {
    format!("{dismissed} dismissed · {missing} missing references")
}
pub(crate) fn stale_evidence(
    doc: &str,
    reference: &str,
    doc_time: i64,
    doc_commit: &str,
    ref_time: i64,
    ref_commit: &str,
) -> String {
    let doc_time = context_date(doc_time);
    let ref_time = context_date(ref_time);
    format!("{doc} → {reference} · document {doc_time} ({doc_commit}) · reference {ref_time} ({ref_commit})")
}
pub(crate) fn ask_gap(evidence: &str) -> String {
    format!("Please investigate and fix this context gap: {evidence}")
}
pub(crate) fn figure(value: usize) -> String {
    value.to_string()
}
pub(crate) fn gap_figure(stale: usize, code: usize) -> String {
    format!("{stale} stale references · {code} unreferenced code paths")
}
pub(crate) const PLANNING: &str = "Planning";
pub(crate) const INSTRUCTIONS: &str = "Instructions";
pub(crate) const CONTEXT_LOADING: &str = "Loading context…";
pub(crate) const CONTEXT_UNAVAILABLE: &str = "Context is unavailable without a local project root.";
pub(crate) const PLANNING_EMPTY: &str = "No planning documents found.";
pub(crate) const INSTRUCTIONS_EMPTY: &str = "No rule files found.";
pub(crate) const CONTEXT_FAILED: &str = "Context could not be loaded.";
pub(crate) const TRUNCATED: &str = "Some content is not shown.";
pub(crate) const NO_PRD: &str = "This planning folder has no prd.md.";
pub(crate) const DESIGNS: &str = "Designs";
pub(crate) const RULE_FILES: &str = "Rule files";
pub(crate) const RULE_FILES_DESCRIPTION: &str = "Rule files are distinct from pullable vault documents.";
pub(crate) const PREVIEW: &str = "Preview — files that apply to this folder (estimate)";
pub(crate) const PREVIEW_BUTTON: &str = "Preview folder";
pub(crate) const SHOW_INVENTORY: &str = "Show rule-file inventory";
pub(crate) const FOLDER_HINT: &str = "Project-relative folder";
pub(crate) const BUNDLE_NOT_YET: &str = "Not yet";
pub(crate) const BUNDLE_ABSENT: &str = "—";
pub(crate) const BUNDLE_TICKET: &str = "Ticket";
pub(crate) const BUNDLE_ESTIMATE: &str = "Estimated total";
pub(crate) const BUNDLE_SCHEMA_UNAVAILABLE: &str = "Schema unavailable or not attached";
pub(crate) fn bundle_version(version: i64) -> String {
    format!("v{version}")
}

pub(crate) fn bundle_cell(version: i64, agent: &str, provider: &str, updated_at: i64, size: i64) -> String {
    let updated_at = context_date(updated_at);
    format!("v{version} · {agent} ({provider}) · {updated_at} · ~{size} tokens (estimate)")
}

fn context_date(timestamp: i64) -> String {
    Local
        .timestamp_opt(timestamp, 0)
        .single()
        .map(|date| date.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|| FIGURE_UNAVAILABLE.to_owned())
}

pub(crate) fn bundle_total(size: i64) -> String {
    format!("~{size} tokens (estimate)")
}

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
pub(crate) const GAPS: &str = "See staleness in Gaps";
pub(crate) const START_HERE: &str = "Start here";
pub(crate) const REMOTE_UNAVAILABLE: &str = "Context is unavailable for a shared project on another machine.";

pub(crate) fn ask_update(path: &str) -> String {
    format!("Please update the document {path}.")
}
