//! Android notification delivery through `YachActivity`.

use jni::{
    EnvUnowned, JValue, jni_sig, jni_str,
    objects::{JClass, JString},
    sys::{JNI_FALSE, JNI_TRUE, jboolean},
};

use super::super::platform::{Context, with_activity};

#[unsafe(no_mangle)]
extern "system" fn Java_me_yach_mobile_YachActivity_openNotification<'local>(
    mut env: EnvUnowned<'local>,
    _: JClass<'local>,
    host: JString<'local>,
    target: JString<'local>,
) -> jboolean {
    env.with_env(|env| -> jni::errors::Result<jboolean> {
        let host = host.try_to_string(env)?;
        let target = target.try_to_string(env)?;
        Ok(flag(super::open(host, target)))
    })
    .resolve::<jni::errors::LogErrorAndDefault>()
}

fn flag(value: bool) -> jboolean {
    if value { JNI_TRUE } else { JNI_FALSE }
}

pub(super) fn preference(context: &Context, key: &str, fallback: bool) -> bool {
    with_activity(context, |env, activity| {
        let key = JString::from_str(env, key)?;
        env.call_method(
            activity,
            jni_str!("notificationPreference"),
            jni_sig!("(Ljava/lang/String;Z)Z"),
            &[JValue::Object(key.as_ref()), JValue::Bool(flag(fallback))],
        )?
        .z()
    })
    .unwrap_or(fallback)
}

pub(super) fn set_preference(context: &Context, key: &str, value: bool) -> bool {
    with_activity(context, |env, activity| {
        let key = JString::from_str(env, key)?;
        env.call_method(
            activity,
            jni_str!("setNotificationPreference"),
            jni_sig!("(Ljava/lang/String;Z)Z"),
            &[JValue::Object(key.as_ref()), JValue::Bool(flag(value))],
        )?
        .z()
    })
    .unwrap_or(false)
}

pub(super) fn post(context: &Context, event: &str, fallback: bool, host: &str, target: &str, tag: &str, title: &str) {
    let result = with_activity(context, |env, activity| {
        let event = JString::from_str(env, event)?;
        let host = JString::from_str(env, host)?;
        let target = JString::from_str(env, target)?;
        let tag = JString::from_str(env, tag)?;
        let title = JString::from_str(env, title)?;
        env.call_method(
            activity,
            jni_str!("postHostNotification"),
            jni_sig!("(Ljava/lang/String;ZLjava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V"),
            &[
                JValue::Object(event.as_ref()),
                JValue::Bool(flag(fallback)),
                JValue::Object(host.as_ref()),
                JValue::Object(target.as_ref()),
                JValue::Object(tag.as_ref()),
                JValue::Object(title.as_ref()),
            ],
        )?;
        Ok(())
    });
    if let Err(error) = result {
        tracing::warn!(%error, "Could not post Android notification");
    }
}

pub(super) fn cancel(context: &Context, tag: &str) {
    let _ = with_activity(context, |env, activity| {
        let tag = JString::from_str(env, tag)?;
        env.call_method(
            activity,
            jni_str!("cancelHostNotification"),
            jni_sig!("(Ljava/lang/String;)V"),
            &[JValue::Object(tag.as_ref())],
        )?;
        Ok(())
    });
}

pub(super) fn clear(context: &Context) {
    let _ = with_activity(context, |env, activity| {
        env.call_method(activity, jni_str!("clearHostNotifications"), jni_sig!("()V"), &[])?;
        Ok(())
    });
}

pub(super) fn open_pending(context: &Context) {
    let _ = with_activity(context, |env, activity| {
        env.call_method(activity, jni_str!("openPendingNotification"), jni_sig!("()V"), &[])?;
        Ok(())
    });
}
