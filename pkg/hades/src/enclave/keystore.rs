//! Root custody storage in the operating-system keyring under the `yach.enclave` namespace.

use std::collections::HashSet;
use std::sync::Arc;

use keyring::{Error as KeyringError, v1::Entry as KeyringEntry};
use keyring_core::{Entry, api::CredentialStore};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zeroize::Zeroizing;

use super::cryptography::EncryptedKeyBlob;
use super::types::{EnclaveError, RootInconsistency, RootMechanism};

/// Base for the profile-local root custody namespace.
pub(super) const ROOT_SERVICE: &str = "yach.enclave";
/// Entry holding the 32-byte plaintext Ed25519 seed.
pub(super) const ROOT_SEED_USER: &str = "root-plaintext";
/// Entry holding public root metadata; contains no secret material.
pub(super) const ROOT_STATE_USER: &str = "root-state-v1";
/// Index of password-unlocked mechanisms and their transition phase; holds IDs and labels only.
const MECHANISM_INDEX_USER: &str = "mechanisms-v1";
/// Prefix of the per-mechanism wrapped seed entry; the mechanism UUID follows.
const MECHANISM_BLOB_PREFIX: &str = "mechanism-";
/// Only mechanism index version this slice writes or accepts.
const MECHANISM_INDEX_VERSION: u32 = 1;

/// Durable transition phase of the mechanism index. Non-stable phases name the mechanism in flight.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum MechanismPhase {
    #[default]
    Stable,
    Migrating {
        mechanism_id: Uuid,
    },
    Removing {
        mechanism_id: Uuid,
    },
    Rotating {
        old_public_key: [u8; 32],
        new_public_key: [u8; 32],
        new_ids: Vec<RootMechanism>,
        old_ids: Vec<Uuid>,
        #[serde(default)]
        root_rotated_proof: Option<Vec<u8>>,
    },
    Retiring {
        old_ids: Vec<Uuid>,
    },
}

/// Mechanism index contents: the durable transition phase and the public mechanism list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct MechanismState {
    pub(super) phase: MechanismPhase,
    pub(super) mechanisms: Vec<RootMechanism>,
}

/// On-keyring layout of the mechanism index. `phase` has no default, so every write names it.
#[derive(Debug, Serialize, Deserialize)]
struct MechanismIndex {
    version: u32,
    phase: MechanismPhase,
    mechanisms: Vec<RootMechanism>,
}

/// Keyring access for root records, with an injectable SDK store for isolated tests.
pub(super) struct RootKeyring {
    service: String,
    store: Option<Arc<CredentialStore>>,
}

impl RootKeyring {
    /// Uses the native keyring when `store` is `None`, or an injected SDK store otherwise.
    pub(super) fn with_store(service: String, store: Option<Arc<CredentialStore>>) -> Self {
        Self { service, store }
    }

    fn entry(&self, user: &str) -> Result<Entry, KeyringError> {
        match &self.store {
            Some(store) => store.build(&self.service, user, None),
            None => KeyringEntry::new(&self.service, user).map(|entry| entry.inner),
        }
    }

    /// Returns `None` when the entry is absent; never creates it.
    pub(super) fn read(&self, user: &str) -> Result<Option<Zeroizing<Vec<u8>>>, EnclaveError> {
        let entry = self.entry(user).map_err(EnclaveError::KeyringRead)?;
        match entry.get_secret() {
            Ok(secret) => Ok(Some(Zeroizing::new(secret))),
            Err(KeyringError::NoEntry) => Ok(None),
            Err(error) => Err(EnclaveError::KeyringRead(error)),
        }
    }

    pub(super) fn write(&self, user: &str, payload: &[u8]) -> Result<(), EnclaveError> {
        let entry = self.entry(user).map_err(EnclaveError::KeyringWrite)?;
        entry
            .set_secret(payload)
            .map_err(EnclaveError::KeyringWrite)
    }

    /// Returns whether an entry was removed.
    pub(super) fn delete(&self, user: &str) -> Result<bool, EnclaveError> {
        let entry = self.entry(user).map_err(EnclaveError::KeyringDelete)?;
        match entry.delete_credential() {
            Ok(()) => Ok(true),
            Err(KeyringError::NoEntry) => Ok(false),
            Err(error) => Err(EnclaveError::KeyringDelete(error)),
        }
    }

    /// Reads the full index including its phase. An absent index is stable and empty, and nothing is written.
    pub(super) fn read_mechanism_state(&self) -> Result<MechanismState, EnclaveError> {
        match self.read(MECHANISM_INDEX_USER)? {
            Some(bytes) => decode_index(&bytes),
            None => Ok(MechanismState::default()),
        }
    }

