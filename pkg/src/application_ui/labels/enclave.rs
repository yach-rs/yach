//! Root custody display text for the enclave domain.

pub(crate) const ROOT_ALREADY_EXISTS: &str = "A root already exists; creation was refused.";
pub(crate) const CREDENTIAL_LOCKED: &str = "Unlock the root to use credentials.";
pub(crate) const CREDENTIAL_ROOTLESS: &str = "Create a root to use credentials.";
pub(crate) const CREDENTIAL_PLAINTEXT: &str = "Add a wrapping to the root to use credentials.";
pub(crate) const CREDENTIAL_PENDING: &str = "Complete the root transition before using credentials.";
pub(crate) const CREDENTIAL_MISSING: &str = "The credential does not exist.";
pub(crate) const CREDENTIAL_INVENTORY_CORRUPT: &str = "The credential inventory is corrupt.";
pub(crate) const CREDENTIAL_PAYLOAD_CORRUPT: &str = "The credential payload is missing or corrupt.";
pub(crate) const CREDENTIAL_ORIGIN_MISMATCH: &str = "The requested origin is not permitted for this credential.";
pub(crate) const CREDENTIAL_ORIGIN_INVALID: &str = "The credential origin must be a valid HTTPS URL.";
pub(crate) const ROOT_NOT_FOUND: &str = "No root exists.";
pub(crate) const ROOT_NOT_LOCKABLE: &str = "The plaintext root cannot be locked.";
pub(crate) const ROOT_INCONSISTENT: &str = "The root custody record is inconsistent; the operation was refused.";
pub(crate) const ROOT_SEED_WITHOUT_METADATA: &str = "seed without metadata";
pub(crate) const ROOT_METADATA_WITHOUT_SEED: &str = "metadata without seed";
pub(crate) const ROOT_UNSUPPORTED_VERSION: &str = "unsupported metadata version";
pub(crate) const ROOT_SEED_LENGTH_INVALID: &str = "invalid seed length";
pub(crate) const ROOT_PUBLIC_KEY_MISMATCH: &str = "public key mismatch";
pub(crate) const ROOT_DUPLICATE_MECHANISM_ID: &str = "duplicate mechanism ID";
pub(crate) const ROOT_MECHANISM_WITHOUT_METADATA: &str = "mechanism without metadata";
pub(crate) const ROOT_UNEXPECTED_PLAINTEXT_SEED: &str = "unexpected plaintext seed";
pub(crate) const ROOT_MECHANISM_TRANSITION_PENDING: &str = "mechanism transition pending";
pub(crate) const ROOT_MECHANISM_TRANSITION_MISMATCH: &str = "mechanism transition mismatch";
pub(crate) const ROOT_MECHANISM_WITH_PLAINTEXT: &str = "mechanism with plaintext root";
pub(crate) const ROOT_MECHANISM_BLOB_INVALID: &str = "invalid mechanism blob";
pub(crate) const ROOT_HOLDER_UNSUPPORTED: &str = "This root holder is not supported yet.";
pub(crate) const ROOT_ENTROPY_UNAVAILABLE: &str = "Secure random bytes are unavailable.";
pub(crate) const ROOT_KEYRING_READ: &str = "Reading the root from the operating-system keyring failed.";
pub(crate) const ROOT_KEYRING_WRITE: &str = "Writing the root to the operating-system keyring failed.";
pub(crate) const ROOT_KEYRING_DELETE: &str = "Removing the root from the operating-system keyring failed.";
pub(crate) const ROOT_METADATA_ENCODE: &str = "Encoding root metadata failed.";
pub(crate) const ROOT_METADATA_DECODE: &str = "Decoding root metadata failed.";
pub(crate) const ROOT_COMPENSATION_FAILED: &str =
    "Root creation failed, and the newly written seed could not be removed.";
pub(crate) const ROOT_CHANNEL_SEND: &str = "The enclave channel could not send the request.";
pub(crate) const ROOT_CHANNEL_RECEIVE: &str = "The enclave channel did not return a response.";
pub(crate) const ROOT_SERVICE_PUBLISH_FAILED: &str = "The enclave management service could not be published.";
pub(crate) const ROOT_SIGNING_SERVICE_PUBLISH_FAILED: &str = "The enclave root signing service could not be published.";
pub(crate) const ROOT_SIGNING_LOCKED: &str = "Unlock the root to sign this record.";
pub(crate) const ROOT_SIGNING_PLAINTEXT: &str = "Protect the root before signing collective records.";
pub(crate) const ROOT_SIGNING_PENDING: &str = "Complete the root transition before signing records.";
pub(crate) const CREDENTIAL_SERVICE_PUBLISH_FAILED: &str = "The enclave credential service could not be published.";
pub(crate) const PUBLISHING_CREDENTIAL_SERVICE_PUBLISH_FAILED: &str =
    "The publishing credential service could not be published.";
pub(crate) const ROOT_DISPATCH_CONTEXT_INVALID: &str = "The enclave request context is invalid.";
pub(crate) const ROOT_AUTHENTICATION_FAILED: &str = "The enclave request could not be authenticated.";
pub(crate) const ROOT_UNEXPECTED_RESPONSE: &str = "The enclave returned an unexpected response.";

