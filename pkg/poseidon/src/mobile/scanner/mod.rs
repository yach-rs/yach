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
