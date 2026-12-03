//! Mobile startup text.

pub(super) const ROOTS: &str = "Preparing storage";
pub(super) const LOGGING: &str = "Starting diagnostics";
pub(super) const STORE: &str = "Opening secure storage";
pub(super) const RECOVERY: &str = "Finishing any pending setup";
pub(super) const BACKEND: &str = "Starting Yach";
pub(super) const READY: &str = "Yach is ready";
pub(super) const START_FAILED: &str = "Yach could not start. Please try again.";
pub(super) const SCANNER_UNAVAILABLE: &str = "The scanner is unavailable on this device.";
pub(super) const INVALID_INVITATION: &str = "This invitation is invalid or expired. Please scan another.";
pub(super) const PAIRING_FAILED: &str = "Pairing could not be completed. Please try again.";
pub(super) const STEP_ROOT: &str = "Checking this phone's identity";
pub(super) const STEP_CONNECTIVITY: &str = "Turning on connections to your machines";
pub(super) const STEP_FIRST_CONTACT: &str = "Contacting your desktop";
pub(super) const STEP_CONFIRMATION: &str = "Confirming your desktop";
pub(super) const STEP_HOST_RECORD: &str = "Saving your desktop on this phone";
pub(super) const STEP_ADOPTION: &str = "Joining your identity";
pub(super) const STEP_RESTART: &str = "Applying the paired identity";
pub(super) const ROOT_REQUIRES_UNLOCK: &str =
    "Pairing could not be completed: this phone's identity is locked or unprotected.";
pub(super) const PROOF_FAILED: &str = "Could not verify the connection. Please try again.";
pub(super) const CHECKING_BUS: &str = "Checking the connection to your host";
pub(super) const WAITING_PIPE: &str = "Waiting for the connection to your host";

#[cfg(target_os = "android")]
pub(super) const SCANNER_FAILED: &str = "Could not scan the invitation. Please try again.";

/// The failed pairing step and the error it reported, shown to the user as is.
pub(super) fn pairing_step_failed(step: &str, error: &dyn std::fmt::Display) -> String {
    format!("Pairing could not be completed. {step} failed: {error}")
}
#[cfg(target_os = "android")]
pub(super) use notifications::{
    NOTIFY_APPROVAL, NOTIFY_BLOCKED, NOTIFY_CLOSED, NOTIFY_FAILED, NOTIFY_FINISHED, NOTIFY_PERMISSION, NOTIFY_QUESTION,
    NOTIFY_SESSION_FAILED, NOTIFY_SETUP, NOTIFY_STARTED,
};

#[cfg(target_os = "android")]
mod notifications {
    pub(crate) const NOTIFY_PERMISSION: &str = "A chat needs permission";
    pub(crate) const NOTIFY_QUESTION: &str = "A chat has a question";
    pub(crate) const NOTIFY_SESSION_FAILED: &str = "A chat failed";
    pub(crate) const NOTIFY_APPROVAL: &str = "A ticket is ready for approval";
    pub(crate) const NOTIFY_BLOCKED: &str = "A ticket review is blocked";
    pub(crate) const NOTIFY_SETUP: &str = "A ticket needs setup approval";
    pub(crate) const NOTIFY_STARTED: &str = "A ticket stage started";
    pub(crate) const NOTIFY_FINISHED: &str = "A ticket stage finished";
    pub(crate) const NOTIFY_FAILED: &str = "A ticket stage failed";
    pub(crate) const NOTIFY_CLOSED: &str = "A ticket closed";
}
