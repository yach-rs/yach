use serde_json::Value;

use super::{chat, tickets_ui};
use hades::tasks::TaskProgress;

pub(crate) fn progress_label(progress: TaskProgress) -> &'static str {
    match progress {
        TaskProgress::Pending => "Pending",
        TaskProgress::Claimed => "Claimed",
        TaskProgress::Submitted => "Submitted",
        TaskProgress::Approved => "Approved",
        TaskProgress::Completed => "Completed",
    }
}

pub(crate) fn progress_mark(progress: TaskProgress) -> &'static str {
    match progress {
        TaskProgress::Pending => tickets_ui::TASK_PENDING_MARK,
        TaskProgress::Claimed => tickets_ui::TASK_CLAIMED_MARK,
        TaskProgress::Submitted | TaskProgress::Approved => tickets_ui::TASK_REVIEW_MARK,
        TaskProgress::Completed => tickets_ui::GLYPH_PASSED,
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

/// The legend's name for an upcoming task still waiting on unfinished dependencies.
pub(crate) const BLOCKED: &str = "Blocked";

/// A pending task still waiting on unfinished dependencies, naming the first two.
pub(crate) fn waits_on(names: &[String]) -> String {
    let shown = names.iter().take(2).cloned().collect::<Vec<_>>().join(", ");
    match names.len().saturating_sub(2) {
        0 => format!("Waits on {shown}"),
        more => format!("Waits on {shown} +{more}"),
    }
}

/// What a blocked task waits on, with its owner appended.
pub(crate) fn with_owner(status: &str, owner: &str) -> String {
    format!("{status} · {owner}")
}

pub(crate) fn completed_summary(done: usize, total: usize) -> String {
    format!("{done} of {total} completed")
}

pub(crate) const RAIL_BUTTON: &str = "Tasks";
pub(crate) const RAIL_TITLE: &str = "Tasks";
pub(crate) const RAIL_EMPTY: &str = "No tasks yet.";
pub(crate) const ORDER_DEPENDENCIES: &str = "By dependency";
pub(crate) const ORDER_TITLE: &str = "By title";
pub(crate) const DEPENDS_ON: &str = "Depends on";
pub(crate) const TASKS: &str = "Tasks";
pub(crate) const NO_DEPENDENCIES: &str = "No dependencies";
pub(crate) const NO_PROJECT_WORKBOOKS: &str = "No workbooks to choose from yet.";
pub(crate) const TICKET_WORKBOOK: &str = "Ticket workbook";
pub(crate) const OPEN_TASKS_ON_TICKET: &str = "Open on the ticket page";
pub(crate) const EXPANDED_MARK: &str = "⌄";
pub(crate) const COLLAPSED_MARK: &str = tickets_ui::SCROLL_RIGHT;
pub(crate) const DEPENDENCY_SEPARATOR: &str = chat::META_SEPARATOR;

pub(crate) fn rail_subtitle(stage: &str, summary: &str) -> String {
    format!("{stage} · {summary}")
}

pub(crate) const STORAGE: &str = "Could not read or write task storage.";
