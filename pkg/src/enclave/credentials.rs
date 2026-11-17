//! Root-protected HTTPS credentials and their non-secret inventory.

use std::collections::HashSet;

use ed25519_dalek::SigningKey;
use serde::{Deserialize, Serialize};
use serde_json::{from_slice, to_vec};
use uuid::Uuid;
use zeroize::Zeroizing;

use super::{Actor, DurableRoot, RootState, compensated, now_seconds};
use crate::enclave::cryptography::{CredentialBlob, decrypt_credential, encrypt_credential};
use crate::enclave::keystore::{MechanismPhase, RootKeyring};
use crate::enclave::types::{CredentialKind, CredentialMetadata, EnclaveError, HttpsCredential, HttpsOrigin};

const INVENTORY: &str = "credentials-v1";
const PAYLOAD_PREFIX: &str = "credential-payload-";

#[derive(Serialize, Deserialize)]
struct Inventory {
    version: u8,
    credentials: Vec<CredentialMetadata>,
}

#[derive(Serialize, Deserialize)]
struct Payloads {
    version: u8,
    generations: Vec<CredentialBlob>,
}

#[derive(Serialize, Deserialize)]
struct ProtectedCredential {
    origin: HttpsOrigin,
    credential: HttpsCredential,
}

fn payload_user(id: Uuid) -> String {
    let mut name = String::from(PAYLOAD_PREFIX);
    name.push_str(&id.to_string());
    name
}

impl RootKeyring {
    fn credential_inventory(&self) -> Result<Vec<CredentialMetadata>, EnclaveError> {
        let Some(bytes) = self.read(INVENTORY)? else {
            return Ok(Vec::new());
        };
        let index: Inventory = from_slice(&bytes).map_err(|_| EnclaveError::CredentialInventoryCorrupt)?;
        let mut ids = HashSet::new();
        if index.version != 1
            || index
                .credentials
                .iter()
                .any(|item| !ids.insert(item.id) || !item.origin.is_valid())
        {
            return Err(EnclaveError::CredentialInventoryCorrupt);
        }
        Ok(index.credentials)
    }

    fn write_credential_inventory(&self, credentials: Vec<CredentialMetadata>) -> Result<(), EnclaveError> {
        let bytes = to_vec(&Inventory {
            version: 1,
            credentials,
        })
        .map_err(|_| EnclaveError::CredentialInventoryCorrupt)?;
        self.write(INVENTORY, &bytes)
    }

    fn restore_credential_inventory(&self, original: Option<&[u8]>) -> Result<(), EnclaveError> {
        match original {
            Some(bytes) => self.write(INVENTORY, bytes),
            None => self.delete(INVENTORY).map(|_| ()),
        }
    }

    fn credential_payloads(&self, id: Uuid) -> Result<Payloads, EnclaveError> {
        let bytes = self
            .read(&payload_user(id))?
            .ok_or(EnclaveError::CredentialPayloadCorrupt)?;
        let payloads: Payloads = from_slice(&bytes).map_err(|_| EnclaveError::CredentialPayloadCorrupt)?;
        let mut keys = HashSet::new();
        if payloads.version != 1
            || payloads.generations.is_empty()
            || payloads
                .generations
                .iter()
                .any(|blob| blob.version != 1 || blob.ciphertext.len() < 16 || !keys.insert(blob.public_key))
        {
            return Err(EnclaveError::CredentialPayloadCorrupt);
        }
        Ok(payloads)
    }

    fn write_credential_payloads(&self, id: Uuid, payloads: &Payloads) -> Result<(), EnclaveError> {
        let bytes = to_vec(payloads).map_err(|_| EnclaveError::CredentialPayloadCorrupt)?;
        self.write(&payload_user(id), &bytes)
    }

    /// Clears indexed credentials before deleting their inventory, including all generations.
    pub(in crate::enclave) fn clear_credentials_for_adoption(&self) -> Result<(), EnclaveError> {
        for item in self.credential_inventory()? {
            self.delete(&payload_user(item.id))?;
        }
        self.delete(INVENTORY)?;
        Ok(())
    }

    /// Rewraps every indexed payload while the durable rotation journal is pending.
    pub(super) fn stage_credentials(
        &self,
        old_seed: &[u8; 32],
        old_key: [u8; 32],
        new_seed: &[u8; 32],
        new_key: [u8; 32],
    ) -> Result<(), EnclaveError> {
        for item in self.credential_inventory()? {
            let mut payloads = self.credential_payloads(item.id)?;
            let old = payloads
                .generations
                .iter()
                .find(|blob| blob.public_key == old_key)
                .ok_or(EnclaveError::CredentialPayloadCorrupt)?;
            let bytes = decrypt_credential(old_seed, item.id, old_key, old)
                .map_err(|_| EnclaveError::CredentialPayloadCorrupt)?;
            let protected: ProtectedCredential =
                from_slice(&bytes).map_err(|_| EnclaveError::CredentialPayloadCorrupt)?;
            if protected.origin != item.origin {
                return Err(EnclaveError::CredentialPayloadCorrupt);
            }
            let successor = encrypt_credential(new_seed, item.id, new_key, &bytes).map_err(EnclaveError::from)?;
            payloads
                .generations
                .retain(|blob| blob.public_key != new_key);
            payloads.generations.push(successor);
            self.write_credential_payloads(item.id, &payloads)?;
        }
        Ok(())
    }

