pub const DATABASE: &str = "Unable to access user state.";
pub const STORED_STATE: &str = "The saved user state is invalid.";
pub const INFRASTRUCTURE: &str = "The user service is unavailable.";
pub const INVALID_INPUT: &str = "The user information is invalid.";
pub const FIRST_TOUCH_STALE: &str = "The selected provider or welcome session has changed.";
pub const CLOCK: &str = "The current time is unavailable.";
pub const BILL_MISSING: &str = "The achievement has not been earned.";
pub const CONFIG_REQUIRED: &str = "User requires a configuration directory";
pub const SERVICE_FAILED: &str = "User service could not be published";
pub const FIRST_APPROVAL: &str = "Approved your first ticket";

pub fn unexpected_response(expected: &str, actual: &str) -> String {
    format!("Unexpected user response: expected {expected}, received {actual}")
}
