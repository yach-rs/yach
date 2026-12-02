//! VisionKit's scanner is Swift-only; iOS scanning is deferred.

use super::super::platform::Context;
use super::{PickError, PickedImage, ScanContext, ScanOutcome};

pub(super) async fn scan(_context: ScanContext) -> ScanOutcome {
    ScanOutcome::Unavailable
}

pub(super) fn pick_image(_context: Context) -> Result<Option<PickedImage>, PickError> {
    Err(PickError::Unavailable)
}
