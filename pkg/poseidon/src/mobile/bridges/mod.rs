//! Platform scanner boundary. Scanners return only decoded invitation text.

#[cfg(target_os = "android")]
mod android;
#[cfg(target_os = "ios")]
mod ios;

#[cfg(target_os = "android")]
use slint::android::AndroidApp;

#[cfg(target_os = "android")]
pub(crate) type ScanContext = AndroidApp;

#[cfg(not(target_os = "android"))]
pub(crate) struct ScanContext;

/// A scanner failure that is neither cancellation nor platform unavailability.
#[cfg(target_os = "android")]
#[derive(Debug)]
pub(crate) enum ScanError {
    /// The platform scanner could not complete the request.
    Platform,
}

/// The outcome of presenting the platform scanner.
#[derive(Debug)]
pub(crate) enum ScanOutcome {
    #[cfg(target_os = "android")]
    Text(String),
    #[cfg(target_os = "android")]
    Cancelled,
    Unavailable,
    #[cfg(target_os = "android")]
    Failed(ScanError),
}

/// Scan an invitation without performing image capture or decoding in Yach.
pub(crate) async fn scan(context: ScanContext) -> ScanOutcome {
    #[cfg(target_os = "android")]
    {
        android::scan(context).await
    }
    #[cfg(target_os = "ios")]
    {
        ios::scan(context).await
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let _ = context;
        ScanOutcome::Unavailable
    }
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
    /// Image selection is unavailable on this platform.
    #[cfg(target_os = "ios")]
    Unavailable,
    /// The selected image exceeds the size limit.
    #[cfg(target_os = "android")]
    TooLarge,
    /// The selected document does not have an image MIME type.
    #[cfg(target_os = "android")]
    NotImage,
    /// The platform picker or document read failed.
    #[cfg(target_os = "android")]
    Failed,
}

/// Select an image. Call from a blocking worker, never the UI thread.
pub(crate) fn pick_image(context: super::platform::Context) -> Result<Option<PickedImage>, PickError> {
    #[cfg(target_os = "android")]
    {
        android::pick_image(context)
    }
    #[cfg(target_os = "ios")]
    {
        ios::pick_image(context)
    }
}
