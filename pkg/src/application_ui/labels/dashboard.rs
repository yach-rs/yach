pub(crate) const TITLE: &str = "Delivery pathways";
pub(crate) const WORKSPACE_DASHBOARD: &str = "Dashboard";
pub(crate) const EMPTY: &str = "No tickets yet.";
pub(crate) const LOCATION_UNAVAILABLE: &str = "Work location could not be loaded.";
pub(crate) const NAVIGATOR: &str = "Projects";
pub(crate) const CLOSE_NAVIGATOR: &str = "Close project navigator";
pub(crate) const REORDER_DELIVERY: &str = "Reorder ticket; focus and use Up or Down.";
pub(crate) const PROGRESS: &str = "Completed stages";
pub(crate) const INSPECT_WORK: &str = "Look into it";
pub(crate) const LEGEND_COMPLETE: &str = "✓ Completed";
pub(crate) const LEGEND_CURRENT: &str = "● Current";
pub(crate) const LEGEND_UPCOMING: &str = "○ Upcoming";
pub(crate) const LEGEND_HUMAN: &str = "◇ Decision";
pub(crate) const COMMANDS: &str = "Commands";

pub(crate) fn stage_progress(completed: usize, total: usize) -> String {
    format!("{completed} / {total} stages completed")
}
