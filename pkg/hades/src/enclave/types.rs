use std::fmt;

use aves::auth::AvesAuthError;
use aves::bus::DispatchContextError;
use aves::runtime::GeneratedCallError;
use aves::utils::errors::SharedInfraError;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;
use zeroize::{Zeroize, Zeroizing};

use super::cryptography::CryptoError;

/// Only metadata version this slice writes or accepts.
pub(super) const ROOT_STATE_VERSION: u32 = 1;
/// Length of the plaintext Ed25519 seed.
pub(super) const ROOT_SEED_LEN: usize = 32;
/// Signing purpose of Aves `MachineBound`. Mirrors Aves `RegisteredTransaction::PURPOSE`, which Aves does not
/// re-export, so this copy is pinned by the enclave tests.
pub(super) const MACHINE_BOUND_PURPOSE: &str = "aves/coordination/record/machine-bound/v1";
/// Signing purpose of Aves `MachineUnbound`. Mirrors Aves `RegisteredTransaction::PURPOSE`; see `MACHINE_BOUND_PURPOSE`.
pub(super) const MACHINE_UNBOUND_PURPOSE: &str = "aves/coordination/record/machine-unbound/v1";

/// Passphrase text. The bytes are zeroized on drop and `Debug` never prints them.
#[derive(Clone, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(transparent)]
pub struct SecretString(pub(crate) String);

impl SecretString {
    /// Whether the user entered no text.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Takes ownership of passphrase text an interface collected.
    pub fn new(text: String) -> Self {
        Self(text)
    }

    /// Copies the text into a zeroizing owner for key work that runs off the actor.
    pub(super) fn to_zeroizing(&self) -> Zeroizing<String> {
        Zeroizing::new(self.0.clone())
    }
}

impl Drop for SecretString {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("<redacted>")
    }
}

/// Username and token, both redacted and zeroized on drop.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HttpsCredential {
    pub username: SecretString,
    pub token: SecretString,
}

/// A normalized HTTPS origin; paths and user information are not part of the binding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HttpsOrigin {
    scheme: String,
    host: String,
    port: u16,
}

impl HttpsOrigin {
    /// Returns the normalized scheme, host, and explicit port.
    pub fn as_origin_string(&self) -> String {
        let mut origin = self.scheme.clone();
        origin.push_str("://");
        origin.push_str(&self.host);
        origin.push(':');
        origin.push_str(&self.port.to_string());
        origin
    }

    pub fn parse(input: &str) -> Result<Self, EnclaveError> {
        let url = url::Url::parse(input).map_err(|_| EnclaveError::CredentialOriginInvalid)?;
        if url.scheme() != "https" {
            return Err(EnclaveError::CredentialOriginInvalid);
        }
        Ok(Self {
            scheme: url.scheme().to_owned(),
            host: url
                .host_str()
                .ok_or(EnclaveError::CredentialOriginInvalid)?
                .to_owned(),
            port: url
                .port_or_known_default()
                .ok_or(EnclaveError::CredentialOriginInvalid)?,
        })
    }

    pub(super) fn is_valid(&self) -> bool {
        let mut url = String::from("https://");
        url.push_str(&self.host);
        url.push(':');
        url.push_str(&self.port.to_string());
        Self::parse(&url).is_ok_and(|parsed| parsed == *self) && self.port != 0
    }
}

/// Non-secret information shown in the credential inventory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CredentialMetadata {
    pub id: Uuid,
    pub display_name: String,
    pub(crate) kind: CredentialKind,
    pub origin: HttpsOrigin,
    pub(crate) created_at: i64,
    pub updated_at: i64,
}

/// Supported credential kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CredentialKind {
    Https,
}

/// Explicit disposition of one existing unlock mechanism during root rotation.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct RotationDecision {
    pub mechanism_id: Uuid,
    pub action: RotationAction,
}

/// Credentials used to wrap the replacement root, or a request to remove a mechanism.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum RotationAction {
    UpdatePassword(SecretString),
    UpdateFido { pin: Option<SecretString> },
    Remove,
}

/// Public root state; carries no secret material.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum RootStatus {
    Rootless,
    Plaintext { public_key: [u8; 32] },
    Locked { public_key: [u8; 32] },
    Unlocked { public_key: [u8; 32] },
}

