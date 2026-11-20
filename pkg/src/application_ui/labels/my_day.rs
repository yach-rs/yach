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

pub(crate) const REPLY_PLACEHOLDER: &str = "Reply to Sonya…";
pub(crate) const REPLY_CAPTION: &str = "Your Yach session with Sonya";
pub(crate) const SEND_ACCESSIBLE_NAME: &str = "Send reply to Sonya";
pub(crate) const ATTACHING: &str = "Attaching to Sonya…";
pub(crate) const HARNESS_READ_ONLY: &str = "This session is being driven from your harness.";
pub(crate) const TURN_RUNNING: &str = "Sonya is responding…";
pub(crate) const SEND_FAILED: &str = "Your reply could not be sent. Your text is still here.";
pub(crate) const ATTACH_FAILED: &str = "Sonya's session could not be attached.";
pub(crate) const NO_PROVIDER: &str = "No provider is available for Sonya's session.";

/// Stable identity used as the system task's display name; never derive behavior from translated text.
pub(crate) const MY_DAY_TASK_NAME: &str = "My Day briefing";
/// Stable singleton/deduplication key for the machine-local briefing task; not translatable.
pub(crate) const MY_DAY_TASK_PURPOSE: &str = "my_day_briefing";
pub(crate) const LOCAL_SCHEDULE_TIME_UNAVAILABLE: &str = "09:00 is a valid local time";
pub(crate) const AGENT_NODE_KIND_INVALID: &str = "AgentNode is a valid node kind";
pub(crate) const AGENT_CONFIGURATION_SERIALIZATION_FAILED: &str = "agent configuration serializes";

/// Agent-facing instruction for producing and saving the cross-project briefing.
pub(crate) const SEED_BRIEFING_PROMPT: &str = "You are Sonya, the chief of staff. Write today's briefing across ALL projects by reading your real project, ticket, and gate data with the Yach tools. Ground every statement in what you read; never invent ids or references, and omit anything you cannot ground. Then call the saveDayBriefing tool exactly once with these camelCase fields: greeting (1–2000 characters); waiting (at most 20 rows), each with summary (at most 400 characters), projectId, ticketId, stageNumber (at least 1), the stage's CURRENT executionId, and action set to approve for finished work awaiting the user's sign-off or lookInto for work needing the user's judgment; waitingNote, required and non-empty in your own words when waiting is empty, otherwise it may be empty; moved (at most 40 items), each with projectId and a summary of what moved across projects; and handled (1–4000 characters) written in your first person. Read before reporting; omit ungrounded references. Save the briefing only once.";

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
