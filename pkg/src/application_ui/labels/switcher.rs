pub(crate) const MACHINE: &str = "Machine";
pub(crate) const AGENTS: &str = "Agents";
pub(crate) const TERMINAL: &str = "Terminal";
pub(crate) const WORKSHOP: &str = "Workshop";
pub(crate) const DASHBOARD: &str = "Dashboard";
pub(crate) const SELECT_MACHINE: &str = "Show projects on this machine";
pub(crate) const SELECT_AGENTS: &str = "Show agent projects";
pub(crate) const SELECT_TERMINAL: &str = "Terminal is not available yet";
pub(crate) const SELECT_WORKSHOP: &str = "Workshop is not available yet";
pub(crate) const SELECT_DASHBOARD: &str = "Show all projects";
pub(crate) const MACHINE_DESCRIPTION: &str = "Projects on this machine";
pub(crate) const AGENTS_DESCRIPTION: &str = "Agent projects";
pub(crate) const TERMINAL_DESCRIPTION: &str = "Not available yet";
pub(crate) const WORKSHOP_DESCRIPTION: &str = "Not available yet";
pub(crate) const DASHBOARD_DESCRIPTION: &str = "All projects";

/// The compact pendant's caption naming the current workspace.
pub(crate) fn current(name: &str, description: &str) -> String {
    format!("{name} · {description}")
}
