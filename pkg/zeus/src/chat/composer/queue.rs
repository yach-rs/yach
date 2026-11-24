//! The send queue: drafts become batches that dispatch one at a time, wait out busy turns and recover failures.

use std::collections::VecDeque;
use std::time::Instant;

use corv::{AcpAgentMessagePayload, DiscussError, DiscussStreamEvent};
use gpui::{Context, Window, prelude::*};
use tokio::sync::oneshot;

use super::{ActiveTiming, Composer, ComposerEvent, ComposerImage, TimingProbe};
use crate::chat::view_model::{AcknowledgedUserTurn, turn_ended_after_dispatch};
use hermes::{BridgeError, SessionPhase};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct QueuePresentation {
    pub(super) busy: bool,
    pub(super) dispatching: bool,
    pub(super) queued: bool,
    pub(super) failed: bool,
    pub(super) cancel_failed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct FooterActions {
    pub(super) cancel_turn: bool,
    pub(super) send_enabled: bool,
    pub(super) show_queued_status: bool,
    pub(super) show_dispatch_status: bool,
    pub(super) show_retry: bool,
}

impl QueuePresentation {
    pub(super) fn footer_actions(self, has_draft: bool) -> FooterActions {
        FooterActions {
            cancel_turn: self.busy,
            send_enabled: has_draft && !self.failed,
            show_queued_status: self.queued,
            show_dispatch_status: self.dispatching,
            show_retry: self.failed || self.cancel_failed,
        }
    }
}

pub(super) enum PendingEntry {
    Draft { text: String, images: Vec<ComposerImage> },
    Standalone { text: String },
}

pub(super) struct SteerBoundary {
    id: Option<u64>,
    generation: u64,
    offset: u64,
    cancelling: bool,
    failed: bool,
}

impl PendingEntry {
    pub(super) fn text(&self) -> &str {
        match self {
            Self::Draft { text, .. } | Self::Standalone { text } => text,
        }
    }
}

#[derive(Default)]
pub(super) struct PendingTextQueue {
    pub(super) messages: VecDeque<PendingEntry>,
    ids: VecDeque<u64>,
    next_id: u64,
    claimed: Vec<u64>,
    pub(super) dispatching: bool,
    pub(super) failed: bool,
    batch_count: Option<usize>,
}

impl PendingTextQueue {
    pub(super) fn enqueue(&mut self, text: String) {
        self.enqueue_draft(text, Vec::new());
    }

    fn enqueue_draft(&mut self, text: String, images: Vec<ComposerImage>) {
        self.next_id = self
            .next_id
            .checked_add(1)
            .expect("queue entry identity exhausted");
        self.ids.push_back(self.next_id);
        self.messages
            .push_back(PendingEntry::Draft { text, images });
    }

    fn enqueue_standalone(&mut self, text: String) {
        self.next_id = self
            .next_id
            .checked_add(1)
            .expect("queue entry identity exhausted");
        self.ids.push_back(self.next_id);
        self.messages.push_back(PendingEntry::Standalone { text });
    }

    pub(super) fn pending_rows(&self) -> Vec<(u64, String, bool)> {
        self.ids
            .iter()
            .zip(&self.messages)
            .map(|(&id, entry)| (id, entry.text().to_owned(), self.claimed.contains(&id)))
            .collect()
    }

    pub(super) fn edit(&mut self, id: u64, text: String) -> bool {
        if self.claimed.contains(&id) {
            return false;
        }
        let Some(index) = self.ids.iter().position(|candidate| *candidate == id) else {
            return false;
        };
        match &mut self.messages[index] {
            PendingEntry::Draft { text: current, .. } | PendingEntry::Standalone { text: current } => *current = text,
        }
        true
    }

    pub(super) fn delete(&mut self, id: u64) -> bool {
        if self.claimed.contains(&id) {
            return false;
        }
        let Some(index) = self.ids.iter().position(|candidate| *candidate == id) else {
            return false;
        };
        self.ids.remove(index);
        self.messages.remove(index);
        true
    }

    pub(super) fn begin(&mut self) -> Option<(String, usize)> {
        if self.messages.is_empty() || self.dispatching || self.failed {
            return None;
        }
        self.dispatching = true;
        if !self.claimed.is_empty() {
            let count = self.claimed.len();
            return Some((self.batch_text(count), count));
        }
        let count = self
            .batch_count
            .unwrap_or_else(|| match self.messages.front() {
                Some(PendingEntry::Standalone { .. }) => 1,
                Some(PendingEntry::Draft { .. }) => self
                    .messages
                    .iter()
                    .take_while(|entry| matches!(entry, PendingEntry::Draft { .. }))
                    .count(),
                None => 0,
            });
        self.batch_count = Some(count);
        self.claimed = self.ids.iter().take(count).copied().collect();
        Some((self.batch_text(count), count))
    }

    pub(super) fn batch_text(&self, count: usize) -> String {
        self.ids
            .iter()
            .zip(&self.messages)
            .filter(|(id, _)| self.claimed.is_empty() || self.claimed.contains(id))
            .take(count)
            .map(|(_, entry)| entry)
            .map(PendingEntry::text)
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    fn batch_images(&self, count: usize) -> Vec<ComposerImage> {
        self.ids
            .iter()
            .zip(&self.messages)
            .filter(|(id, _)| self.claimed.is_empty() || self.claimed.contains(id))
            .take(count)
            .map(|(_, entry)| entry)
            .filter_map(|entry| match entry {
                PendingEntry::Draft { images, .. } => Some(images.iter().cloned()),
                PendingEntry::Standalone { .. } => None,
            })
            .flatten()
            .collect()
    }

    fn bind_restored_images(&mut self, count: usize, images: &mut Vec<ComposerImage>) {
        if let Some((_, PendingEntry::Draft { images: bound, .. })) = self
            .ids
            .iter()
            .zip(&mut self.messages)
            .filter(|(id, _)| self.claimed.contains(id))
            .take(count)
            .last()
        {
            bound.append(images);
        }
    }

    pub(super) fn finish(&mut self, _count: usize) {
        self.dispatching = false;
        self.batch_count = None;
        for id in std::mem::take(&mut self.claimed) {
            if let Some(index) = self.ids.iter().position(|candidate| *candidate == id) {
                self.ids.remove(index);
                self.messages.remove(index);
            }
        }
        self.failed = false;
    }

    pub(super) fn mark_failed(&mut self) {
        self.dispatching = false;
        self.failed = true;
    }

    pub(super) fn defer_for_busy_turn(&mut self) {
        self.dispatching = false;
        self.claimed.clear();
        self.failed = false;
        self.batch_count = None;
    }

    pub(super) fn retry(&mut self) {
        self.failed = false;
    }

    fn claim_one(&mut self, id: u64) -> bool {
        if self.dispatching || self.failed || !self.claimed.is_empty() || !self.ids.contains(&id) {
            return false;
        }
        self.claimed.push(id);
        self.batch_count = Some(1);
        true
    }

    fn release(&mut self) {
        self.claimed.clear();
        self.batch_count = None;
        self.dispatching = false;
    }

    fn claimed_standalone(&self) -> bool {
        self.ids
            .iter()
            .zip(&self.messages)
            .find(|(id, _)| self.claimed.contains(id))
            .is_some_and(|(_, entry)| matches!(entry, PendingEntry::Standalone { .. }))
    }
}

pub(super) fn is_busy_rejection(error: &BridgeError) -> bool {
    matches!(error, BridgeError::Discuss(DiscussError::Validation { message })
        if message == "user turn received while the prior turn is active")
}

pub(super) fn can_restore_failed_text(current: &str, previously_restored: Option<&str>) -> bool {
    current.is_empty() || previously_restored.is_some_and(|previous| previous == current)
}

pub(super) fn is_restored_queue_duplicate(
    draft: &str,
    restored: Option<&str>,
    count: Option<usize>,
    queue: &PendingTextQueue,
) -> bool {
    restored == Some(draft) && count.is_some_and(|count| queue.batch_text(count) == draft)
}

impl Composer {
    pub(super) fn submit_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only || !self.agent_admitted() || self.pending_text.failed {
            return;
        }
        let text = String::from(self.input.read(cx).value().to_string().trim());
        if text.is_empty() && self.attachments.is_empty() {
            return;
        }
        if is_restored_queue_duplicate(
            &text,
            self.restored_failed_text.as_deref(),
            self.restored_failed_count,
            &self.pending_text,
        ) {
            self.pending_text
                .bind_restored_images(self.restored_failed_count.unwrap_or(0), &mut self.attachments);
            return;
        }
        self.pending_text
            .enqueue_draft(text, std::mem::take(&mut self.attachments));
        self.input
            .update(cx, |state, cx| state.set_value(String::new(), window, cx));
        self.refresh_queue(cx);
        self.drain_queued_text(cx);
        cx.notify();
    }

    /// Sends application-supplied text through the ordinary queued send path.
    pub(crate) fn send_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.read_only || self.pending_text.failed {
            return;
        }
        self.pending_text.enqueue(text.to_owned());
        self.refresh_queue(cx);
        self.drain_queued_text(cx);
        cx.notify();
    }

    /// Enqueues text as an isolated, attachment-free send without consuming the draft.
    pub(super) fn send_standalone_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.read_only || !self.agent_admitted() || self.pending_text.failed {
            return;
        }
        self.pending_text.enqueue_standalone(text.to_owned());
        self.refresh_queue(cx);
        self.drain_queued_text(cx);
        cx.notify();
    }

    pub(super) fn turn_busy(&self) -> bool {
        let Some(session) = self
            .bridge
            .session_snapshot(self.session_id)
            .ok()
            .flatten()
            .filter(|session| !session.is_inspector)
        else {
            return self.awaiting_turn;
        };
        let awaiting_busy = self.awaiting_turn
            && !turn_ended_after_dispatch(
                self.awaiting_generation,
                self.awaiting_stream_baseline.as_ref(),
                &session.events,
                session.connection_generation,
                session
                    .epoch_start_offset
                    .saturating_sub(session.truncated_events)
                    .min(session.events.len() as u64) as usize,
            );
        awaiting_busy || session.turn_active
    }

    pub(super) fn refresh_queue(&mut self, cx: &mut Context<Self>) {
        self.queue = QueuePresentation {
            busy: self.turn_busy(),
            dispatching: self.pending_text.dispatching,
            queued: !self.pending_text.messages.is_empty(),
            failed: self.pending_text.failed,
            cancel_failed: self.queue.cancel_failed,
        };
        cx.notify();
    }

    pub(super) fn drain_queued_text(&mut self, cx: &mut Context<Self>) {
        if self.read_only || !self.agent_admitted() || self.disconnected || self.steer_boundary.is_some() {
            return;
        }
        if !self
            .bridge
            .session_snapshot(self.session_id)
            .ok()
            .flatten()
            .filter(|session| !session.is_inspector)
            .is_some_and(|session| session.phase == SessionPhase::Ready)
        {
            return;
        }
        if self.turn_busy() {
            self.refresh_queue(cx);
            return;
        }
        let Some((text, count)) = self.pending_text.begin() else {
            return;
        };
        let standalone = self.pending_text.claimed_standalone();
        let batch_text = text.clone();
        let snapshot = self
            .bridge
            .session_snapshot(self.session_id)
            .ok()
            .flatten()
            .filter(|session| !session.is_inspector)
            .map(|session| {
                (
                    session.events.back().cloned(),
                    session.connection_generation,
                    session
                        .truncated_events
                        .saturating_add(u64::try_from(session.events.len()).unwrap_or(u64::MAX)),
                )
            });
        let has_baseline = snapshot.is_some();
        let (baseline, generation, event_offset) = snapshot.unwrap_or((None, self.awaiting_generation, 0));
        self.next_acknowledgement = self.next_acknowledgement.saturating_add(1);
        let dispatch_id = self.next_acknowledgement;
        let start = if has_baseline {
            let probe = TimingProbe::new(self.session_id, generation, event_offset, dispatch_id);
            let start = probe.start_slot();
            self.timing = Some(ActiveTiming {
                probe,
                generation,
                next_offset: event_offset,
                observed: false,
                terminal: false,
            });
            Some(start)
        } else {
            self.timing = None;
            None
        };
        self.refresh_queue(cx);
        let bridge = self.bridge.clone();
        let session_id = self.session_id;
        let runtime = self.runtime.clone();
        let input = self.input.clone();
        let mut async_window = self.async_window.clone();
        let restore_text_on_channel_error = batch_text.clone();
        let images = self.pending_text.batch_images(count);
        let sent_images = images
            .iter()
            .filter_map(|image| match image {
                ComposerImage::Image { attachment, .. } => Some(attachment.clone()),
                _ => None,
            })
            .collect();
        let resource_links = images
            .iter()
            .filter_map(|image| match image {
                ComposerImage::Resource(link) => Some(link.clone()),
                _ => None,
            })
            .collect();
        let (tx, rx) = oneshot::channel();
        let (start_tx, start_rx) = oneshot::channel();
        runtime.spawn(async move {
            if let Some(start) = start {
                let instant = Instant::now();
                let _ = start.set(instant);
                let _ = start_tx.send(instant);
            } else {
                drop(start_tx);
            }
            let result = bridge
                .send_admitted_turn(session_id, text, sent_images, resource_links, generation)
                .await;
            let _ = tx.send((count, batch_text, baseline, generation, event_offset, result));
        });
        cx.spawn(async move |weak, app| {
            if let Ok(start) = start_rx.await {
                let _ = weak.update(app, |_, cx| {
                    cx.emit(ComposerEvent::TimingStart(super::TimingStart {
                        session: session_id,
                        generation,
                        dispatch_id,
                        start,
                    }))
                });
            }
            match rx.await {
                Ok((count, batch_text, baseline, generation, event_offset, result)) => {
                    let update = weak.update(app, |this, cx| {
                        let deferred = matches!(result, Ok(None));
                        let result = result.map(|_| ());
                        let busy = result.as_ref().err().is_some_and(is_busy_rejection);
                        let current_generation = this
                            .bridge
                            .session_snapshot(session_id)
                            .ok()
                            .flatten()
                            .filter(|session| !session.is_inspector)
                            .map(|session| session.connection_generation);
                        let same_generation = current_generation == Some(generation);
                        if deferred || result.is_err() || !same_generation {
                            this.timing = None;
                            cx.emit(ComposerEvent::TimingDiscard(session_id, generation, dispatch_id));
                        }
                        let mut clear_restored = None;
                        let mut restore_failed = None;
                        if deferred {
                            this.pending_text.defer_for_busy_turn();
                        } else if result.is_ok() {
                            this.pending_text.finish(count);
                            if !standalone {
                                clear_restored = this.restored_failed_text.take();
                                this.restored_failed_count = None;
                            }
                            this.awaiting_turn = same_generation;
                            this.awaiting_stream_baseline = if same_generation { baseline } else { None };
                            this.awaiting_generation = current_generation.unwrap_or(generation);
                            if same_generation {
                                if let Some(turn) = AcknowledgedUserTurn::from_dispatch_result(
                                    &result,
                                    session_id,
                                    generation,
                                    event_offset,
                                    dispatch_id,
                                    &batch_text,
                                ) {
                                    let sent = images
                                        .iter()
                                        .filter_map(|image| match image {
                                            ComposerImage::Image { attachment, .. } => Some(attachment.clone()),
                                            _ => None,
                                        })
                                        .collect();
                                    cx.emit(ComposerEvent::Acknowledge(turn.with_images(sent)));
                                }
                                if let Some(timing) = this.timing.as_mut()
                                    && let Some(result) = timing.probe.acknowledge()
                                {
                                    this.timing = None;
                                    cx.emit(ComposerEvent::Timing(result));
                                }
                            }
                        } else if busy {
                            this.pending_text.defer_for_busy_turn();
                            this.awaiting_turn = same_generation;
                            this.awaiting_stream_baseline = if same_generation { baseline } else { None };
                            this.awaiting_generation = current_generation.unwrap_or(generation);
                        } else {
                            this.pending_text.mark_failed();
                            if !standalone {
                                let previous = this.restored_failed_text.take();
                                this.restored_failed_count = None;
                                let current = this.input.read(cx).value().to_string();
                                if can_restore_failed_text(&current, previous.as_deref()) {
                                    this.restored_failed_text = Some(batch_text.clone());
                                    this.restored_failed_count = Some(count);
                                    restore_failed = Some((batch_text.clone(), previous));
                                }
                            }
                        }
                        this.refresh_queue(cx);
                        if (!deferred || same_generation && this.agent_admitted()) && !this.turn_busy() {
                            this.drain_queued_text(cx);
                        }
                        (clear_restored, restore_failed)
                    });
                    match update {
                        Ok((Some(restored), _)) => {
                            let _ = async_window.update_window_entity(&input, |state, window, cx| {
                                if state.value() == restored {
                                    state.set_value(String::new(), window, cx);
                                }
                            });
                        }
                        Ok((_, Some((restored, previous)))) => {
                            let _ = async_window.update_window_entity(&input, |state, window, cx| {
                                let current = state.value().to_string();
                                if can_restore_failed_text(&current, previous.as_deref()) {
                                    state.set_value(restored, window, cx);
                                }
                            });
                        }
                        _ => {}
                    }
                }
                Err(_) => {
                    let update = weak.update(app, |this, cx| {
                        this.timing = None;
                        cx.emit(ComposerEvent::TimingDiscard(session_id, generation, dispatch_id));
                        this.pending_text.mark_failed();
                        if standalone {
                            this.refresh_queue(cx);
                            return None;
                        }
                        let previous = this.restored_failed_text.take();
                        this.restored_failed_count = None;
                        let current = this.input.read(cx).value().to_string();
                        let restore = if can_restore_failed_text(&current, previous.as_deref()) {
                            this.restored_failed_text = Some(restore_text_on_channel_error.clone());
                            this.restored_failed_count = Some(count);
                            Some((restore_text_on_channel_error.clone(), previous))
                        } else {
                            None
                        };
                        this.refresh_queue(cx);
                        restore
                    });
                    if let Ok(Some((restored, previous))) = update {
                        let _ = async_window.update_window_entity(&input, |state, window, cx| {
                            let current = state.value().to_string();
                            if can_restore_failed_text(&current, previous.as_deref()) {
                                state.set_value(restored, window, cx);
                            }
                        });
                    }
                }
            }
        })
        .detach();
    }

    pub(super) fn retry_queued_text(&mut self, cx: &mut Context<Self>) {
        if self.steer_boundary.is_some() {
            self.retry_steer(cx);
            return;
        }
        self.queue.cancel_failed = false;
        self.pending_text.retry();
        self.refresh_queue(cx);
        self.drain_queued_text(cx);
    }

    pub(super) fn cancel_turn(&mut self, cx: &mut Context<Self>) {
        if self.steer_boundary.is_some() || self.pending_text.dispatching {
            return;
        }
        self.start_cancel_boundary(None, cx);
    }

    /// Snapshot rows for the queue view; the boolean marks an immutable claim.
    pub(super) fn pending_rows(&self) -> Vec<(u64, String, bool)> {
        self.pending_text.pending_rows()
    }

    pub(super) fn edit_pending(&mut self, id: u64, text: String, cx: &mut Context<Self>) -> bool {
        let changed = self.pending_text.edit(id, text);
        if changed {
            self.refresh_queue(cx);
        }
        changed
    }

    pub(super) fn delete_pending(&mut self, id: u64, cx: &mut Context<Self>) -> bool {
        let changed = self.pending_text.delete(id);
        if changed {
            self.refresh_queue(cx);
        }
        changed
    }

    pub(super) fn send_now(&mut self, id: u64, cx: &mut Context<Self>) {
        let ready = self
            .bridge
            .session_snapshot(self.session_id)
            .ok()
            .flatten()
            .filter(|session| !session.is_inspector)
            .is_some_and(|session| session.phase == SessionPhase::Ready);
        if self.read_only
            || !self.agent_admitted()
            || self.disconnected
            || !ready
            || self.steer_boundary.is_some()
            || !self.pending_text.claim_one(id)
        {
            return;
        }
        if self.turn_busy() || self.awaiting_turn {
            self.start_cancel_boundary(Some(id), cx);
        } else {
            self.drain_queued_text(cx);
        }
        self.refresh_queue(cx);
    }

    fn start_cancel_boundary(&mut self, id: Option<u64>, cx: &mut Context<Self>) {
        let Some(session) = self
            .bridge
            .session_snapshot(self.session_id)
            .ok()
            .flatten()
            .filter(|session| !session.is_inspector)
        else {
            self.pending_text.release();
            self.queue.cancel_failed = true;
            self.refresh_queue(cx);
            return;
        };
        if session.phase != SessionPhase::Ready {
            self.pending_text.release();
            self.pending_text.failed = true;
            self.queue.cancel_failed = true;
            self.refresh_queue(cx);
            return;
        }
        let old_terminal = self.awaiting_turn
            && turn_ended_after_dispatch(
                self.awaiting_generation,
                self.awaiting_stream_baseline.as_ref(),
                &session.events,
                session.connection_generation,
                session
                    .epoch_start_offset
                    .saturating_sub(session.truncated_events)
                    .min(session.events.len() as u64) as usize,
            );
        if !session.turn_active && (!self.awaiting_turn || old_terminal) {
            self.awaiting_turn = false;
            self.awaiting_stream_baseline = None;
            if id.is_some() {
                self.drain_queued_text(cx);
            }
            return;
        }
        let generation = session.connection_generation;
        let offset = session
            .truncated_events
            .saturating_add(session.events.len() as u64);
        self.steer_boundary = Some(SteerBoundary {
            id,
            generation,
            offset,
            cancelling: true,
            failed: false,
        });
        self.issue_cancel(generation, offset, cx);
    }

    fn issue_cancel(&mut self, generation: u64, offset: u64, cx: &mut Context<Self>) {
        let bridge = self.bridge.clone();
        let session_id = self.session_id;
        let runtime = self.runtime.clone();
        let (tx, rx) = oneshot::channel();
        runtime.spawn(async move {
            let _ = tx.send(bridge.cancel_turn(session_id).await);
        });
        cx.spawn(async move |weak, app| {
            let result = rx.await.unwrap_or(Err(BridgeError::ServiceUnavailable));
            let _ = weak.update(app, |this, cx| {
                let Some(boundary) = this.steer_boundary.as_mut() else {
                    return;
                };
                if boundary.generation != generation || boundary.offset != offset {
                    return;
                }
                boundary.cancelling = false;
                boundary.failed = result.is_err();
                this.queue.cancel_failed = boundary.failed;
                if boundary.failed {
                    tracing::warn!("Could not cancel the active Discuss turn");
                }
                this.resume_steer(cx);
                this.refresh_queue(cx);
                if this.steer_boundary.is_none() && !this.turn_busy() {
                    this.drain_queued_text(cx);
                }
            });
        })
        .detach();
    }

    /// Resume only after evidence in the old generation, never reported idleness.
    pub(super) fn resume_steer(&mut self, cx: &mut Context<Self>) {
        let Some(boundary) = self.steer_boundary.as_ref() else {
            return;
        };
        let Some(session) = self
            .bridge
            .session_snapshot(self.session_id)
            .ok()
            .flatten()
            .filter(|session| !session.is_inspector)
        else {
            return;
        };
        if session.connection_generation != boundary.generation {
            self.steer_boundary = None;
            self.pending_text.release();
            self.pending_text.failed = true;
            self.queue.cancel_failed = true;
            return;
        }
        let start = boundary.offset.saturating_sub(session.truncated_events) as usize;
        let terminal = session
            .events
            .iter()
            .skip(start)
            .find_map(|event| match event.as_ref() {
                DiscussStreamEvent::SessionFailed { .. } => Some(false),
                DiscussStreamEvent::AgentMessage {
                    payload: AcpAgentMessagePayload::StopReason { .. },
                    ..
                } => Some(true),
                _ => None,
            });
        if terminal == Some(false) || session.phase == SessionPhase::Failed {
            self.steer_boundary = None;
            self.pending_text.release();
            self.pending_text.failed = true;
            self.queue.cancel_failed = true;
            return;
        }
        if terminal != Some(true) || boundary.cancelling || boundary.failed {
            return;
        }
        let selected = boundary.id;
        self.steer_boundary = None;
        self.queue.cancel_failed = false;
        self.awaiting_turn = false;
        self.awaiting_stream_baseline = None;
        if selected.is_some() {
            self.drain_queued_text(cx);
        }
    }

    fn retry_steer(&mut self, cx: &mut Context<Self>) {
        let Some(boundary) = self.steer_boundary.as_mut() else {
            return;
        };
        if boundary.cancelling || !boundary.failed {
            return;
        }
        boundary.failed = false;
        self.queue.cancel_failed = false;
        self.resume_steer(cx);
        if let Some(boundary) = self.steer_boundary.as_mut() {
            boundary.cancelling = true;
            let (generation, offset) = (boundary.generation, boundary.offset);
            self.issue_cancel(generation, offset, cx);
        }
    }
}
