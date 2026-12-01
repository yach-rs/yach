use serde_json::Value;

use hades::tasks::TaskProgress;

pub(crate) fn progress_label(progress: TaskProgress) -> &'static str {
    match progress {
        TaskProgress::Pending => "Pending",
        TaskProgress::Claimed => "Claimed",
        TaskProgress::Submitted => "Submitted",
        TaskProgress::Approved => "Approved",
        TaskProgress::Completed => "Completed",
        TaskProgress::Cancelled => "Cancelled",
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

/// A task field's name as a reader sees it: `done_when` reads "Done when".
pub(crate) fn field_label(name: &str) -> String {
    let spaced = name.replace(['_', '-'], " ");
    let mut chars = spaced.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// The sidebar's Tasks label with its progress.
pub(crate) fn tasks_heading(summary: &str) -> String {
    format!("Tasks · {summary}")
}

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

pub(crate) fn rail_subtitle(stage: &str, summary: &str) -> String {
    format!("{stage} · {summary}")
}

pub(crate) const STORAGE: &str = "Could not read or write task storage.";
pub(crate) const SUPERSEDED_BY: &str = "Superseded by";
pub(crate) const CAPTURE_FIELD: &str = "Capture files for task history";
pub(crate) const CAPTURE_LOAD_FAILED: &str = "The capture field could not be loaded.";
pub(crate) const CAPTURE_SAVE_FAILED: &str = "The capture field could not be changed.";
