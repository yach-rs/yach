pub(crate) const ENDED: &str = "The shell ended. Select Terminal again to start a new shell.";
pub(crate) const HOME_UNAVAILABLE: &str =
    "The terminal could not start because your home directory could not be determined.";
pub(crate) const WORKING_DIRECTORY_NOT_UTF8: &str =
    "The terminal could not start because your home directory path is not valid UTF-8.";

pub(crate) fn settings_failed(detail: &str) -> String {
    format!("Terminal settings could not be read: {detail}")
}

pub(crate) fn pty_failed(detail: &str) -> String {
    format!("The shell could not be started. Check the configured shell path: {detail}")
}

pub(crate) fn machine_failed(detail: &str) -> String {
    format!("The terminal could not start its reader: {detail}")
}