    /// Writes the full index with its explicit phase after validating IDs and transition membership.
    pub(super) fn write_mechanism_state(&self, state: &MechanismState) -> Result<(), EnclaveError> {
        let bytes = encode_index(state)?;
        self.write(MECHANISM_INDEX_USER, &bytes)
    }

    /// Reads the stable mechanism list. A pending transition is refused, never returned as stable.
    pub(super) fn read_mechanisms(&self) -> Result<Vec<RootMechanism>, EnclaveError> {
        let state = self.read_mechanism_state()?;
        if state.phase != MechanismPhase::Stable {
            return Err(inconsistent(RootInconsistency::MechanismTransitionPending));
        }
        Ok(state.mechanisms)
    }

    /// Replaces the index with a stable phase and the given mechanisms.
    pub(super) fn write_mechanisms(&self, mechanisms: &[RootMechanism]) -> Result<(), EnclaveError> {
        self.write_mechanism_state(&MechanismState {
            phase: MechanismPhase::Stable,
            mechanisms: mechanisms.to_vec(),
        })
    }

    /// Reads one wrapped seed. An indexed mechanism whose blob is missing is inconsistent.
    pub(super) fn read_wrapped_seed(&self, id: Uuid) -> Result<EncryptedKeyBlob, EnclaveError> {
        let user = mechanism_blob_user(id);
        let bytes = self.read(&user)?.ok_or(EnclaveError::RootInconsistent {
            reason: RootInconsistency::MetadataWithoutSeed,
        })?;
        serde_json::from_slice(&bytes).map_err(EnclaveError::MetadataDecode)
    }

    /// Reads one wrapped seed, or `None` when its entry is absent. Malformed data is refused.
    pub(super) fn read_wrapped_seed_if_present(&self, id: Uuid) -> Result<Option<EncryptedKeyBlob>, EnclaveError> {
        match self.read(&mechanism_blob_user(id))? {
            Some(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(EnclaveError::MetadataDecode),
            None => Ok(None),
        }
    }

    pub(super) fn write_wrapped_seed(&self, id: Uuid, blob: &EncryptedKeyBlob) -> Result<(), EnclaveError> {
        let bytes = serde_json::to_vec(blob).map_err(EnclaveError::MetadataEncode)?;
        self.write(&mechanism_blob_user(id), &bytes)
    }

    pub(super) fn delete_wrapped_seed(&self, id: Uuid) -> Result<(), EnclaveError> {
        self.delete(&mechanism_blob_user(id)).map(|_| ())
    }

    /// Removes indexed root custody material, leaving the index until its blobs are gone.
    pub(super) fn clear_root_for_adoption(&self) -> Result<(), EnclaveError> {
        self.clear_credentials_for_adoption()?;
        let state = self.read_mechanism_state()?;
        for mechanism in &state.mechanisms {
            self.delete_wrapped_seed(mechanism.id)?;
        }
        match &state.phase {
            MechanismPhase::Rotating { new_ids, old_ids, .. } => {
                for mechanism in new_ids {
                    self.delete_wrapped_seed(mechanism.id)?;
                }
                for id in old_ids {
                    self.delete_wrapped_seed(*id)?;
                }
            }
            MechanismPhase::Retiring { old_ids } => {
                for id in old_ids {
                    self.delete_wrapped_seed(*id)?;
                }
            }
            MechanismPhase::Stable | MechanismPhase::Migrating { .. } | MechanismPhase::Removing { .. } => {}
        }
        self.delete(ROOT_SEED_USER)?;
        self.delete(ROOT_STATE_USER)?;
        self.delete(MECHANISM_INDEX_USER)?;
        Ok(())
    }
}

/// Keyring entry name for one mechanism's wrapped seed.
fn mechanism_blob_user(id: Uuid) -> String {
    let mut user = String::from(MECHANISM_BLOB_PREFIX);
    user.push_str(&id.to_string());
    user
}

fn inconsistent(reason: RootInconsistency) -> EnclaveError {
    EnclaveError::RootInconsistent { reason }
}

fn has_unique_ids(mechanisms: &[RootMechanism]) -> bool {
    let mut seen = HashSet::with_capacity(mechanisms.len());
    mechanisms.iter().all(|mechanism| seen.insert(mechanism.id))
}

/// Refuses duplicate IDs and a transition whose mechanism is not in the list.
fn validate_state(state: &MechanismState) -> Result<(), EnclaveError> {
    if !has_unique_ids(&state.mechanisms) {
        return Err(inconsistent(RootInconsistency::DuplicateMechanismId));
    }
    match &state.phase {
        MechanismPhase::Stable => Ok(()),
        MechanismPhase::Migrating { mechanism_id } | MechanismPhase::Removing { mechanism_id } => {
            if state
                .mechanisms
                .iter()
                .any(|mechanism| mechanism.id == *mechanism_id)
            {
                Ok(())
            } else {
                Err(inconsistent(RootInconsistency::MechanismTransitionMismatch))
            }
        }
        MechanismPhase::Rotating {
            old_public_key,
            new_public_key,
            new_ids,
            old_ids,
            ..
        } => {
            let old: HashSet<_> = old_ids.iter().copied().collect();
            let new: HashSet<_> = new_ids.iter().map(|item| item.id).collect();
            if old_public_key == new_public_key
                || old.len() != old_ids.len()
                || new.len() != new_ids.len()
                || new.is_empty()
                || old.len() != state.mechanisms.len()
                || !state.mechanisms.iter().all(|item| old.contains(&item.id))
                || !old.is_disjoint(&new)
            {
                return Err(inconsistent(RootInconsistency::MechanismTransitionMismatch));
            }
            Ok(())
        }
        MechanismPhase::Retiring { old_ids } => {
            let old: HashSet<_> = old_ids.iter().copied().collect();
            if old.len() != old_ids.len()
                || state.mechanisms.is_empty()
                || state.mechanisms.iter().any(|item| old.contains(&item.id))
            {
                return Err(inconsistent(RootInconsistency::MechanismTransitionMismatch));
            }
            Ok(())
        }
    }
}

fn decode_index(bytes: &[u8]) -> Result<MechanismState, EnclaveError> {
    let index: MechanismIndex = serde_json::from_slice(bytes).map_err(EnclaveError::MetadataDecode)?;
    if index.version != MECHANISM_INDEX_VERSION {
        return Err(inconsistent(RootInconsistency::UnsupportedVersion));
    }
    let state = MechanismState {
        phase: index.phase,
        mechanisms: index.mechanisms,
    };
    validate_state(&state)?;
    Ok(state)
}

fn encode_index(state: &MechanismState) -> Result<Vec<u8>, EnclaveError> {
    validate_state(state)?;
    let index = MechanismIndex {
        version: MECHANISM_INDEX_VERSION,
        phase: state.phase.clone(),
        mechanisms: state.mechanisms.clone(),
    };
    serde_json::to_vec(&index).map_err(EnclaveError::MetadataEncode)
}

#[cfg(test)]
mod tests {
    use keyring_core::mock;

