//! Platform scanner and image picker boundary. Scanners return only decoded invitation text.

#[cfg(target_os = "android")]
mod android;
#[cfg(target_os = "ios")]
mod ios;

#[cfg(target_os = "android")]
use self::android as native;
#[cfg(target_os = "ios")]
use self::ios as native;
use super::platform::Context;

/// A scanner failure that is neither cancellation nor platform unavailability.
#[derive(Debug)]
pub(crate) enum ScanError {
    /// The platform scanner could not complete the request.
    Platform,
}

/// The outcome of presenting the platform scanner.
#[derive(Debug)]
pub(crate) enum ScanOutcome {
    Text(String),
    Cancelled,
    Unavailable,
    Failed(ScanError),
}

/// Scan an invitation without performing image capture or decoding in Yach.
pub(crate) async fn scan(context: Context) -> ScanOutcome {
    native::scan(context).await
}

/// An image selected by the user, bounded to four MiB.
pub(crate) struct PickedImage {
    pub(crate) name: String,
    pub(crate) mime: String,
    pub(crate) bytes: Vec<u8>,
}

/// Failures while selecting or reading an image.
#[derive(Debug)]
pub(crate) enum PickError {
    /// The selected image exceeds the size limit.
    TooLarge,
    /// The selection is not an image.
    NotImage,
    /// The platform picker or image read failed.
    Failed,
}

/// Select an image. Call from a blocking worker, never the UI thread.
pub(crate) fn pick_image(context: Context) -> Result<Option<PickedImage>, PickError> {
    native::pick_image(context)
}