    /// Keeps only the committed root generation, usable in rollback and retirement.
    pub(super) fn retain_credential_generation(&self, committed: [u8; 32]) -> Result<(), EnclaveError> {
        for item in self.credential_inventory()? {
            let mut payloads = self.credential_payloads(item.id)?;
            if !payloads
                .generations
                .iter()
                .any(|blob| blob.public_key == committed)
            {
                return Err(EnclaveError::CredentialPayloadCorrupt);
            }
            payloads
                .generations
                .retain(|blob| blob.public_key == committed);
            self.write_credential_payloads(item.id, &payloads)?;
        }
        Ok(())
    }
}

impl Actor {
    fn credential_root(&self) -> Result<Zeroizing<[u8; 32]>, EnclaveError> {
        if self.keyring.read_mechanism_state()?.phase != MechanismPhase::Stable {
            return Err(EnclaveError::CredentialTransitionPending);
        }
        match self.read_root()? {
            None => Err(EnclaveError::CredentialRootless),
            Some(DurableRoot::Plaintext(_)) => Err(EnclaveError::CredentialPlaintext),
            Some(DurableRoot::Wrapped { public_key }) => match &self.state {
                RootState::Unlocked(root) if root.public_key() == public_key => Ok(root.seed()),
                _ => Err(EnclaveError::CredentialLocked),
            },
        }
    }

    fn credential_open(&self, metadata: &CredentialMetadata, seed: &[u8; 32]) -> Result<HttpsCredential, EnclaveError> {
        let public_key = SigningKey::from_bytes(seed).verifying_key().to_bytes();
        let payloads = self.keyring.credential_payloads(metadata.id)?;
        let blob = payloads
            .generations
            .iter()
            .find(|blob| blob.public_key == public_key)
            .ok_or(EnclaveError::CredentialPayloadCorrupt)?;
        let bytes = decrypt_credential(seed, metadata.id, public_key, blob)
            .map_err(|_| EnclaveError::CredentialPayloadCorrupt)?;
        let protected: ProtectedCredential = from_slice(&bytes).map_err(|_| EnclaveError::CredentialPayloadCorrupt)?;
        if protected.origin != metadata.origin {
            return Err(EnclaveError::CredentialPayloadCorrupt);
        }
        Ok(protected.credential)
    }

    fn credential_write(
        &self,
        metadata: &CredentialMetadata,
        credential: HttpsCredential,
        seed: &[u8; 32],
    ) -> Result<(), EnclaveError> {
        let protected = ProtectedCredential {
            origin: metadata.origin.clone(),
            credential,
        };
        let bytes = Zeroizing::new(to_vec(&protected).map_err(|_| EnclaveError::CredentialPayloadCorrupt)?);
        let public_key = SigningKey::from_bytes(seed).verifying_key().to_bytes();
        let blob = encrypt_credential(seed, metadata.id, public_key, &bytes).map_err(EnclaveError::from)?;
        self.keyring.write_credential_payloads(
            metadata.id,
            &Payloads {
                version: 1,
                generations: vec![blob],
            },
        )
    }

    /// Lists metadata without decrypting, in every stable root state.
    pub(super) fn list_credentials(&self) -> Result<Vec<CredentialMetadata>, EnclaveError> {
        if self.keyring.read_mechanism_state()?.phase != MechanismPhase::Stable {
            return Err(EnclaveError::CredentialTransitionPending);
        }
        self.read_root()?;
        self.keyring.credential_inventory()
    }

