//! Android's native activity entry point.
#![cfg_attr(
    target_os = "android",
    expect(
        unused_crate_dependencies,
        reason = "The cdylib carries only the Android entry; the yach binary uses the package's other dependencies."
    )
)]

#[cfg(target_os = "android")]
mod mobile;

#[cfg(target_os = "android")]
use slint::android::AndroidApp;

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: AndroidApp) {
    if let Err(error) = slint::android::init(app.clone()) {
        tracing::error!(%error, "Android platform initialization failed");
        return;
    }
    if let Err(error) = mobile::run_android(app) {
        tracing::error!(%error, "Mobile launch failed");
    }
}
