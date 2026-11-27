use std::fmt::Display;

pub(crate) const ABOUT: &str = "An application for reading and writing ... thoughtfully.";
pub(crate) const CONFIG_HELP: &str = "Use a specific Yach configuration directory.";
pub(crate) const DATA_DIR_HELP: &str = "Use a specific Yach data directory.";
pub(crate) const VERBOSE_HELP: &str = "Enable verbose diagnostic logging.";
pub(crate) const LOG_FILE_HELP: &str =
    "Write logs to a daily-rotated file under the data directory, keeping seven days.";
pub(crate) const DAEMON_HELP: &str = "Run the complete runtime without opening a window.";
pub(crate) const DAEMON_UNLOCK_HELP: &str = "Unlock a local root using a password read from the terminal.";
pub(crate) const DAEMON_TTY_REQUIRED: &str = "Unlock requires a local interactive terminal.";
pub(crate) const DAEMON_NO_PASSWORD: &str =
    "This root has no password unlock mechanism. Use a root-holding interactive machine.";
pub(crate) const DAEMON_PASSWORD_PROMPT: &str = "Identity password: ";
pub(crate) const DAEMON_UNLOCK_CANCELLED: &str = "Identity unlock cancelled.";
pub(crate) const VERSION_HELP: &str = "Print version information and exit.";
pub(crate) const MACHINES_HELP: &str = "Pair this installation with another Aves-based machine.";
pub(crate) const INVITE_HELP: &str = "Create an invitation and wait for an authenticated machine.";
pub(crate) const ACCEPT_HELP: &str = "Accept an invitation from another Aves-based machine.";
pub(crate) const UNKNOWN_REVISION: &str = "unknown";
pub(crate) const INVITATION_EXPIRY: &str = "Expires: 15 minutes";
pub(crate) const WAITING_FOR_MACHINE: &str = "Waiting for an authenticated machine...";
pub(crate) const TRUST_MACHINE: &str = "Trust this machine on this device?";
pub(crate) const TRUSTED_LOCALLY: &str = "Trusted locally.";
pub(crate) const ACCEPT_ADOPTION_NOTICE: &str =
    "Identity adoption will replace this profile's local history. Yach will exit and must be restarted.";
pub(crate) const ADOPTION_RESTART_REQUIRED: &str =
    "Identity adoption is staged. Yach will exit; restart it to continue. Local history will be replaced.";

pub(crate) fn version(package: &str, sha: &str, describe: &str) -> String {
    if describe.is_empty() || describe == sha {
        format!("{package} (commit {sha})")
    } else {
        format!("{package} ({describe}, commit {sha})")
    }
}

pub(crate) fn version_output(version: &str) -> String {
    format!("yach {version}")
}

pub(crate) fn invitation(invitation: impl Display) -> String {
    format!("Invitation: {invitation}")
}

pub(crate) fn authenticated_machine(peer: impl Display) -> String {
    format!("Authenticated machine: {peer}")
}

pub(crate) fn confirmation(prompt: &str) -> String {
    format!("{prompt} [y/N]")
}
