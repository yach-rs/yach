//! FIDO2 `hmac-secret` adapter for enclave root unlock. Each HID session is opened, used and dropped
//! inside one blocking closure, so the device handle and the keyring never cross the boundary. Only
//! the derived output is returned, as a zeroizing buffer. Credential ID, RP ID and salt are public
//! metadata retained only in the keyring.

use ctap_hid_fido2::fidokey::get_assertion::get_assertion_params::Assertion;
use ctap_hid_fido2::fidokey::get_assertion::get_assertion_params::Extension as AssertionExtension;
use ctap_hid_fido2::fidokey::get_info::{InfoOption, InfoParam};
use ctap_hid_fido2::fidokey::make_credential::make_credential_params::Extension as CredentialExtension;
use ctap_hid_fido2::public_key::{PublicKey, PublicKeyType};
use ctap_hid_fido2::{Cfg, FidoKeyHid, FidoKeyHidFactory, verifier};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use zeroize::{Zeroize, Zeroizing};

const SALT_LENGTH: usize = 32;
const OUTPUT_LENGTH: usize = 32;
pub(super) const RP_ID: &str = "yach.enclave";

/// Typed FIDO2 adapter failure. Carries no SDK message text and no secret bytes; the SDK's
/// `anyhow` errors are dropped because the SDK source does not establish a classification for them.
#[derive(Debug, Error)]
pub(super) enum FidoError {
    /// The FIDO device could not be opened.
    #[error(
        "No single FIDO2 security key is available over HID. Connect exactly one key and check device permissions."
    )]
    DeviceUnavailable,
    /// The device does not support hmac-secret.
    #[error("This security key does not support the hmac-secret extension.")]
    HmacSecretUnsupported,
    /// Checking device capabilities failed.
    #[error("The security key's capabilities could not be read.")]
    CapabilityCheck,
    /// Credential creation failed.
    #[error(
        "The security key did not create a credential. It may have timed out, been cancelled, or rejected the PIN."
    )]
    CredentialCreate,
    /// Attestation or stored credential metadata is invalid.
    #[error("The security key's attestation could not be verified; the credential was not saved.")]
    AttestationInvalid,
    /// An assertion failed or could not be verified.
    #[error(
        "The security key did not return an assertion. It may have timed out, been cancelled, or rejected the PIN."
    )]
    Assertion,
    /// The assertion omitted its hmac-secret output.
    #[error("The security key did not return the hmac-secret output.")]
    OutputMissing,
    /// The hmac-secret output echoed the supplied salt.
    #[error("The security key returned the salt instead of a derived secret; the unlock was refused.")]
    OutputEchoedSalt,
    /// Secure random salt generation failed.
    #[error("Secure random bytes are unavailable.")]
    Entropy,
    /// The blocking FIDO task failed to join.
    #[error("The security key task stopped before it finished.")]
    BlockingTask(#[source] tokio::task::JoinError),
}

/// Public credential record stored as mechanism metadata. Holds no PIN and no HMAC output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct FidoCredentialMetadata {
    pub(super) credential_id: Vec<u8>,
    pub(super) rp_id: String,
    pub(super) hmac_salt: [u8; SALT_LENGTH],
    pub(super) public_key: Vec<u8>,
    pub(super) ed25519: bool,
}

impl FidoCredentialMetadata {
    pub(super) fn is_valid(&self) -> bool {
        self.rp_id == RP_ID
            && !self.credential_id.is_empty()
            && self.credential_id.len() <= 1024
            && if self.ed25519 {
                self.public_key.len() == 32
            } else {
                self.public_key.len() == 65 && self.public_key.first() == Some(&4)
            }
    }
}

/// Enrollment result: public metadata plus the authenticator output for the fresh salt.
/// No `Debug` derive, so the output cannot be printed by accident.
pub(super) struct Enrollment {
    pub(super) metadata: FidoCredentialMetadata,
    pub(super) output: Zeroizing<[u8; OUTPUT_LENGTH]>,
}

/// Accepts the extension output only when present and different from the salt sent.
/// Equality means the input was echoed back, which is not key material. This guard detects exact
/// echo only; it does not prove the output came from the authenticator.
fn classify_output(
    salt: &[u8; SALT_LENGTH],
    output: Option<[u8; OUTPUT_LENGTH]>,
) -> Result<Zeroizing<[u8; OUTPUT_LENGTH]>, FidoError> {
    let secret = Zeroizing::new(output.ok_or(FidoError::OutputMissing)?);
    if *secret == *salt {
        return Err(FidoError::OutputEchoedSalt);
    }
    Ok(secret)
}

