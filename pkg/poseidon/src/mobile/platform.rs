//! Platform-owned directories and credential stores.

use std::io::Error;
use std::path::PathBuf;
use std::sync::Arc;

use hades::utils::error::YachError;
#[cfg(target_os = "android")]
use jni::{
    Env, EnvUnowned, JValue,
    errors::Result as JniResult,
    jni_sig, jni_str,
    objects::{JClass, JObject, JString},
    sys::{JNI_FALSE, JNI_TRUE, jboolean},
    vm::JavaVM,
};
use keyring_core::api::CredentialStore;
#[cfg(target_os = "android")]
use slint::android::AndroidApp;
#[cfg(target_os = "android")]
use {std::sync::Mutex, tokio::sync::oneshot};
#[cfg(target_os = "android")]
use uranus::{ComponentHandle, MobileApp};

#[cfg(target_os = "android")]
pub(crate) type Context = AndroidApp;

#[cfg(target_os = "android")]
static NOTIFICATION_PERMISSION: Mutex<Option<oneshot::Sender<bool>>> = Mutex::new(None);

#[cfg(target_os = "android")]
static BACK_VIEW: Mutex<Option<slint::Weak<MobileApp>>> = Mutex::new(None);

#[cfg(target_os = "android")]
pub(super) fn bind_back_navigation(context: &Context, app: &MobileApp) {
    if let Ok(mut view) = BACK_VIEW.lock() {
        *view = Some(app.as_weak());
    }
    let context = context.clone();
    app.on_back_availability_changed(move |enabled| {
        if let Err(error) = with_activity(&context, |env, activity| {
            env.call_method(
                activity,
                jni_str!("setCanNavigateBack"),
                jni_sig!("(Z)V"),
                &[JValue::Bool(if enabled { JNI_TRUE } else { JNI_FALSE })],
            )?;
            Ok(())
        }) {
            tracing::warn!(%error, "Could not update Android Back handling");
        }
    });
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
extern "system" fn Java_me_yach_mobile_YachActivity_navigateBack(_: EnvUnowned<'_>, _: JClass<'_>) {
    let view = BACK_VIEW.lock().ok().and_then(|view| view.clone());
    if let Some(view) = view {
        let _ = view.upgrade_in_event_loop(|app| app.invoke_go_back());
    }
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
extern "system" fn Java_me_yach_mobile_YachActivity_notificationPermissionResult(
    _: EnvUnowned<'_>,
    _: JClass<'_>,
    enabled: jboolean,
) {
    if let Ok(mut pending) = NOTIFICATION_PERMISSION.lock()
        && let Some(reply) = pending.take()
    {
        let _ = reply.send(enabled == JNI_TRUE);
    }
}

#[cfg(target_os = "android")]
pub(super) fn request_notification_permission(app: &Context) -> Option<oneshot::Receiver<bool>> {
    let (reply, result) = oneshot::channel();
    {
        let mut pending = NOTIFICATION_PERMISSION.lock().ok()?;
        if pending.is_some() {
            return None;
        }
        *pending = Some(reply);
    }
    if with_activity(app, |env, activity| {
        env.call_method(
            activity,
            jni_str!("requestNotificationPermission"),
            jni_sig!("()V"),
            &[],
        )?;
        Ok(())
    })
    .is_err()
    {
        let _ = NOTIFICATION_PERMISSION.lock().ok()?.take();
        return None;
    }
    Some(result)
}

#[cfg(target_os = "android")]
pub(super) fn post_notification(
    app: &Context,
    channel: &str,
    channel_name: &str,
    id: i32,
    title: &str,
    body: &str,
) -> JniResult<bool> {
    with_activity(app, |env, activity| {
        let channel = JString::from_str(env, channel)?;
        let channel_name = JString::from_str(env, channel_name)?;
        let title = JString::from_str(env, title)?;
        let body = JString::from_str(env, body)?;
        env.call_method(
            activity,
            jni_str!("postNotification"),
            jni_sig!("(Ljava/lang/String;Ljava/lang/String;ILjava/lang/String;Ljava/lang/String;)Z"),
            &[
                JValue::Object(channel.as_ref()),
                JValue::Object(channel_name.as_ref()),
                JValue::Int(id),
                JValue::Object(title.as_ref()),
                JValue::Object(body.as_ref()),
            ],
        )?
        .z()
    })
}

#[cfg(target_os = "android")]
fn with_activity<T>(app: &Context, call: impl FnOnce(&mut Env<'_>, &JObject<'_>) -> JniResult<T>) -> JniResult<T> {
    // AndroidApp owns the VM and activity references for the duration of the call.
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) };
    vm.attach_current_thread_for_scope(|env| -> JniResult<T> {
        let raw = app.activity_as_ptr().cast();
        let activity = unsafe { env.as_cast_raw::<JObject>(&raw)? };
        let result = call(env, &activity);
        if env.exception_check() {
            let _ = env.exception_clear();
        }
        result
    })
}

#[cfg(target_os = "ios")]
#[derive(Clone)]
pub(crate) struct Context;

#[derive(Clone)]
pub(super) struct Roots {
    pub config: PathBuf,
    pub data: PathBuf,
    pub cache: PathBuf,
}

impl Roots {
    pub fn resolve(context: &Context) -> Result<Self, YachError> {
        #[cfg(target_os = "android")]
        let base = context
            .internal_data_path()
            .ok_or(YachError::DataDirectoryUnavailable)?;
        #[cfg(target_os = "ios")]
        let base = {
            let _ = context;
            PathBuf::from(std::env::var_os("HOME").ok_or(YachError::DataDirectoryUnavailable)?).join("Library")
        };
        #[cfg(target_os = "android")]
        let (config, data, cache) = (
            base.join("yach/config"),
            base.join("yach/data"),
            base.join("yach/cache"),
        );
        #[cfg(target_os = "ios")]
        let (config, data, cache) = (
            base.join("Application Support/yach"),
            base.join("Application Support/me.yach"),
            base.join("Caches/me.yach"),
        );
        for path in [&config, &data, &cache] {
            std::fs::create_dir_all(path)?;
        }
        Ok(Self {
            config: config.canonicalize()?,
            data: data.canonicalize()?,
            cache: cache.canonicalize()?,
        })
    }
}

pub(super) fn store() -> Result<Arc<CredentialStore>, YachError> {
    #[cfg(target_os = "android")]
    let store = android_native_keyring_store::Store::new();
    #[cfg(target_os = "ios")]
    let store = apple_native_keyring_store::protected::Store::new();
    let store: Arc<CredentialStore> = store.map_err(Error::other)?;
    keyring_core::set_default_store(Arc::clone(&store));
    Ok(store)
}