pub(crate) fn enclave_unexpected_response(expected: &str, actual: &str) -> String {
    format!("{ROOT_UNEXPECTED_RESPONSE} (expected {expected}, got {actual})")
}

pub(crate) const CRYPTO_EMPTY_INPUT: &str = "The unlock secret and the root must not be empty.";
pub(crate) const CRYPTO_KEY_DERIVATION: &str = "Deriving the key from the unlock secret failed.";
pub(crate) const CRYPTO_ENCRYPTION: &str = "Encrypting the root failed.";
pub(crate) const CRYPTO_DECRYPTION: &str =
    "Decrypting the root failed: the unlock secret does not match or the stored data is damaged.";
pub(crate) const CRYPTO_UNSUPPORTED_VERSION: &str = "The stored root uses an unsupported encryption version.";
pub(crate) const CRYPTO_ROOT_LENGTH: &str = "The decrypted root has an unexpected length.";
pub(crate) const ROOT_NOT_UNLOCKABLE: &str = "The plaintext root has no passphrase to unlock.";
pub(crate) const ROOT_MECHANISM_NOT_FOUND: &str = "No unlock mechanism matches this request.";
pub(crate) const ROOT_MECHANISM_KIND_MISMATCH: &str = "This unlock mechanism requires a different unlock method.";
pub(crate) const FIDO_UNLOCK_FAILED: &str =
    "The security key did not unlock this root; the credential or stored data may not match.";
pub(crate) const ROOT_PASSPHRASE_EMPTY: &str = "The passphrase must not be empty.";
pub(crate) const ROOT_WRONG_PASSPHRASE: &str = "The passphrase does not unlock this root; the root remains locked.";
pub(crate) const ROOT_KEY_WRAP_FAILED: &str = "Protecting the root with the passphrase failed.";
pub(crate) const ROOT_CLOCK_UNAVAILABLE: &str = "The system clock is unavailable.";
pub(crate) const ROOT_PASSPHRASE_MECHANISM_LABEL: &str = "Passphrase";
pub(crate) const ROOT_NOT_UNLOCKED: &str = "The root must be unlocked for this operation.";
pub(crate) const ROOT_CERTIFICATION_ENCODE: &str = "Encoding the certification body failed.";
pub(crate) const CERTIFICATE_INVALID: &str = "The machine certificate is invalid or belongs to another identity.";
pub(crate) const CERTIFICATE_ANCHOR_MISSING: &str = "The certificate trust anchor is missing.";
pub(crate) const CERTIFICATE_ANCHOR_MISMATCH: &str = "The certificate trust anchor does not match.";
pub(crate) const ROOT_MECHANISM_LABEL_EMPTY: &str = "The mechanism label must not be empty.";
pub(crate) const ROOT_PEER_STATUS_UNAVAILABLE: &str =
    "The machine's peer status could not be read, so the last unlock mechanism was not removed.";
pub(crate) const ROOT_LAST_MECHANISM_HAS_PEERS: &str =
    "Remote machines are admitted; the last unlock mechanism cannot be removed.";
pub(crate) const CRYPTO_MALFORMED_BLOB: &str =
    "The stored root blob has parameters or a length this build does not accept.";
pub(crate) const FIDO_DEVICE_UNAVAILABLE: &str =
    "No single FIDO2 security key is available over HID. Connect exactly one key and check device permissions.";
pub(crate) const FIDO_HMAC_SECRET_UNSUPPORTED: &str = "This security key does not support the hmac-secret extension.";
pub(crate) const FIDO_CAPABILITY_CHECK: &str = "The security key's capabilities could not be read.";
pub(crate) const FIDO_CREDENTIAL_CREATE: &str =
    "The security key did not create a credential. It may have timed out, been cancelled, or rejected the PIN.";
pub(crate) const FIDO_ATTESTATION_INVALID: &str =
    "The security key's attestation could not be verified; the credential was not saved.";
pub(crate) const FIDO_ASSERTION: &str =
    "The security key did not return an assertion. It may have timed out, been cancelled, or rejected the PIN.";
pub(crate) const FIDO_OUTPUT_MISSING: &str = "The security key did not return the hmac-secret output.";
pub(crate) const FIDO_OUTPUT_ECHOED_SALT: &str =
    "The security key returned the salt instead of a derived secret; the unlock was refused.";
pub(crate) const FIDO_BLOCKING_TASK: &str = "The security key task stopped before it finished.";
/// The requested owner conflicts with the pinned personal chain.
pub(crate) const CREATOR_OWNER_MISMATCH: &str = "The personal chain owner does not match the pinned descriptor.";
/// Automatic genesis is blocked until an owner chooses a creator.
pub(crate) const CREATOR_SELECTION_REQUIRED: &str = "Choose the personal chain creator before initialization.";
/// Only the selected local machine can mint automatically.
pub(crate) const CREATOR_MACHINE_MISMATCH: &str = "The requested creator is not this machine.";
pub(crate) const CREATOR_DESCRIPTOR_CONFLICT: &str = "Conflicting personal chain descriptors were observed.";
