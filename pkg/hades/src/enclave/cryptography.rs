//! Argon2id and ChaCha20-Poly1305 wrapping for the enclave root seed.
//!
//! Adapted from Sluice `pkg/poseidon/src/enclave/cryptography.rs` (`mod encryption`). Errors are
//! typed and carry no formatted detail, so no secret material can reach a message.

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use serde::{Deserialize, Serialize};
use std::fmt;
use uuid::Uuid;
use zeroize::Zeroizing;

use super::fido::FidoCredentialMetadata;

const ROOT_SEED_LENGTH: usize = 32;
const ENCRYPTED_KEY_VERSION: u8 = 1;
const SALT_LENGTH: usize = 16;
const NONCE_LENGTH: usize = 12;
const DERIVED_KEY_LENGTH: usize = 32;
const TAG_LENGTH: usize = 16;
const ARGON2_MEMORY_COST_KIB: u32 = 19_456;
const ARGON2_TIME_COST: u32 = 2;
const ARGON2_PARALLELISM: u32 = 1;
const CREDENTIAL_KEY_CONTEXT: &str = "yach enclave credential payload key v1";

/// Authenticated credential ciphertext for one root generation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct CredentialBlob {
    pub(super) version: u8,
    pub(super) public_key: [u8; 32],
    pub(super) nonce: [u8; NONCE_LENGTH],
    pub(super) ciphertext: Vec<u8>,
}

/// Encrypts arbitrary credential bytes under a root-derived key and binds identity and generation.
pub(super) fn encrypt_credential(
    seed: &[u8; ROOT_SEED_LENGTH],
    id: Uuid,
    public_key: [u8; 32],
    plaintext: &[u8],
) -> Result<CredentialBlob, CryptoError> {
    let key = Zeroizing::new(blake3::derive_key(CREDENTIAL_KEY_CONTEXT, seed));
    let cipher = ChaCha20Poly1305::new((&*key).into());
    let mut nonce = [0; NONCE_LENGTH];
    getrandom::fill(&mut nonce).map_err(|_| CryptoError::Entropy)?;
    let mut aad = [0; 48];
    aad[..16].copy_from_slice(id.as_bytes());
    aad[16..].copy_from_slice(&public_key);
    let ciphertext = cipher
        .encrypt(
            (&nonce).into(),
            Payload {
                msg: plaintext,
                aad: &aad,
            },
        )
        .map_err(|_| CryptoError::Encryption)?;
    Ok(CredentialBlob {
        version: 1,
        public_key,
        nonce,
        ciphertext,
    })
}

/// Authenticates and decrypts one credential generation into zeroizing memory.
pub(super) fn decrypt_credential(
    seed: &[u8; ROOT_SEED_LENGTH],
    id: Uuid,
    public_key: [u8; 32],
    blob: &CredentialBlob,
) -> Result<Zeroizing<Vec<u8>>, CryptoError> {
    if blob.version != 1 || blob.public_key != public_key || blob.ciphertext.len() < TAG_LENGTH {
        return Err(CryptoError::MalformedBlob);
    }
    let key = Zeroizing::new(blake3::derive_key(CREDENTIAL_KEY_CONTEXT, seed));
    let cipher = ChaCha20Poly1305::new((&*key).into());
    let mut aad = [0; 48];
    aad[..16].copy_from_slice(id.as_bytes());
    aad[16..].copy_from_slice(&public_key);
    cipher
        .decrypt(
            (&blob.nonce).into(),
            Payload {
                msg: &blob.ciphertext,
                aad: &aad,
            },
        )
        .map(Zeroizing::new)
        .map_err(|_| CryptoError::Decryption)
}

