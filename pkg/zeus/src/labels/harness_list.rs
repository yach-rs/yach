//! Harness list display text.

pub(crate) const HARNESSES_TITLE: &str = "Harnesses";
pub(crate) const HARNESSES_DESCRIPTION: &str = "Coding agents Yach runs on this machine.";
pub(crate) const ADD_HARNESS: &str = "+ Add harness";
pub(crate) const NEW_HARNESS: &str = "New harness";
pub(crate) const REMOVE_HARNESS: &str = "Remove harness";
pub(crate) const RETRY: &str = "Retry";
pub(crate) const CANCEL: &str = "Cancel";
pub(crate) const STOP: &str = "Stop";
pub(crate) const REMOVE: &str = "Remove";
pub(crate) const RUNNING: &str = "Running";
pub(crate) const STOPPED: &str = "Stopped";
pub(crate) const STARTING: &str = "Starting";
pub(crate) const RESTARTING: &str = "Restarting";
pub(crate) const ACTIONS: &str = "Harness actions";
pub(crate) const DETAILS: &str = "Harness details";

pub(crate) fn control_id(name: &str, control: &str) -> String {
    format!("harness-{name}-{control}")
}

pub(crate) fn stop_confirm(name: &str, working: usize) -> String {
    if working == 1 {
        format!("Stop {name}? 1 working chat will be interrupted.")
    } else {
        format!("Stop {name}? {working} working chats will be interrupted.")
    }
}

pub(crate) fn remove_confirm(name: &str) -> String {
    format!("Remove {name}? Its configuration is deleted.")
}

pub(crate) fn detail(command: &str, state: &str) -> String {
    format!("{command} · {state}")
}