    /// Creates an origin-bound credential under the unlocked root.
    pub(super) fn create_credential(
        &self,
        display_name: String,
        origin: HttpsOrigin,
        credential: HttpsCredential,
    ) -> Result<CredentialMetadata, EnclaveError> {
        let seed = self.credential_root()?;
        if !origin.is_valid() {
            return Err(EnclaveError::CredentialOriginInvalid);
        }
        let original = self.keyring.read(INVENTORY)?;
        let mut inventory = self.keyring.credential_inventory()?;
        let now = now_seconds()?;
        let metadata = CredentialMetadata {
            id: Uuid::new_v4(),
            display_name,
            kind: CredentialKind::Https,
            origin,
            created_at: now,
            updated_at: now,
        };
        if let Err(error) = self.credential_write(&metadata, credential, &seed) {
            return Err(compensated(error, || {
                self.keyring.delete(&payload_user(metadata.id)).map(|_| ())
            }));
        }
        inventory.push(metadata.clone());
        if let Err(error) = self.keyring.write_credential_inventory(inventory) {
            return Err(compensated(error, || {
                self.keyring
                    .restore_credential_inventory(original.as_deref().map(Vec::as_slice))?;
                self.keyring.delete(&payload_user(metadata.id)).map(|_| ())
            }));
        }
        Ok(metadata)
    }

    /// Replaces the secret and/or binding while preserving the ID.
    pub(super) fn replace_credential(
        &self,
        id: Uuid,
        origin: Option<HttpsOrigin>,
        credential: Option<HttpsCredential>,
    ) -> Result<CredentialMetadata, EnclaveError> {
        let seed = self.credential_root()?;
        let original = self.keyring.read(INVENTORY)?;
        let mut inventory = self.keyring.credential_inventory()?;
        let item = inventory
            .iter_mut()
            .find(|item| item.id == id)
            .ok_or(EnclaveError::CredentialNotFound)?;
        let current = self.credential_open(item, &seed)?;
        let old = self
            .keyring
            .read(&payload_user(id))?
            .ok_or(EnclaveError::CredentialPayloadCorrupt)?;
        if let Some(origin) = origin {
            if !origin.is_valid() {
                return Err(EnclaveError::CredentialOriginInvalid);
            }
            item.origin = origin;
        }
        item.updated_at = now_seconds()?.max(item.updated_at.saturating_add(1));
        let result = item.clone();
        if let Err(error) = self.credential_write(item, credential.unwrap_or(current), &seed) {
            return Err(compensated(error, || self.keyring.write(&payload_user(id), &old)));
        }
        if let Err(error) = self.keyring.write_credential_inventory(inventory) {
            return Err(compensated(error, || {
                self.keyring.write(&payload_user(id), &old)?;
                self.keyring
                    .restore_credential_inventory(original.as_deref().map(Vec::as_slice))
            }));
        }
        Ok(result)
    }

    /// Renames metadata without exposing the protected payload.
    pub(super) fn rename_credential(&self, id: Uuid, display_name: String) -> Result<CredentialMetadata, EnclaveError> {
        self.credential_root()?;
        let original = self.keyring.read(INVENTORY)?;
        let mut inventory = self.keyring.credential_inventory()?;
        let item = inventory
            .iter_mut()
            .find(|item| item.id == id)
            .ok_or(EnclaveError::CredentialNotFound)?;
        item.display_name = display_name;
        item.updated_at = now_seconds()?.max(item.updated_at.saturating_add(1));
        let result = item.clone();
        if let Err(error) = self.keyring.write_credential_inventory(inventory) {
            return Err(compensated(error, || {
                self.keyring
                    .restore_credential_inventory(original.as_deref().map(Vec::as_slice))
            }));
        }
        Ok(result)
    }

    /// Deletes an indexed credential, restoring the inventory if payload deletion fails.
    pub(super) fn delete_credential(&self, id: Uuid) -> Result<(), EnclaveError> {
        self.credential_root()?;
        let original = self.keyring.read(INVENTORY)?;
        let mut inventory = self.keyring.credential_inventory()?;
        if !inventory.iter().any(|item| item.id == id) {
            return Err(EnclaveError::CredentialNotFound);
        }
        inventory.retain(|item| item.id != id);
        if let Err(error) = self.keyring.write_credential_inventory(inventory) {
            return Err(compensated(error, || {
                self.keyring
                    .restore_credential_inventory(original.as_deref().map(Vec::as_slice))
            }));
        }
        if let Err(error) = self.keyring.delete(&payload_user(id)) {
            return Err(compensated(error, || {
                self.keyring
                    .restore_credential_inventory(original.as_deref().map(Vec::as_slice))
            }));
        }
        Ok(())
    }

    /// Resolves only when the requested HTTPS origin exactly matches the stored binding.
    pub(super) fn resolve_credential(&self, id: Uuid, requested_url: &str) -> Result<HttpsCredential, EnclaveError> {
        let seed = self.credential_root()?;
        let inventory = self.keyring.credential_inventory()?;
        let item = inventory
            .iter()
            .find(|item| item.id == id)
            .ok_or(EnclaveError::CredentialNotFound)?;
        let requested = HttpsOrigin::parse(requested_url).map_err(|_| EnclaveError::CredentialOriginMismatch)?;
        if item.origin != requested {
            return Err(EnclaveError::CredentialOriginMismatch);
        }
        self.credential_open(item, &seed)
    }
}
