//! The send queue: drafts become batches that dispatch one at a time, wait out busy turns and recover failures.

use std::collections::VecDeque;

use corv::DiscussError;
use gpui::{Context, Window, prelude::*};
use tokio::sync::oneshot;

use super::{Composer, ComposerEvent};
use crate::{
    bridges::BridgeError,
    chat_ui::view_model::{AcknowledgedUserTurn, turn_ended_after_dispatch},
};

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
            show_retry: self.failed,
        }
    }
}

#[derive(Default)]
pub(super) struct PendingTextQueue {
    pub(super) messages: VecDeque<String>,
    pub(super) dispatching: bool,
    pub(super) failed: bool,
}

impl PendingTextQueue {
    pub(super) fn enqueue(&mut self, text: String) {
        self.messages.push_back(text);
    }

    pub(super) fn begin(&mut self) -> Option<(String, usize)> {
        if self.messages.is_empty() || self.dispatching || self.failed {
            return None;
        }
        self.dispatching = true;
        Some((
            self.messages
                .iter()
                .cloned()
                .collect::<Vec<_>>()
                .join("\n\n"),
            self.messages.len(),
        ))
    }

    pub(super) fn batch_text(&self, count: usize) -> String {
        self.messages
            .iter()
            .take(count)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    pub(super) fn finish(&mut self, count: usize) {
        self.dispatching = false;
        for _ in 0..count {
            self.messages.pop_front();
        }
        self.failed = false;
    }

    pub(super) fn mark_failed(&mut self) {
        self.dispatching = false;
        self.failed = true;
    }

    pub(super) fn defer_for_busy_turn(&mut self) {
        self.dispatching = false;
        self.failed = false;
    }

    pub(super) fn retry(&mut self) {
        self.failed = false;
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
        if self.read_only || self.pending_text.failed {
            return;
        }
        let text = String::from(self.input.read(cx).value().to_string().trim());
        if text.is_empty() && self.attachments.is_empty() {
            return;
        }
        self.queued_images.append(&mut self.attachments);
        if is_restored_queue_duplicate(
            &text,
            self.restored_failed_text.as_deref(),
            self.restored_failed_count,
            &self.pending_text,
        ) {
            return;
        }
        self.pending_text.enqueue(text);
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

    pub(super) fn turn_busy(&self) -> bool {
        let Some(session) = self.bridge.snapshot().ok().and_then(|snapshot| {
            snapshot
                .sessions
                .into_iter()
                .find(|session| session.id == self.session_id && !session.is_inspector)
        }) else {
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
        if self.read_only {
            return;
        }
        if self.turn_busy() {
            self.refresh_queue(cx);
            return;
        }
        let Some((text, count)) = self.pending_text.begin() else {
            return;
        };
        let batch_text = text.clone();
        let snapshot = self.bridge.snapshot().ok().and_then(|snapshot| {
            snapshot
                .sessions
                .into_iter()
                .find(|session| session.id == self.session_id && !session.is_inspector)
                .map(|session| {
                    (
                        session.events.back().cloned(),
                        session.connection_generation,
                        session
                            .truncated_events
                            .saturating_add(u64::try_from(session.events.len()).unwrap_or(u64::MAX)),
                    )
                })
        });
        let (baseline, generation, event_offset) = snapshot.unwrap_or((None, self.awaiting_generation, 0));
        self.refresh_queue(cx);
        let bridge = self.bridge.clone();
        let session_id = self.session_id;
        let runtime = self.runtime.clone();
        let input = self.input.clone();
        let mut async_window = self.async_window.clone();
        let restore_text_on_channel_error = batch_text.clone();
        let images = std::mem::take(&mut self.queued_images);
        let sent_images = images
            .iter()
            .map(|image| image.attachment.clone())
            .collect();
        let (tx, rx) = oneshot::channel();
        runtime.spawn(async move {
            let result = bridge
                .send_user_turn_with_images(session_id, text, sent_images)
                .await;
            let _ = tx.send((count, batch_text, baseline, generation, event_offset, result));
        });
        cx.spawn(async move |weak, app| match rx.await {
            Ok((count, batch_text, baseline, generation, event_offset, result)) => {
                let update = weak.update(app, |this, cx| {
                    let busy = result.as_ref().err().is_some_and(is_busy_rejection);
                    let current_generation = this.bridge.snapshot().ok().and_then(|snapshot| {
                        snapshot
                            .sessions
                            .into_iter()
                            .find(|session| session.id == session_id && !session.is_inspector)
                            .map(|session| session.connection_generation)
                    });
                    let same_generation = current_generation == Some(generation);
                    let mut clear_restored = None;
                    let mut restore_failed = None;
                    if result.is_ok() {
                        this.pending_text.finish(count);
                        clear_restored = this.restored_failed_text.take();
                        this.restored_failed_count = None;
                        this.awaiting_turn = same_generation;
                        this.awaiting_stream_baseline = if same_generation { baseline } else { None };
                        this.awaiting_generation = current_generation.unwrap_or(generation);
                        if same_generation {
                            this.next_acknowledgement = this.next_acknowledgement.saturating_add(1);
                            if let Some(turn) = AcknowledgedUserTurn::from_dispatch_result(
                                &result,
                                session_id,
                                generation,
                                event_offset,
                                this.next_acknowledgement,
                                &batch_text,
                            ) {
                                let sent = images
                                    .iter()
                                    .map(|image| image.attachment.clone())
                                    .collect();
                                cx.emit(ComposerEvent::Acknowledge(turn.with_images(sent)));
                            }
                        }
                    } else if busy {
                        this.queued_images.splice(0..0, images);
                        this.pending_text.defer_for_busy_turn();
                        this.awaiting_turn = same_generation;
                        this.awaiting_stream_baseline = if same_generation { baseline } else { None };
                        this.awaiting_generation = current_generation.unwrap_or(generation);
                    } else {
                        // A failed send gives its images back to the input, like its text.
                        this.attachments.splice(0..0, images);
                        this.pending_text.mark_failed();
                        let previous = this.restored_failed_text.take();
                        this.restored_failed_count = None;
                        let current = this.input.read(cx).value().to_string();
                        if can_restore_failed_text(&current, previous.as_deref()) {
                            this.restored_failed_text = Some(batch_text.clone());
                            this.restored_failed_count = Some(count);
                            restore_failed = Some((batch_text.clone(), previous));
                        }
                    }
                    this.refresh_queue(cx);
                    if !this.turn_busy() {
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
                    this.pending_text.mark_failed();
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
        })
        .detach();
    }

    pub(super) fn retry_queued_text(&mut self, cx: &mut Context<Self>) {
        self.pending_text.retry();
        self.refresh_queue(cx);
        self.drain_queued_text(cx);
    }

    pub(super) fn cancel_turn(&mut self, cx: &mut Context<Self>) {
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
                match result {
                    Ok(()) => {
                        this.awaiting_turn = false;
                        this.awaiting_stream_baseline = None;
                        this.queue.cancel_failed = false;
                    }
                    Err(_) => {
                        this.queue.cancel_failed = true;
                        tracing::warn!("Could not cancel the active Discuss turn");
                    }
                }
                this.refresh_queue(cx);
                if !this.turn_busy() {
                    this.drain_queued_text(cx);
                }
            });
        })
        .detach();
    }
}
