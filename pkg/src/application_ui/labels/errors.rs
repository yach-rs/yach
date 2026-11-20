use std::fmt::Display;

pub(crate) const DATA_DIRECTORY_UNAVAILABLE: &str = "application configuration directory is unavailable";
pub(crate) const ALREADY_RUNNING: &str =
    "Yach is already running for this configuration; finish or quit it before running a machine command";
pub(crate) const CONFIG_SERVICE_UNAVAILABLE: &str = "Config registration service is unavailable";
pub(crate) const DISCUSS_SERVICE_UNAVAILABLE: &str = "Discuss streaming service is unavailable";
pub(crate) const DISCUSS_STATE_UNAVAILABLE: &str = "Discuss view state is unavailable";
pub(crate) const DISCUSS_SESSION_CAPACITY: &str = "Discuss view capacity is exhausted";
pub(crate) const SONYA_MOVE_PENDING: &str = "Sonya is finishing work before moving to the project directory";
pub(crate) const FRONTEND_RPC_UNAVAILABLE: &str = "Yach does not serve a frontend RPC API";
pub(crate) const INSTANCE_BUSY: &str = "Yach is busy running a machine command";

pub(crate) fn duplicate_command_id(id: &str) -> String {
    format!("Duplicate compiled-in command ID: {id}")
}

pub(crate) fn operation_failed(domain: &str) -> String {
    format!("{domain} operation failed")
}

pub(crate) fn discuss_timeout(error: impl Display) -> String {
    format!("Discuss command timed out: {error}")
}

pub(crate) fn activation_failed(error: impl Display) -> String {
    format!("Yach cannot accept an activation request: {error}")
}
