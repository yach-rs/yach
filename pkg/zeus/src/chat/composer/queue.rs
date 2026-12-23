//! Chat presentation and controls for the Hermes-owned send queue.

use std::fmt::Write as _;

use gpui::{Context, Window, prelude::*};
use hermes::{QueueEvent, QueueOutcome, QueuedAttachment, VoiceOutcome};

use super::{ActiveTiming, Composer, ComposerEvent, ComposerImage, TimingProbe, TimingStart};
use crate::chat::view_model::AcknowledgedUserTurn;
use crate::labels::chat as labels;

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
            send_enabled: has_draft,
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

fn referenced_removals(text: &str, removed: &[u64]) -> Vec<u64> {
    removed
        .iter()
        .copied()
        .filter(|number| {
            let mut marker = String::new();
            let _ = write!(marker, "(image {number})");
            text.contains(&marker)
        })
        .collect()
}

fn queue_draft(
    text: String,
    images: Vec<ComposerImage>,
    removed: &[u64],
    failed_ids: Option<&[u64]>,
    enqueue: impl FnOnce(String, Vec<QueuedAttachment>, Vec<Option<u64>>, Vec<u64>, Option<&[u64]>) -> bool,
) -> bool {
    let numbers = images
        .iter()
        .map(|image| match image {
            ComposerImage::Image { number, .. } => Some(*number),
            ComposerImage::Resource(_) => None,
        })
        .collect();
    let removed = referenced_removals(&text, removed);
    let attachments = images.into_iter().map(queued_attachment).collect();
    enqueue(text, attachments, numbers, removed, failed_ids)
}