/// Typed failure of root wrapping. Carries no secret bytes and no formatted detail.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(super) enum CryptoError {
    /// An unlock secret or plaintext was empty.
    EmptyInput,
    /// Secure random bytes were unavailable.
    Entropy,
    /// Argon2id parameter construction or derivation failed.
    KeyDerivation,
    /// ChaCha20-Poly1305 encryption failed.
    Encryption,
    /// Authentication failed: wrong unlock secret or damaged stored data.
    Decryption,
    /// The stored blob uses an encryption version this build does not read.
    UnsupportedVersion,
    /// The decrypted root did not have the expected length.
    InvalidRootLength,
    /// The stored blob's parameters or ciphertext length are not ones this build writes.
    MalformedBlob,
}

impl fmt::Display for CryptoError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::EmptyInput => "The unlock secret and the root must not be empty.",
            Self::Entropy => "Secure random bytes are unavailable.",
            Self::KeyDerivation => "Deriving the key from the unlock secret failed.",
            Self::Encryption => "Encrypting the root failed.",
            Self::Decryption => {
                "Decrypting the root failed: the unlock secret does not match or the stored data is damaged."
            }
            Self::UnsupportedVersion => "The stored root uses an unsupported encryption version.",
            Self::InvalidRootLength => "The decrypted root has an unexpected length.",
            Self::MalformedBlob => "The stored root blob has parameters or a length this build does not accept.",
        })
    }
}

impl std::error::Error for CryptoError {}

/// Argon2id parameters stored beside the encrypted root.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub(super) struct KeyDerivationParams {
    /// Per-encryption random salt.
    pub(super) salt: [u8; SALT_LENGTH],
    /// Argon2 memory cost in KiB.
    pub(super) memory_cost_kib: u32,
    /// Argon2 iteration count.
    pub(super) time_cost: u32,
    /// Argon2 lane count.
    pub(super) parallelism: u32,
}

impl KeyDerivationParams {
    /// Build default Argon2id parameters with a fresh random salt.
    fn generate() -> Result<Self, CryptoError> {
        let mut salt = [0u8; SALT_LENGTH];
        getrandom::fill(&mut salt).map_err(|_| CryptoError::Entropy)?;

        Ok(Self {
            salt,
            memory_cost_kib: ARGON2_MEMORY_COST_KIB,
            time_cost: ARGON2_TIME_COST,
            parallelism: ARGON2_PARALLELISM,
        })
    }
}

/// ChaCha20-Poly1305 encrypted root material and the parameters needed to open it.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub(super) struct EncryptedKeyBlob {
    /// Encryption format version.
    pub(super) version: u8,
    /// Key derivation parameters.
    pub(super) kdf: KeyDerivationParams,
    /// ChaCha20-Poly1305 nonce, fresh for every blob.
    pub(super) nonce: [u8; NONCE_LENGTH],
    /// Authenticated ciphertext.
    pub(super) ciphertext: Vec<u8>,
    /// Private keyring-only FIDO credential data, absent from legacy password wraps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) fido: Option<FidoCredentialMetadata>,
}

/// Wrap a 32-byte root seed under an unlock secret.
pub(super) fn encrypt_root_seed(
    seed: &Zeroizing<[u8; ROOT_SEED_LENGTH]>,
    unlock_secret: &[u8],
) -> Result<EncryptedKeyBlob, CryptoError> {
    encrypt_key_bytes(&seed[..], unlock_secret)
}

/// Open a wrapped root seed. The returned seed is zeroized on drop.
pub(super) fn decrypt_root_seed(
    blob: &EncryptedKeyBlob,
    unlock_secret: &[u8],
) -> Result<Zeroizing<[u8; ROOT_SEED_LENGTH]>, CryptoError> {
    // Structure is checked before any Argon2 work, so stored parameters never reach the KDF unvalidated.
    check_blob_structure(blob)?;
    let plaintext = decrypt_key_bytes(blob, unlock_secret)?;
    if plaintext.len() != ROOT_SEED_LENGTH {
        return Err(CryptoError::InvalidRootLength);
    }

    let mut seed = Zeroizing::new([0u8; ROOT_SEED_LENGTH]);
    seed.copy_from_slice(&plaintext);
    Ok(seed)
}