    use super::*;
    use crate::enclave::types::RootMechanismKind;

    fn mechanism(label: &str) -> RootMechanism {
        RootMechanism {
            id: Uuid::new_v4(),
            label: label.to_owned(),
            created_at: 1_700_000_000,
            kind: RootMechanismKind::Password,
        }
    }

    fn keyring() -> RootKeyring {
        let store = mock::Store::new().expect("isolated mock keyring store");
        RootKeyring::with_store("test.enclave".to_owned(), Some(store))
    }

    #[test]
    fn adoption_root_reset_is_repeatable_and_preserves_other_keys() {
        let keyring = keyring();
        let mechanism = mechanism("backup");
        keyring
            .write_mechanisms(std::slice::from_ref(&mechanism))
            .unwrap();
        keyring
            .write(&mechanism_blob_user(mechanism.id), b"wrapped")
            .unwrap();
        keyring.write(ROOT_SEED_USER, b"seed").unwrap();
        keyring.write(ROOT_STATE_USER, b"metadata").unwrap();
        keyring.write("sonya-key-v1", b"preserved").unwrap();

        keyring.clear_root_for_adoption().unwrap();
        keyring.clear_root_for_adoption().unwrap();

        assert!(
            keyring
                .read(&mechanism_blob_user(mechanism.id))
                .unwrap()
                .is_none()
        );
        assert!(keyring.read(ROOT_SEED_USER).unwrap().is_none());
        assert!(keyring.read(ROOT_STATE_USER).unwrap().is_none());
        assert!(keyring.read(MECHANISM_INDEX_USER).unwrap().is_none());
        assert_eq!(&**keyring.read("sonya-key-v1").unwrap().unwrap(), b"preserved");
    }

    fn state(phase: MechanismPhase, mechanisms: Vec<RootMechanism>) -> MechanismState {
        MechanismState { phase, mechanisms }
    }

