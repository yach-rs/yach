use std::{collections::VecDeque, time::Instant};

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
        images: Vec<DiscussImageAttachment>,
    },
    Failed {
        text: String,
        count: usize,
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

    pub fn enqueue(&mut self, text: String, attachments: Vec<QueuedAttachment>) {
        self.next_id = self
            .next_id
            .checked_add(1)
            .expect("queue entry identity exhausted");
        self.entries.push_back(Entry {
            id: self.next_id,
            text,
            attachments,
        });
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
        self.batch(count)
            .map(|entry| entry.text.as_str())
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
            entry.attachments.extend(attachments);
        }
    }

    pub fn finish(&mut self) {
        self.entries
            .retain(|entry| !self.claimed.contains(&entry.id));
        self.defer_for_busy_turn();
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
        let Boundary { generation, offset, .. } = boundary;
        let (mut images, mut links) = (Vec::new(), Vec::new());
        for attachment in attachments {
            match attachment {
                QueuedAttachment::Image(image) => images.push(image),
                QueuedAttachment::Resource(link) => links.push(link),
            }
        }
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
            Ok(Some(())) => {
                queue.finish();
                queue.awaiting = Some(boundary);
                QueueOutcome::Accepted { text, images }
            }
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
                QueueOutcome::Failed { text, count }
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
