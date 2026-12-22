//! Android voice calls and lifecycle notifications.

use jni::{
    EnvUnowned, JValue, jni_sig, jni_str,
    objects::{JByteArray, JClass, JObjectArray, JString},
};

use super::super::platform::{Context, with_activity};
use super::{
    CaptureResult, DictationResult, LimitHit, Permission, PermissionKind, SpeakResult, VoiceError, VoiceEvent, emit,
};

#[unsafe(no_mangle)]
extern "system" fn Java_me_yach_mobile_YachActivity_voiceEvent(
    _: EnvUnowned<'_>,
    _: JClass<'_>,
    token: i64,
    event: i32,
) {
    match event {
        0 => emit(VoiceEvent::Backgrounded),
        1 => emit(VoiceEvent::LimitReached(token as u64, LimitHit::Time)),
        2 => emit(VoiceEvent::LimitReached(token as u64, LimitHit::Bytes)),
        _ => {}
    }
}

pub(super) fn capture_available(ctx: Context) -> bool {
    with_activity(&ctx, |env, activity| {
        env.call_method(activity, jni_str!("voiceCaptureAvailable"), jni_sig!("()Z"), &[])?
            .z()
    })
    .unwrap_or(false)
}
pub(super) fn dictation_available(ctx: Context) -> bool {
    with_activity(&ctx, |env, activity| {
        env.call_method(activity, jni_str!("voiceDictationAvailable"), jni_sig!("()Z"), &[])?
            .z()
    })
    .unwrap_or(false)
}
pub(super) fn speech_available(ctx: Context) -> bool {
    with_activity(&ctx, |env, activity| {
        env.call_method(activity, jni_str!("voiceSpeechAvailable"), jni_sig!("()Z"), &[])?
            .z()
    })
    .unwrap_or(false)
}
fn kind_value(kind: PermissionKind) -> i32 {
    match kind {
        PermissionKind::Capture => 0,
        PermissionKind::Dictation => 1,
    }
}
fn permission_value(value: i32) -> Permission {
    match value {
        0 => Permission::Granted,
        1 => Permission::Denied,
        _ => Permission::Undetermined,
    }
}
pub(super) fn permission(ctx: Context, kind: PermissionKind) -> Permission {
    permission_value(
        with_activity(&ctx, |env, activity| {
            env.call_method(
                activity,
                jni_str!("voicePermission"),
                jni_sig!("(I)I"),
                &[JValue::Int(kind_value(kind))],
            )?
            .i()
        })
        .unwrap_or(2),
    )
}
pub(super) fn request_permission(ctx: Context, token: u64, kind: PermissionKind) -> Permission {
    permission_value(
        with_activity(&ctx, |env, activity| {
            env.call_method(
                activity,
                jni_str!("voiceRequestPermission"),
                jni_sig!("(JI)I"),
                &[JValue::Long(token as i64), JValue::Int(kind_value(kind))],
            )?
            .i()
        })
        .unwrap_or(2),
    )
}
fn start_result(value: i32) -> Result<(), VoiceError> {
    match value {
        0 => Ok(()),
        2 => Err(VoiceError::PermissionDenied),
        3 => Err(VoiceError::Unavailable),
        _ => Err(VoiceError::Failed),
    }
}
pub(super) fn start_capture(ctx: Context, token: u64) -> Result<(), VoiceError> {
    start_result(
        with_activity(&ctx, |env, activity| {
            env.call_method(
                activity,
                jni_str!("voiceStartCapture"),
                jni_sig!("(J)I"),
                &[JValue::Long(token as i64)],
            )?
            .i()
        })
        .unwrap_or(4),
    )
}
pub(super) fn start_dictation(ctx: Context, token: u64) -> Result<(), VoiceError> {
    start_result(
        with_activity(&ctx, |env, activity| {
            env.call_method(
                activity,
                jni_str!("voiceStartDictation"),
                jni_sig!("(J)I"),
                &[JValue::Long(token as i64)],
            )?
            .i()
        })
        .unwrap_or(4),
    )
}
pub(super) fn finish_capture(ctx: Context, token: u64) -> CaptureResult {
    with_activity(&ctx, |env, activity| {
        let value = env
            .call_method(
                activity,
                jni_str!("voiceFinishCapture"),
                jni_sig!("(J)[Ljava/lang/Object;"),
                &[JValue::Long(token as i64)],
            )?
            .l()?;
        let value = env.cast_local::<JObjectArray<'_>>(value)?;
        let code = value.get_element(env, 0)?;
        let code = env
            .call_method(&code, jni_str!("intValue"), jni_sig!("()I"), &[])?
            .i()?;
        Ok(match code {
            0 => {
                let bytes = value.get_element(env, 1)?;
                let bytes = env.cast_local::<JByteArray<'_>>(bytes)?;
                CaptureResult::Wav(env.convert_byte_array(&bytes)?)
            }
            1 => CaptureResult::Cancelled,
            2 => CaptureResult::Limit(LimitHit::Time),
            3 => CaptureResult::Limit(LimitHit::Bytes),
            _ => CaptureResult::Refused(VoiceError::Failed),
        })
    })
    .unwrap_or(CaptureResult::Refused(VoiceError::Failed))
}
pub(super) fn finish_dictation(ctx: Context, token: u64) -> DictationResult {
    with_activity(&ctx, |env, activity| {
        let value = env
            .call_method(
                activity,
                jni_str!("voiceFinishDictation"),
                jni_sig!("(J)[Ljava/lang/Object;"),
                &[JValue::Long(token as i64)],
            )?
            .l()?;
        let value = env.cast_local::<JObjectArray<'_>>(value)?;
        let code = value.get_element(env, 0)?;
        let code = env
            .call_method(&code, jni_str!("intValue"), jni_sig!("()I"), &[])?
            .i()?;
        Ok(match code {
            0 => {
                let text = value.get_element(env, 1)?;
                DictationResult::Text(env.cast_local::<JString<'_>>(text)?.to_string())
            }
            1 => DictationResult::Cancelled,
            2 => DictationResult::Limit(LimitHit::Time),
            3 => DictationResult::Limit(LimitHit::Bytes),
            _ => DictationResult::Refused(VoiceError::Failed),
        })
    })
    .unwrap_or(DictationResult::Refused(VoiceError::Failed))
}
pub(super) fn cancel(ctx: Context, token: u64) {
    let _ = with_activity(&ctx, |env, activity| {
        env.call_method(
            activity,
            jni_str!("voiceCancel"),
            jni_sig!("(J)V"),
            &[JValue::Long(token as i64)],
        )?;
        Ok(())
    });
}
pub(super) fn speak(ctx: Context, token: u64, utterances: Vec<String>) -> SpeakResult {
    let value = with_activity(&ctx, |env, activity| {
        let joined = utterances.join("\n");
        let text = JString::from_str(env, &joined)?;
        env.call_method(
            activity,
            jni_str!("voiceSpeak"),
            jni_sig!("(JLjava/lang/String;)I"),
            &[JValue::Long(token as i64), JValue::Object(text.as_ref())],
        )?
        .i()
    })
    .unwrap_or(3);
    match value {
        0 => SpeakResult::Finished,
        1 => SpeakResult::Cancelled,
        2 => SpeakResult::Refused,
        _ => SpeakResult::Failed,
    }
}
pub(super) fn stop_speech(ctx: Context) {
    let _ = with_activity(&ctx, |env, activity| {
        env.call_method(activity, jni_str!("voiceStopSpeech"), jni_sig!("()V"), &[])?;
        Ok(())
    });
}
