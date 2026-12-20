//! iOS voice bridge. Swift owns audio and completes each request once.

use std::ffi::{CString, c_char, c_void};
use std::sync::{Once, mpsc};

use super::super::platform::Context;
use super::{
    CaptureResult, DictationResult, LimitHit, Permission, PermissionKind, SpeakResult, VoiceError, VoiceEvent,
};

type Callback = extern "C" fn(*mut c_void, i32, *const u8, isize);
type Reply = (i32, Vec<u8>);

#[link(name = "YachBridge", kind = "framework")]
unsafe extern "C" {
    fn yach_ios_bind_voice_background_notifier(notify: extern "C" fn());
    fn yach_ios_voice_bind_limit(notify: extern "C" fn(u64, i32));
    fn yach_ios_voice_is_main_thread() -> bool;
    fn yach_ios_voice_call(operation: i32, token: u64, text: *const c_char, context: *mut c_void, done: Callback);
}

pub(super) fn bind() {
    static BIND: Once = Once::new();
    BIND.call_once(|| unsafe {
        yach_ios_bind_voice_background_notifier(backgrounded);
        yach_ios_voice_bind_limit(limit_reached);
    });
}

extern "C" fn backgrounded() {
    super::emit(VoiceEvent::Backgrounded);
}
extern "C" fn limit_reached(token: u64, hit: i32) {
    super::emit(VoiceEvent::LimitReached(
        token,
        if hit == 1 { LimitHit::Time } else { LimitHit::Bytes },
    ));
}

extern "C" fn completed(context: *mut c_void, status: i32, bytes: *const u8, length: isize) {
    let sender = unsafe { Box::from_raw(context.cast::<mpsc::Sender<Reply>>()) };
    let data = match usize::try_from(length) {
        Ok(n) if n > 0 && !bytes.is_null() => unsafe { std::slice::from_raw_parts(bytes, n) }.to_vec(),
        _ => Vec::new(),
    };
    let _ = sender.send((status, data));
}

fn call(operation: i32, token: u64, text: Option<&str>) -> Reply {
    // Never block the platform event loop, even if a caller violates the worker contract.
    if unsafe { yach_ios_voice_is_main_thread() } {
        return (9, Vec::new());
    }
    let text = match text.map(CString::new).transpose() {
        Ok(value) => value,
        Err(_) => return (9, Vec::new()),
    };
    let (sender, receiver) = mpsc::channel();
    let context = Box::into_raw(Box::new(sender)).cast();
    unsafe {
        yach_ios_voice_call(
            operation,
            token,
            text.as_ref().map_or(std::ptr::null(), |s| s.as_ptr()),
            context,
            completed,
        )
    };
    receiver.recv().unwrap_or((9, Vec::new()))
}

fn kind(kind: PermissionKind) -> u64 {
    if kind == PermissionKind::Capture { 0 } else { 1 }
}
fn permission_result(status: i32) -> Permission {
    match status {
        0 => Permission::Granted,
        1 => Permission::Denied,
        _ => Permission::Undetermined,
    }
}
fn error(status: i32) -> VoiceError {
    match status {
        1 => VoiceError::Cancelled,
        2 => VoiceError::Unavailable,
        3 => VoiceError::PermissionDenied,
        4 => VoiceError::PermissionUndetermined,
        _ => VoiceError::Failed,
    }
}
fn started(status: i32) -> Result<(), VoiceError> {
    if status == 0 { Ok(()) } else { Err(error(status)) }
}

pub(super) fn capture_available(_: Context) -> bool {
    call(0, 0, None).0 == 0
}
pub(super) fn dictation_available(_: Context) -> bool {
    call(1, 0, None).0 == 0
}
pub(super) fn speech_available(_: Context) -> bool {
    call(2, 0, None).0 == 0
}
pub(super) fn permission(_: Context, value: PermissionKind) -> Permission {
    permission_result(call(3, kind(value), None).0)
}
pub(super) fn request_permission(_: Context, _: u64, value: PermissionKind) -> Permission {
    permission_result(call(4, kind(value), None).0)
}
pub(super) fn start_capture(_: Context, token: u64) -> Result<(), VoiceError> {
    started(call(5, token, None).0)
}
pub(super) fn finish_capture(_: Context, token: u64) -> CaptureResult {
    match call(6, token, None) {
        (0, bytes) => CaptureResult::Wav(bytes),
        (1, _) => CaptureResult::Cancelled,
        (5, _) => CaptureResult::Limit(LimitHit::Time),
        (6, _) => CaptureResult::Limit(LimitHit::Bytes),
        (status, _) => CaptureResult::Refused(error(status)),
    }
}
pub(super) fn start_dictation(_: Context, token: u64) -> Result<(), VoiceError> {
    started(call(7, token, None).0)
}
pub(super) fn finish_dictation(_: Context, token: u64) -> DictationResult {
    match call(8, token, None) {
        (0, bytes) => {
            String::from_utf8(bytes).map_or(DictationResult::Refused(VoiceError::Failed), DictationResult::Text)
        }
        (1, _) => DictationResult::Cancelled,
        (5, _) => DictationResult::Limit(LimitHit::Time),
        (6, _) => DictationResult::Limit(LimitHit::Bytes),
        (status, _) => DictationResult::Refused(error(status)),
    }
}
pub(super) fn cancel(_: Context, token: u64) {
    let _ = call(9, token, None);
}
pub(super) fn speak(_: Context, token: u64, utterances: Vec<String>) -> SpeakResult {
    let Ok(text) = serde_json::to_string(&utterances) else {
        return SpeakResult::Failed;
    };
    match call(10, token, Some(&text)).0 {
        0 => SpeakResult::Finished,
        1 => SpeakResult::Cancelled,
        2 => SpeakResult::Refused,
        _ => SpeakResult::Failed,
    }
}
pub(super) fn stop_speech(_: Context) {
    let _ = call(11, 0, None);
}
