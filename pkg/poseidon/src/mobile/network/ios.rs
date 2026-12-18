//! iOS foreground network-change entry point.

#[link(name = "YachBridge", kind = "framework")]
unsafe extern "C" {
    fn yach_ios_bind_network_notifier(notify: extern "C" fn());
}

pub(super) fn bind() {
    unsafe { yach_ios_bind_network_notifier(notify) };
}

extern "C" fn notify() {
    super::notify();
}