fn open_device() -> Result<FidoKeyHid, FidoError> {
    let mut config = Cfg::init();
    // The touch prompt is a UI concern; keep the SDK from printing to the terminal.
    config.enable_keep_alive_msg = false;
    FidoKeyHidFactory::create(&config).map_err(|_| FidoError::DeviceUnavailable)
}

fn require_hmac_secret(device: &FidoKeyHid) -> Result<(), FidoError> {
    let supported = device
        .enable_info_param(&InfoParam::ExtensionsHmacSecret)
        .map_err(|_| FidoError::CapabilityCheck)?;
    if supported {
        Ok(())
    } else {
        Err(FidoError::HmacSecretUnsupported)
    }
}

fn random_salt() -> Result<[u8; SALT_LENGTH], FidoError> {
    let mut salt = [0u8; SALT_LENGTH];
    getrandom::fill(&mut salt).map_err(|_| FidoError::Entropy)?;
    Ok(salt)
}

/// Wipes decrypted extension outputs retained by the returned SDK assertion.
struct AssertionGuard(Assertion);

impl Drop for AssertionGuard {
    fn drop(&mut self) {
        for extension in &mut self.0.extensions {
            match extension {
                AssertionExtension::HmacSecret(Some(value)) => value.zeroize(),
                AssertionExtension::HmacSecret2(Some((first, second))) => {
                    first.zeroize();
                    second.zeroize();
                }
                _ => {}
            }
        }
    }
}

/// Runs and verifies one hmac-secret assertion for a credential and salt.
fn derive_output(
    device: &FidoKeyHid,
    rp_id: &str,
    credential_id: &[u8],
    public_key: &PublicKey,
    salt: &[u8; SALT_LENGTH],
    pin: Option<&str>,
) -> Result<Zeroizing<[u8; OUTPUT_LENGTH]>, FidoError> {
    let challenge = verifier::create_challenge();
    let extensions = vec![AssertionExtension::HmacSecret(Some(*salt))];
    let assertion = AssertionGuard(
        device
            .get_assertion_with_extensions(rp_id, &challenge, &[credential_id.to_vec()], pin, Some(&extensions))
            .map_err(|_| FidoError::Assertion)?,
    );
    let assertion = &assertion.0;
    if (!assertion.credential_id.is_empty() && assertion.credential_id != credential_id)
        || !assertion.flags.user_present_result
        || !assertion.flags.user_verified_result
        || assertion.flags.attested_credential_data_included
        || !assertion.flags.extension_data_included
        || !verifier::verify_assertion(rp_id, public_key, &challenge, assertion)
    {
        return Err(FidoError::Assertion);
    }
    let output = assertion
        .extensions
        .iter()
        .find_map(|extension| match extension {
            AssertionExtension::HmacSecret(bytes) => *bytes,
            _ => None,
        });
    classify_output(salt, output)
}

fn enroll_blocking(rp_id: &str, pin: Option<&str>) -> Result<Enrollment, FidoError> {
    let device = open_device()?;
    require_hmac_secret(&device)?;

    let challenge = verifier::create_challenge();
    let extensions = vec![CredentialExtension::HmacSecret(Some(true))];
    let attestation = device
        .make_credential_with_extensions(rp_id, &challenge, pin, Some(&extensions))
        .map_err(|_| FidoError::CredentialCreate)?;

    if attestation.attstmt_x5c.is_empty()
        || !attestation.flags.user_present_result
        || !attestation.flags.user_verified_result
        || !attestation.flags.attested_credential_data_included
        || !attestation
            .extensions
            .iter()
            .any(|ext| matches!(ext, CredentialExtension::HmacSecret(Some(true))))
    {
        return Err(FidoError::AttestationInvalid);
    }
    // The SDK verifier panics for malformed certificates. Convert that to a recoverable refusal.
    let verified = std::panic::catch_unwind(|| verifier::verify_attestation(rp_id, &challenge, &attestation))
        .map_err(|_| FidoError::AttestationInvalid)?;
    if !verified.is_success || verified.credential_id.is_empty() || verified.credential_public_key.der.is_empty() {
        return Err(FidoError::AttestationInvalid);
    }
    let ed25519 = match &verified.credential_public_key.key_type {
        PublicKeyType::Ecdsa256 => false,
        PublicKeyType::Ed25519 => true,
        PublicKeyType::Unknown => return Err(FidoError::AttestationInvalid),
    };
    let credential_id = verified.credential_id;

    let hmac_salt = random_salt()?;
    let metadata = FidoCredentialMetadata {
        credential_id,
        rp_id: rp_id.to_owned(),
        hmac_salt,
        public_key: verified.credential_public_key.der,
        ed25519,
    };
    if !metadata.is_valid() {
        return Err(FidoError::AttestationInvalid);
    }
    let key_type = if ed25519 {
        PublicKeyType::Ed25519
    } else {
        PublicKeyType::Ecdsa256
    };
    let key = PublicKey::with_der(&metadata.public_key, key_type);
    let output = derive_output(&device, rp_id, &metadata.credential_id, &key, &hmac_salt, pin)?;
    Ok(Enrollment { metadata, output })
}

