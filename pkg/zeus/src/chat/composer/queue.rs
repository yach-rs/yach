//! Chat presentation and controls for the Hermes-owned send queue.

use gpui::{Context, Window, prelude::*};
use hermes::{QueueEvent, QueueOutcome, QueuedAttachment};

use super::{ActiveTiming, Composer, ComposerEvent, ComposerImage, TimingProbe, TimingStart};
use crate::chat::view_model::AcknowledgedUserTurn;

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
    pub(super) fn read(bridge: &hermes::DiscussBridge, session: corv::DiscussSessionId) -> Self {
        let active = bridge
            .read_session(session, |session| session.turn_active)
            .ok()
            .flatten()
            .unwrap_or(false);
        bridge.read_turn_queue(session, |queue| Self {
            busy: active || queue.awaiting_turn(),
            dispatching: queue.dispatching(),
            queued: !queue.is_empty(),
            failed: queue.failed(),
            cancel_failed: queue.cancel_failed(),
        })
    }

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

fn queued_attachment(image: ComposerImage) -> QueuedAttachment {
    match image {
        ComposerImage::Image { attachment, .. } => QueuedAttachment::Image(attachment),
        ComposerImage::Resource(link) => QueuedAttachment::Resource(link),
    }
}

pub(super) fn can_restore_failed_text(current: &str, previously_restored: Option<&str>) -> bool {
    current.is_empty() || previously_restored.is_some_and(|previous| previous == current)
}

impl Composer {
    pub(super) fn refresh_queue(&mut self, cx: &mut Context<Self>) {
        let snapshot = QueuePresentation::read(&self.bridge, self.session_id);
        if self.queue != snapshot {
            self.queue = snapshot;
            cx.notify();
        }
    }

    pub(super) fn submit_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only || !self.agent_admitted() || self.queue.failed {
            return;
        }
        let text = self.input.read(cx).value().trim().to_owned();
        if text.is_empty() && self.attachments.is_empty() {
            return;
        }
        let restored_count = self
            .restored_failed_count
            .filter(|_| self.restored_failed_text.as_deref() == Some(text.as_str()));
        let attachments = std::mem::take(&mut self.attachments)
            .into_iter()
            .map(queued_attachment)
            .collect();
        if self
            .bridge
            .enqueue_draft(self.session_id, text, attachments, restored_count)
        {
            self.input
                .update(cx, |state, cx| state.set_value(String::new(), window, cx));
        }
        self.refresh_queue(cx);
    }

    pub(crate) fn send_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if !self.read_only && !self.queue.failed {
            self.bridge
                .enqueue_turn(self.session_id, text.to_owned(), Vec::new());
            self.refresh_queue(cx);
        }
    }

    pub(super) fn retry_queued_text(&mut self, cx: &mut Context<Self>) {
        self.bridge.retry_queue(self.session_id);
        self.refresh_queue(cx);
    }

    pub(super) fn cancel_turn(&mut self, cx: &mut Context<Self>) {
        self.bridge.steer_queue(self.session_id, None);
        self.refresh_queue(cx);
    }

    pub(super) fn pending_rows(&self) -> Vec<(u64, String, bool)> {
        self.bridge
            .read_turn_queue(self.session_id, |queue| queue.pending_rows())
    }

    pub(super) fn edit_pending(&mut self, id: u64, text: String, cx: &mut Context<Self>) -> bool {
        let edited = self.bridge.edit_queued_turn(self.session_id, id, text);
        if edited {
            cx.notify();
        }
        edited
    }

    pub(super) fn delete_pending(&mut self, id: u64, cx: &mut Context<Self>) -> bool {
        let deleted = self.bridge.delete_queued_turn(self.session_id, id);
        if deleted {
            self.refresh_queue(cx);
            cx.notify();
        }
        deleted
    }

    pub(super) fn send_now(&mut self, id: u64, cx: &mut Context<Self>) {
        if !self.read_only && !self.disconnected {
            self.bridge.steer_queue(self.session_id, Some(id));
            cx.notify();
        }
    }

    pub(super) fn queue_event(&mut self, event: QueueEvent, cx: &mut Context<Self>) {
        match event {
            QueueEvent::Changed => {}
            QueueEvent::Started {
                id,
                generation,
                offset,
                at,
            } => {
                let probe = TimingProbe::new(self.session_id, generation, offset, id);
                let _ = probe.start_slot().set(at);
                self.timing = Some(ActiveTiming {
                    probe,
                    generation,
                    next_offset: offset,
                    observed: false,
                    terminal: false,
                });
                cx.emit(ComposerEvent::TimingStart(TimingStart {
                    session: self.session_id,
                    generation,
                    dispatch_id: id,
                    start: at,
                }));
                self.bridge_revision = None;
                self.bridge_changed(cx);
            }
            QueueEvent::Finished {
                id,
                generation,
                offset,
                outcome,
            } => {
                let same_generation = self
                    .bridge
                    .read_session(self.session_id, |session| session.connection_generation)
                    .ok()
                    .flatten()
                    == Some(generation);
                match outcome {
                    QueueOutcome::Accepted { text, images } => {
                        self.restore_queue_input(None, cx);
                        if same_generation {
                            if let Some(turn) = AcknowledgedUserTurn::from_dispatch_result(
                                &Ok::<(), ()>(()),
                                self.session_id,
                                generation,
                                offset,
                                id,
                                &text,
                            ) {
                                cx.emit(ComposerEvent::Acknowledge(turn.with_images(images)));
                            }
                            if let Some(timing) = self.timing.as_mut()
                                && let Some(result) = timing.probe.acknowledge()
                            {
                                self.timing = None;
                                cx.emit(ComposerEvent::Timing(result));
                            }
                        }
                    }
                    QueueOutcome::Failed { text, count } => {
                        self.discard_queue_timing(generation, id, cx);
                        self.restore_queue_input(Some((text, count)), cx);
                    }
                    QueueOutcome::Deferred => self.discard_queue_timing(generation, id, cx),
                }
                if !same_generation && self.timing.is_some() {
                    self.discard_queue_timing(generation, id, cx);
                }
            }
        }
        self.refresh_queue(cx);
        cx.notify();
    }

    fn discard_queue_timing(&mut self, generation: u64, id: u64, cx: &mut Context<Self>) {
        self.timing = None;
        cx.emit(ComposerEvent::TimingDiscard(self.session_id, generation, id));
    }

    fn restore_queue_input(&mut self, failed: Option<(String, usize)>, cx: &mut Context<Self>) {
        let previous = self.restored_failed_text.take();
        self.restored_failed_count = None;
        let value = self.input.read(cx).value().to_string();
        let next = match failed {
            Some((text, count)) if can_restore_failed_text(&value, previous.as_deref()) => {
                self.restored_failed_text = Some(text.clone());
                self.restored_failed_count = Some(count);
                text
            }
            None if previous.as_ref() == Some(&value) => String::new(),
            _ => return,
        };
        let mut window = self.async_window.clone();
        let input = self.input.clone();
        cx.spawn(async move |_, _| {
            let _ = window.update_window_entity(&input, |input, window, cx| {
                if input.value() == value {
                    input.set_value(next, window, cx);
                }
            });
        })
        .detach();
    }
}
