//! Mobile voice boundary.
//!
//! Platform main-thread work must be posted and never waited on there. Permission
//! requests, capture and dictation finalization, and speech wait only on their
//! calling worker. Native capture and buffered dictation enforce both 60 seconds
//! and 4 MiB, returning `Limit` and emitting `LimitReached` on a bound. Speech is
//! device-local only. Never log audio bytes or spoken text.

#[cfg(target_os = "android")]
mod android;
#[cfg(target_os = "ios")]
mod ios;

#[cfg(target_os = "android")]
use self::android as native;
#[cfg(target_os = "ios")]
use self::ios as native;
use std::sync::{Arc, Mutex};

use super::platform::Context;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PermissionKind {
    Capture,
    Dictation,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Permission {
    Granted,
    Denied,
    Undetermined,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LimitHit {
    Time,
    Bytes,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VoiceError {
    #[cfg(target_os = "ios")]
    Cancelled,
    Unavailable,
    PermissionDenied,
    #[cfg(target_os = "ios")]
    PermissionUndetermined,
    Failed,
}
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CaptureResult {
    Wav(Vec<u8>),
    Cancelled,
    Limit(LimitHit),
    Refused(VoiceError),
}
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum DictationResult {
    Text(String),
    Cancelled,
    Limit(LimitHit),
    Refused(VoiceError),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SpeakResult {
    Finished,
    Cancelled,
    Refused,
    Failed,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VoiceEvent {
    LimitReached(u64, LimitHit),
    Backgrounded,
}

type Notifier = Arc<dyn Fn(VoiceEvent) + Send + Sync>;
static NOTIFIER: Mutex<Option<Notifier>> = Mutex::new(None);

pub(crate) fn bind_events(notifier: Notifier) {
    if let Ok(mut slot) = NOTIFIER.lock() {
        *slot = Some(notifier);
    }
    #[cfg(target_os = "ios")]
    ios::bind();
}

pub(crate) fn emit(event: VoiceEvent) {
    let notifier = NOTIFIER.lock().ok().and_then(|slot| slot.clone());
    if let Some(notifier) = notifier {
        notifier(event);
    }
}

pub(crate) fn capture_available(ctx: Context) -> bool {
    native::capture_available(ctx)
}
pub(crate) fn dictation_available(ctx: Context) -> bool {
    native::dictation_available(ctx)
}
pub(crate) fn speech_available(ctx: Context) -> bool {
    native::speech_available(ctx)
}
pub(crate) fn permission(ctx: Context, kind: PermissionKind) -> Permission {
    native::permission(ctx, kind)
}
pub(crate) fn request_permission(ctx: Context, token: u64, kind: PermissionKind) -> Permission {
    native::request_permission(ctx, token, kind)
}
pub(crate) fn start_capture(ctx: Context, token: u64) -> Result<(), VoiceError> {
    native::start_capture(ctx, token)
}
pub(crate) fn finish_capture(ctx: Context, token: u64) -> CaptureResult {
    native::finish_capture(ctx, token)
}
pub(crate) fn start_dictation(ctx: Context, token: u64) -> Result<(), VoiceError> {
    native::start_dictation(ctx, token)
}
pub(crate) fn finish_dictation(ctx: Context, token: u64) -> DictationResult {
    native::finish_dictation(ctx, token)
}
pub(crate) fn cancel(ctx: Context, token: u64) {
    native::cancel(ctx, token);
}
pub(crate) fn speak(ctx: Context, token: u64, utterances: Vec<String>) -> SpeakResult {
    native::speak(ctx, token, utterances)
}
pub(crate) fn stop_speech(ctx: Context) {
    native::stop_speech(ctx);
}
