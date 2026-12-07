//! VisionKit and PhotosUI run in the Swift bridge; no camera frames enter Yach.

use std::ffi::{CStr, c_char, c_void};
use std::slice;
use std::sync::mpsc;

use tokio::sync::oneshot;

use super::super::platform::Context;
use super::{PickError, PickedImage, ScanError, ScanOutcome};

type Picked = Result<Option<PickedImage>, PickError>;

#[link(name = "YachBridge", kind = "framework")]
unsafe extern "C" {
    fn yach_ios_scan(context: *mut c_void, done: extern "C" fn(*mut c_void, i32, *const c_char));
    fn yach_ios_pick_image(
        context: *mut c_void,
        done: extern "C" fn(*mut c_void, i32, *const c_char, *const c_char, *const u8, isize),
    );
}

pub(super) async fn scan(_context: Context) -> ScanOutcome {
    start_scan()
        .await
        .unwrap_or(ScanOutcome::Failed(ScanError::Platform))
}

fn start_scan() -> oneshot::Receiver<ScanOutcome> {
    let (sender, receiver) = oneshot::channel();
    let context = Box::into_raw(Box::new(sender));
    // The bridge calls `scanned` exactly once, which takes the sender back.
    unsafe { yach_ios_scan(context.cast(), scanned) };
    receiver
}

extern "C" fn scanned(context: *mut c_void, status: i32, text: *const c_char) {
    // `context` is the sender boxed by `start_scan`.
    let sender = unsafe { Box::from_raw(context.cast::<oneshot::Sender<ScanOutcome>>()) };
    let outcome = match status {
        0 if !text.is_null() => ScanOutcome::Text(owned(text)),
        1 => ScanOutcome::Cancelled,
        2 => ScanOutcome::Unavailable,
        _ => ScanOutcome::Failed(ScanError::Platform),
    };
    let _ = sender.send(outcome);
}

pub(super) fn pick_image(_context: Context) -> Picked {
    let (sender, receiver) = mpsc::channel::<Picked>();
    let context = Box::into_raw(Box::new(sender));
    // The bridge calls `picked` exactly once, which takes the sender back.
    unsafe { yach_ios_pick_image(context.cast(), picked) };
    receiver.recv().unwrap_or(Err(PickError::Failed))
}

extern "C" fn picked(
    context: *mut c_void,
    status: i32,
    name: *const c_char,
    mime: *const c_char,
    bytes: *const u8,
    length: isize,
) {
    // `context` is the sender boxed by `pick_image`.
    let sender = unsafe { Box::from_raw(context.cast::<mpsc::Sender<Picked>>()) };
    let outcome = match (status, usize::try_from(length)) {
        (0, Ok(length)) if !name.is_null() && !mime.is_null() && !bytes.is_null() => Ok(Some(PickedImage {
            name: owned(name),
            mime: owned(mime),
            // The bridge keeps `bytes` valid for `length` bytes until this call returns.
            bytes: unsafe { slice::from_raw_parts(bytes, length) }.to_vec(),
        })),
        (1, _) => Ok(None),
        (2, _) => Err(PickError::TooLarge),
        (3, _) => Err(PickError::NotImage),
        _ => Err(PickError::Failed),
    };
    let _ = sender.send(outcome);
}

/// Copies a non-null, NUL-terminated string the bridge keeps valid for the call.
fn owned(text: *const c_char) -> String {
    unsafe { CStr::from_ptr(text) }
        .to_string_lossy()
        .into_owned()
}
