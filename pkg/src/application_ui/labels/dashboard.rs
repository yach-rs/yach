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
pub(crate) const TASKS_LOADING: &str = "Loading projects and tasks…";
pub(crate) const PROJECTS_FAILED: &str = "Projects could not be loaded.";
pub(crate) const PROJECTS_EMPTY: &str = "No projects yet.";
pub(crate) const TASKS_FAILED: &str = "Tasks could not be loaded.";
pub(crate) const TASKS_EMPTY: &str = "No scheduled tasks.";
pub(crate) const TASK_SUCCEEDED: &str = "Succeeded";
pub(crate) const TASK_FAILED: &str = "Failed";
pub(crate) const TASK_ABORTED: &str = "Aborted";
pub(crate) const TASK_NO_RESULT: &str = "No result yet";
pub(crate) const TASK_NO_NEXT_RUN: &str = "Not scheduled";
pub(crate) const TASK_NEXT_RUN_UNAVAILABLE: &str = "Unavailable";

pub(crate) fn task_schedule(schedule: &str) -> String {
    format!("Schedule: {schedule}")
}

pub(crate) fn task_last_result(result: &str) -> String {
    format!("Last result: {result}")
}

pub(crate) fn task_next_run(next: &str) -> String {
    format!("Next run: {next}")
}

pub(crate) fn stage_progress(completed: usize, total: usize) -> String {
    format!("{completed} / {total} stages completed")
}
