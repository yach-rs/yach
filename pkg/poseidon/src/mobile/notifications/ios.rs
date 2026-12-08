//! iOS notification delivery through the Swift bridge's UserNotifications calls.

use std::ffi::{CStr, CString, c_char};

use super::super::platform::Context;

#[link(name = "YachBridge", kind = "framework")]
unsafe extern "C" {
    fn yach_ios_notification_preference(key: *const c_char, fallback: bool) -> bool;
    fn yach_ios_set_notification_preference(key: *const c_char, enabled: bool) -> bool;
    fn yach_ios_post_notification(
        event: *const c_char,
        fallback: bool,
        host: *const c_char,
        target: *const c_char,
        tag: *const c_char,
        title: *const c_char,
    );
    fn yach_ios_cancel_notification(tag: *const c_char);
    fn yach_ios_clear_notifications();
    fn yach_ios_bind_notification_opener(open: extern "C" fn(*const c_char, *const c_char) -> bool);
    fn yach_ios_open_pending_notification();
}

/// Starts receiving notification taps; the bridge holds a tap until `opened` accepts it.
pub(super) fn bind() {
    unsafe { yach_ios_bind_notification_opener(opened) };
}

extern "C" fn opened(host: *const c_char, target: *const c_char) -> bool {
    if host.is_null() || target.is_null() {
        return false;
    }
    // The bridge keeps both NUL-terminated strings valid until this call returns.
    let text = |value| {
        unsafe { CStr::from_ptr(value) }
            .to_string_lossy()
            .into_owned()
    };
    super::open(text(host), text(target))
}

pub(super) fn preference(_: &Context, key: &str, fallback: bool) -> bool {
    let Ok(key) = CString::new(key) else {
        return fallback;
    };
    unsafe { yach_ios_notification_preference(key.as_ptr(), fallback) }
}

pub(super) fn set_preference(_: &Context, key: &str, value: bool) -> bool {
    let Ok(key) = CString::new(key) else {
        return false;
    };
    unsafe { yach_ios_set_notification_preference(key.as_ptr(), value) }
}

pub(super) fn post(_: &Context, event: &str, fallback: bool, host: &str, target: &str, tag: &str, title: &str) {
    let [Ok(event), Ok(host), Ok(target), Ok(tag), Ok(title)] = [event, host, target, tag, title].map(CString::new)
    else {
        tracing::warn!("Could not post iOS notification");
        return;
    };
    unsafe {
        yach_ios_post_notification(
            event.as_ptr(),
            fallback,
            host.as_ptr(),
            target.as_ptr(),
            tag.as_ptr(),
            title.as_ptr(),
        );
    }
}

pub(super) fn cancel(_: &Context, tag: &str) {
    if let Ok(tag) = CString::new(tag) {
        unsafe { yach_ios_cancel_notification(tag.as_ptr()) };
    }
}

pub(super) fn clear(_: &Context) {
    unsafe { yach_ios_clear_notifications() };
}

pub(super) fn open_pending(_: &Context) {
    unsafe { yach_ios_open_pending_notification() };
}
