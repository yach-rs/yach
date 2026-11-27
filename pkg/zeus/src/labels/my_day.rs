use chrono::{DateTime, Local, TimeZone as _};

pub(crate) const TITLE: &str = "My Day";
pub(crate) const TOGGLE: &str = "Toggle My Day";
pub(crate) const SHORTCUT_HINT: &str = "⌘J";
pub(crate) const CLOSE: &str = "Close My Day";
pub(crate) const NO_BRIEFING: &str = "No briefing yet";
pub(crate) const LOADING: &str = "Loading My Day…";
pub(crate) const ACTION_DONE: &str = "Done";
pub(crate) const WAITING: &str = "Waiting on you";
pub(crate) const MOVED: &str = "What moved across all projects";
pub(crate) const HANDLED: &str = "What I handled";
pub(crate) const APPROVE: &str = "Approve";
pub(crate) const LOOK_INTO_IT: &str = "Look into it";
pub(crate) const SONYA_NAME: &str = "Sonya";
pub(crate) const SONYA_AVATAR: &str = "S";
pub(crate) const STALE_ROW: &str = "This work changed since Sonya wrote this. Nothing was approved.";
pub(crate) const APPROVE_FAILED: &str = "This work could not be approved. Nothing was approved.";
pub(crate) const TICKET_UNAVAILABLE: &str = "This ticket is unavailable.";
pub(crate) const PROJECT_UNAVAILABLE: &str = "This project is unavailable.";
pub(crate) const BRIEFING_READ_FAILED: &str = "My Day briefing could not be loaded.";
pub(crate) const RETRY: &str = "Retry";

pub(crate) const BRIEFING_TAB: &str = "Briefing";
pub(crate) const STICKY_NOTES_TAB: &str = "Sticky notes";
pub(crate) const ADD_NOTE: &str = "Add note";
pub(crate) const SAVE_NOTE: &str = "Save";
pub(crate) const CANCEL_NOTE: &str = "Cancel";
pub(crate) const EDIT_NOTE: &str = "Edit";
pub(crate) const DELETE_NOTE: &str = "Delete";
pub(crate) const DELETE_NOTE_CONFIRMATION: &str = "Delete this note?";
pub(crate) const CONFIRM_DELETE_NOTE: &str = "Delete";
pub(crate) const CANCEL_DELETE_NOTE: &str = "Cancel";
pub(crate) const SHOW_MORE: &str = "Show more";
pub(crate) const SHOW_LESS: &str = "Show less";
pub(crate) const NOTES_EMPTY: &str = "No notes yet.";
pub(crate) const NOTES_READ_FAILED: &str = "Sticky notes could not be loaded.";
pub(crate) const NOTE_SAVE_FAILED: &str = "This note could not be saved. Your text is still here.";
pub(crate) const NOTE_DELETE_FAILED: &str = "This note could not be deleted.";
pub(crate) const NOTE_NOT_FOUND: &str = "This note no longer exists.";

pub(crate) const REPLY_PLACEHOLDER: &str = "Reply to Sonya…";
pub(crate) const REPLY_CAPTION: &str = "Your Yach session with Sonya";
pub(crate) const SEND_ACCESSIBLE_NAME: &str = "Send reply to Sonya";
pub(crate) const ATTACHING: &str = "Attaching to Sonya…";
pub(crate) const HARNESS_READ_ONLY: &str = "This session is being driven from your harness.";
pub(crate) const TURN_RUNNING: &str = "Sonya is responding…";
pub(crate) const SEND_FAILED: &str = "Your reply could not be sent. Your text is still here.";
pub(crate) const ATTACH_FAILED: &str = "Sonya's session could not be attached.";
pub(crate) const NO_PROVIDER: &str = "No provider is available for Sonya's session.";

/// Today's date in the machine's local timezone, for the overlay header.
pub(crate) fn today_date() -> String {
    Local::now().format("%B %-d, %Y").to_string()
}

/// Local clock time for the briefing's saved timestamp, with the date when it is not today.
pub(crate) fn saved_at_time(saved_at_secs: i64) -> String {
    let Some(at) = Local.timestamp_opt(saved_at_secs, 0).single() else {
        return String::new();
    };
    let now: DateTime<Local> = Local::now();
    if at.date_naive() == now.date_naive() {
        at.format("%-I:%M %p").to_string()
    } else {
        at.format("%b %-d, %-I:%M %p").to_string()
    }
}
