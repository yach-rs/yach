use std::{collections::VecDeque, fmt::Write, time::Instant};

use corv::{
    AcpAgentMessagePayload, DiscussError, DiscussImageAttachment, DiscussResourceLink, DiscussSessionId,
    DiscussStreamEvent,
};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{DiscussBridge, SessionSnapshot};
use crate::BridgeError;

/// How many recent submission identities a session's queue remembers.
const SUBMISSION_LIMIT: usize = 64;

pub const VOICE_MIME_TYPE: &str = "audio/wav";
pub const VOICE_MAX_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VoiceAttachment {
    pub mime_type: String,
    pub data: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum VoiceAdmissionRefusal {
    Malformed,
    Oversized,
    UnsupportedType,
    NotReady,
    NotAdmitted,
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum VoiceFailure {
    Unsupported,
    Failed,
    TimedOut,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum VoiceOutcome {
    Accepted {
        mime_type: String,
        submission: Option<Uuid>,
    },
    Failed {
        reason: VoiceFailure,
        submission: Option<Uuid>,
    },
}

#[derive(Clone)]
pub enum QueueEvent {
    Changed,
    Started {
        id: u64,
        generation: u64,
        offset: u64,
        at: Instant,
    },
    Finished {
        id: u64,
        generation: u64,
        offset: u64,
        outcome: QueueOutcome,
    },
}

#[derive(Clone)]
pub enum QueueOutcome {
    Accepted {
        text: String,
        raw_text: String,
        images: Vec<DiscussImageAttachment>,
    },
    Failed {
        text: String,
        count: usize,
        entry_ids: Vec<u64>,
        image_count: u64,
    },
    Deferred,
    Voice(VoiceOutcome),
}

#[derive(Clone, Copy)]
struct Boundary {
    generation: u64,
    offset: u64,
    idle_revision: u64,
}

impl Boundary {
    fn at(session: &SessionSnapshot) -> Self {
        Self {
            generation: session.connection_generation,
            offset: session.truncated_events + session.events.len() as u64,
            idle_revision: session.idle_revision,
        }
    }

    fn ended(self, session: &SessionSnapshot) -> bool {
        self.idle_revision != session.idle_revision
            || session
                .events
                .iter()
                .skip(self.offset.saturating_sub(session.truncated_events) as usize)
                .any(|event| {
                    matches!(
                        event.as_ref(),
                        DiscussStreamEvent::AgentMessage {
                            payload: AcpAgentMessagePayload::StopReason { .. },
                            ..
                        }
                    )
                })
    }
}

struct Steer {
    boundary: Boundary,
    request: CancelRequest,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CancelRequest {
    Pending,
    InFlight,
    Acknowledged,
    Failed,
}

pub(super) enum Work {
    Send(Send),
    Cancel { generation: u64 },
}

pub(super) struct Send {
    id: u64,
    boundary: Boundary,
    text: String,
    attachments: Vec<QueuedAttachment>,
    voice: Option<VoiceAttachment>,
    count: usize,
}

/// A queued attachment, independent of the native composer's previews.
#[derive(Clone)]
pub enum QueuedAttachment {
    Image(DiscussImageAttachment),
    Resource(DiscussResourceLink),
}

/// One session's pending sends and the batch currently claimed for delivery.
#[derive(Default)]
pub struct PendingTurnQueue {
    entries: VecDeque<Entry>,
    next_id: u64,
    claimed: Vec<u64>,
    dispatching: bool,
    failed: bool,
    awaiting: Option<Boundary>,
    steer: Option<Steer>,
    cancel_failed: bool,
    dispatch_id: u64,
    /// Submissions already admitted, so a resend after a lost reply is not queued twice.
    submissions: VecDeque<Uuid>,
}

struct Entry {
    id: u64,
    text: String,
    attachments: Vec<QueuedAttachment>,
    image_numbers: Vec<Option<u64>>,
    removed_numbers: Vec<u64>,
    voice: Option<VoiceAttachment>,
    voice_submission: Option<Uuid>,
}

impl Entry {
    fn numbered_text(&self, ordinal: &mut u64) -> String {
        let mapping: Vec<_> = self
            .attachments
            .iter()
            .zip(&self.image_numbers)
            .filter_map(|(attachment, number)| {
                let position = image_ordinal(attachment, ordinal)?;
                number.map(|number| (number, position))
            })
            .collect();
        let mut text = String::with_capacity(self.text.len());
        let mut copied = 0;
        for (start, prefix) in self.text.match_indices("(image ") {
            let suffix = &self.text[start + prefix.len()..];
            let digits = suffix.bytes().take_while(u8::is_ascii_digit).count();
            if !suffix[digits..].starts_with(')') {
                continue;
            }
            let Ok(number) = suffix[..digits].parse::<u64>() else {
                continue;
            };
            let replacement = mapping.iter().find(|(draft, _)| *draft == number);
            if replacement.is_none() && !self.removed_numbers.contains(&number) {
                continue;
            }
            text.push_str(&self.text[copied..start]);
            if let Some((_, position)) = replacement {
                let _ = write!(text, "(image {position})");
            } else {
                text.push_str("(image removed)");
            }
            copied = start + prefix.len() + digits + 1;
        }
        text.push_str(&self.text[copied..]);
        text
    }
}

fn image_ordinal(attachment: &QueuedAttachment, ordinal: &mut u64) -> Option<u64> {
    if matches!(attachment, QueuedAttachment::Image(_)) {
        *ordinal += 1;
        Some(*ordinal)
    } else {
        None
    }
}

impl PendingTurnQueue {
    pub fn cancel_failed(&self) -> bool {
        self.cancel_failed
    }

    pub fn awaiting_turn(&self) -> bool {
        self.awaiting.is_some()
    }

    pub(super) fn has_work(&self) -> bool {
        !self.is_empty() || self.steer.is_some() || self.awaiting.is_some()
    }

    pub(super) fn steer(&mut self, id: Option<u64>, session: &SessionSnapshot) {
        if self.dispatching || self.steer.is_some() || id.is_some_and(|id| !self.claim_one(id)) {
            return;
        }
        if session.turn_active
            || self.awaiting.is_some_and(|boundary| {
                boundary.generation == session.connection_generation && !boundary.ended(session)
            })
        {
            self.steer = Some(Steer {
                boundary: Boundary::at(session),
                request: CancelRequest::Pending,
            });
        }
    }

    pub(super) fn next_work(&mut self, session: &SessionSnapshot, admitted: bool) -> Option<Work> {
        if let Some(steer) = &mut self.steer {
            if steer.boundary.generation != session.connection_generation || session.phase.terminal() {
                // The old turn is gone. Cancelling it never dispatched the queued message.
                self.steer = None;
                self.cancel_failed = false;
                if !self.failed {
                    self.release();
                }
            } else if steer.boundary.ended(session) && !session.turn_active && steer.request != CancelRequest::InFlight
            {
                self.steer = None;
                self.cancel_failed = false;
                self.awaiting = None;
            } else if steer.request == CancelRequest::Pending && admitted {
                steer.request = CancelRequest::InFlight;
                return Some(Work::Cancel {
                    generation: steer.boundary.generation,
                });
            }
        }
        if self.awaiting.is_some_and(|boundary| {
            boundary.generation != session.connection_generation || boundary.ended(session) || session.phase.terminal()
        }) {
            self.awaiting = None;
        }
        if !admitted || session.turn_active || self.awaiting.is_some() || self.steer.is_some() {
            return None;
        }
        let (text, count) = self.begin()?;
        self.dispatch_id = self.dispatch_id.wrapping_add(1);
        Some(Work::Send(Send {
            id: self.dispatch_id,
            boundary: Boundary::at(session),
            text,
            attachments: self.batch_attachments(count),
            voice: self.batch(count).find_map(|entry| entry.voice.clone()),
            count,
        }))
    }

    pub(super) fn cancel_completed(&mut self, generation: u64, result: Result<(), BridgeError>) {
        if let Some(steer) = &mut self.steer
            && steer.boundary.generation == generation
            && steer.request == CancelRequest::InFlight
        {
            self.cancel_failed = result.is_err();
            steer.request = if self.cancel_failed {
                CancelRequest::Failed
            } else {
                CancelRequest::Acknowledged
            };
        }
    }

    pub(super) fn should_cancel(&self, session: &SessionSnapshot, generation: u64) -> bool {
        session.connection_generation == generation
            && self.steer.as_ref().is_some_and(|steer| {
                steer.request == CancelRequest::InFlight
                    && steer.boundary.generation == generation
                    && !steer.boundary.ended(session)
            })
    }
    /// Admits a submission once; `false` means the queue already took it.
    pub(super) fn admit_submission(&mut self, submission: Uuid) -> bool {
        if self.submissions.contains(&submission) {
            return false;
        }
        if self.submissions.len() == SUBMISSION_LIMIT {
            self.submissions.pop_front();
        }
        self.submissions.push_back(submission);
        true
    }

    pub(crate) fn accepted_submissions(&self) -> Vec<Uuid> {
        self.submissions.iter().copied().collect()
    }

    pub(super) fn has_submission(&self, id: Uuid) -> bool {
        self.submissions.contains(&id)
    }

    pub fn enqueue(&mut self, text: String, attachments: Vec<QueuedAttachment>) {
        let mut ordinal = 0;
        let numbers = attachments
            .iter()
            .map(|attachment| image_ordinal(attachment, &mut ordinal))
            .collect();
        self.enqueue_numbered(text, attachments, numbers, Vec::new());
    }

    fn enqueue_numbered(
        &mut self,
        text: String,
        attachments: Vec<QueuedAttachment>,
        image_numbers: Vec<Option<u64>>,
        removed_numbers: Vec<u64>,
    ) {
        assert_eq!(attachments.len(), image_numbers.len());
        self.next_id = self
            .next_id
            .checked_add(1)
            .expect("queue entry identity exhausted");
        self.entries.push_back(Entry {
            id: self.next_id,
            text,
            attachments,
            image_numbers,
            removed_numbers,
            voice: None,
            voice_submission: None,
        });
    }

    pub(super) fn enqueue_voice(&mut self, voice: VoiceAttachment, submission: Option<Uuid>) {
        self.enqueue_numbered(String::new(), Vec::new(), Vec::new(), Vec::new());
        let entry = self.entries.back_mut().expect("entry just inserted");
        entry.voice = Some(voice);
        entry.voice_submission = submission;
    }

    /// Resubmit a restored batch only while its exact claimed identities remain failed.
    pub(super) fn resubmit(
        &mut self,
        text: String,
        attachments: Vec<QueuedAttachment>,
        image_numbers: Vec<Option<u64>>,
        removed_numbers: Vec<u64>,
        failed_ids: Option<&[u64]>,
    ) -> bool {
        assert_eq!(attachments.len(), image_numbers.len());
        if let Some(ids) = failed_ids
            && self.failed
            && !self.dispatching
            && !ids.is_empty()
            && self.claimed == ids
        {
            if attachments.is_empty() && removed_numbers.is_empty() && self.matches_batch(&text, ids.len()) {
                return false;
            }
            let position = self
                .entries
                .iter()
                .position(|entry| ids.contains(&entry.id))
                .unwrap();
            let mut combined = Vec::new();
            self.entries.retain(|entry| {
                if ids.contains(&entry.id) {
                    combined.extend(entry.attachments.iter().cloned());
                    false
                } else {
                    true
                }
            });
            let mut ordinal = 0;
            let mut numbers: Vec<_> = combined
                .iter()
                .map(|attachment| image_ordinal(attachment, &mut ordinal))
                .collect();
            combined.extend(attachments);
            numbers.extend(image_numbers);
            self.enqueue_numbered(text, combined, numbers, removed_numbers);
            let replacement = self.entries.pop_back().unwrap();
            self.claimed = vec![replacement.id];
            self.entries.insert(position, replacement);
            return true;
        }
        self.enqueue_numbered(text, attachments, image_numbers, removed_numbers);
        true
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn dispatching(&self) -> bool {
        self.dispatching
    }

    pub fn failed(&self) -> bool {
        self.failed
    }

    pub fn pending_rows(&self) -> Vec<(u64, String, bool)> {
        self.entries
            .iter()
            .map(|entry| (entry.id, entry.text.clone(), self.claimed.contains(&entry.id)))
            .collect()
    }

    pub fn is_voice(&self, id: u64) -> bool {
        self.entries
            .iter()
            .any(|entry| entry.id == id && entry.voice.is_some())
    }

    pub fn edit(&mut self, id: u64, text: String) -> bool {
        if self.claimed.contains(&id) {
            return false;
        }
        let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == id) else {
            return false;
        };
        if entry.voice.is_some() {
            return false;
        }
        entry.text = text;
        true
    }

    pub fn delete(&mut self, id: u64) -> bool {
        if self.claimed.contains(&id) {
            return false;
        }
        let Some(index) = self.entries.iter().position(|entry| entry.id == id) else {
            return false;
        };
        self.entries.remove(index);
        true
    }

    pub fn begin(&mut self) -> Option<(String, usize)> {
        if self.is_empty() || self.dispatching || self.failed {
            return None;
        }
        self.dispatching = true;
        if self.claimed.is_empty() {
            if self
                .entries
                .front()
                .is_some_and(|entry| entry.voice.is_some())
            {
                self.claimed
                    .push(self.entries.front().expect("nonempty queue").id);
            } else {
                self.claimed = self
                    .entries
                    .iter()
                    .take_while(|entry| entry.voice.is_none())
                    .map(|entry| entry.id)
                    .collect();
            }
        }
        let count = self.claimed.len();
        Some((self.batch_text(count), count))
    }

    pub fn batch_text(&self, count: usize) -> String {
        let mut ordinal = 0;
        self.batch(count)
            .map(|entry| entry.numbered_text(&mut ordinal))
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    pub fn matches_batch(&self, text: &str, count: usize) -> bool {
        self.batch_text(count) == text
    }

    pub fn batch_attachments(&self, count: usize) -> Vec<QueuedAttachment> {
        self.batch(count)
            .flat_map(|entry| entry.attachments.iter().cloned())
            .collect()
    }

    fn batch(&self, count: usize) -> impl Iterator<Item = &Entry> {
        self.entries
            .iter()
            .filter(|entry| self.claimed.is_empty() || self.claimed.contains(&entry.id))
            .take(count)
    }

    pub fn bind_restored_attachments(&mut self, count: usize, attachments: impl IntoIterator<Item = QueuedAttachment>) {
        if let Some(entry) = self
            .entries
            .iter_mut()
            .filter(|entry| self.claimed.contains(&entry.id))
            .take(count)
            .last()
        {
            let attachments: Vec<_> = attachments.into_iter().collect();
            entry
                .image_numbers
                .extend(std::iter::repeat_n(None, attachments.len()));
            entry.attachments.extend(attachments);
        }
    }

    pub fn finish(&mut self) {
        self.entries
            .retain(|entry| !self.claimed.contains(&entry.id));
        self.defer_for_busy_turn();
    }

    fn accepted(
        &mut self,
        boundary: Boundary,
        text: String,
        raw_text: String,
        images: Vec<DiscussImageAttachment>,
    ) -> QueueOutcome {
        self.finish();
        self.awaiting = Some(boundary);
        QueueOutcome::Accepted { text, raw_text, images }
    }

    fn voice_failed(&mut self, reason: VoiceFailure) -> QueueOutcome {
        let submission = self.batch(1).find_map(|entry| entry.voice_submission);
        self.finish();
        QueueOutcome::Voice(VoiceOutcome::Failed { reason, submission })
    }

    pub fn mark_failed(&mut self) {
        self.dispatching = false;
        self.failed = true;
    }

    pub fn defer_for_busy_turn(&mut self) {
        self.release();
        self.failed = false;
    }

    pub fn retry(&mut self) {
        self.failed = false;
        self.cancel_failed = false;
        if let Some(steer) = &mut self.steer
            && steer.request == CancelRequest::Failed
        {
            steer.request = CancelRequest::Pending;
        }
    }

    pub fn claim_one(&mut self, id: u64) -> bool {
        if self.dispatching
            || self.failed
            || !self.claimed.is_empty()
            || !self.entries.iter().any(|entry| entry.id == id)
        {
            return false;
        }
        self.claimed.push(id);
        true
    }

    pub fn release(&mut self) {
        self.claimed.clear();
        self.dispatching = false;
    }
}

fn is_busy_rejection(error: &BridgeError) -> bool {
    matches!(error, BridgeError::Discuss(DiscussError::Validation { message })
        if message == "user turn received while the prior turn is active")
}

fn is_audio_refusal(error: &BridgeError) -> bool {
    matches!(error, BridgeError::Discuss(DiscussError::AudioUnavailable { .. }))
}

impl Send {
    pub(super) async fn deliver(self, bridge: &DiscussBridge, session: DiscussSessionId) {
        let Self {
            id,
            boundary,
            text,
            attachments,
            voice,
            count,
        } = self;
        let raw_text = text;
        let Boundary { generation, offset, .. } = boundary;
        let (mut images, mut links) = (Vec::new(), Vec::new());
        for attachment in attachments {
            match attachment {
                QueuedAttachment::Image(image) => images.push(image),
                QueuedAttachment::Resource(link) => links.push(link),
            }
        }
        let text = dispatch_text(&raw_text, images.len());
        bridge.publish_queue_event(
            session,
            QueueEvent::Started {
                id,
                generation,
                offset,
                at: Instant::now(),
            },
        );
        let result = bridge
            .send_admitted_turn(
                session,
                text.clone(),
                images.clone(),
                links,
                voice.clone().into_iter().collect(),
                generation,
            )
            .await;
        if matches!(result, Ok(Some(()))) {
            let image_types: Vec<_> = images.iter().map(|image| image.mime_type.clone()).collect();
            let audio_types: Vec<_> = voice.iter().map(|audio| audio.mime_type.clone()).collect();
            let _ = bridge.update(|state| {
                state.accepted_turn(session, generation, &text, &image_types, &audio_types);
            });
        }
        let outcome = bridge.with_turn_queue(session, |queue| match (result, voice) {
            (Ok(Some(())), Some(voice)) => {
                let submission = queue.batch(1).find_map(|entry| entry.voice_submission);
                queue.finish();
                queue.awaiting = Some(boundary);
                QueueOutcome::Voice(VoiceOutcome::Accepted {
                    mime_type: voice.mime_type,
                    submission,
                })
            }
            (Ok(Some(())), None) => queue.accepted(boundary, text, raw_text, images),
            (Ok(None), _) => {
                queue.defer_for_busy_turn();
                QueueOutcome::Deferred
            }
            (Err(error), _) if is_busy_rejection(&error) => {
                queue.defer_for_busy_turn();
                queue.awaiting = Some(boundary);
                QueueOutcome::Deferred
            }
            (Err(error), Some(_)) if is_audio_refusal(&error) => queue.voice_failed(VoiceFailure::Unsupported),
            (Err(error), Some(_)) => queue.voice_failed(if matches!(error, BridgeError::Timeout(_)) {
                VoiceFailure::TimedOut
            } else {
                VoiceFailure::Failed
            }),
            (Err(_), None) => {
                queue.mark_failed();
                QueueOutcome::Failed {
                    text: raw_text,
                    count,
                    entry_ids: queue.claimed.clone(),
                    image_count: images.len() as u64,
                }
            }
        });
        bridge.publish_queue_event(
            session,
            QueueEvent::Finished {
                id,
                generation,
                offset,
                outcome,
            },
        );
    }
}

/// Compose the machine-readable image map only over the final claimed batch.
fn dispatch_text(raw: &str, image_count: usize) -> String {
    if image_count == 0 {
        return raw.to_owned();
    }
    let mut text = raw.to_owned();
    if !text.is_empty() {
        text.push_str("\n\n");
    }
    text.push_str("Attached images, in order: ");
    for number in 1..=image_count {
        if number > 1 {
            text.push_str("; ");
        }
        let _ = write!(text, "{number}) image {number}");
    }
    text.push('.');
    text
}

#[cfg(test)]
mod tests {
    use super::{
        Boundary, PendingTurnQueue, QueueOutcome, QueuedAttachment, VoiceAttachment, VoiceFailure, VoiceOutcome,
        dispatch_text, is_audio_refusal,
    };
    use corv::DiscussImageAttachment;

    #[test]
    fn audio_refusal_matches_the_typed_error_only() {
        let session = corv::DiscussSessionId::new();
        let refusal = crate::BridgeError::Discuss(corv::DiscussError::AudioUnavailable {
            discuss_session_id: session,
        });
        assert!(
            matches!(refusal, crate::BridgeError::Discuss(corv::DiscussError::AudioUnavailable { discuss_session_id }) if discuss_session_id == session)
        );
        assert!(is_audio_refusal(&refusal));
        let validation = crate::BridgeError::Discuss(corv::DiscussError::Validation {
            message: "Audio input isn't available for this session's agent.".into(),
        });
        assert!(!is_audio_refusal(&validation));
    }

    fn image() -> QueuedAttachment {
        QueuedAttachment::Image(DiscussImageAttachment {
            mime_type: "image/png".into(),
            data: "eA==".into(),
        })
    }

    fn voice() -> VoiceAttachment {
        VoiceAttachment {
            mime_type: "audio/wav".into(),
            data: "eA==".into(),
        }
    }

    #[test]
    fn voice_separates_draft_batches_and_cannot_be_edited() {
        let mut queue = PendingTurnQueue::default();
        queue.enqueue("one".into(), vec![]);
        queue.enqueue("two".into(), vec![]);
        queue.enqueue_voice(voice(), None);
        queue.enqueue("three".into(), vec![]);
        queue.enqueue("four".into(), vec![]);
        assert!(queue.is_voice(3));
        assert!(!queue.edit(3, "changed".into()));
        assert_eq!(queue.begin(), Some(("one\n\ntwo".into(), 2)));
        queue.finish();
        assert_eq!(queue.begin(), Some((String::new(), 1)));
        assert!(queue.batch_attachments(1).is_empty());
        assert_eq!(dispatch_text(&queue.batch_text(1), 0), "");
        queue.finish();
        assert_eq!(queue.begin(), Some(("three\n\nfour".into(), 2)));
    }

    #[test]
    fn voice_failures_remove_the_entry_and_carry_only_metadata() {
        for reason in [VoiceFailure::Failed, VoiceFailure::TimedOut, VoiceFailure::Unsupported] {
            let mut queue = PendingTurnQueue::default();
            queue.enqueue_voice(voice(), None);
            queue.begin().unwrap();
            let outcome = queue.voice_failed(reason);
            assert!(queue.is_empty());
            assert!(!queue.failed());
            assert!(
                matches!(outcome, QueueOutcome::Voice(VoiceOutcome::Failed { reason: actual, submission: None }) if actual == reason)
            );
            let serialized = serde_json::to_string(&VoiceOutcome::Failed {
                reason,
                submission: None,
            })
            .unwrap();
            assert!(!serialized.contains("eA=="));
        }
    }

    #[test]
    fn voice_failure_preserves_submission_identity() {
        let submission = uuid::Uuid::new_v4();
        let mut queue = PendingTurnQueue::default();
        queue.enqueue_voice(voice(), Some(submission));
        queue.begin().unwrap();
        assert!(matches!(queue.voice_failed(VoiceFailure::Failed),
            QueueOutcome::Voice(VoiceOutcome::Failed { submission: Some(id), .. }) if id == submission));
    }

    #[test]
    fn voice_can_be_deleted_or_selected_for_send_now() {
        let mut queue = PendingTurnQueue::default();
        queue.enqueue_voice(voice(), None);
        assert!(queue.delete(1));
        queue.enqueue("draft".into(), vec![]);
        queue.enqueue_voice(voice(), None);
        assert!(queue.claim_one(3));
        assert_eq!(queue.begin(), Some((String::new(), 1)));
        assert!(!queue.delete(3));
    }

    #[test]
    fn deferred_voice_remains_queued_and_submission_is_remembered() {
        let mut queue = PendingTurnQueue::default();
        let submission = uuid::Uuid::new_v4();
        assert!(queue.admit_submission(submission));
        assert!(!queue.admit_submission(submission));
        queue.enqueue_voice(voice(), None);
        queue.begin().unwrap();
        queue.defer_for_busy_turn();
        assert!(queue.is_voice(1));
        assert!(!queue.failed());
        assert_eq!(queue.begin(), Some((String::new(), 1)));
    }

    #[test]
    fn coalesced_drafts_map_their_local_markers_to_the_sent_image_order() {
        let mut queue = PendingTurnQueue::default();
        queue.enqueue_numbered(
            "removed (image 1), kept (image 2)".into(),
            vec![image()],
            vec![Some(2)],
            vec![1],
        );
        queue.enqueue("phone (image 1)".into(), vec![image()]);
        queue.enqueue_numbered("desktop (image 1)".into(), vec![image()], vec![Some(1)], vec![]);
        let (text, _) = queue.begin().unwrap();
        assert_eq!(
            text,
            "removed (image removed), kept (image 1)\n\nphone (image 2)\n\ndesktop (image 3)"
        );
        queue.finish();
        queue.enqueue("next (image 1)".into(), vec![image()]);
        assert_eq!(queue.begin().unwrap().0, "next (image 1)");
    }

    #[test]
    fn manifest_lists_only_attached_images_in_turn_order() {
        assert_eq!(dispatch_text("raw", 0), "raw");
        assert_eq!(
            dispatch_text("raw", 2),
            "raw\n\nAttached images, in order: 1) image 1; 2) image 2."
        );
    }

    #[test]
    fn accepted_outcome_retains_dispatched_and_raw_text() {
        let mut queue = PendingTurnQueue::default();
        queue.enqueue_numbered("look (image 2)".into(), vec![image()], vec![Some(2)], vec![]);
        let (raw, count) = queue.begin().unwrap();
        let attachments = queue.batch_attachments(count);
        let dispatched = dispatch_text(&raw, 1);
        let images = attachments
            .into_iter()
            .filter_map(|attachment| match attachment {
                QueuedAttachment::Image(image) => Some(image),
                QueuedAttachment::Resource(_) => None,
            })
            .collect();
        let outcome = queue.accepted(
            Boundary {
                generation: 1,
                offset: 0,
                idle_revision: 0,
            },
            dispatched,
            raw,
            images,
        );
        let QueueOutcome::Accepted { text, raw_text, images } = outcome else {
            panic!("expected accepted outcome");
        };
        assert_eq!(text, "look (image 1)\n\nAttached images, in order: 1) image 1.");
        assert_eq!(raw_text, "look (image 1)");
        assert_eq!(images.len(), 1);
        assert!(queue.is_empty());
        assert!(queue.awaiting_turn());
    }

    #[test]
    fn send_now_claim_uses_only_the_selected_entry() {
        let mut queue = PendingTurnQueue::default();
        queue.enqueue_numbered("first".into(), vec![image()], vec![Some(1)], vec![]);
        queue.enqueue_numbered("second".into(), vec![image()], vec![Some(2)], vec![]);
        assert!(queue.claim_one(2));
        let (raw, count) = queue.begin().unwrap();
        assert_eq!(queue.batch_attachments(count).len(), 1);
        assert_eq!(raw, "second");
        assert_eq!(
            dispatch_text(&raw, 1),
            "second\n\nAttached images, in order: 1) image 1."
        );
        assert_eq!(queue.pending_rows()[1].1, "second");
    }

    #[test]
    fn exact_and_edited_restores_keep_one_claimed_batch() {
        let mut queue = PendingTurnQueue::default();
        queue.enqueue_numbered("one (image 3)".into(), vec![image()], vec![Some(3)], vec![]);
        queue.enqueue("two (image 1)".into(), vec![image()]);
        let (raw, _) = queue.begin().unwrap();
        queue.mark_failed();
        assert!(!queue.resubmit(raw, vec![], vec![], vec![], Some(&[1, 2])));
        assert_eq!(queue.batch_attachments(2).len(), 2);
        let edited = "edited (image 1), (image 2), (image 3)";
        assert!(queue.resubmit(edited.into(), vec![image()], vec![Some(3)], vec![], Some(&[1, 2])));
        assert_eq!(queue.pending_rows().len(), 1);
        assert_eq!(queue.batch_text(1), edited);
        assert_eq!(queue.batch_attachments(1).len(), 3);
        assert_eq!(queue.claimed, vec![3]);
        assert!(queue.resubmit("stale".into(), vec![], vec![], vec![], Some(&[1, 2])));
        assert_eq!(queue.pending_rows().len(), 2);
        assert_eq!(queue.batch_text(1), edited);
    }
}