/// Checks a stored blob's version, KDF parameters, and ciphertext length without deriving a key.
/// Parameters must equal the ones this build writes; anything else is refused before any Argon2 work.
pub(super) fn check_blob_structure(blob: &EncryptedKeyBlob) -> Result<(), CryptoError> {
    if blob.version != ENCRYPTED_KEY_VERSION {
        return Err(CryptoError::UnsupportedVersion);
    }
    let kdf = &blob.kdf;
    if kdf.memory_cost_kib != ARGON2_MEMORY_COST_KIB
        || kdf.time_cost != ARGON2_TIME_COST
        || kdf.parallelism != ARGON2_PARALLELISM
        || blob.ciphertext.len() != ROOT_SEED_LENGTH + TAG_LENGTH
    {
        return Err(CryptoError::MalformedBlob);
    }
    Ok(())
}

/// Encrypt key bytes using Argon2id and ChaCha20-Poly1305.
fn encrypt_key_bytes(plaintext: &[u8], unlock_secret: &[u8]) -> Result<EncryptedKeyBlob, CryptoError> {
    if plaintext.is_empty() {
        return Err(CryptoError::EmptyInput);
    }

    let kdf = KeyDerivationParams::generate()?;
    let cipher = cipher_from_secret(unlock_secret, &kdf)?;
    let mut nonce_bytes = [0u8; NONCE_LENGTH];
    getrandom::fill(&mut nonce_bytes).map_err(|_| CryptoError::Entropy)?;

    let nonce: &Nonce = (&nonce_bytes).into();
    let ciphertext = cipher
        .encrypt(nonce, plaintext)
        .map_err(|_| CryptoError::Encryption)?;

    Ok(EncryptedKeyBlob {
        version: ENCRYPTED_KEY_VERSION,
        kdf,
        nonce: nonce_bytes,
        ciphertext,
        fido: None,
    })
}

/// Decrypt key bytes using Argon2id and ChaCha20-Poly1305.
fn decrypt_key_bytes(blob: &EncryptedKeyBlob, unlock_secret: &[u8]) -> Result<Zeroizing<Vec<u8>>, CryptoError> {
    if blob.version != ENCRYPTED_KEY_VERSION {
        return Err(CryptoError::UnsupportedVersion);
    }

    let cipher = cipher_from_secret(unlock_secret, &blob.kdf)?;
    let nonce: &Nonce = (&blob.nonce).into();

    cipher
        .decrypt(nonce, blob.ciphertext.as_ref())
        .map(Zeroizing::new)
        .map_err(|_| CryptoError::Decryption)
}

