//! User-facing credential-storage messages.

/// Keyring services can be unavailable or require platform-specific authorization.
pub const STORAGE_UNAVAILABLE: &str = "Secure credential storage is unavailable on this device.";

/// Tyto's private messaging credential capability could not complete an operation.
pub const SERVICE_UNAVAILABLE: &str = "Messaging credentials could not be supplied securely.";

/// The account operation may have committed but its final state could not be verified.
pub const SAVE_PARTIAL: &str = "The account may have been saved, but credential cleanup could not be verified.";

/// The account could not be saved and the new credential was safely discarded.
pub const SAVE_FAILED: &str = "The account could not be saved.";

/// A connection probe failed; provider details stay in the typed error source.
pub const TEST_FAILED: &str = "The account connection could not be verified.";

/// Required runtime service publication invariant.
pub const MESSAGING_SERVICE_REQUIRED: &str =
    "Messaging credential service must be published during runtime construction.";
