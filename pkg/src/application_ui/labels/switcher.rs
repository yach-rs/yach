pub(crate) const MACHINE: &str = "Machine";
pub(crate) const CHAT: &str = "Chat";
pub(crate) const AGENTS: &str = "Agents";
pub(crate) const TERMINAL: &str = "Terminal";
pub(crate) const MYSELF: &str = "Myself";
pub(crate) const WORKSHOP: &str = "Workshop";
pub(crate) const REPORTS: &str = "Reports";
pub(crate) const SELECT_MACHINE: &str = "Show projects on this machine";
pub(crate) const SELECT_CHAT: &str = "Show Chat";
pub(crate) const SELECT_AGENTS: &str = "Show agent projects";
pub(crate) const SELECT_TERMINAL: &str = "Show Terminal";
pub(crate) const SELECT_MYSELF: &str = "Open your profile";
pub(crate) const SELECT_WORKSHOP: &str = "Show Workshop";
pub(crate) const SELECT_REPORTS: &str = "Show Reports";
pub(crate) const MACHINE_DESCRIPTION: &str = "Projects on this machine";
pub(crate) const CHAT_DESCRIPTION: &str = "Recent conversations";
pub(crate) const AGENTS_DESCRIPTION: &str = "Agent projects";
pub(crate) const TERMINAL_DESCRIPTION: &str = "Shell workspace";
pub(crate) const MYSELF_DESCRIPTION: &str = "Your profile, machines, keys and Bills";
pub(crate) const WORKSHOP_DESCRIPTION: &str = "Your personal Work lab";
pub(crate) const CHAT_PROVIDER_UNAVAILABLE: &str = "No provider is available for Sonya's chat.";
pub(crate) const REPORTS_DESCRIPTION: &str = "Usage, allowances and delivery time";

/// The compact pendant's caption naming the current workspace.
pub(crate) fn current(name: &str, description: &str) -> String {
    format!("{name} · {description}")
}
