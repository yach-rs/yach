//! Application-authored text for messaging account settings.

pub const EMAIL: &str = "Email";
pub const CHAT: &str = "Chat";
pub const PUBLISHING_CREDENTIALS: &str = "Publishing credentials";
pub const PROVIDER_EMAIL: &str = "Email";
pub const PROVIDER_SLACK: &str = "Slack";
pub const PROVIDER_TELEGRAM: &str = "Telegram";
pub const LOADING: &str = "Loading connections…";
pub const LOAD_FAILED: &str = "Connections could not be loaded.";
pub const RETRY: &str = "Retry";
pub const OPTIONAL_INTRO: &str = "Connections are optional. Add one when you are ready.";
pub const ATTENTION_NONE: &str = "No connection issues";
pub const EMAIL_EMPTY: &str = "No email connections yet.";
pub const CHAT_EMPTY: &str = "No chat connections yet.";
pub const ADD_EMAIL_CONNECTION: &str = "Add email connection";
pub const ADD_CHAT_CONNECTION: &str = "Add chat connection";
pub const EXPANDED: &str = "Expanded";
pub const COLLAPSED: &str = "Collapsed";
pub const TRANSPORT_CONFIGURED: &str = "Transport configured";
pub const TRANSPORT_SLACK: &str = "Slack Socket Mode";
pub const TRANSPORT_TELEGRAM: &str = "Telegram Bot API";
pub const INBOUND_ENABLED: &str = "Listening enabled";
pub const INBOUND_DISABLED: &str = "Listening disabled";
pub const CREDENTIAL_MISSING: &str = "Credential needs to be supplied again.";
pub const CREDENTIAL_INVALID: &str = "Stored credential could not be read.";
pub const CREDENTIAL_REJECTED: &str = "Messaging service rejected this credential.";
pub const CREDENTIALS_UNAVAILABLE: &str = "Credential restoration is unavailable.";
pub const RETENTION_EMAIL_LONG_TERM: &str = "About 1,000 years";
pub const RETENTION_CHAT_DEFAULT: &str = "1 day";
pub fn connection_count(count: usize) -> String {
    if count == 1 {
        "1 connection".to_owned()
    } else {
        format!("{count} connections")
    }
}

pub fn group_accessibility_label(title: &str, count: usize, attention: &str, open: bool) -> String {
    let state = if open { EXPANDED } else { COLLAPSED };
    format!("{title}, {}, {attention}. {state}", connection_count(count))
}

pub fn attention(count: usize) -> String {
    if count == 1 {
        "1 connection needs attention".to_owned()
    } else {
        format!("{count} connections need attention")
    }
}

pub fn retention(seconds: u64) -> String {
    if seconds == 31_557_600_000 {
        RETENTION_EMAIL_LONG_TERM.to_owned()
    } else if seconds == 86_400 {
        RETENTION_CHAT_DEFAULT.to_owned()
    } else {
        format!("{seconds} seconds retained")
    }
}
