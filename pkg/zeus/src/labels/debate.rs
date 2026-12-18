//! Debate setup and shared room display text.

pub(crate) const LOOP_IN: &str = "Loop in…";
pub(crate) const LOOP_IN_TITLE: &str = "Loop in";
pub(crate) const CHAT: &str = "Chat";
pub(crate) const DEBATE: &str = "Debate";
pub(crate) const PARTICIPANTS: &str = "Participants";
pub(crate) const QUESTION_AND_RULES: &str = "Question and rules";
pub(crate) const THIS_CHAT: &str = "this chat";
pub(crate) const PARTICIPANT_SEARCH: &str = "Loop in a ticket or Sonya…";
pub(crate) const PICKER_KEYS: &str = "↑↓ move · Enter add · Esc close";
pub(crate) const ROLE: &str = "Role";
pub(crate) const REMOVE_PARTICIPANT: &str = "Remove participant";
pub(crate) const QUESTION: &str = "Question";
pub(crate) const AGREEMENT: &str = "Agreement";
pub(crate) const DISAGREEMENT: &str = "Disagreement";
pub(crate) const ALL_RULES: &str = "All rules";
pub(crate) const ANY_RULE: &str = "Any rule";
pub(crate) const ADD_RULE: &str = "+ Add rule";
pub(crate) const SAME_AS_AGREEMENT: &str = "Same as agreement";
pub(crate) const LIMITS: &str = "Limits";
pub(crate) const MIC_TIME: &str = "Mic time";
pub(crate) const LIVE_PROPOSALS: &str = "Live proposals";
pub(crate) const TURNS_BEFORE_PROPOSALS: &str = "Turns before proposals";
pub(crate) const YOU: &str = "You";
pub(crate) const COUNT_MY_VOTE: &str = "Count my vote";
pub(crate) const BACK: &str = "Back";
pub(crate) const CANCEL: &str = "Cancel";
pub(crate) const NEXT: &str = "Next";
pub(crate) const START: &str = "Start";
pub(crate) const LIVE: &str = "Live";
pub(crate) const PAUSED: &str = "Paused";
pub(crate) const AGREED: &str = "Agreed";
pub(crate) const NO_CONSENSUS: &str = "No consensus";
pub(crate) const CANCELLED: &str = "Cancelled";
pub(crate) const FAILED: &str = "Failed";
pub(crate) const PAUSE: &str = "Pause";
pub(crate) const RESUME: &str = "Resume";
pub(crate) const END: &str = "End";
pub(crate) const ROOM: &str = "Room";
pub(crate) const MORE: &str = "More room actions";
pub(crate) const MIC: &str = "Mic";
pub(crate) const MIC_CLOSED: &str = "Closed";
pub(crate) const QUEUE: &str = "Queue";
pub(crate) const NO_ONE_QUEUED: &str = "No one queued";
pub(crate) const GRANT_MIC: &str = "Grant mic";
pub(crate) const MUTE: &str = "Mute";
pub(crate) const UNMUTE: &str = "Unmute";
pub(crate) const MUTED: &str = "Muted";
pub(crate) const PROPOSALS: &str = "Proposals";
pub(crate) const QUORUM: &str = "Quorum";
pub(crate) const COMMENT: &str = "Comment to the room…";
pub(crate) const SEND: &str = "Send";
pub(crate) const VIEW: &str = "View";
pub(crate) const ANSWER: &str = "Answer";
pub(crate) const ARGUMENT: &str = "Argument";
pub(crate) const POSITIONS: &str = "Positions";
pub(crate) const AGREE: &str = "Agree";
pub(crate) const DISAGREE: &str = "Disagree";
pub(crate) const UNDECIDED: &str = "Undecided";
pub(crate) const INACTIVE: &str = "Inactive";
pub(crate) const ACCEPTED: &str = "Accepted";
pub(crate) const AGREED_ANSWER: &str = "AGREED ANSWER";
pub(crate) const BACKED_BY: &str = "Backed by";
pub(crate) const VIEW_PROPOSAL: &str = "View proposal";
pub(crate) const ARCHIVE: &str = "Archive";
pub(crate) const DELETE: &str = "Delete";
pub(crate) const DELETE_UNAVAILABLE: &str = "Delete is unavailable until the room's evidence is stored.";
pub(crate) const ARCHIVE_CONFIRM_TITLE: &str = "Archive this debate?";
pub(crate) const ARCHIVE_CONFIRM_DESCRIPTION: &str = "This removes the finished debate from the conversation list.";
pub(crate) const DELETE_CONFIRM_TITLE: &str = "Delete this debate?";
pub(crate) const DELETE_CONFIRM_DESCRIPTION: &str = "This permanently deletes the finished debate.";
pub(crate) const END_CONFIRM_TITLE: &str = "End this debate?";
pub(crate) const END_CONFIRM_DESCRIPTION: &str = "The debate will end without consensus.";
pub(crate) const END_REASON: &str = "Ended by the user before agreement.";
pub(crate) const SESSION_ALREADY_ACTIVE: &str = "This session is already in an active debate.";
pub(crate) const PARTICIPANT_REFUSED: &str = "This participant could not join the debate.";
pub(crate) const RECONNECT_FAILED: &str = "This session could not reconnect.";
pub(crate) const CONCLUDED_SESSION: &str = "This phase session has concluded and cannot reconnect.";
pub(crate) const ORIGIN_NOT_ELIGIBLE: &str = "This chat is not an eligible debate participant.";
pub(crate) const START_FAILED: &str = "The debate could not be started.";
pub(crate) const ROOM_LOAD_FAILED: &str = "The debate could not be loaded.";
pub(crate) const ACTION_FAILED: &str = "The debate action could not be completed.";
pub(crate) const ENDED_BY_YOU: &str = "Ended by you";
pub(crate) const ENDED_BY_TIMEOUT: &str = "Ended by Flow timeout";

pub(crate) fn positions(agree: usize, disagree: usize, undecided: usize) -> String {
    format!("{agree} agree · {disagree} disagree · {undecided} undecided")
}

pub(crate) fn participant(name: &str, roles: &[String]) -> String {
    if roles.is_empty() {
        name.to_owned()
    } else {
        format!("{name} · {}", roles.join(", "))
    }
}

pub(crate) fn timestamp(at_ms: i64) -> String {
    super::chat::session_relative_time(at_ms)
}

pub(crate) fn proposal_announced(number: usize) -> String {
    format!("Proposal {number}")
}

pub(crate) fn holds_mic(name: &str) -> String {
    format!("{name} has the mic")
}

pub(crate) fn rule(count: usize, role: &str) -> String {
    format!("{count} of {role}")
}

pub(crate) fn proposal_number(number: usize) -> String {
    format!("PROPOSAL {number}")
}

pub(crate) fn proposal_count(count: usize, maximum: usize) -> String {
    format!("{count} of {maximum}")
}

pub(crate) fn your_vote(role: &str) -> String {
    format!("Your vote · {role}")
}
