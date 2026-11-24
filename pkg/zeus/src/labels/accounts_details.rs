//! Application-authored text for messaging account details.

pub const EDIT: &str = "Edit details";
pub const SAVE: &str = "Save changes";
pub const CANCEL: &str = "Cancel edits";
pub const ENABLE_LISTENING: &str = "Enable listening";
pub const DISABLE_LISTENING: &str = "Disable listening";
pub const RETENTION: &str = "Retain local history for";
pub const REMOVE: &str = "Remove account";
pub const REMOVE_TITLE: &str = "Remove this connection?";
pub const REMOVE_DESCRIPTION: &str = "This removes the connection from Yach. It does not delete the provider mailbox. Locally retained history follows its retention policy.";
pub const CONFIRM_REMOVE: &str = "Remove connection";
pub const SAVE_FAILED: &str = "Changes could not be saved. Review the connection and retry.";
pub const SAVE_PARTIAL: &str = "The save outcome could not be confirmed. Reload the connection before retrying.";
pub const REMOVE_FAILED: &str = "The connection could not be removed. Retry.";
pub const DISPLAY_NAME: &str = "Account name";
pub const SECRET_UNCHANGED: &str = "Leave blank to keep the saved credential.";
pub const RETENTION_POSITIVE_ERROR: &str = "Enter a duration greater than zero.";
pub const RETENTION_OVERFLOW_ERROR: &str = "That retention duration is too large.";
pub const RETENTION_EXPIRY_ERROR: &str = "That retention duration exceeds the supported expiry range.";
pub const RETENTION_EMAIL_APPROXIMATE: &str = "About 1,000 years (approximate)";
pub const RETENTION_CHAT_DEFAULT: &str = "24 hours";
pub const LISTENING: &str = "Inbound listening";
pub const OUTBOUND: &str = "Outbound sending";
pub const ENABLE_FAILED: &str = "Listening preference could not be changed. Retry.";
pub const EMAIL_ADDRESS: &str = "Mailbox address";
pub const IMAP_SERVER: &str = "IMAP server";
pub const IMAP_PORT: &str = "IMAP port";
pub const SMTP_SERVER: &str = "SMTP server";
pub const SMTP_PORT: &str = "SMTP port";
pub const SLACK_APP_TOKEN: &str = "Slack app token";
pub const SLACK_BOT_TOKEN: &str = "Slack bot token";
pub const TELEGRAM_TOKEN: &str = "Telegram bot token";
pub const TELEGRAM_API: &str = "Telegram API URL";
pub const UNIT_SECONDS: &str = "Seconds";
pub const UNIT_MINUTES: &str = "Minutes";
pub const UNIT_HOURS: &str = "Hours";
pub const UNIT_DAYS: &str = "Days";
pub const TEST_PASSED: &str = "Connection test succeeded.";
pub const TEST_FAILED: &str = "Connection test failed.";
pub const CONNECTION_FAILED: &str = "The service could not be reached. Check the connection details and retry.";
pub const CREDENTIALS_UNAVAILABLE: &str =
    "The secure credential store is unavailable. Retry after checking system keychain access.";
pub const TESTING: &str = "Testing connection…";
pub const EMAIL_PASSWORD: &str = "Mailbox password";
pub const INVALID: &str = "Check the account details and try again.";
pub const TEST_REQUIRED: &str = "Test the replacement credential before saving.";
pub const SECRET_REQUIRED: &str = "Enter a replacement credential to test it.";
pub const PROBE_REPLACEMENT: &str = "Test replacement credential";
pub const SAVING: &str = "Saving…";
pub const RELOAD: &str = "Reload connection";
pub const CANCEL_REMOVE: &str = "Keep connection";
pub const ENABLED: &str = "Enabled";
pub const DISABLED: &str = "Disabled";
pub const SEPARATE_OUTBOUND: &str = "Sending uses the configured SMTP transport.";
pub const SLACK_TRANSPORT: &str = "Slack Socket Mode";
pub const TELEGRAM_TRANSPORT: &str = "Telegram Bot API";
pub const EMAIL: &str = "Email";
pub const SLACK: &str = "Slack";
pub const TELEGRAM: &str = "Telegram";
pub const SLACK_AUTO_THREAD: &str = "Reply in the same thread";
pub const SLACK_UNFURL: &str = "Expand links in thread replies";
pub const SLACK_THREAD_RETENTION: &str = "Thread context hours";
pub const ON: &str = "On";
pub const OFF: &str = "Off";
pub const TEST_READING: &str = "Test the saved IMAP connection";
pub const TEST_SENDING: &str = "Test the saved SMTP connection";
pub const TEST_CHAT: &str = "Test the saved chat connection";
pub const IMAP_ENDPOINT: &str = "IMAP: ";
pub const SMTP_ENDPOINT: &str = "SMTP: ";
pub const SERVER_NOT_CONFIGURED: &str = "not configured";

pub fn retention(seconds: u64) -> String {
    format!("{seconds} seconds")
}

pub fn email_endpoints(imap: Option<&str>, smtp: Option<&str>) -> String {
    let imap = imap.unwrap_or(SERVER_NOT_CONFIGURED);
    let smtp = smtp.unwrap_or(SERVER_NOT_CONFIGURED);
    format!("{}{} · {}{}", IMAP_ENDPOINT, imap, SMTP_ENDPOINT, smtp)
}
