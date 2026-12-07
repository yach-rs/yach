//! Google Code Scanner runs in Play services; no camera frames enter Yach.

use jni::{
    Env, JValue,
    errors::Result as JniResult,
    jni_sig, jni_str,
    objects::{JByteArray, JClass, JObject, JObjectArray, JString, JThrowable},
    vm::JavaVM,
};
use tokio::sync::oneshot;

use super::super::platform::Context;
use super::{PickError, PickedImage, ScanError, ScanOutcome};

pub(super) async fn scan(app: Context) -> ScanOutcome {
    let (sender, receiver) = oneshot::channel();
    std::thread::spawn(move || {
        // AndroidApp owns both pointers for the lifetime of the application.
        let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) };
        let outcome = vm
            .attach_current_thread_for_scope(|env| -> JniResult<ScanOutcome> {
                // Borrow the activity reference, which remains owned by AndroidApp.
                let raw = app.activity_as_ptr().cast();
                let borrowed = unsafe { env.as_cast_raw::<JObject>(&raw)? };
                let activity = env.new_local_ref(&*borrowed)?;
                let result = run(env, &activity);
                if env.exception_check() {
                    let outcome = classify_exception(env, &activity);
                    let _ = env.exception_clear();
                    Ok(outcome)
                } else {
                    Ok(result.unwrap_or(ScanOutcome::Failed(ScanError::Platform)))
                }
            })
            .unwrap_or(ScanOutcome::Failed(ScanError::Platform));
        let _ = sender.send(outcome);
    });
    receiver
        .await
        .unwrap_or(ScanOutcome::Failed(ScanError::Platform))
}

fn app_class<'a>(env: &mut Env<'a>, activity: &JObject<'_>, name: &str) -> JniResult<JClass<'a>> {
    let loader = env
        .call_method(
            activity,
            jni_str!("getClassLoader"),
            jni_sig!("()Ljava/lang/ClassLoader;"),
            &[],
        )?
        .l()?;
    let name = JString::from_str(env, name)?;
    let class = env
        .call_method(
            &loader,
            jni_str!("loadClass"),
            jni_sig!("(Ljava/lang/String;)Ljava/lang/Class;"),
            &[JValue::Object(name.as_ref())],
        )?
        .l()?;
    env.cast_local::<JClass<'_>>(class)
}

pub(super) fn pick_image(app: Context) -> Result<Option<PickedImage>, PickError> {
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) };
    vm.attach_current_thread_for_scope(|env| -> JniResult<Result<Option<PickedImage>, PickError>> {
        let raw = app.activity_as_ptr().cast();
        let borrowed = unsafe { env.as_cast_raw::<JObject>(&raw)? };
        let activity = env.new_local_ref(&*borrowed)?;
        let result = read_picked_image(env, &activity);
        if env.exception_check() {
            let error = classify_pick_exception(env, &activity);
            if env.exception_check() {
                env.exception_clear();
            }
            Ok(Err(error))
        } else {
            Ok(result.map_err(|_| PickError::Failed))
        }
    })
    .unwrap_or(Err(PickError::Failed))
}

fn read_picked_image(env: &mut Env<'_>, activity: &JObject<'_>) -> JniResult<Option<PickedImage>> {
    let picker = app_class(env, activity, "me.yach.mobile.PickerActivity")?;
    let result = env
        .call_static_method(
            picker,
            jni_str!("pick"),
            jni_sig!("(Landroid/app/Activity;)[Ljava/lang/Object;"),
            &[JValue::Object(activity)],
        )?
        .l()?;
    if result.is_null() {
        return Ok(None);
    }
    let result = env.cast_local::<JObjectArray<'_>>(result)?;
    let name = result.get_element(env, 0)?;
    let mime = result.get_element(env, 1)?;
    let bytes = result.get_element(env, 2)?;
    let name = env.cast_local::<JString<'_>>(name)?.to_string();
    let mime = env.cast_local::<JString<'_>>(mime)?.to_string();
    let bytes = env.cast_local::<JByteArray<'_>>(bytes)?;
    Ok(Some(PickedImage {
        name,
        mime,
        bytes: env.convert_byte_array(&bytes)?,
    }))
}