fn unlock_blocking(
    metadata: &FidoCredentialMetadata,
    pin: Option<&str>,
) -> Result<Zeroizing<[u8; OUTPUT_LENGTH]>, FidoError> {
    if !metadata.is_valid() {
        return Err(FidoError::AttestationInvalid);
    }
    let device = open_device()?;
    require_hmac_secret(&device)?;
    let key_type = if metadata.ed25519 {
        PublicKeyType::Ed25519
    } else {
        PublicKeyType::Ecdsa256
    };
    let key = PublicKey::with_der(&metadata.public_key, key_type);
    derive_output(
        &device,
        &metadata.rp_id,
        &metadata.credential_id,
        &key,
        &metadata.hmac_salt,
        pin,
    )
}

async fn run_blocking<T, F>(work: F) -> Result<T, FidoError>
where
    F: FnOnce() -> Result<T, FidoError> + Send + 'static,
    T: Send + 'static,
{
    tokio::task::spawn_blocking(work)
        .await
        .map_err(FidoError::BlockingTask)?
}

/// Reads whether the key verifies the user itself, needs a PIN, or can do neither. No touch is requested.
/// A key whose built-in verification has run out of attempts needs its PIN.
pub(super) async fn probe() -> Result<super::types::SecurityKeyStatus, FidoError> {
    use super::types::SecurityKeyStatus;
    run_blocking(|| {
        let device = open_device()?;
        require_hmac_secret(&device)?;
        let option = |option| {
            device
                .enable_info_option(&option)
                .map_err(|_| FidoError::CapabilityCheck)
        };
        let pin_set = option(InfoOption::ClientPin)?;
        // With no built-in attempts left the key refuses its own verification until the PIN is given.
        // A key that cannot report the count is treated as usable.
        let uv_blocked = pin_set == Some(true) && device.get_uv_retries().is_ok_and(|left| left <= 0);
        Ok(match (option(InfoOption::Uv)?, pin_set) {
            (Some(true), _) if !uv_blocked => SecurityKeyStatus::Ready,
            (_, Some(true)) => SecurityKeyStatus::PinRequired,
            _ => SecurityKeyStatus::PinNotSet,
        })
    })
    .await
}

/// Creates a credential, verifies its attestation with the SDK, and derives the output for a fresh salt.
pub(super) async fn enroll(rp_id: String, pin: Option<Zeroizing<String>>) -> Result<Enrollment, FidoError> {
    run_blocking(move || enroll_blocking(&rp_id, pin.as_ref().map(|text| text.as_str()))).await
}

/// Derives the output for stored public metadata. Requires a touch on the device.
pub(super) async fn unlock(
    metadata: FidoCredentialMetadata,
    pin: Option<Zeroizing<String>>,
) -> Result<Zeroizing<[u8; OUTPUT_LENGTH]>, FidoError> {
    run_blocking(move || unlock_blocking(&metadata, pin.as_ref().map(|text| text.as_str()))).await
}

#[cfg(test)]
mod tests {
    use super::*;

    const SALT: [u8; SALT_LENGTH] = [7; SALT_LENGTH];

    #[test]
    fn distinct_output_is_accepted() {
        let secret = classify_output(&SALT, Some([9; OUTPUT_LENGTH])).expect("distinct output is accepted");

        assert_eq!(*secret, [9; OUTPUT_LENGTH]);
    }

    #[test]
    fn echoed_salt_is_refused() {
        let error = classify_output(&SALT, Some(SALT)).expect_err("echoed salt is refused");

        assert!(matches!(error, FidoError::OutputEchoedSalt));
    }

    #[test]
    fn missing_output_is_refused() {
        let error = classify_output(&SALT, None).expect_err("missing output is refused");

        assert!(matches!(error, FidoError::OutputMissing));
    }

    #[test]
    fn metadata_round_trips_public_fields_only() {
        let metadata = FidoCredentialMetadata {
            credential_id: vec![1, 2, 3],
            rp_id: "yach.enclave".to_owned(),
            hmac_salt: SALT,
            public_key: vec![4, 5, 6],
            ed25519: false,
        };
        let json = serde_json::to_string(&metadata).expect("metadata encodes");
        let decoded: FidoCredentialMetadata = serde_json::from_str(&json).expect("metadata decodes");

        assert_eq!(decoded, metadata);
        assert!(!json.contains("output"));
        assert!(!json.contains("pin"));
    }
}