/// Public mechanism type; credential details remain in the keyring.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum RootMechanismKind {
    #[default]
    Password,
    Fido2,
}

/// Public record of one root mechanism. Carries no credential metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct RootMechanism {
    pub id: Uuid,
    pub label: String,
    pub created_at: i64,
    #[serde(default)]
    pub kind: RootMechanismKind,
}

/// Who holds the root seed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RootHolder {
    Plaintext,
    WrappedLocked,
    /// Never persisted; a record claiming it is refused on load.
    WrappedUnlocked,
}

/// Public metadata stored beside the seed; contains the public key and holder state only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RootMetadata {
    pub version: u32,
    pub holder: RootHolder,
    pub public_key: [u8; 32],
}

/// Why a partially present or mismatched root record was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, specta::Type)]
pub enum RootInconsistency {
    SeedWithoutMetadata,
    MetadataWithoutSeed,
    UnsupportedVersion,
    SeedLength,
    PublicKeyMismatch,
    DuplicateMechanismId,
    /// Mechanism entries exist but the root metadata that governs them is absent.
    MechanismWithoutMetadata,
    /// A wrapped root record still has a plaintext seed beside it.
    UnexpectedPlaintextSeed,
    /// A mechanism transition is pending; the stable list cannot be read until it resolves.
    MechanismTransitionPending,
    /// A pending transition names a mechanism that is not in the index list.
    MechanismTransitionMismatch,
    /// Passphrase mechanisms are indexed beside a plaintext root record.
    MechanismWithPlaintextRoot,
    /// An indexed wrapped blob is structurally unsupported (lengths or parameters).
    MechanismBlobInvalid,
}

impl RootInconsistency {
    /// Returns the display label for this inconsistency.
    fn label(&self) -> &'static str {
        match self {
            Self::SeedWithoutMetadata => "seed without metadata",
            Self::MetadataWithoutSeed => "metadata without seed",
            Self::UnsupportedVersion => "unsupported metadata version",
            Self::SeedLength => "invalid seed length",
            Self::PublicKeyMismatch => "public key mismatch",
            Self::DuplicateMechanismId => "duplicate mechanism ID",
            Self::MechanismWithoutMetadata => "mechanism without metadata",
            Self::UnexpectedPlaintextSeed => "unexpected plaintext seed",
            Self::MechanismTransitionPending => "mechanism transition pending",
            Self::MechanismTransitionMismatch => "mechanism transition mismatch",
            Self::MechanismWithPlaintextRoot => "mechanism with plaintext root",
            Self::MechanismBlobInvalid => "invalid mechanism blob",
        }
    }
}

