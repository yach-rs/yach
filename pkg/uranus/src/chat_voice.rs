//! Thread-independent state for one push-to-talk hold.

use std::sync::atomic::{AtomicU64, Ordering};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use corv::DiscussSessionId;
use hermes::{Call, HostBinding, VOICE_MIME_TYPE, VoiceAttachment};
use uuid::Uuid;

use crate::{CaptureOutcome, DictationOutcome, PermissionState, VoiceKind, VoiceRefusal, VoiceToken};

static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VoiceMode {
    Direct,
    Dictation,
}

impl VoiceMode {
    pub(crate) fn kind(self) -> VoiceKind {
        match self {
            Self::Direct => VoiceKind::Capture,
            Self::Dictation => VoiceKind::Dictation,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HoldState {
    Idle,
    Requesting,
    Recording,
    Finishing,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct VoiceBinding {
    pub(crate) instance: Uuid,
    pub(crate) session: DiscussSessionId,
    pub(crate) host: HostBinding,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StartPlan {
    RequestPermission(VoiceToken),
    Record(VoiceToken),
}

pub(crate) enum Completion {
    Voice { call: Call, binding: HostBinding },
    Discarded,
    Stale,
    Failed(VoiceRefusal),
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum DictationCompletion {
    Insert(String),
    Discarded,
    Failed(VoiceRefusal),
}

pub(crate) struct VoiceHold {
    mode: VoiceMode,
    state: HoldState,
    direct: bool,
    dictation: bool,
    token: Option<VoiceToken>,
    binding: Option<VoiceBinding>,
    awaiting_permission: bool,
    pub(crate) denied: bool,
}

impl VoiceHold {
    pub(crate) fn new() -> Self {
        Self {
            mode: VoiceMode::Direct,
            state: HoldState::Idle,
            direct: false,
            dictation: false,
            token: None,
            binding: None,
            awaiting_permission: false,
            denied: false,
        }
    }

    pub(crate) fn set_availability(&mut self, direct: bool, dictation: bool) {
        self.direct = direct;
        self.dictation = dictation;
        if self.state == HoldState::Idle && !self.available(self.mode) {
            self.mode = if direct {
                VoiceMode::Direct
            } else if dictation {
                VoiceMode::Dictation
            } else {
                VoiceMode::Direct
            };
        }
    }

    fn available(&self, mode: VoiceMode) -> bool {
        match mode {
            VoiceMode::Direct => self.direct,
            VoiceMode::Dictation => self.dictation,
        }
    }

    pub(crate) fn select_mode(&mut self, mode: VoiceMode) {
        if self.state == HoldState::Idle && self.available(mode) {
            self.mode = mode;
            self.denied = false;
        }
    }

    pub(crate) fn mode(&self) -> VoiceMode {
        self.mode
    }
    pub(crate) fn state(&self) -> HoldState {
        self.state
    }

    pub(crate) fn start(
        &mut self,
        binding: VoiceBinding,
        writable: bool,
        permission: PermissionState,
    ) -> Option<StartPlan> {
        if self.state != HoldState::Idle || !self.available(self.mode) || !writable {
            return None;
        }
        self.denied = permission == PermissionState::Denied;
        if self.denied {
            return None;
        }
        let token = VoiceToken(NEXT_TOKEN.fetch_add(1, Ordering::Relaxed));
        self.token = Some(token);
        self.binding = Some(binding);
        self.awaiting_permission = permission == PermissionState::Undetermined;
        self.state = HoldState::Requesting;
        Some(match permission {
            PermissionState::Undetermined => StartPlan::RequestPermission(token),
            PermissionState::Granted => StartPlan::Record(token),
            PermissionState::Denied => unreachable!(),
        })
    }

    pub(crate) fn permission_resolved(&mut self, token: VoiceToken, permission: PermissionState) {
        if self.state == HoldState::Requesting && self.awaiting_permission && self.token == Some(token) {
            self.denied = permission == PermissionState::Denied;
            self.interrupt();
        }
    }

    pub(crate) fn recording_started(&mut self, token: VoiceToken) {
        if self.state == HoldState::Requesting && !self.awaiting_permission && self.token == Some(token) {
            self.state = HoldState::Recording;
        }
    }

    pub(crate) fn finish(&mut self) -> Option<VoiceToken> {
        if self.state != HoldState::Recording {
            return None;
        }
        self.state = HoldState::Finishing;
        self.token
    }

    pub(crate) fn interrupt(&mut self) -> Option<VoiceToken> {
        self.state = HoldState::Idle;
        self.binding = None;
        self.awaiting_permission = false;
        self.token.take()
    }

    pub(crate) fn complete_capture(
        &mut self,
        token: VoiceToken,
        outcome: CaptureOutcome,
        current: &VoiceBinding,
        writable: bool,
        submission: Uuid,
    ) -> Completion {
        if self.state != HoldState::Finishing || self.token != Some(token) || self.mode != VoiceMode::Direct {
            return Completion::Stale;
        }
        let binding = self.binding.take();
        self.interrupt();
        let Some(binding) = binding.filter(|binding| writable && binding == current) else {
            return Completion::Stale;
        };
        match outcome {
            CaptureOutcome::Wav(bytes) => Completion::Voice {
                call: Call::Voice {
                    session: binding.session,
                    attachment: VoiceAttachment {
                        mime_type: VOICE_MIME_TYPE.into(),
                        data: STANDARD.encode(bytes),
                    },
                    submission: Some(submission),
                },
                binding: binding.host,
            },
            CaptureOutcome::Cancelled | CaptureOutcome::Limit(_) => Completion::Discarded,
            CaptureOutcome::Refused(reason) => Completion::Failed(reason),
        }
    }

    pub(crate) fn complete_dictation(&mut self, token: VoiceToken, outcome: DictationOutcome) -> DictationCompletion {
        if self.state != HoldState::Finishing || self.token != Some(token) || self.mode != VoiceMode::Dictation {
            return DictationCompletion::Discarded;
        }
        self.interrupt();
        match outcome {
            DictationOutcome::Text(text) => DictationCompletion::Insert(text),
            DictationOutcome::Cancelled | DictationOutcome::Limit(_) => DictationCompletion::Discarded,
            DictationOutcome::Refused(reason) => DictationCompletion::Failed(reason),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LimitHit;

    fn binding() -> VoiceBinding {
        VoiceBinding {
            instance: Uuid::new_v4(),
            session: DiscussSessionId::new(),
            host: HostBinding {
                generation: 1,
                host: "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"
                    .parse()
                    .unwrap(),
            },
        }
    }

    fn finishing(hold: &mut VoiceHold, binding: &VoiceBinding) -> VoiceToken {
        let Some(StartPlan::Record(token)) = hold.start(binding.clone(), true, PermissionState::Granted) else {
            panic!("expected recording")
        };
        hold.recording_started(token);
        assert_eq!(hold.finish(), Some(token));
        token
    }

    #[test]
    fn availability_and_permissions_are_checked_for_each_hold() {
        let mut hold = VoiceHold::new();
        let binding = binding();
        assert!(
            hold.start(binding.clone(), true, PermissionState::Granted)
                .is_none()
        );
        hold.set_availability(false, true);
        assert_eq!(hold.mode(), VoiceMode::Dictation);
        assert_eq!(hold.mode().kind(), VoiceKind::Dictation);
        assert!(
            hold.start(binding.clone(), false, PermissionState::Granted)
                .is_none()
        );
        assert!(
            hold.start(binding.clone(), true, PermissionState::Denied)
                .is_none()
        );
        assert!(hold.denied);
        let Some(StartPlan::RequestPermission(token)) =
            hold.start(binding.clone(), true, PermissionState::Undetermined)
        else {
            panic!("expected permission")
        };
        hold.recording_started(token);
        assert_eq!(hold.state(), HoldState::Requesting);
        hold.permission_resolved(token, PermissionState::Granted);
        assert_eq!(hold.state(), HoldState::Idle);
        assert!(matches!(
            hold.start(binding.clone(), true, PermissionState::Granted),
            Some(StartPlan::Record(_))
        ));
        hold.interrupt();
        hold.set_availability(true, true);
        hold.select_mode(VoiceMode::Direct);
        assert_eq!(hold.mode().kind(), VoiceKind::Capture);
    }

    #[test]
    fn capture_is_one_bound_voice_call_and_cannot_repeat() {
        let mut hold = VoiceHold::new();
        hold.set_availability(true, true);
        assert_eq!(hold.mode(), VoiceMode::Direct);
        let binding = binding();
        let token = finishing(&mut hold, &binding);
        let submission = Uuid::new_v4();
        let Completion::Voice {
            call:
                Call::Voice {
                    session,
                    attachment,
                    submission: sent,
                },
            binding: host,
        } = hold.complete_capture(token, CaptureOutcome::Wav(vec![1, 2, 3]), &binding, true, submission)
        else {
            panic!("expected voice")
        };
        assert_eq!(session, binding.session);
        assert_eq!(host, binding.host);
        assert_eq!(attachment.mime_type, VOICE_MIME_TYPE);
        assert_eq!(attachment.data, "AQID");
        assert_eq!(sent, Some(submission));
        assert!(matches!(
            hold.complete_capture(token, CaptureOutcome::Wav(vec![1]), &binding, true, submission),
            Completion::Stale
        ));
    }

    #[test]
    fn capture_rejects_changed_origin_and_interruption() {
        let original = binding();
        let mut hold = VoiceHold::new();
        hold.set_availability(true, false);
        let mut changed = original.clone();
        changed.instance = Uuid::new_v4();
        let mut generation = original.clone();
        generation.host.generation += 1;
        let mut session = original.clone();
        session.session = DiscussSessionId::new();
        let mut host = original.clone();
        host.host.host = "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c"
            .parse()
            .unwrap();
        for (current, writable) in [
            (&changed, true),
            (&generation, true),
            (&session, true),
            (&host, true),
            (&original, false),
        ] {
            let token = finishing(&mut hold, &original);
            assert!(matches!(
                hold.complete_capture(token, CaptureOutcome::Wav(vec![1]), current, writable, Uuid::nil()),
                Completion::Stale
            ));
        }
        let token = finishing(&mut hold, &original);
        assert_eq!(hold.interrupt(), Some(token));
        assert!(matches!(
            hold.complete_capture(token, CaptureOutcome::Wav(vec![1]), &original, true, Uuid::nil()),
            Completion::Stale
        ));
        let current = finishing(&mut hold, &original);
        assert_ne!(token, current);
        assert!(matches!(
            hold.complete_capture(token, CaptureOutcome::Wav(vec![1]), &original, true, Uuid::nil()),
            Completion::Stale
        ));
        assert_eq!(hold.state(), HoldState::Finishing);
        hold.interrupt();
    }

    #[test]
    fn limits_cancellation_and_refusal_never_produce_content() {
        let binding = binding();
        let mut hold = VoiceHold::new();
        hold.set_availability(true, true);
        for limit in [LimitHit::Time, LimitHit::Bytes] {
            let token = finishing(&mut hold, &binding);
            assert!(matches!(
                hold.complete_capture(token, CaptureOutcome::Limit(limit), &binding, true, Uuid::nil()),
                Completion::Discarded
            ));
        }
        let token = finishing(&mut hold, &binding);
        assert!(matches!(
            hold.complete_capture(
                token,
                CaptureOutcome::Refused(VoiceRefusal::Failed),
                &binding,
                true,
                Uuid::nil()
            ),
            Completion::Failed(VoiceRefusal::Failed)
        ));
        let token = finishing(&mut hold, &binding);
        assert!(matches!(
            hold.complete_capture(token, CaptureOutcome::Cancelled, &binding, true, Uuid::nil()),
            Completion::Discarded
        ));
        hold.select_mode(VoiceMode::Dictation);
        for limit in [LimitHit::Time, LimitHit::Bytes] {
            let token = finishing(&mut hold, &binding);
            assert_eq!(
                hold.complete_dictation(token, DictationOutcome::Limit(limit)),
                DictationCompletion::Discarded
            );
        }
        let token = finishing(&mut hold, &binding);
        assert_eq!(
            hold.complete_dictation(token, DictationOutcome::Cancelled),
            DictationCompletion::Discarded
        );
        let token = finishing(&mut hold, &binding);
        assert_eq!(
            hold.complete_dictation(token, DictationOutcome::Refused(VoiceRefusal::Failed)),
            DictationCompletion::Failed(VoiceRefusal::Failed)
        );
        let token = finishing(&mut hold, &binding);
        hold.interrupt();
        assert_eq!(
            hold.complete_dictation(token, DictationOutcome::Text("late".into())),
            DictationCompletion::Discarded
        );
        let token = finishing(&mut hold, &binding);
        assert_eq!(
            hold.complete_dictation(token, DictationOutcome::Text("hello".into())),
            DictationCompletion::Insert("hello".into())
        );
    }
}
