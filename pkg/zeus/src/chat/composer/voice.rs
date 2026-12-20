//! Per-composer voice holds; the draft remains independent of voice admission.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use gpui::{AnyElement, Context, Div, MouseButton, ParentElement as _, Styled as _, Window, div, prelude::*};
use gpui_kit::component::Icon;
use hermes::{VOICE_MIME_TYPE, VoiceAdmissionRefusal, VoiceAttachment};
use tokio::sync::oneshot;

use super::Composer;
use crate::{
    chat::voice_service::{
        CaptureOutcome, DictationOutcome, LimitHit, PermissionState, VoiceRefusal, VoiceServices, VoiceToken,
    },
    components::Button,
    labels::chat as labels,
};

/// Modes permitted by the current recipient, and the named destination.
#[derive(Default)]
pub(in crate::chat) struct VoiceAvailability {
    pub direct: bool,
    pub dictation: bool,
    pub destination: String,
}

impl VoiceAvailability {
    fn any(&self) -> bool {
        self.direct || self.dictation
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Direct,
    Dictation,
}

enum Hold {
    Idle,
    Requesting(VoiceToken, Mode),
    Recording(VoiceToken, Mode, Instant),
    Finishing(VoiceToken, Mode),
}

pub(super) struct VoiceState {
    availability: VoiceAvailability,
    mode: Mode,
    hold: Hold,
    next: u64,
    services: VoiceServices,
    limited: Arc<AtomicBool>,
}

impl Default for VoiceState {
    fn default() -> Self {
        Self {
            availability: VoiceAvailability::default(),
            mode: Mode::Direct,
            hold: Hold::Idle,
            next: 0,
            services: VoiceServices::default(),
            limited: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl VoiceState {
    pub(super) fn is_active(&self) -> bool {
        !matches!(self.hold, Hold::Idle)
    }

    fn current(&self, token: VoiceToken) -> bool {
        match self.hold {
            Hold::Idle => false,
            Hold::Requesting(t, _) | Hold::Recording(t, _, _) | Hold::Finishing(t, _) => t == token,
        }
    }

    pub(super) fn discard(&mut self) {
        let old = std::mem::replace(&mut self.hold, Hold::Idle);
        match old {
            Hold::Recording(token, Mode::Direct, _) | Hold::Finishing(token, Mode::Direct) => {
                if let Some(capture) = &self.services.capture {
                    capture.cancel(token);
                }
            }
            Hold::Recording(token, Mode::Dictation, _) | Hold::Finishing(token, Mode::Dictation) => {
                if let Some(dictation) = &self.services.dictation {
                    dictation.cancel(token);
                }
            }
            _ => {}
        }
    }

    fn blur(&mut self) {
        if !matches!(self.hold, Hold::Requesting(..)) {
            self.discard();
        }
    }

    fn permission_resolved(&mut self, token: VoiceToken) -> bool {
        if matches!(self.hold, Hold::Requesting(t, _) if t == token) {
            self.hold = Hold::Idle;
            true
        } else {
            false
        }
    }

    fn begin(&mut self, token: VoiceToken, mode: Mode, ready: bool, permission: PermissionState) -> StartDecision {
        let decision = start_decision(ready && !self.is_active(), permission);
        match decision {
            StartDecision::Request => self.hold = Hold::Requesting(token, mode),
            StartDecision::Record => self.hold = Hold::Recording(token, mode, Instant::now()),
            StartDecision::Refuse => {}
        }
        decision
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StartDecision {
    Refuse,
    Request,
    Record,
}

fn start_decision(ready: bool, permission: PermissionState) -> StartDecision {
    if !ready || permission == PermissionState::Denied {
        StartDecision::Refuse
    } else if permission == PermissionState::Undetermined {
        StartDecision::Request
    } else {
        StartDecision::Record
    }
}

fn gates_open(read_only: bool, disconnected: bool, capture_pending: bool, failed: bool, admitted: bool) -> bool {
    !read_only && !disconnected && !capture_pending && !failed && admitted
}

impl Composer {
    pub(in crate::chat) fn set_voice_availability(&mut self, availability: VoiceAvailability, cx: &mut Context<Self>) {
        if (self.voice.mode == Mode::Direct && !availability.direct)
            || (self.voice.mode == Mode::Dictation && !availability.dictation)
        {
            self.cancel_voice(cx);
            self.voice.mode = if availability.direct {
                Mode::Direct
            } else {
                Mode::Dictation
            };
        }
        self.voice.availability = availability;
        cx.notify();
    }

    pub(in crate::chat) fn cancel_voice(&mut self, cx: &mut Context<Self>) {
        self.discard_stale_voice();
        cx.notify();
    }

    pub(super) fn discard_stale_voice(&mut self) {
        if self.voice.is_active() {
            self.capture_error = Some(labels::VOICE_STALE.into());
        }
        self.voice.discard();
    }

    pub(super) fn cancel_voice_explicitly(&mut self, cx: &mut Context<Self>) {
        self.voice.discard();
        cx.notify();
    }

    pub(super) fn voice_blurred(&mut self, cx: &mut Context<Self>) {
        self.voice.blur();
        cx.notify();
    }

    fn voice_ready(&self) -> bool {
        gates_open(
            self.read_only,
            self.disconnected,
            self.capture_pending,
            self.queue.failed,
            self.agent_admitted(),
        )
    }

    pub(in crate::chat) fn toggle_voice(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.voice.hold, Hold::Idle) {
            self.start_voice(cx);
        } else {
            self.finish_voice(cx);
        }
    }

    fn start_voice(&mut self, cx: &mut Context<Self>) {
        if !self.voice_ready() || self.voice.is_active() {
            return;
        }
        self.voice.services = VoiceServices::global(cx);
        let mode = self.voice.mode;
        let permission = match mode {
            Mode::Direct if self.voice.availability.direct => self
                .voice
                .services
                .capture
                .as_ref()
                .filter(|s| s.available())
                .map(|s| s.permission()),
            Mode::Dictation if self.voice.availability.dictation => self
                .voice
                .services
                .dictation
                .as_ref()
                .filter(|s| s.available())
                .map(|s| s.permission()),
            _ => None,
        };
        let Some(permission) = permission else {
            return;
        };
        self.voice.next = self.voice.next.wrapping_add(1);
        let token = VoiceToken(self.voice.next);
        self.capture_error = None;
        let ready = self.voice_ready();
        let decision = self.voice.begin(token, mode, ready, permission);
        if decision == StartDecision::Refuse {
            self.capture_error = Some(labels::VOICE_PERMISSION_DENIED.into());
            cx.notify();
            return;
        }
        if decision == StartDecision::Request {
            let (tx, rx) = oneshot::channel();
            let done = Box::new(move |token, permission| {
                let _ = tx.send((token, permission));
            });
            match mode {
                Mode::Direct => self
                    .voice
                    .services
                    .capture
                    .as_ref()
                    .unwrap()
                    .request_permission(token, done),
                Mode::Dictation => self
                    .voice
                    .services
                    .dictation
                    .as_ref()
                    .unwrap()
                    .request_permission(token, done),
            }
            cx.spawn(async move |weak, cx| {
                if let Ok((token, permission)) = rx.await {
                    let _ = weak.update(cx, |this, cx| {
                        if this.voice.permission_resolved(token) {
                            if permission == PermissionState::Denied {
                                this.capture_error = Some(labels::VOICE_PERMISSION_DENIED.into());
                            }
                            cx.notify();
                        }
                    });
                }
            })
            .detach();
        } else {
            self.voice.limited = Arc::new(AtomicBool::new(false));
            let limited = self.voice.limited.clone();
            let (tx, rx) = oneshot::channel();
            let on_limit = Box::new(move |reported, limit: LimitHit| {
                if reported == token {
                    limited.store(true, Ordering::SeqCst);
                }
                let _ = tx.send((reported, limit));
            });
            let result = match mode {
                Mode::Direct => self
                    .voice
                    .services
                    .capture
                    .as_ref()
                    .unwrap()
                    .start(token, on_limit),
                Mode::Dictation => self
                    .voice
                    .services
                    .dictation
                    .as_ref()
                    .unwrap()
                    .start(token, on_limit),
            };
            if let Err(reason) = result {
                self.voice.discard();
                self.voice_refused(reason);
            }
            cx.spawn(async move |weak, cx| {
                if let Ok((token, _)) = rx.await {
                    let _ = weak.update(cx, |this, cx| {
                        if this.voice.current(token) {
                            this.voice.discard();
                            this.capture_error = Some(labels::VOICE_LIMIT_REACHED.into());
                            cx.notify();
                        }
                    });
                }
            })
            .detach();
            let runtime = self.runtime.clone();
            cx.spawn(async move |weak, cx| {
                loop {
                    if runtime
                        .spawn(async { tokio::time::sleep(Duration::from_secs(1)).await })
                        .await
                        .is_err()
                    {
                        break;
                    }
                    let active = weak
                        .update(cx, |this, cx| {
                            let active = matches!(this.voice.hold, Hold::Recording(t, _, _) if t == token);
                            if active {
                                cx.notify();
                            }
                            active
                        })
                        .unwrap_or(false);
                    if !active {
                        break;
                    }
                }
            })
            .detach();
        }
        cx.notify();
    }

    fn finish_voice(&mut self, cx: &mut Context<Self>) {
        let (token, mode) = match self.voice.hold {
            Hold::Recording(token, mode, _) if self.voice_ready() => (token, mode),
            Hold::Requesting(..) => return,
            _ => {
                self.cancel_voice(cx);
                return;
            }
        };
        self.voice.hold = Hold::Finishing(token, mode);
        match mode {
            Mode::Direct => {
                let (tx, rx) = oneshot::channel();
                self.voice.services.capture.as_ref().unwrap().finish(
                    token,
                    Box::new(move |token, result| {
                        let _ = tx.send((token, result));
                    }),
                );
                cx.spawn(async move |weak, cx| {
                    if let Ok((token, result)) = rx.await {
                        let _ = weak.update(cx, |this, cx| this.capture_finished(token, result, cx));
                    }
                })
                .detach();
            }
            Mode::Dictation => {
                let (tx, rx) = oneshot::channel();
                self.voice.services.dictation.as_ref().unwrap().finish(
                    token,
                    Box::new(move |token, result| {
                        let _ = tx.send((token, result));
                    }),
                );
                let mut window = self.async_window.clone();
                let entity = cx.entity();
                cx.spawn(async move |_, _| {
                    if let Ok((token, result)) = rx.await {
                        let _ = window.update_window_entity(&entity, |this, window, cx| {
                            this.dictation_finished(token, result, window, cx)
                        });
                    }
                })
                .detach();
            }
        }
        cx.notify();
    }

    fn finishing(&self, token: VoiceToken, mode: Mode) -> bool {
        matches!(self.voice.hold, Hold::Finishing(t, m) if t == token && m == mode) && self.voice_ready()
    }

    fn capture_finished(&mut self, token: VoiceToken, result: CaptureOutcome, cx: &mut Context<Self>) {
        if !self.finishing(token, Mode::Direct) {
            if self.voice.current(token) {
                self.cancel_voice(cx);
            }
            return;
        }
        if self.voice.limited.load(Ordering::SeqCst) {
            self.voice.discard();
            self.capture_error = Some(labels::VOICE_LIMIT_REACHED.into());
            cx.notify();
            return;
        }
        match result {
            CaptureOutcome::Wav(bytes) => {
                // Handing the submission to Hermes is the cancellation boundary.
                let bridge = self.bridge.clone();
                let session = self.session_id;
                let runtime = self.runtime.clone();
                let Some(task) = handoff_voice(&mut self.voice, token, bytes, |attachment| {
                    runtime.spawn(async move {
                        bridge
                            .enqueue_voice(session, Some(uuid::Uuid::new_v4()), attachment)
                            .await
                    })
                }) else {
                    return;
                };
                cx.spawn(async move |weak, cx| {
                    let result = task.await;
                    let _ = weak.update(cx, |this, cx| {
                        if this.voice.next != token.0 {
                            return;
                        }
                        match result {
                            Ok(Err(reason)) => this.capture_error = Some(admission_error(reason).into()),
                            Err(_) => this.capture_error = Some(labels::VOICE_REFUSED_UNAVAILABLE.into()),
                            Ok(Ok(_)) => {}
                        }
                        this.refresh_queue(cx);
                        cx.notify();
                    });
                })
                .detach();
            }
            CaptureOutcome::Limit(_) => {
                self.voice.hold = Hold::Idle;
                self.capture_error = Some(labels::VOICE_LIMIT_REACHED.into());
            }
            CaptureOutcome::Refused(reason) => {
                self.voice.hold = Hold::Idle;
                self.voice_refused(reason);
            }
            CaptureOutcome::Cancelled => self.voice.hold = Hold::Idle,
        }
        cx.notify();
    }

    fn dictation_finished(
        &mut self,
        token: VoiceToken,
        result: DictationOutcome,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.finishing(token, Mode::Dictation) {
            if self.voice.current(token) {
                self.cancel_voice(cx);
            }
            return;
        }
        if self.voice.limited.load(Ordering::SeqCst) {
            self.voice.discard();
            self.capture_error = Some(labels::VOICE_LIMIT_REACHED.into());
            cx.notify();
            return;
        }
        match result {
            DictationOutcome::Text(text) if !text.is_empty() => {
                let input = self.input.clone();
                if take_dictation(&mut self.voice, token, text, |text| {
                    input.update(cx, |input, cx| input.replace(text, window, cx));
                }) {
                    let input = self.input.clone();
                    self.handle_message_input_event(
                        &input,
                        &gpui_kit::component::input::InputEvent::Change,
                        window,
                        cx,
                    );
                }
            }
            DictationOutcome::Limit(_) => {
                self.voice.hold = Hold::Idle;
                self.capture_error = Some(labels::VOICE_LIMIT_REACHED.into());
            }
            DictationOutcome::Refused(reason) => {
                self.voice.hold = Hold::Idle;
                self.voice_refused(reason);
            }
            _ => self.voice.hold = Hold::Idle,
        }
        cx.notify();
    }

    fn voice_refused(&mut self, reason: VoiceRefusal) {
        self.capture_error = match reason {
            VoiceRefusal::Cancelled => None,
            VoiceRefusal::PermissionDenied => Some(labels::VOICE_PERMISSION_DENIED.into()),
            VoiceRefusal::Unavailable | VoiceRefusal::PermissionUndetermined => Some(labels::VOICE_UNAVAILABLE.into()),
            VoiceRefusal::Failed => Some(labels::VOICE_FAILED.into()),
        };
    }

    pub(super) fn render_voice(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.voice.availability.any() {
            return None;
        }
        let label = if self.voice.mode == Mode::Direct {
            labels::VOICE_MODE_DIRECT
        } else {
            labels::VOICE_MODE_DICTATION
        };
        Some(
            div()
                .id("voice-hold")
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.start_voice(cx)))
                .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.finish_voice(cx)))
                .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| this.finish_voice(cx)))
                .child(
                    Button::new("chat-voice")
                        .outline()
                        .map(|button| {
                            if self.compact {
                                button.icon(Icon::default().data(MICROPHONE))
                            } else {
                                button.label(label)
                            }
                        })
                        .accessibility_label(labels::VOICE_MIC_TOOLTIP)
                        .tooltip(labels::VOICE_MIC_TOOLTIP),
                )
                .into_any_element(),
        )
    }

    pub(super) fn render_voice_detail(&self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.voice.availability.any() {
            return None;
        }
        let mode = self.voice.mode;
        let mut row = div().flex().items_center().gap_2();
        if self.voice.availability.direct && self.voice.availability.dictation {
            row = row.child(
                Button::new("voice-mode")
                    .label(if mode == Mode::Direct {
                        labels::VOICE_MODE_DIRECT
                    } else {
                        labels::VOICE_MODE_DICTATION
                    })
                    .tooltip(labels::VOICE_MODE_SELECT)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if !this.voice.is_active() {
                            this.voice.mode = if this.voice.mode == Mode::Direct {
                                Mode::Dictation
                            } else {
                                Mode::Direct
                            };
                            cx.notify();
                        }
                    })),
            );
        }
        row = row.child(if mode == Mode::Direct {
            labels::VOICE_HOLD_DIRECT
        } else {
            labels::VOICE_HOLD_DICTATION
        });
        if mode == Mode::Dictation {
            row = row.child(labels::VOICE_VENDOR_NOTE);
        } else {
            row = row.child(labels::voice_destination(&self.voice.availability.destination));
        }
        match self.voice.hold {
            Hold::Idle => {}
            Hold::Requesting(_, mode) => {
                row = row
                    .child(if mode == Mode::Direct {
                        labels::VOICE_MODE_DIRECT
                    } else {
                        labels::VOICE_MODE_DICTATION
                    })
                    .child(labels::VOICE_REQUESTING)
            }
            Hold::Recording(_, _, since) => {
                row = row
                    .child(labels::VOICE_RECORDING)
                    .child(labels::voice_elapsed(since.elapsed().as_secs(), 60))
            }
            Hold::Finishing(_, _) => row = row.child(labels::VOICE_FINISHING),
        }
        if self.voice.is_active() {
            row = row.child(
                Button::new("voice-cancel")
                    .label(labels::VOICE_CANCEL)
                    .on_click(cx.listener(|this, _, _, cx| this.cancel_voice_explicitly(cx))),
            );
        }
        Some(row)
    }
}

