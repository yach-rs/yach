//! Display text for Hermes-owned plugin failures.

pub(crate) const WIRE_OVERSIZED: &str = "plugin protocol line exceeds the limit";
pub(crate) const WIRE_INVALID: &str = "invalid plugin protocol line";
pub(crate) const LINE_EXCEEDS_LIMIT: &str = "line exceeds limit";
pub(crate) const PLUGIN_UNAVAILABLE: &str = "plugin is unavailable";
pub(crate) const PLUGIN_STALE: &str = "plugin contribution is stale";
pub(crate) const PLUGIN_FAILED: &str = "plugin failed";
pub(crate) const INVOCATION_FAILED: &str = "invocation failed or became stale";
pub(crate) const FORWARD_UNCLAIMED: &str = "forward is not actively claimed";
pub(crate) const PLUGIN_EXITED: &str = "plugin exited";
pub(crate) const SPAWN_FAILED: &str = "failed to start plugin";
pub(crate) const STDIN_UNAVAILABLE: &str = "plugin stdin unavailable";
pub(crate) const STDOUT_UNAVAILABLE: &str = "plugin stdout unavailable";
pub(crate) const STDERR_UNAVAILABLE: &str = "plugin stderr unavailable";
pub(crate) const INITIALIZE_FITS: &str = "fixed initialize message fits the wire limit";
pub(crate) const BEFORE_READY: &str = "message received before ready";
pub(crate) const DUPLICATE_READY: &str = "duplicate ready message";
pub(crate) const UNTERMINATED_FRAME: &str = "unterminated plugin frame";
pub(crate) const FRAME_EXCEEDS_LIMIT: &str = "plugin frame exceeds limit";
pub(crate) const FRAME_NOT_UTF8: &str = "plugin frame is not UTF-8";
pub(crate) const READY_TIMEOUT: &str = "plugin did not become ready before the deadline";
pub(crate) const INVOCATION_TIMEOUT: &str = "plugin invocation timed out";
