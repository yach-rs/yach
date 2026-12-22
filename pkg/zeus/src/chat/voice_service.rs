//! Desktop voice boundary. Calls must never block the interface thread.
//!
//! Every callback reports its originating token; callers discard results for another token.
//! Diagnostics must never contain captured audio bytes or the text being spoken.

use std::sync::Arc;

use gpui::{App, Global};

/// Identifies one voice operation and its callbacks.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct VoiceToken(pub u64);

/// Authorization for a particular input mode.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PermissionState {
    Granted,
    Denied,
    Undetermined,
}

/// Why a voice operation could not proceed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum VoiceRefusal {
    /// The operation was cancelled.
    Cancelled,
    /// The requested capability is unavailable on this device.
    Unavailable,
    /// The required permission was denied.
    PermissionDenied,
    /// The required permission has not yet been determined.
    PermissionUndetermined,
    /// The platform operation failed.
    Failed,
}

/// A capture reached the 60 second or 4 MiB Yach-owned buffer bound.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LimitHit {
    Time,
    Bytes,
}

/// Capture completion; a limit requires discarding the recording.
pub enum CaptureOutcome {
    Wav(Vec<u8>),
    Cancelled,
    Limit(LimitHit),
    Refused(VoiceRefusal),
}

/// Dictation completion; a limit carries no text and must never insert text.
pub enum DictationOutcome {
    Text(String),
    Cancelled,
    Limit(LimitHit),
    Refused(VoiceRefusal),
}

/// Completion of local speech playback.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SpeechEnd {
    Finished,
    Stopped,
    Failed,
}

/// Completion callback carrying the token issued with the operation.
pub type VoiceDone<T> = Box<dyn FnOnce(VoiceToken, T) + Send + 'static>;

/// Bounded raw audio capture; permission is independent of dictation permission.
pub trait VoiceCapture: Send + Sync {
    /// Reports whether raw capture is available on this device.
    fn available(&self) -> bool;
    /// Reads raw capture permission without requesting it.
    fn permission(&self) -> PermissionState;
    /// Requests raw capture permission and reports the result with the originating token.
    fn request_permission(&self, token: VoiceToken, done: VoiceDone<PermissionState>);
    /// Starts capture for this token; `on_limit` reports a safety bound asynchronously.
    fn start(&self, token: VoiceToken, on_limit: VoiceDone<LimitHit>) -> Result<(), VoiceRefusal>;
    /// Finishes this capture asynchronously, returning its outcome through `done`.
    fn finish(&self, token: VoiceToken, done: VoiceDone<CaptureOutcome>);
    /// Cancels the capture associated with this token; discard stale callbacks.
    fn cancel(&self, token: VoiceToken);
}

/// OS dictation; its permission is queried separately from raw capture.
pub trait VoiceDictation: Send + Sync {
    /// Reports whether OS dictation is available on this device.
    fn available(&self) -> bool;
    /// Reads dictation permission without requesting it.
    fn permission(&self) -> PermissionState;
    /// Requests dictation permission and reports the result with the originating token.
    fn request_permission(&self, token: VoiceToken, done: VoiceDone<PermissionState>);
    /// Starts dictation for this token; `on_limit` reports a safety bound asynchronously.
    fn start(&self, token: VoiceToken, on_limit: VoiceDone<LimitHit>) -> Result<(), VoiceRefusal>;
    /// Finishes this dictation asynchronously, returning its outcome through `done`.
    fn finish(&self, token: VoiceToken, done: VoiceDone<DictationOutcome>);
    /// Cancels the dictation associated with this token; discard stale callbacks.
    fn cancel(&self, token: VoiceToken);
}

/// Device-local speech only: availability requires an established local voice or service.
/// Reply text must never leave the device for speech.
pub trait VoiceSpeech: Send + Sync {
    /// Reports whether device-local speech is available.
    fn available(&self) -> bool;
    /// Speaks the utterances locally and reports completion with the originating token.
    fn speak(&self, token: VoiceToken, utterances: Vec<String>, done: VoiceDone<SpeechEnd>);
    /// Stops the current speech operation.
    fn stop(&self);
}

/// Optional platform voice services supplied to every desktop window.
#[derive(Clone, Default)]
pub struct VoiceServices {
    pub capture: Option<Arc<dyn VoiceCapture>>,
    pub dictation: Option<Arc<dyn VoiceDictation>>,
    pub speech: Option<Arc<dyn VoiceSpeech>>,
}

struct InstalledVoiceServices(VoiceServices);

impl Global for InstalledVoiceServices {}

impl VoiceServices {
    /// Returns empty services when no platform services have been installed.
    pub(crate) fn global(cx: &App) -> VoiceServices {
        cx.try_global::<InstalledVoiceServices>()
            .map(|installed| installed.0.clone())
            .unwrap_or_default()
    }

    pub(crate) fn install(self, cx: &mut App) {
        cx.set_global(InstalledVoiceServices(self));
    }
}
