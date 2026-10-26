//! Application-authored text for chat connection setup.

pub const TITLE: &str = "Add chat connection";
pub const NAME: &str = "Connection name";
pub const PROVIDER: &str = "Provider";
pub const SLACK: &str = "Slack Socket Mode";
pub const TELEGRAM: &str = "Telegram Bot";
pub const SLACK_GUIDANCE: &str =
    "Create a Slack app with Socket Mode enabled and provide its app-level and bot tokens.";
pub const TELEGRAM_GUIDANCE: &str = "Create a Telegram bot and provide its bot token.";
pub const APP_TOKEN: &str = "Slack app-level token";
pub const BOT_TOKEN: &str = "Slack bot token";
pub const TELEGRAM_TOKEN: &str = "Telegram bot token";
pub const RETENTION: &str = "Message history retention";
pub const RETENTION_AMOUNT: &str = "Duration";
pub const RETENTION_UNIT: &str = "Retention unit";
pub const TEST: &str = "Test connection";
pub const SAVE: &str = "Save connection";
pub const CANCEL: &str = "Cancel";
pub const CHECKING: &str = "Checking connection…";
pub const PASSED: &str = "Pre-save verification succeeded. This does not guarantee future delivery.";
pub const FAILED: &str = "Pre-save verification failed. Check the connection details and try again.";
pub const CONNECTION_FAILED: &str = "The chat service could not be reached. Check the connection details and retry.";
pub const CREDENTIALS_UNAVAILABLE: &str =
    "The secure credential store is unavailable. Retry after checking system keychain access.";
pub const INVALID: &str = "Complete the required fields with valid values.";
pub const SAVE_FAILED: &str = "The connection could not be saved.";
pub const SAVE_PARTIAL: &str =
    "The connection may have been saved, but cleanup could not be confirmed. Review connections before retrying.";
pub const EXPECT_CHAT_TRANSPORT_MATCHES_CHAT_CAPABILITY: &str = "chat transport matches chat capability";
pub const EXPECT_CURRENT_PROBE_DRAFT_HAS_AN_OWNER_TOKEN: &str = "current probe draft has an owner token";

pub const UNIT_SECONDS: &str = "Seconds";
pub const UNIT_MINUTES: &str = "Minutes";
pub const UNIT_HOURS: &str = "Hours";
pub const UNIT_DAYS: &str = "Days";
