mod manager;
mod queue;
mod speech_text;
mod state;

pub use manager::DiscussBridge;
pub use queue::{
    PendingTurnQueue, QueueEvent, QueueOutcome, QueuedAttachment, VOICE_MAX_BYTES, VOICE_MIME_TYPE,
    VoiceAdmissionRefusal, VoiceAttachment, VoiceFailure, VoiceOutcome,
};
pub use speech_text::utterances;
pub use state::{
    ConnectionRecord, SessionIssue, SessionPhase, SessionRevision, SessionSnapshot, SnapshotRef, is_accepted_turn,
};

/// Parses the cross-session prefix for display, never for authentication.
pub fn split_session_message(text: &str) -> Option<(&str, Option<&str>, &str)> {
    let (header, body) = text.strip_prefix("[Message from ")?.split_once('\n')?;
    let (agent, source) = header.strip_suffix(']')?.split_once(" · ")?;
    if agent.trim().is_empty() {
        return None;
    }
    let ticket = if source == "project Sonya" {
        None
    } else {
        Some(source.strip_prefix("ticket \"")?.strip_suffix('"')?)
    };
    Some((agent, ticket, body))
}

#[cfg(test)]
mod tests;
