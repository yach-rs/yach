//! Application-authored text for email account setup.

pub const TITLE: &str = "Add email";
pub const STEP_PROVIDER: &str = "Provider";
pub const STEP_IDENTITY: &str = "Account";
pub const STEP_DETAILS: &str = "Connection details";
pub const PROVIDER_PROMPT: &str =
    "Choose your email provider. Presets are editable starting points, not verified settings.";
pub const GOOGLE: &str = "Google";
pub const MICROSOFT: &str = "Microsoft";
pub const OTHER: &str = "Other email provider";
pub const NAME: &str = "Account name";
pub const ADDRESS: &str = "Email address";
pub const USE_FOR: &str = "Use this account for";
pub const READING: &str = "Reading email";
pub const SENDING: &str = "Sending email";
pub const IMAP_SERVER: &str = "IMAP server";
pub const IMAP_PORT: &str = "IMAP port";
pub const SMTP_SERVER: &str = "SMTP server";
pub const SMTP_PORT: &str = "SMTP port";
pub const PASSWORD: &str = "Password";
pub const RETENTION: &str = "Approximate long-term message retention (seconds)";
pub const PRE_SAVE: &str = "Verification is a one-time pre-save check, not a health or delivery guarantee.";
pub const CHECK_READING: &str = "Test reading";
pub const CHECK_SENDING: &str = "Test sending";
pub const CHECKING: &str = "Checking connection…";
pub const PASSED: &str = "Pre-save verification succeeded.";
pub const FAILED: &str = "Pre-save verification failed.";
pub const RETRY: &str = "Retry";
pub const READING_UNRESOLVED: &str = "Reading has not been verified.";
pub const SENDING_UNRESOLVED: &str = "Sending has not been verified and will remain unresolved.";
pub const BACK: &str = "Back";
pub const REVIEW: &str = "Review connection details";
pub const SAVE: &str = "Save account";
pub const CANCEL: &str = "Cancel";
pub const INVALID: &str = "Check the account name, address, server settings, and retention value.";
pub const SAVE_FAILED: &str = "The account could not be saved. Your entries remain available to retry.";
pub const SAVE_PARTIAL: &str = "The account may have been saved, but credential cleanup could not be verified. Check the account list before retrying.";
pub const OPERATION_FAILED: &str = "The secure credential operation could not be completed.";
pub const CONNECTION_FAILED: &str = "The server could not be reached. Check the server and port, then retry.";
pub const CREDENTIALS_UNAVAILABLE: &str =
    "The secure credential store is unavailable. Retry after checking system keychain access.";
pub const EMPTY_CAPABILITY: &str = "Choose reading, sending, or both.";
pub const RETENTION_HINT: &str = "About 1,000 years";
pub const STEP_SEPARATOR: &str = " / ";

pub fn step_progress(provider: &str, identity: &str, details: &str) -> String {
    format!("{provider}{STEP_SEPARATOR}{identity}{STEP_SEPARATOR}{details}")
}