/// Typed root custody failure. Keyring failures keep their SDK source; no secret is carried.
#[derive(Debug, Error, specta::Type)]
pub enum EnclaveError {
    /// The requested owner differs from the pinned descriptor.
    #[error("The personal chain owner does not match the pinned descriptor.")]
    CreatorOwnerMismatch,
    /// Paired installations require an explicit owner choice.
    #[error("Choose the personal chain creator before initialization.")]
    CreatorSelectionRequired,
    /// Automatic creation may name only the local machine.
    #[error("The requested creator is not this machine.")]
    CreatorMachineMismatch,
    /// Conflicting root-authorized personal genesis descriptors require owner intervention.
    #[error("Conflicting personal chain descriptors were observed.")]
    CreatorDescriptorConflict,
    /// A locked root cannot sign coordination records.
    #[error("Unlock the root to sign this record.")]
    RootSigningLocked,
    /// Plaintext custody permits only personal bootstrap.
    #[error("Protect the root before signing collective records.")]
    RootSigningPlaintext,
    /// Root transitions cannot authorize signatures.
    #[error("Complete the root transition before signing records.")]
    RootSigningTransitionPending,
    /// The root must be unlocked before credential use.
    #[error("Unlock the root to use credentials.")]
    CredentialLocked,
    /// A root must exist before credential use.
    #[error("Create a root to use credentials.")]
    CredentialRootless,
    /// Plaintext roots cannot protect credentials.
    #[error("Add a wrapping to the root to use credentials.")]
    CredentialPlaintext,
    /// Root transitions block credential access.
    #[error("Complete the root transition before using credentials.")]
    CredentialTransitionPending,
    /// No credential matches the ID.
    #[error("The credential does not exist.")]
    CredentialNotFound,
    /// Inventory cannot be trusted.
    #[error("The credential inventory is corrupt.")]
    CredentialInventoryCorrupt,
    /// Payload cannot be trusted.
    #[error("The credential payload is missing or corrupt.")]
    CredentialPayloadCorrupt,
    /// Request does not match the bound origin.
    #[error("The requested origin is not permitted for this credential.")]
    CredentialOriginMismatch,
    /// URL is not a valid HTTPS origin.
    #[error("The credential origin must be a valid HTTPS URL.")]
    CredentialOriginInvalid,
    /// Root creation was requested when a root already exists.
    #[error("A root already exists; creation was refused.")]
    RootAlreadyExists,
    /// No root exists for the requested operation.
    #[error("No root exists.")]
    RootNotFound,
    /// The root cannot be locked in its current state.
    #[error("The plaintext root cannot be locked.")]
    RootNotLockable,
    /// The root cannot be unlocked in its current state.
    #[error("The plaintext root has no passphrase to unlock.")]
    RootNotUnlockable,
    /// The requested root mechanism does not exist.
    #[error("No unlock mechanism matches this request.")]
    MechanismNotFound,
    /// The selected mechanism has a different kind than requested.
    #[error("This unlock mechanism requires a different unlock method.")]
    MechanismKindMismatch,
    /// The FIDO device could not be opened.
    #[error(
        "No single FIDO2 security key is available over HID. Connect exactly one key and check device permissions."
    )]
    FidoDeviceUnavailable,
    /// The FIDO device does not support hmac-secret.
    #[error("This security key does not support the hmac-secret extension.")]
    FidoUnsupported,
    /// Checking the FIDO device's capabilities failed.
    #[error("The security key's capabilities could not be read.")]
    FidoCapabilityCheck,
    /// The FIDO credential could not be created.
    #[error(
        "The security key did not create a credential. It may have timed out, been cancelled, or rejected the PIN."
    )]
    FidoCredentialCreate,
    /// FIDO attestation or stored credential metadata is invalid.
    #[error("The security key's attestation could not be verified; the credential was not saved.")]
    FidoCredentialInvalid,
    /// A FIDO assertion failed or could not be verified.
    #[error(
        "The security key did not return an assertion. It may have timed out, been cancelled, or rejected the PIN."
    )]
    FidoAssertion,
    /// The FIDO assertion omitted its hmac-secret output.
    #[error("The security key did not return the hmac-secret output.")]
    FidoOutputMissing,
    /// The FIDO output echoed the supplied salt instead of key material.
    #[error("The security key returned the salt instead of a derived secret; the unlock was refused.")]
    FidoOutputEchoedSalt,
    /// The blocking FIDO task failed to join.
    #[error("The security key task stopped before it finished.")]
    FidoBlockingTask,
    /// The FIDO-derived key could not unlock the root.
    #[error("The security key did not unlock this root; the credential or stored data may not match.")]
    FidoUnlockFailed,
    /// The operation requires an unlocked root.
    #[error("The root must be unlocked for this operation.")]
    RootNotUnlocked,
    /// A mechanism label was empty.
    #[error("The mechanism label must not be empty.")]
    MechanismLabelEmpty,
    /// Peer status could not be obtained for the operation.
    #[error("The machine's peer status could not be read, so the last unlock mechanism was not removed.")]
    PeerStatusUnavailable,
    /// Removing the last mechanism is refused while peers exist.
    #[error("Remote machines are admitted; the last unlock mechanism cannot be removed.")]
    LastMechanismHasPeers,
    /// Root custody records are inconsistent for the stated reason.
    #[error("The root custody record is inconsistent; the operation was refused. ({})", .reason.label())]
    RootInconsistent { reason: RootInconsistency },
    /// The root holder type is unsupported.
    #[error("This root holder is not supported yet.")]
    RootHolderUnsupported,
    /// An empty passphrase was supplied.
    #[error("The passphrase must not be empty.")]
    PassphraseEmpty,
    /// The passphrase could not unlock the root.
    #[error("The passphrase does not unlock this root; the root remains locked.")]
    WrongPassphrase,
    /// Wrapping the root key failed.
    #[error("Protecting the root with the passphrase failed.")]
    KeyWrapFailed,
    /// Secure random bytes could not be obtained.
    #[error("Secure random bytes are unavailable.")]
    EntropyUnavailable,
    /// The system clock could not provide the required time.
    #[error("The system clock is unavailable.")]
    ClockUnavailable,
    /// Reading a keyring entry failed.
    #[error("Reading the root from the operating-system keyring failed.")]
    #[specta(skip)]
    KeyringRead(#[source] keyring::Error),
    /// Writing a keyring entry failed.
    #[error("Writing the root to the operating-system keyring failed.")]
    #[specta(skip)]
    KeyringWrite(#[source] keyring::Error),
    /// Deleting a keyring entry failed.
    #[error("Removing the root from the operating-system keyring failed.")]
    #[specta(skip)]
    KeyringDelete(#[source] keyring::Error),
    /// Root metadata could not be encoded.
    #[error("Encoding root metadata failed.")]
    #[specta(skip)]
    MetadataEncode(#[source] serde_json::Error),
    /// Stored root metadata could not be decoded.
    #[error("Decoding root metadata failed.")]
    #[specta(skip)]
    MetadataDecode(#[source] serde_json::Error),
    /// A write failed and the writes made before it could not all be removed.
    #[error("Root creation failed, and the newly written seed could not be removed.")]
    CreateCompensationFailed,
    /// Certificate data could not be encoded.
    #[error("Encoding the certification body failed.")]
    #[specta(skip)]
    CertificationEncode(#[source] serde_json::Error),
    /// A certificate failed signature or identity verification.
    #[error("The machine certificate is invalid or belongs to another identity.")]
    CertificateInvalid,
    /// No public verification anchor has been installed.
    #[error("The certificate trust anchor is missing.")]
    CertificateAnchorMissing,
    /// The requested anchor or signing domain differs from the installed one.
    #[error("The certificate trust anchor does not match.")]
    CertificateAnchorMismatch,
    /// The bus dispatch context was invalid.
    #[error("The enclave request context is invalid.")]
    #[specta(skip)]
    DispatchContext(#[from] DispatchContextError),
    /// An underlying authentication operation failed.
    #[error("The enclave request could not be authenticated.")]
    #[specta(skip)]
    Auth(#[from] AvesAuthError),
    /// Sending a request to the enclave actor failed.
    #[error("The enclave channel could not send the request.")]
    ChannelSend,
    /// Receiving the enclave actor's response failed.
    #[error("The enclave channel did not return a response.")]
    ChannelReceive,
    /// The enclave actor returned a response of an unexpected kind.
    #[error("The enclave returned an unexpected response. (expected {expected}, got {actual})")]
    UnexpectedResponse { expected: String, actual: String },
}

impl rspc::Error for EnclaveError {
    fn into_procedure_error(self) -> rspc::ProcedureError {
        rspc::ProcedureError::Resolver(rspc::ResolverError::new(self.to_string(), Some(self)))
    }
}

impl EnclaveError {
    /// Stable client-facing error code for root custody failures.
    pub(crate) fn rpc_code(&self) -> &'static str {
        match self {
            Self::CreatorOwnerMismatch => "enclave_creator_owner_mismatch",
            Self::CreatorSelectionRequired => "enclave_creator_selection_required",
            Self::CreatorMachineMismatch => "enclave_creator_machine_mismatch",
            Self::CreatorDescriptorConflict => "enclave_creator_descriptor_conflict",
            Self::RootSigningLocked => "enclave_root_signing_locked",
            Self::RootSigningPlaintext => "enclave_root_signing_plaintext",
            Self::RootSigningTransitionPending => "enclave_root_signing_transition_pending",
            Self::CredentialLocked => "enclave_credential_locked",
            Self::CredentialRootless => "enclave_credential_rootless",
            Self::CredentialPlaintext => "enclave_credential_plaintext",
            Self::CredentialTransitionPending => "enclave_credential_transition_pending",
            Self::CredentialNotFound => "enclave_credential_not_found",
            Self::CredentialInventoryCorrupt => "enclave_credential_inventory_corrupt",
            Self::CredentialPayloadCorrupt => "enclave_credential_payload_corrupt",
            Self::CredentialOriginMismatch => "enclave_credential_origin_mismatch",
            Self::CredentialOriginInvalid => "enclave_credential_origin_invalid",
            Self::RootAlreadyExists => "enclave_root_already_exists",
            Self::RootNotFound => "enclave_root_not_found",
            Self::RootNotLockable => "enclave_root_not_lockable",
            Self::RootNotUnlockable => "enclave_root_not_unlockable",
            Self::MechanismNotFound => "enclave_mechanism_not_found",
            Self::MechanismKindMismatch => "enclave_mechanism_kind_mismatch",
            Self::FidoDeviceUnavailable => "enclave_fido_device_unavailable",
            Self::FidoUnsupported => "enclave_fido_unsupported",
            Self::FidoCapabilityCheck => "enclave_fido_capability_check",
            Self::FidoCredentialCreate => "enclave_fido_credential_create",
            Self::FidoCredentialInvalid => "enclave_fido_credential_invalid",
            Self::FidoAssertion => "enclave_fido_assertion",
            Self::FidoOutputMissing => "enclave_fido_output_missing",
            Self::FidoOutputEchoedSalt => "enclave_fido_output_echoed_salt",
            Self::FidoBlockingTask => "enclave_fido_blocking_task",
            Self::FidoUnlockFailed => "enclave_fido_unlock_failed",
            Self::RootNotUnlocked => "enclave_root_not_unlocked",
            Self::MechanismLabelEmpty => "enclave_mechanism_label_empty",
            Self::PeerStatusUnavailable => "enclave_peer_status_unavailable",
            Self::LastMechanismHasPeers => "enclave_last_mechanism_has_peers",
            Self::RootInconsistent { .. } => "enclave_root_inconsistent",
            Self::RootHolderUnsupported => "enclave_root_holder_unsupported",
            Self::PassphraseEmpty => "enclave_passphrase_empty",
            Self::WrongPassphrase => "enclave_wrong_passphrase",
            Self::KeyWrapFailed => "enclave_key_wrap_failed",
            Self::EntropyUnavailable => "enclave_entropy_unavailable",
            Self::ClockUnavailable => "clock_unavailable",
            Self::KeyringRead(_) | Self::KeyringWrite(_) | Self::KeyringDelete(_) => "keyring",
            Self::MetadataEncode(_) | Self::MetadataDecode(_) => "enclave_metadata",
            Self::CreateCompensationFailed => "enclave_compensation_failed",
            Self::CertificationEncode(_) => "enclave_certification_encode",
            Self::CertificateInvalid => "enclave_certificate_invalid",
            Self::CertificateAnchorMissing => "enclave_certificate_anchor_missing",
            Self::CertificateAnchorMismatch => "enclave_certificate_anchor_mismatch",
            Self::DispatchContext(_) | Self::Auth(_) | Self::ChannelSend | Self::ChannelReceive => "infrastructure",
            Self::UnexpectedResponse { .. } => "unexpected_response",
        }
    }
}

impl From<CryptoError> for EnclaveError {
    fn from(error: CryptoError) -> Self {
        match error {
            CryptoError::EmptyInput => Self::PassphraseEmpty,
            CryptoError::Entropy => Self::EntropyUnavailable,
            CryptoError::Decryption => Self::WrongPassphrase,
            CryptoError::KeyDerivation
            | CryptoError::Encryption
            | CryptoError::UnsupportedVersion
            | CryptoError::InvalidRootLength
            | CryptoError::MalformedBlob => Self::KeyWrapFailed,
        }
    }
}

impl From<GeneratedCallError<EnclaveError>> for EnclaveError {
    fn from(error: GeneratedCallError<EnclaveError>) -> Self {
        match error {
            GeneratedCallError::DomainError(error) => error,
            GeneratedCallError::Authentication(error) => error.into(),
            GeneratedCallError::InputClosed => Self::ChannelSend,
            GeneratedCallError::ReplyDropped => Self::ChannelReceive,
            GeneratedCallError::UnexpectedResponse { expected, actual } => Self::UnexpectedResponse {
                expected: expected.to_owned(),
                actual: actual.to_owned(),
            },
        }
    }
}

impl From<SharedInfraError> for EnclaveError {
    fn from(error: SharedInfraError) -> Self {
        match error {
            SharedInfraError::ChannelSend { .. } => Self::ChannelSend,
            SharedInfraError::ChannelRecv { .. }
            | SharedInfraError::OneshotReplyTimeout { .. }
            | SharedInfraError::OneshotReplyMissing { .. } => Self::ChannelReceive,
        }
    }
}