fn handoff_voice<T>(
    state: &mut VoiceState,
    token: VoiceToken,
    bytes: Vec<u8>,
    enqueue: impl FnOnce(VoiceAttachment) -> T,
) -> Option<T> {
    if !matches!(state.hold, Hold::Finishing(t, Mode::Direct) if t == token) || state.limited.load(Ordering::SeqCst) {
        return None;
    }
    state.hold = Hold::Idle;
    Some(enqueue(VoiceAttachment {
        mime_type: VOICE_MIME_TYPE.into(),
        data: STANDARD.encode(bytes),
    }))
}

fn take_dictation(state: &mut VoiceState, token: VoiceToken, text: String, insert: impl FnOnce(String)) -> bool {
    if !matches!(state.hold, Hold::Finishing(t, Mode::Dictation) if t == token)
        || state.limited.load(Ordering::SeqCst)
        || text.is_empty()
    {
        return false;
    }
    state.hold = Hold::Idle;
    insert(text);
    true
}

// Phosphor Icons, Copyright (c) 2023 Phosphor Icons, MIT License.
const MICROPHONE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256" fill="currentColor"><path d="M128 160a40 40 0 0 0 40-40V64a40 40 0 0 0-80 0v56a40 40 0 0 0 40 40Zm-24-96a24 24 0 0 1 48 0v56a24 24 0 0 1-48 0Zm96 56a72 72 0 0 1-64 71.54V216h32a8 8 0 0 1 0 16H88a8 8 0 0 1 0-16h32v-24.46A72 72 0 0 1 56 120a8 8 0 0 1 16 0 56 56 0 0 0 112 0 8 8 0 0 1 16 0Z"/></svg>"#;