    #[test]
    fn phase_and_list_round_trip() {
        let keyring = keyring();
        let first = mechanism("laptop");
        let migrating = state(
            MechanismPhase::Migrating { mechanism_id: first.id },
            vec![first.clone(), mechanism("backup")],
        );

        keyring
            .write_mechanism_state(&migrating)
            .expect("pending state writes");
        let read = keyring.read_mechanism_state().expect("pending state reads");

        assert_eq!(read, migrating);
    }

    #[test]
    fn absent_index_reads_stable_and_writes_nothing() {
        let keyring = keyring();

        let read = keyring.read_mechanism_state().expect("absent index reads");

        assert_eq!(read, MechanismState::default());
        assert!(
            keyring
                .read(MECHANISM_INDEX_USER)
                .expect("absence reads")
                .is_none()
        );
    }

    #[test]
    fn malformed_phase_is_a_decode_failure() {
        let keyring = keyring();
        keyring
            .write(
                MECHANISM_INDEX_USER,
                br#"{"version":1,"phase":"bogus","mechanisms":[]}"#,
            )
            .expect("raw fixture writes");

        let error = keyring
            .read_mechanism_state()
            .expect_err("unknown phase fails");

        assert!(matches!(error, EnclaveError::MetadataDecode(_)));
    }

    #[test]
    fn transition_id_must_belong_to_list() {
        let keyring = keyring();
        let listed = mechanism("laptop");
        let stranger = Uuid::new_v4();

        let error = keyring
            .write_mechanism_state(&state(
                MechanismPhase::Removing { mechanism_id: stranger },
                vec![listed],
            ))
            .expect_err("foreign transition id fails");

        assert!(matches!(
            error,
            EnclaveError::RootInconsistent {
                reason: RootInconsistency::MechanismTransitionMismatch
            }
        ));
    }

    #[test]
    fn stable_read_refuses_while_pending() {
        let keyring = keyring();
        let first = mechanism("laptop");
        keyring
            .write_mechanism_state(&state(MechanismPhase::Removing { mechanism_id: first.id }, vec![first]))
            .expect("pending state writes");

        let error = keyring
            .read_mechanisms()
            .expect_err("stable read refuses pending");

        assert!(matches!(
            error,
            EnclaveError::RootInconsistent {
                reason: RootInconsistency::MechanismTransitionPending
            }
        ));
    }

    #[test]
    fn write_mechanisms_stores_stable_phase() {
        let keyring = keyring();
        let list = vec![mechanism("laptop")];

        keyring.write_mechanisms(&list).expect("stable list writes");
        let read = keyring.read_mechanism_state().expect("stable state reads");

        assert_eq!(read, state(MechanismPhase::Stable, list.clone()));
        assert_eq!(keyring.read_mechanisms().expect("stable list reads"), list);
    }

    #[test]
    fn duplicate_ids_are_refused_on_encode_and_decode() {
        let keyring = keyring();
        let first = mechanism("laptop");

        let encode_error = keyring
            .write_mechanism_state(&state(MechanismPhase::Stable, vec![first.clone(), first.clone()]))
            .expect_err("duplicates fail to encode");
        assert!(matches!(
            encode_error,
            EnclaveError::RootInconsistent {
                reason: RootInconsistency::DuplicateMechanismId
            }
        ));

        let raw = serde_json::to_vec(&MechanismIndex {
            version: MECHANISM_INDEX_VERSION,
            phase: MechanismPhase::Stable,
            mechanisms: vec![first.clone(), first],
        })
        .expect("raw index encodes");
        keyring
            .write(MECHANISM_INDEX_USER, &raw)
            .expect("raw fixture writes");
        let decode_error = keyring
            .read_mechanism_state()
            .expect_err("duplicates fail to decode");
        assert!(matches!(
            decode_error,
            EnclaveError::RootInconsistent {
                reason: RootInconsistency::DuplicateMechanismId
            }
        ));
    }

    #[test]
    fn unsupported_index_version_is_inconsistent() {
        let keyring = keyring();
        keyring
            .write(
                MECHANISM_INDEX_USER,
                br#"{"version":2,"phase":"stable","mechanisms":[]}"#,
            )
            .expect("raw fixture writes");

        let error = keyring
            .read_mechanism_state()
            .expect_err("unknown version fails");

        assert!(matches!(
            error,
            EnclaveError::RootInconsistent {
                reason: RootInconsistency::UnsupportedVersion
            }
        ));
    }

    #[test]
    fn blob_entry_name_uses_mechanism_prefix_and_uuid() {
        let id = Uuid::new_v4();
        let user = mechanism_blob_user(id);

        assert!(user.starts_with("mechanism-"));
        assert!(user.ends_with(&id.to_string()));
    }
}
