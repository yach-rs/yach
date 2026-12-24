//! Application-authored text for messaging account settings.

pub const EMAIL: &str = "Email";
pub const CHAT: &str = "Chat";
pub const WEBHOOKS: &str = "Webhooks";
pub const WEBHOOK_LOADING: &str = "Loading webhook sources…";
pub const WEBHOOK_LOAD_FAILED: &str = "Webhook sources could not be loaded.";
pub const WEBHOOK_EMPTY: &str = "No webhook sources yet.";
pub const WEBHOOK_GITHUB: &str = "GitHub";
pub const WEBHOOK_AVAILABLE: &str = "Available";
pub const WEBHOOK_UNAVAILABLE: &str = "Unavailable";
pub const WEBHOOK_ENDPOINT: &str = "Listener endpoint";
pub const WEBHOOK_NOT_RUNNING: &str = "Listener not running";
pub const WEBHOOK_CALLBACK: &str = "Callback path";
pub const WEBHOOK_CONFIGURED_UNAVAILABLE: &str = "Listener unavailable";
pub const WEBHOOK_ADD: &str = "Add webhook source";
pub const WEBHOOK_EDIT: &str = "Edit";
pub const WEBHOOK_NAME: &str = "Display name";
pub const WEBHOOK_PROVIDER: &str = "Provider";
pub const WEBHOOK_REPOSITORY: &str = "Repository identity";
pub const WEBHOOK_EVENT: &str = "Event filter";
pub const WEBHOOK_PULL_REQUEST: &str = "Pull request opened";
pub const WEBHOOK_SECRET: &str = "Webhook secret";
pub const WEBHOOK_SECRET_UNCHANGED: &str = "Leave empty to keep the current secret.";
pub const WEBHOOK_ENABLED: &str = "Enabled";
pub const WEBHOOK_ENABLE: &str = "Enable";
pub const WEBHOOK_DISABLE: &str = "Disable";
pub const WEBHOOK_DELETE: &str = "Delete";
pub const WEBHOOK_DELETE_TITLE: &str = "Delete webhook source?";
pub const WEBHOOK_DELETE_DESCRIPTION: &str = "This removes the source and its stored secret.";
pub const WEBHOOK_CANCEL: &str = "Cancel";
pub const WEBHOOK_SAVE: &str = "Save";
pub const WEBHOOK_CLEAR: &str = "Clear endpoint";
pub const WEBHOOK_EDIT_ENDPOINT: &str = "Edit endpoint";
pub const WEBHOOK_INVALID: &str = "Enter a display name, repository identity, and a secret for a new source.";
pub const WEBHOOK_OPERATION_FAILED: &str = "The webhook operation could not be completed.";
pub const WEBHOOK_ENDPOINT_FAILED: &str = "The listener endpoint could not be saved or bound.";
pub const WEBHOOK_JSON: &str = "Set the provider's webhook content type to application/json.";
pub const WEBHOOK_LISTENER_CONFIGURED: &str = "Listener configured";
pub fn webhook_count(count: usize) -> String {
    if count == 1 {
        "1 webhook source".to_owned()
    } else {
        format!("{count} webhook sources")
    }
}
pub fn webhook_group_accessibility(count: usize, open: bool) -> String {
    let state = if open { EXPANDED } else { COLLAPSED };
    format!("{WEBHOOKS}, {}. {state}", webhook_count(count))
}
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