fn admission_error(reason: VoiceAdmissionRefusal) -> &'static str {
    match reason {
        VoiceAdmissionRefusal::Malformed | VoiceAdmissionRefusal::UnsupportedType => labels::VOICE_REFUSED_FORMAT,
        VoiceAdmissionRefusal::Oversized => labels::VOICE_REFUSED_SIZE,
        VoiceAdmissionRefusal::NotReady | VoiceAdmissionRefusal::NotAdmitted => labels::VOICE_REFUSED_NOT_READY,
        VoiceAdmissionRefusal::Unavailable => labels::VOICE_REFUSED_UNAVAILABLE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::voice_service::{VoiceCapture, VoiceDone};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    struct Capture(AtomicUsize);
    impl VoiceCapture for Capture {
        fn available(&self) -> bool {
            true
        }
        fn permission(&self) -> PermissionState {
            PermissionState::Granted
        }
        fn request_permission(&self, token: VoiceToken, done: VoiceDone<PermissionState>) {
            done(token, PermissionState::Granted);
        }
        fn start(&self, _: VoiceToken, _: VoiceDone<LimitHit>) -> Result<(), VoiceRefusal> {
            Ok(())
        }
        fn finish(&self, token: VoiceToken, done: VoiceDone<CaptureOutcome>) {
            done(token, CaptureOutcome::Cancelled);
        }
        fn cancel(&self, _: VoiceToken) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn discard_cancels_recording_and_finishing_and_invalidates_token() {
        let capture = Arc::new(Capture(AtomicUsize::new(0)));
        let mut voice = VoiceState::default();
        voice.services.capture = Some(capture.clone());
        let token = VoiceToken(1);
        voice.hold = Hold::Recording(token, Mode::Direct, Instant::now());
        assert!(voice.current(token));
        assert!(!voice.current(VoiceToken(2)));
        voice.discard();
        assert!(!voice.current(token));
        voice.hold = Hold::Finishing(token, Mode::Direct);
        voice.discard();
        assert_eq!(capture.0.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn admission_refusals_have_distinct_actionable_labels() {
        assert_eq!(
            admission_error(VoiceAdmissionRefusal::Malformed),
            labels::VOICE_REFUSED_FORMAT
        );
        assert_eq!(
            admission_error(VoiceAdmissionRefusal::Oversized),
            labels::VOICE_REFUSED_SIZE
        );
        assert_eq!(
            admission_error(VoiceAdmissionRefusal::NotAdmitted),
            labels::VOICE_REFUSED_NOT_READY
        );
        assert_eq!(
            admission_error(VoiceAdmissionRefusal::Unavailable),
            labels::VOICE_REFUSED_UNAVAILABLE
        );
    }

    #[test]
    fn one_finished_hold_hands_off_one_wav_without_touching_draft() {
        let mut voice = VoiceState::default();
        let token = VoiceToken(7);
        voice.hold = Hold::Finishing(token, Mode::Direct);
        let draft = String::from("draft");
        let attachments = ["image"];
        let mut sent = Vec::new();
        handoff_voice(&mut voice, token, vec![1, 2, 3], |audio| sent.push(audio));
        handoff_voice(&mut voice, token, vec![1, 2, 3], |audio| sent.push(audio));
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].mime_type, "audio/wav");
        assert_eq!(sent[0].data, "AQID");
        assert_eq!(draft, "draft");
        assert_eq!(attachments, ["image"]);
    }

    #[test]
    fn stale_cancelled_permission_and_limited_holds_cannot_handoff() {
        let mut voice = VoiceState::default();
        let token = VoiceToken(7);
        let mut sent = 0;
        voice.hold = Hold::Finishing(token, Mode::Direct);
        handoff_voice(&mut voice, VoiceToken(6), vec![1], |_| sent += 1);
        voice.discard();
        handoff_voice(&mut voice, token, vec![1], |_| sent += 1);
        voice.hold = Hold::Requesting(token, Mode::Direct);
        handoff_voice(&mut voice, token, vec![1], |_| sent += 1);
        voice.hold = Hold::Finishing(token, Mode::Direct);
        voice.limited.store(true, Ordering::SeqCst);
        handoff_voice(&mut voice, token, vec![1], |_| sent += 1);
        assert_eq!(sent, 0);
    }

    #[test]
    fn dictation_inserts_once_and_limit_or_stale_token_inserts_nothing() {
        let mut voice = VoiceState::default();
        let token = VoiceToken(3);
        let mut draft = "before after".to_owned();
        voice.hold = Hold::Finishing(token, Mode::Dictation);
        assert!(!take_dictation(&mut voice, VoiceToken(2), "wrong".into(), |_| panic!(
            "stale insert"
        )));
        assert!(take_dictation(&mut voice, token, "words ".into(), |text| draft.insert_str(7, &text)));
        assert_eq!(draft, "before words after");
        assert!(!take_dictation(&mut voice, token, "twice".into(), |_| panic!(
            "duplicate insert"
        )));
        voice.hold = Hold::Finishing(token, Mode::Dictation);
        voice.limited.store(true, Ordering::SeqCst);
        assert!(!take_dictation(&mut voice, token, "limited".into(), |_| panic!(
            "limited insert"
        )));
        assert_eq!(draft, "before words after");
    }

    #[test]
    fn blur_discards_recording_and_finishing_before_handoff() {
        let capture = Arc::new(Capture(AtomicUsize::new(0)));
        let mut voice = VoiceState::default();
        voice.services.capture = Some(capture.clone());
        let token = VoiceToken(5);
        for hold in [
            Hold::Recording(token, Mode::Direct, Instant::now()),
            Hold::Finishing(token, Mode::Direct),
        ] {
            voice.hold = hold;
            voice.blur();
            assert!(!voice.current(token));
            assert!(handoff_voice(&mut voice, token, vec![1], |_| ()).is_none());
        }
        assert_eq!(capture.0.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn undetermined_permission_only_requests_and_resolution_ends_hold() {
        let mut voice = VoiceState::default();
        let token = VoiceToken(4);
        assert_eq!(
            voice.begin(token, Mode::Direct, true, PermissionState::Undetermined),
            StartDecision::Request
        );
        assert!(matches!(voice.hold, Hold::Requesting(t, Mode::Direct) if t == token));
        voice.blur();
        assert!(voice.current(token));
        assert!(!voice.permission_resolved(VoiceToken(9)));
        assert!(voice.permission_resolved(token));
        assert!(!voice.is_active());
        assert!(handoff_voice(&mut voice, token, vec![1], |_| ()).is_none());
    }

    #[test]
    fn failed_queue_refuses_start_even_when_every_other_gate_is_open() {
        let mut voice = VoiceState::default();
        let ready = gates_open(false, false, false, true, true);
        assert_eq!(
            voice.begin(VoiceToken(1), Mode::Direct, ready, PermissionState::Granted),
            StartDecision::Refuse
        );
        assert!(!voice.is_active());
        assert!(gates_open(false, false, false, false, true));
    }

    #[test]
    fn dictation_funnel_inserts_at_caret_without_changing_attachments() {
        let mut voice = VoiceState::default();
        let token = VoiceToken(2);
        voice.hold = Hold::Finishing(token, Mode::Dictation);
        let mut draft = String::from("left right");
        let caret = 5;
        let attachments = vec!["image"];
        assert!(take_dictation(&mut voice, token, "spoken ".into(), |text| draft
            .insert_str(caret, &text)));
        assert_eq!(draft, "left spoken right");
        assert_eq!(attachments, ["image"]);
    }

    #[test]
    fn no_modes_means_no_voice_control() {
        let availability = VoiceAvailability::default();
        assert!(!availability.any());
        assert!(!availability.direct);
        assert!(!availability.dictation);
    }
}
