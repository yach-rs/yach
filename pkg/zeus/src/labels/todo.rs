use serde_json::Value;

use super::{chat, tickets_ui};
use hades::todo::TodoProgress;

pub(crate) fn progress_label(progress: TodoProgress) -> &'static str {
    match progress {
        TodoProgress::Pending => "Pending",
        TodoProgress::Claimed => "Claimed",
        TodoProgress::Submitted => "Submitted",
        TodoProgress::Approved => "Approved",
        TodoProgress::Completed => "Completed",
    }
}

pub(crate) fn progress_mark(progress: TodoProgress) -> &'static str {
    match progress {
        TodoProgress::Pending => tickets_ui::TODO_PENDING_MARK,
        TodoProgress::Claimed => tickets_ui::TODO_CLAIMED_MARK,
        TodoProgress::Submitted | TodoProgress::Approved => tickets_ui::TODO_REVIEW_MARK,
        TodoProgress::Completed => tickets_ui::GLYPH_PASSED,
    }
}

pub(crate) fn payload_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(items) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .map_or_else(|| item.to_string(), str::to_owned)
            })
            .collect::<Vec<_>>()
            .join("\n"),
        other => other.to_string(),
    }
}

pub(crate) fn completed_summary(done: usize, total: usize) -> String {
    format!("{done} of {total} completed")
}

pub(crate) const RAIL_BUTTON: &str = "Todos";
pub(crate) const RAIL_TITLE: &str = "Todos";
pub(crate) const DEPENDS_ON: &str = "Depends on";
pub(crate) const TODOS: &str = "Todos";
pub(crate) const NO_DEPENDENCIES: &str = "No dependencies";
pub(crate) const OPEN_TODOS_ON_TICKET: &str = "Open on the ticket page";
pub(crate) const EXPANDED_MARK: &str = "⌄";
pub(crate) const COLLAPSED_MARK: &str = tickets_ui::SCROLL_RIGHT;
pub(crate) const DEPENDENCY_SEPARATOR: &str = chat::META_SEPARATOR;

pub(crate) fn rail_subtitle(stage: &str, summary: &str) -> String {
    format!("{stage} · {summary}")
}

pub(crate) const STORAGE: &str = "Could not read or write todo storage.";
