pub(crate) const MACHINE: &str = "Machine";
pub(crate) const AGENTS: &str = "Agents";
pub(crate) const TERMINAL: &str = "Terminal";
pub(crate) const WORKSHOP: &str = "Workshop";
pub(crate) const SELECT_MACHINE: &str = "Show projects on this machine";
pub(crate) const SELECT_AGENTS: &str = "Show agent projects";
pub(crate) const SELECT_TERMINAL: &str = "Show Terminal";
pub(crate) const SELECT_WORKSHOP: &str = "Workshop is not available yet";
pub(crate) const MACHINE_DESCRIPTION: &str = "Projects on this machine";
pub(crate) const AGENTS_DESCRIPTION: &str = "Agent projects";
pub(crate) const TERMINAL_DESCRIPTION: &str = "Shell workspace";
pub(crate) const WORKSHOP_DESCRIPTION: &str = "Not available yet";

/// The compact pendant's caption naming the current workspace.
pub(crate) fn current(name: &str, description: &str) -> String {
    format!("{name} · {description}")
}