fn acknowledged_turn(
    session: corv::DiscussSessionId,
    generation: u64,
    offset: u64,
    id: u64,
    text: &str,
    raw_text: String,
    images: Vec<corv::DiscussImageAttachment>,
) -> Option<AcknowledgedUserTurn> {
    AcknowledgedUserTurn::from_dispatch_result(&Ok::<(), ()>(()), session, generation, offset, id, text)
        .map(|turn| turn.with_raw_text(raw_text).with_images(images))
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
        if self.capture_pending
            || self.read_only
            || !self.agent_admitted()
            || (self.queue.failed && self.restored_failed_ids.is_none())
        {
            return;
        }
        self.submit_admitted_draft(window, cx);
    }

    fn submit_admitted_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.input.read(cx).value().to_string();
        let text = raw.trim().to_owned();
        if text.is_empty() && self.attachments.is_empty() {
            return;
        }
        self.capture_error = None;
        if self.restored_failed_ids.is_none() && self.bridge.plugins().is_some() {
            self.capture_pending = true;
            let bridge = self.bridge.clone();
            let session = self.session_id;
            let submitted = raw.clone();
            let attachments = std::mem::take(&mut self.attachments);
            let removed = self.removed_image_numbers.clone();
            let image_number = self.draft_image_number;
            let has_attachments = !attachments.is_empty();
            self.clear_submitted_draft(window, cx);
            let task = self.runtime.spawn(async move {
                bridge
                    .capture_submission(session, None, &submitted, has_attachments, true)
                    .await
            });
            let mut async_window = self.async_window.clone();
            let composer = cx.entity();
            cx.spawn(async move |_, _| {
                let result = task.await;
                let _ = async_window.update_window_entity(&composer, |this, window, cx| {
                    this.capture_pending = false;
                    match result {
                        Ok(hermes::plugins::CaptureResult::NoMatch) => {
                            queue_draft(
                                text,
                                attachments,
                                &removed,
                                None,
                                |text, attachments, numbers, removed, ids| {
                                    this.bridge.enqueue_numbered_draft(
                                        session,
                                        text,
                                        attachments,
                                        numbers,
                                        removed,
                                        ids,
                                    )
                                },
                            );
                            this.refresh_queue(cx);
                        }
                        Ok(hermes::plugins::CaptureResult::Captured(outcome)) => {
                            cx.emit(ComposerEvent::OpenPluginLayers(session, outcome));
                        }
                        failure => {
                            match failure {
                                Ok(hermes::plugins::CaptureResult::Failed(failure))
                                    if this.bridge.plugins().is_some_and(|service| {
                                        service
                                            .session(session)
                                            .spaces
                                            .iter()
                                            .any(|space| space.plugin_id == failure.plugin_id)
                                    }) =>
                                {
                                    cx.emit(ComposerEvent::PluginCommandFailed(session, failure))
                                }
                                Ok(hermes::plugins::CaptureResult::Failed(failure)) => {
                                    this.capture_error = Some(failure.message)
                                }
                                _ => this.capture_error = Some(labels::SESSION_ACTION_FAILED.to_owned()),
                            }
                            let current = this.input.read(cx).value().to_string();
                            let restored = if current.is_empty() {
                                raw
                            } else {
                                [raw, current].join("\n")
                            };
                            this.input
                                .update(cx, |input, cx| input.set_value(restored, window, cx));
                            this.attachments.splice(0..0, attachments);
                            this.removed_image_numbers.extend(removed);
                            this.draft_image_number = this.draft_image_number.max(image_number);
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
            cx.notify();
            return;
        }
        queue_draft(
            text,
            std::mem::take(&mut self.attachments),
            &self.removed_image_numbers,
            self.restored_failed_ids.as_deref(),
            |text, attachments, numbers, removed, ids| {
                self.bridge
                    .enqueue_numbered_draft(self.session_id, text, attachments, numbers, removed, ids)
            },
        );
        self.clear_submitted_draft(window, cx);
        self.refresh_queue(cx);
    }

    fn clear_submitted_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.restored_failed_ids = None;
        self.restored_failed_text = None;
        self.recall = None;
        self.removed_image_numbers.clear();
        self.draft_image_number = 0;
        self.input
            .update(cx, |state, cx| state.set_value(String::new(), window, cx));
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
        let current = match &event {
            QueueEvent::Changed => None,
            _ => self
                .bridge
                .read_session(self.session_id, |session| session.connection_generation)
                .ok()
                .flatten(),
        };
        if let QueueEvent::Started { generation, .. } | QueueEvent::Finished { generation, .. } = &event
            && current.is_some_and(|current| current != *generation)
        {
            self.refresh_queue(cx);
            return;
        }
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
                let same_generation = current == Some(generation);
                match outcome {
                    QueueOutcome::Accepted { text, raw_text, images } => {
                        self.restore_queue_input(None, cx);
                        if same_generation {
                            if let Some(turn) =
                                acknowledged_turn(self.session_id, generation, offset, id, &text, raw_text, images)
                            {
                                cx.emit(ComposerEvent::Acknowledge(turn));
                            }
                            if let Some(timing) = self.timing.as_mut()
                                && let Some(result) = timing.probe.acknowledge()
                            {
                                self.timing = None;
                                cx.emit(ComposerEvent::Timing(result));
                            }
                        }
                    }
                    QueueOutcome::Failed {
                        text,
                        entry_ids,
                        image_count,
                        ..
                    } => {
                        self.discard_queue_timing(generation, id, cx);
                        self.restore_queue_input(Some((text, entry_ids, image_count)), cx);
                    }
                    QueueOutcome::Deferred => self.discard_queue_timing(generation, id, cx),
                    QueueOutcome::Voice(VoiceOutcome::Accepted { mime_type, .. }) => {
                        if same_generation {
                            cx.emit(ComposerEvent::Acknowledge(AcknowledgedUserTurn::from_voice(
                                self.session_id,
                                generation,
                                offset,
                                id,
                                mime_type,
                            )));
                            if let Some(timing) = self.timing.as_mut()
                                && let Some(result) = timing.probe.acknowledge()
                            {
                                self.timing = None;
                                cx.emit(ComposerEvent::Timing(result));
                            }
                        }
                    }
                    QueueOutcome::Voice(VoiceOutcome::Failed { .. }) => {
                        self.discard_queue_timing(generation, id, cx);
                        self.capture_error = Some(labels::VOICE_SEND_FAILED.to_owned());
                    }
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

    fn restore_queue_input(&mut self, failed: Option<(String, Vec<u64>, u64)>, cx: &mut Context<Self>) {
        let previous = self.restored_failed_text.take();
        self.restored_failed_ids = None;
        let value = self.input.read(cx).value().to_string();
        let (next, image_count) = match failed {
            Some((text, ids, image_count))
                if self.attachments.is_empty()
                    && self.removed_image_numbers.is_empty()
                    && can_restore_failed_text(&value, previous.as_deref()) =>
            {
                self.restored_failed_text = Some(text.clone());
                self.restored_failed_ids = Some(ids);
                (text, image_count)
            }
            None if previous.as_ref() == Some(&value) && self.attachments.is_empty() => (String::new(), 0),
            _ => return,
        };
        let mut window = self.async_window.clone();
        let composer = cx.entity();
        cx.spawn(async move |_, _| {
            let _ = window.update_window_entity(&composer, |composer, window, cx| {
                if composer.input.read(cx).value() == value {
                    composer.recall = None;
                    composer.draft_image_number = image_count;
                    composer
                        .input
                        .update(cx, |input, cx| input.set_value(next, window, cx));
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{Composer, acknowledged_turn, labels, queue_draft, referenced_removals};
    use crate::chat::view_model::{Speaker, TranscriptItem, TranscriptProjection, Turn};
    use corv::{AcpAgentMessagePayload, AcpDispatchPayload, DiscussSessionId, DiscussStreamEvent};
    use gpui::{TestAppContext, VisualContext as _};
    use hermes::DiscussBridge;
    use tokio::runtime::Builder;

    #[test]
    fn only_removed_numbers_still_referenced_are_sent() {
        assert_eq!(
            referenced_removals("(image 1) and (image 12)", &[1, 2, 12]),
            vec![1, 12]
        );
    }

    #[test]
    fn edited_restored_draft_passes_exact_failed_ids_to_queue_boundary() {
        let ids = vec![4, 7];
        let accepted = queue_draft(
            "edited (image 1)".into(),
            vec![],
            &[1, 2],
            Some(&ids),
            |text, attachments, numbers, removed, failed_ids| {
                assert_eq!(text, "edited (image 1)");
                assert!(attachments.is_empty());
                assert!(numbers.is_empty());
                assert_eq!(removed, vec![1]);
                assert_eq!(failed_ids, Some(&[4, 7][..]));
                true
            },
        );
        assert!(accepted);
    }

    #[test]
    fn acknowledgement_keeps_dispatched_text_and_raw_recall_text() {
        let session = corv::DiscussSessionId::new();
        let turn = acknowledged_turn(
            session,
            1,
            2,
            3,
            "look\n\nAttached images, in order: 1) image 1.",
            "look".into(),
            vec![],
        )
        .unwrap();
        assert_eq!(turn.text, "look\n\nAttached images, in order: 1) image 1.");
        assert_eq!(turn.raw_text.as_deref(), Some("look"));
    }

    #[test]
    fn voice_acknowledgement_contains_only_dispatch_metadata() {
        let session = DiscussSessionId::new();
        let turn = crate::chat::view_model::AcknowledgedUserTurn::from_voice(session, 3, 8, 11, "audio/wav".into());
        assert_eq!(turn.session, session);
        assert_eq!(turn.generation, 3);
        assert_eq!(turn.event_offset, 8);
        assert_eq!(turn.dispatch_id, 11);
        assert_eq!(turn.audio_types, ["audio/wav"]);
        assert!(turn.text.is_empty());
        assert!(turn.raw_text.is_none());
        assert!(turn.images.is_empty());
    }

    #[test]
    fn acknowledged_dispatch_suppresses_exact_echo_and_recall_stays_raw() {
        let session = corv::DiscussSessionId::new();
        let raw = "look (image 1)";
        let sent = "look (image 1)\n\nAttached images, in order: 1) image 1.";
        let mut projection = TranscriptProjection::default();
        projection.consume_snapshot(session, 3, 0, 0, &[]);
        projection.acknowledge_outgoing(acknowledged_turn(session, 3, 0, 1, sent, raw.into(), vec![]).unwrap());
        let echo = Arc::new(DiscussStreamEvent::AgentMessage {
            discuss_session_id: session,
            acp_session_id: "provider-session".into(),
            turn_usage: None,
            turn_author: None,
            payload: AcpAgentMessagePayload::Dispatch {
                session_id: "provider-session".into(),
                dispatch: AcpDispatchPayload::Notification {
                    method: "session/update".into(),
                    params: serde_json::json!({"sessionId":"provider-session","update":{
                        "sessionUpdate":"user_message_chunk","content":{"type":"text","text":sent}
                    }}),
                },
            },
        });
        projection.consume_snapshot(session, 3, 0, 0, &[echo]);
        assert_eq!(
            projection
                .items()
                .iter()
                .filter(|item| matches!(
                    item,
                    TranscriptItem::Turn(Turn {
                        speaker: Speaker::User,
                        ..
                    })
                ))
                .count(),
            1
        );
        assert_eq!(projection.recall_history(), vec![raw.to_owned()]);
    }

    #[gpui::test]
    fn failed_voice_does_not_restore_or_change_the_draft(cx: &mut TestAppContext) {
        let runtime = Builder::new_current_thread().enable_all().build().unwrap();
        let bridge = DiscussBridge::new(None, None);
        let session = DiscussSessionId::new();
        cx.update(gpui_kit::init);
        let (composer, visual) = cx.add_window_view({
            let handle = runtime.handle().clone();
            move |window, cx| Composer::new(session, bridge, handle, vec![], Default::default(), window, cx)
        });
        visual.update_window_entity(&composer, |composer, window, cx| {
            composer
                .input
                .update(cx, |input, cx| input.set_value("draft", window, cx));
            composer.queue_event(
                hermes::QueueEvent::Finished {
                    id: 1,
                    generation: 1,
                    offset: 0,
                    outcome: hermes::QueueOutcome::Voice(hermes::VoiceOutcome::Failed {
                        reason: hermes::VoiceFailure::Failed,
                        submission: None,
                    }),
                },
                cx,
            );
            assert_eq!(composer.input.read(cx).value(), "draft");
            assert_eq!(composer.capture_error.as_deref(), Some(labels::VOICE_SEND_FAILED));
            assert!(composer.restored_failed_ids.is_none());
        });
    }

    #[gpui::test]
    fn failed_entry_identities_survive_editing_the_restored_draft(cx: &mut TestAppContext) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let bridge = hermes::DiscussBridge::new(None, None);
        let session = corv::DiscussSessionId::new();
        cx.update(gpui_kit::init);
        let (composer, visual) = cx.add_window_view({
            let handle = runtime.handle().clone();
            move |window, cx| super::Composer::new(session, bridge, handle, vec![], Default::default(), window, cx)
        });
        visual.update_window_entity(&composer, |composer, _, cx| {
            composer.queue_event(
                hermes::QueueEvent::Finished {
                    id: 9,
                    generation: 1,
                    offset: 0,
                    outcome: hermes::QueueOutcome::Failed {
                        text: "failed".into(),
                        count: 2,
                        entry_ids: vec![4, 7],
                        image_count: 0,
                    },
                },
                cx,
            );
        });
        visual.run_until_parked();
        visual.update_window_entity(&composer, |composer, window, cx| {
            assert_eq!(composer.input.read(cx).value(), "failed");
            composer
                .input
                .update(cx, |input, cx| input.set_value("edited".to_owned(), window, cx));
            let input = composer.input.clone();
            composer.handle_message_input_event(&input, &gpui_kit::component::input::InputEvent::Change, window, cx);
            assert_eq!(composer.restored_failed_ids.as_deref(), Some(&[4, 7][..]));
        });
    }

    #[gpui::test]
    fn submitting_recalled_draft_starts_a_fresh_traversal(cx: &mut TestAppContext) {
        let runtime = Builder::new_current_thread().enable_all().build().unwrap();
        let bridge = DiscussBridge::new(None, None);
        let session = DiscussSessionId::new();
        cx.update(gpui_kit::init);
        let (composer, visual) = cx.add_window_view({
            let handle = runtime.handle().clone();
            move |window, cx| Composer::new(session, bridge, handle, vec![], Default::default(), window, cx)
        });
        visual.update_window_entity(&composer, |composer, window, cx| {
            composer.set_recall_reader(|_| vec!["newest".into(), "older".into()]);
            composer.recall_history(false, window, cx);
            assert_eq!(composer.input.read(cx).value(), "newest");
            assert!(composer.pending_rows().is_empty());
            composer.submit_admitted_draft(window, cx);
            assert_eq!(composer.input.read(cx).value(), "");
            assert_eq!(composer.pending_rows(), vec![(1, "newest".into(), false)]);
            composer.recall_history(false, window, cx);
            assert_eq!(composer.input.read(cx).value(), "newest");
            composer.recall_history(true, window, cx);
            assert_eq!(composer.input.read(cx).value(), "");
            assert_eq!(composer.pending_rows(), vec![(1, "newest".into(), false)]);
            composer
                .input
                .update(cx, |input, cx| input.set_value("authored".to_owned(), window, cx));
            composer.recall_history(false, window, cx);
            assert_eq!(composer.input.read(cx).value(), "authored");
        });
    }

    #[gpui::test]
    fn failed_restore_exits_recall_and_protects_the_restored_draft(cx: &mut TestAppContext) {
        let runtime = Builder::new_current_thread().enable_all().build().unwrap();
        let bridge = DiscussBridge::new(None, None);
        let session = DiscussSessionId::new();
        cx.update(gpui_kit::init);
        let (composer, visual) = cx.add_window_view({
            let handle = runtime.handle().clone();
            move |window, cx| Composer::new(session, bridge, handle, vec![], Default::default(), window, cx)
        });
        visual.update_window_entity(&composer, |composer, window, cx| {
            composer.set_recall_reader(|_| vec!["failed".into()]);
            composer.recall_history(false, window, cx);
            composer.restored_failed_text = Some("failed".into());
            composer.restore_queue_input(Some(("failed".into(), vec![1], 0)), cx);
        });
        visual.run_until_parked();
        visual.update_window_entity(&composer, |composer, window, cx| {
            assert!(composer.recall.is_none());
            composer.recall_history(true, window, cx);
            assert_eq!(composer.input.read(cx).value(), "failed");
        });
    }
}