fn classify_pick_exception(env: &mut Env<'_>, activity: &JObject<'_>) -> PickError {
    let Some(exception) = env.exception_occurred() else {
        return PickError::Failed;
    };
    env.exception_clear();
    let result = (|| -> JniResult<PickError> {
        let too_large = app_class(env, activity, "me.yach.mobile.PickerActivity$TooLarge")?;
        if env.is_instance_of(&exception, too_large)? {
            return Ok(PickError::TooLarge);
        }
        let not_image = app_class(env, activity, "me.yach.mobile.PickerActivity$NotImage")?;
        if env.is_instance_of(&exception, not_image)? {
            return Ok(PickError::NotImage);
        }
        Ok(PickError::Failed)
    })();
    result.unwrap_or(PickError::Failed)
}

fn run(env: &mut Env<'_>, activity: &JObject<'_>) -> JniResult<ScanOutcome> {
    let scanner_class = app_class(env, activity, "com.google.mlkit.vision.codescanner.GmsBarcodeScanning")?;
    let tasks_class = app_class(env, activity, "com.google.android.gms.tasks.Tasks")?;
    let client = env
        .call_static_method(
            scanner_class,
            jni_str!("getClient"),
            jni_sig!("(Landroid/content/Context;)Lcom/google/mlkit/vision/codescanner/GmsBarcodeScanner;"),
            &[JValue::Object(activity)],
        )?
        .l()?;
    let task = env
        .call_method(
            &client,
            jni_str!("startScan"),
            jni_sig!("()Lcom/google/android/gms/tasks/Task;"),
            &[],
        )?
        .l()?;
    let barcode = env
        .call_static_method(
            tasks_class,
            jni_str!("await"),
            jni_sig!("(Lcom/google/android/gms/tasks/Task;)Ljava/lang/Object;"),
            &[JValue::Object(&task)],
        )?
        .l()?;
    let raw = env
        .call_method(&barcode, jni_str!("getRawValue"), jni_sig!("()Ljava/lang/String;"), &[])?
        .l()?;
    if raw.is_null() {
        return Ok(ScanOutcome::Failed(ScanError::Platform));
    }
    let value = env.cast_local::<JString<'_>>(raw)?;
    Ok(ScanOutcome::Text(value.to_string()))
}

fn classify_exception(env: &mut Env<'_>, activity: &JObject<'_>) -> ScanOutcome {
    let Some(exception) = env.exception_occurred() else {
        return ScanOutcome::Failed(ScanError::Platform);
    };
    env.exception_clear();
    if env
        .is_instance_of(&exception, jni_str!("java/util/concurrent/CancellationException"))
        .unwrap_or(false)
    {
        return ScanOutcome::Cancelled;
    }
    let result = classify_execution_exception(env, activity, &exception);
    if env.exception_check() {
        env.exception_clear();
    }
    result.unwrap_or(ScanOutcome::Failed(ScanError::Platform))
}

fn classify_execution_exception(
    env: &mut Env<'_>,
    activity: &JObject<'_>,
    exception: &JThrowable<'_>,
) -> JniResult<ScanOutcome> {
    if !env.is_instance_of(exception, jni_str!("java/util/concurrent/ExecutionException"))? {
        return Ok(ScanOutcome::Failed(ScanError::Platform));
    }
    let cause = env
        .call_method(
            exception,
            jni_str!("getCause"),
            jni_sig!("()Ljava/lang/Throwable;"),
            &[],
        )?
        .l()?;
    if cause.is_null() {
        return Ok(ScanOutcome::Failed(ScanError::Platform));
    }
    let api_exception = app_class(env, activity, "com.google.android.gms.common.api.ApiException")?;
    if env.is_instance_of(&cause, api_exception)? {
        return Ok(ScanOutcome::Unavailable);
    }
    let ml_exception = app_class(env, activity, "com.google.mlkit.common.MlKitException")?;
    if env.is_instance_of(&cause, ml_exception)? {
        let code = env
            .call_method(&cause, jni_str!("getErrorCode"), jni_sig!("()I"), &[])?
            .i()?;
        if code == 14 {
            return Ok(ScanOutcome::Unavailable);
        }
    }
    Ok(ScanOutcome::Failed(ScanError::Platform))
}
