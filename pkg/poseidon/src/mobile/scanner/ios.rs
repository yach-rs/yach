//! VisionKit's scanner is Swift-only; iOS scanning is deferred.

use super::{ScanContext, ScanOutcome};

pub(super) async fn scan(_context: ScanContext) -> ScanOutcome {
    ScanOutcome::Unavailable
}
