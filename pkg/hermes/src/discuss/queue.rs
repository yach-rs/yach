use std::{collections::VecDeque, fmt::Write, time::Instant};

use corv::{
    AcpAgentMessagePayload, DiscussError, DiscussImageAttachment, DiscussResourceLink, DiscussSessionId,
    DiscussStreamEvent,
};

use uuid::Uuid;

use super::{DiscussBridge, SessionSnapshot};
use crate::BridgeError;

/// How many recent submission identities a session's queue remembers.
const SUBMISSION_LIMIT: usize = 64;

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
                self.steer = None;
                self.release();
                self.mark_failed();
                self.cancel_failed = true;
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
        });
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

    pub fn edit(&mut self, id: u64, text: String) -> bool {
        if self.claimed.contains(&id) {
            return false;
        }
        let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == id) else {
            return false;
        };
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
            self.claimed = self.entries.iter().map(|entry| entry.id).collect();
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

impl Send {
    pub(super) async fn deliver(self, bridge: &DiscussBridge, session: DiscussSessionId) {
        let Self {
            id,
            boundary,
            text,
            attachments,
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
            .send_admitted_turn(session, text.clone(), images.clone(), links, generation)
            .await;
        if matches!(result, Ok(Some(()))) {
            let image_types: Vec<_> = images.iter().map(|image| image.mime_type.clone()).collect();
            let _ = bridge.update(|state| {
                state.accepted_turn(session, generation, &text, &image_types);
            });
        }
        let outcome = bridge.with_turn_queue(session, |queue| match result {
            Ok(Some(())) => queue.accepted(boundary, text, raw_text, images),
            Ok(None) => {
                queue.defer_for_busy_turn();
                QueueOutcome::Deferred
            }
            Err(error) if is_busy_rejection(&error) => {
                queue.defer_for_busy_turn();
                queue.awaiting = Some(boundary);
                QueueOutcome::Deferred
            }
            Err(_) => {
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
    use super::{Boundary, PendingTurnQueue, QueueOutcome, QueuedAttachment, dispatch_text};
    use corv::DiscussImageAttachment;

    fn image() -> QueuedAttachment {
        QueuedAttachment::Image(DiscussImageAttachment {
            mime_type: "image/png".into(),
            data: "eA==".into(),
        })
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