/// Derive the ChaCha20-Poly1305 key from the unlock secret. The derived key is zeroized on drop.
fn cipher_from_secret(unlock_secret: &[u8], kdf: &KeyDerivationParams) -> Result<ChaCha20Poly1305, CryptoError> {
    if unlock_secret.is_empty() {
        return Err(CryptoError::EmptyInput);
    }

    let mut derived_key = Zeroizing::new([0u8; DERIVED_KEY_LENGTH]);
    let params = Params::new(
        kdf.memory_cost_kib,
        kdf.time_cost,
        kdf.parallelism,
        Some(DERIVED_KEY_LENGTH),
    )
    .map_err(|_| CryptoError::KeyDerivation)?;
    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);

    argon2
        .hash_password_into(unlock_secret, &kdf.salt, &mut derived_key[..])
        .map_err(|_| CryptoError::KeyDerivation)?;

    let key: &Key = (&*derived_key).into();
    Ok(ChaCha20Poly1305::new(key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credential_ciphertext_binds_id_generation_and_rejects_tampering() {
        let seed = root_seed();
        let id = Uuid::new_v4();
        let generation = [4; 32];
        let mut blob = encrypt_credential(&seed, id, generation, b"credential").unwrap();
        assert_eq!(
            &**decrypt_credential(&seed, id, generation, &blob).unwrap(),
            b"credential"
        );
        assert!(decrypt_credential(&seed, Uuid::new_v4(), generation, &blob).is_err());
        assert!(decrypt_credential(&seed, id, [5; 32], &blob).is_err());
        blob.ciphertext[0] ^= 1;
        assert!(decrypt_credential(&seed, id, generation, &blob).is_err());
    }

    const UNLOCK_SECRET: &[u8] = b"correct horse battery staple";

    fn root_seed() -> Zeroizing<[u8; ROOT_SEED_LENGTH]> {
        Zeroizing::new([9u8; ROOT_SEED_LENGTH])
    }

    #[test]
    fn round_trips_root_seed() {
        let blob = encrypt_root_seed(&root_seed(), UNLOCK_SECRET).expect("root seed encrypts");
        let decrypted = decrypt_root_seed(&blob, UNLOCK_SECRET).expect("root seed decrypts");

        assert_eq!(*decrypted, *root_seed());
    }

    #[test]
    fn wrong_unlock_secret_is_rejected() {
        let blob = encrypt_root_seed(&root_seed(), UNLOCK_SECRET).expect("root seed encrypts");
        let error = decrypt_root_seed(&blob, b"wrong secret").expect_err("wrong secret fails");

        assert_eq!(error, CryptoError::Decryption);
    }

    #[test]
    fn tampered_ciphertext_is_rejected() {
        let mut blob = encrypt_root_seed(&root_seed(), UNLOCK_SECRET).expect("root seed encrypts");
        blob.ciphertext[0] ^= 1;
        let error = decrypt_root_seed(&blob, UNLOCK_SECRET).expect_err("tampered ciphertext fails");

        assert_eq!(error, CryptoError::Decryption);
    }

    #[test]
    fn tampered_nonce_is_rejected() {
        let mut blob = encrypt_root_seed(&root_seed(), UNLOCK_SECRET).expect("root seed encrypts");
        blob.nonce[0] ^= 1;
        let error = decrypt_root_seed(&blob, UNLOCK_SECRET).expect_err("tampered nonce fails");

        assert_eq!(error, CryptoError::Decryption);
    }

    #[test]
    fn unsupported_version_is_rejected() {
        let mut blob = encrypt_root_seed(&root_seed(), UNLOCK_SECRET).expect("root seed encrypts");
        blob.version = ENCRYPTED_KEY_VERSION + 1;
        let error = decrypt_root_seed(&blob, UNLOCK_SECRET).expect_err("unknown version fails");

        assert_eq!(error, CryptoError::UnsupportedVersion);
    }

    #[test]
    fn each_blob_uses_fresh_salt_and_nonce() {
        let first = encrypt_root_seed(&root_seed(), UNLOCK_SECRET).expect("first encrypts");
        let second = encrypt_root_seed(&root_seed(), UNLOCK_SECRET).expect("second encrypts");

        assert_ne!(first.kdf.salt, second.kdf.salt);
        assert_ne!(first.nonce, second.nonce);
    }

    #[test]
    fn empty_unlock_secret_is_rejected() {
        let error = encrypt_root_seed(&root_seed(), &[]).expect_err("empty secret fails");

        assert_eq!(error, CryptoError::EmptyInput);
    }

    /// Builds a blob with the parameters this build writes and a ciphertext of the given length.
    fn blob_with_ciphertext_len(len: usize) -> EncryptedKeyBlob {
        EncryptedKeyBlob {
            version: ENCRYPTED_KEY_VERSION,
            kdf: KeyDerivationParams {
                salt: [0u8; SALT_LENGTH],
                memory_cost_kib: ARGON2_MEMORY_COST_KIB,
                time_cost: ARGON2_TIME_COST,
                parallelism: ARGON2_PARALLELISM,
            },
            nonce: [0u8; NONCE_LENGTH],
            ciphertext: vec![0u8; len],
            fido: None,
        }
    }

    #[test]
    fn structure_accepts_exactly_seed_plus_tag_length() {
        let blob = blob_with_ciphertext_len(ROOT_SEED_LENGTH + TAG_LENGTH);

        assert_eq!(check_blob_structure(&blob), Ok(()));
    }

    #[test]
    fn structure_refuses_ciphertext_one_byte_short_of_seed_plus_tag() {
        let blob = blob_with_ciphertext_len(ROOT_SEED_LENGTH + TAG_LENGTH - 1);

        assert_eq!(check_blob_structure(&blob), Err(CryptoError::MalformedBlob));
    }

    #[test]
    fn structure_refuses_tag_only_ciphertext() {
        let blob = blob_with_ciphertext_len(TAG_LENGTH);

        assert_eq!(check_blob_structure(&blob), Err(CryptoError::MalformedBlob));
    }

    #[test]
    fn structure_refuses_ciphertext_one_byte_over_seed_plus_tag() {
        let blob = blob_with_ciphertext_len(ROOT_SEED_LENGTH + TAG_LENGTH + 1);

        assert_eq!(check_blob_structure(&blob), Err(CryptoError::MalformedBlob));
    }

    #[test]
    fn structure_refuses_unsupported_version_before_length() {
        let mut blob = blob_with_ciphertext_len(ROOT_SEED_LENGTH + TAG_LENGTH);
        blob.version = ENCRYPTED_KEY_VERSION + 1;

        assert_eq!(check_blob_structure(&blob), Err(CryptoError::UnsupportedVersion));
    }

    /// Stored KDF parameters that differ from this build's fixed values are refused before Argon2 runs.
    /// The mismatches are bounded: if the guard regressed, a valid-cost derivation would fail with
    /// `Decryption`, not `MalformedBlob`, so the test distinguishes the two without an expensive probe.
    #[test]
    fn decrypt_refuses_malformed_parameters_before_kdf() {
        let cases: [fn(&mut EncryptedKeyBlob); 3] = [
            |blob| blob.kdf.memory_cost_kib = ARGON2_MEMORY_COST_KIB - 1,
            |blob| blob.kdf.time_cost = ARGON2_TIME_COST - 1,
            |blob| blob.kdf.parallelism = ARGON2_PARALLELISM + 1,
        ];
        for tamper in cases {
            let mut blob = blob_with_ciphertext_len(ROOT_SEED_LENGTH + TAG_LENGTH);
            tamper(&mut blob);
            let error = decrypt_root_seed(&blob, UNLOCK_SECRET).expect_err("malformed parameters fail");

            assert_eq!(error, CryptoError::MalformedBlob);
        }
    }

    /// Any ciphertext length other than seed plus tag is refused before Argon2 runs.
    #[test]
    fn decrypt_refuses_wrong_ciphertext_lengths_before_kdf() {
        for len in [
            TAG_LENGTH,
            ROOT_SEED_LENGTH + TAG_LENGTH - 1,
            ROOT_SEED_LENGTH + TAG_LENGTH + 1,
        ] {
            let blob = blob_with_ciphertext_len(len);
            let error = decrypt_root_seed(&blob, UNLOCK_SECRET).expect_err("wrong length fails");

            assert_eq!(error, CryptoError::MalformedBlob);
        }
    }

    /// An unknown encryption version is refused before Argon2 runs.
    #[test]
    fn decrypt_refuses_unsupported_version_before_kdf() {
        let mut blob = blob_with_ciphertext_len(ROOT_SEED_LENGTH + TAG_LENGTH);
        blob.version = ENCRYPTED_KEY_VERSION + 1;
        let error = decrypt_root_seed(&blob, UNLOCK_SECRET).expect_err("unknown version fails");

        assert_eq!(error, CryptoError::UnsupportedVersion);
    }
}
