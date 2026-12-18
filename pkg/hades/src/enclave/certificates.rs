use std::collections::BTreeSet;

use aves::coordination::{
    AUTHORITY_RULES_VERSION, ChainKind, DomainId, GenesisDescriptor, GenesisFingerprint, MachineId, PublicKey,
    RegisteredTransaction, SignedBody, UserId,
};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};

use crate::coordination::{MachineBound, MachineUnbound, UserRootRotated};
use crate::ticket::ProjectId;
use crate::user::BillNumber;

use super::keystore::{MechanismPhase, RootKeyring};
use super::types::{EnclaveError, MACHINE_BOUND_PURPOSE, MACHINE_UNBOUND_PURPOSE};

const ANCHOR: &str = "certificate-anchor-v1";
const CREATOR_DESCRIPTOR: &str = "personal-creator-descriptor-v1";
const CERTIFICATES: &str = "machine-certificates-v1";
const PENDING_ANCHOR: &str = "certificate-anchor-v1-pending";
const PENDING_CERTIFICATES: &str = "machine-certificates-v1-pending";
const PENDING_ROTATION_LINK: &str = "certificate-rotation-link-v1-pending";
const ROTATION_LINK: &str = "certificate-rotation-link-v1";
const ROTATION_LINK_PURPOSE: &str = "yach-certificate-rotation-link-v1";

/// Public verification material, independent of root custody.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct Anchor {
    pub public_key: PublicKey,
    pub domain: DomainId,
}

/// Signed public chain identity and the fingerprint used by Coordination.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct CreatorDescriptor {
    pub signed_bytes: Vec<u8>,
    pub fingerprint: GenesisFingerprint,
}

/// Machine-local creator selection and conflict state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum CreatorDescriptorState {
    None,
    CreatorSelectionRequired,
    Created {
        descriptor: CreatorDescriptor,
    },
    Joined {
        descriptor: CreatorDescriptor,
    },
    Conflict {
        existing: CreatorDescriptor,
        observed: CreatorDescriptor,
    },
}

/// Verifies the signed descriptor before it may be pinned or used for adoption.
pub(crate) fn verify_creator_descriptor(anchor: &Anchor, bytes: &[u8]) -> Result<CreatorDescriptor, EnclaveError> {
    let signed: SignedBody<GenesisDescriptor> = serde_json::from_slice(bytes).map_err(EnclaveError::MetadataDecode)?;
    let body = &signed.body;
    if body.domain != anchor.domain
        || body.owner_root != anchor.public_key
        || body.kind != ChainKind::Personal
        || body.rules_version != AUTHORITY_RULES_VERSION
        || body.initial_roster != vec![(body.creator_machine, 1)]
    {
        return Err(EnclaveError::CertificateInvalid);
    }
    verify(&signed, anchor, GenesisDescriptor::PURPOSE)?;
    let canonical = serde_json::to_vec(&serde_json::to_value(&signed).map_err(EnclaveError::MetadataEncode)?)
        .map_err(EnclaveError::MetadataEncode)?;
    let mut hasher = gix::hash::hasher(gix::hash::Kind::Sha256);
    hasher.update(&canonical);
    let hash = hasher
        .try_finalize()
        .map_err(|_| EnclaveError::CertificateInvalid)?;
    let fingerprint = GenesisFingerprint(
        hash.as_bytes()
            .try_into()
            .map_err(|_| EnclaveError::CertificateInvalid)?,
    );
    Ok(CreatorDescriptor {
        signed_bytes: bytes.to_vec(),
        fingerprint,
    })
}

/// Authorizes a new certificate anchor under the previous root.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct RotationLink {
    pub old_public_key: PublicKey,
    pub new_public_key: PublicKey,
    pub domain: DomainId,
}

/// Public profile facts transferred to a newly paired machine.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct PairingProfile {
    pub display_name: Option<String>,
    pub avatar_letter: Option<String>,
    pub sonya_project_id: Option<ProjectId>,
    pub bills: Vec<PairingBill>,
    /// Present on new-regime bundles, indicating trusted first-approval evidence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_evidence: Option<bool>,
}

impl PairingProfile {
    /// Rejects malformed profile fields before destructive identity adoption.
    pub(crate) fn is_valid(&self) -> bool {
        let name_valid = self
            .display_name
            .as_ref()
            .is_none_or(|name| !name.trim().is_empty());
        let avatar_valid = self
            .avatar_letter
            .as_ref()
            .is_none_or(|letter| letter.chars().count() == 1 && !letter.trim().is_empty());
        let project_valid = self
            .sonya_project_id
            .as_ref()
            .is_none_or(|id| !id.0.trim().is_empty());
        let mut numbers = BTreeSet::new();
        name_valid
            && avatar_valid
            && project_valid
            && self
                .bills
                .iter()
                .all(|bill| !bill.reason.trim().is_empty() && bill.earned_at >= 0 && numbers.insert(bill.number))
    }
}

/// Shared achievement data, excluding machine-local celebration state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct PairingBill {
    pub number: BillNumber,
    pub reason: String,
    pub earned_at: i64,
}

/// Public identity and complete certificate history transferred during pairing.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct PairingBundle {
    pub user_id: UserId,
    pub anchor: Anchor,
    pub bindings: Vec<SignedBody<MachineBound>>,
    pub unbindings: Vec<SignedBody<MachineUnbound>>,
    pub profile: PairingProfile,
    /// Root-signed personal genesis, absent in bundles from older installations.
    #[serde(default)]
    pub creator_descriptor: Option<Vec<u8>>,
}

/// Promoted rotation and the current public certificate history.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct RotationBundle {
    pub link: SignedBody<RotationLink>,
    pub anchor: Anchor,
    pub bindings: Vec<SignedBody<MachineBound>>,
    pub unbindings: Vec<SignedBody<MachineUnbound>>,
    /// Exact source-domain signed rotation proof, when a personal chain exists.
    #[serde(default)]
    pub root_rotated_proof: Option<Vec<u8>>,
}

#[derive(Default, Serialize, Deserialize)]
struct Certificates {
    bindings: Vec<SignedBody<MachineBound>>,
    unbindings: Vec<SignedBody<MachineUnbound>>,
    #[serde(default)]
    root_rotated_proof: Option<Vec<u8>>,
}

impl RootKeyring {
    pub(super) fn creator_descriptor_state(&self) -> Result<CreatorDescriptorState, EnclaveError> {
        self.read(CREATOR_DESCRIPTOR)?
            .map(|bytes| serde_json::from_slice(&bytes).map_err(EnclaveError::MetadataDecode))
            .transpose()
            .map(|state| state.unwrap_or(CreatorDescriptorState::None))
    }

    /// The actor serializes create-only writes; differing observations persist a conflict.
    pub(super) fn record_creator_descriptor(
        &self,
        bytes: &[u8],
        created: bool,
    ) -> Result<CreatorDescriptorState, EnclaveError> {
        let anchor = self
            .certificate_anchor()?
            .ok_or(EnclaveError::CertificateAnchorMissing)?;
        let descriptor = verify_creator_descriptor(&anchor, bytes)?;
        let state = match self.creator_descriptor_state()? {
            CreatorDescriptorState::None | CreatorDescriptorState::CreatorSelectionRequired => {
                if created {
                    CreatorDescriptorState::Created { descriptor }
                } else {
                    CreatorDescriptorState::Joined { descriptor }
                }
            }
            state @ CreatorDescriptorState::Conflict { .. } => return Ok(state),
            state @ (CreatorDescriptorState::Created { .. } | CreatorDescriptorState::Joined { .. }) => {
                let existing = match &state {
                    CreatorDescriptorState::Created { descriptor } | CreatorDescriptorState::Joined { descriptor } => {
                        descriptor
                    }
                    _ => unreachable!(),
                };
                if existing.fingerprint == descriptor.fingerprint {
                    return Ok(state);
                }
                CreatorDescriptorState::Conflict {
                    existing: existing.clone(),
                    observed: descriptor,
                }
            }
        };
        let encoded = serde_json::to_vec(&state).map_err(EnclaveError::MetadataEncode)?;
        self.write(CREATOR_DESCRIPTOR, &encoded)?;
        Ok(state)
    }

    pub(super) fn certificate_anchor(&self) -> Result<Option<Anchor>, EnclaveError> {
        self.read(ANCHOR)?
            .map(|bytes| serde_json::from_slice(&bytes).map_err(EnclaveError::MetadataDecode))
            .transpose()
    }

    /// Installs an anchor only when none exists; replacement cannot invalidate stored revocations.
    pub(super) fn install_certificate_anchor(&self, anchor: &Anchor) -> Result<(), EnclaveError> {
        VerifyingKey::from_bytes(&anchor.public_key.0).map_err(|_| EnclaveError::CertificateInvalid)?;
        if let Some(existing) = self.certificate_anchor()? {
            return if existing == *anchor {
                Ok(())
            } else {
                Err(EnclaveError::CertificateAnchorMismatch)
            };
        }
        let bytes = serde_json::to_vec(anchor).map_err(EnclaveError::MetadataEncode)?;
        self.write(ANCHOR, &bytes)
    }

    pub(super) fn remove_certificate_anchor(&self) -> Result<(), EnclaveError> {
        self.delete(ANCHOR).map(|_| ())
    }

    fn certificates(&self) -> Result<Certificates, EnclaveError> {
        self.read(CERTIFICATES)?
            .map(|bytes| serde_json::from_slice(&bytes).map_err(EnclaveError::MetadataDecode))
            .transpose()
            .map(Option::unwrap_or_default)
    }

    pub(super) fn certificate_history(&self, user_id: UserId) -> Result<PairingBundle, EnclaveError> {
        let anchor = self
            .certificate_anchor()?
            .ok_or(EnclaveError::CertificateAnchorMissing)?;
        let stored = self.certificates()?;
        verify_certificates(&anchor, user_id, &stored.bindings, &stored.unbindings)?;
        let creator_descriptor = match self.creator_descriptor_state()? {
            CreatorDescriptorState::Created { descriptor } | CreatorDescriptorState::Joined { descriptor } => {
                Some(descriptor.signed_bytes)
            }
            CreatorDescriptorState::Conflict { .. } => return Err(EnclaveError::CreatorDescriptorConflict),
            CreatorDescriptorState::None | CreatorDescriptorState::CreatorSelectionRequired => None,
        };
        Ok(PairingBundle {
            user_id,
            anchor,
            bindings: stored.bindings,
            unbindings: stored.unbindings,
            profile: PairingProfile::default(),
            creator_descriptor,
        })
    }

    pub(super) fn rotation_bundle(&self) -> Result<Option<RotationBundle>, EnclaveError> {
        let Some(bytes) = self.read(ROTATION_LINK)? else {
            return Ok(None);
        };
        let link: SignedBody<RotationLink> = serde_json::from_slice(&bytes).map_err(EnclaveError::MetadataDecode)?;
        let anchor = self
            .certificate_anchor()?
            .ok_or(EnclaveError::CertificateAnchorMissing)?;
        if link.body.new_public_key != anchor.public_key || link.body.domain != anchor.domain {
            return Err(EnclaveError::CertificateAnchorMismatch);
        }
        verify(
            &link,
            &Anchor {
                public_key: link.body.old_public_key,
                domain: anchor.domain,
            },
            ROTATION_LINK_PURPOSE,
        )?;
        let stored = self.certificates()?;
        if let Some(bytes) = &stored.root_rotated_proof {
            let proof: SignedBody<UserRootRotated> =
                serde_json::from_slice(bytes).map_err(EnclaveError::MetadataDecode)?;
            if proof.body.previous_root != link.body.old_public_key || proof.body.new_root != anchor.public_key {
                return Err(EnclaveError::CertificateInvalid);
            }
            verify(
                &proof,
                &Anchor {
                    public_key: link.body.old_public_key,
                    domain: anchor.domain,
                },
                UserRootRotated::PURPOSE,
            )?;
        }
        for item in &stored.bindings {
            verify(item, &anchor, MACHINE_BOUND_PURPOSE)?;
        }
        for item in &stored.unbindings {
            verify(item, &anchor, MACHINE_UNBOUND_PURPOSE)?;
        }
        Ok(Some(RotationBundle {
            link,
            anchor,
            bindings: stored.bindings,
            unbindings: stored.unbindings,
            root_rotated_proof: stored.root_rotated_proof,
        }))
    }

    /// Stages a complete re-signed history without modifying the live trust anchor.
    pub(super) fn stage_rotated_certificates(
        &self,
        old_key: &SigningKey,
        key: &SigningKey,
    ) -> Result<Anchor, EnclaveError> {
        let old = self
            .certificate_anchor()?
            .ok_or(EnclaveError::CertificateAnchorMissing)?;
        if old.public_key.0 != old_key.verifying_key().to_bytes() {
            return Err(EnclaveError::CertificateAnchorMismatch);
        }
        let stored = self.certificates()?;
        for binding in &stored.bindings {
            verify(binding, &old, MACHINE_BOUND_PURPOSE)?;
        }
        for unbinding in &stored.unbindings {
            verify(unbinding, &old, MACHINE_UNBOUND_PURPOSE)?;
        }
        let anchor = Anchor {
            public_key: PublicKey(key.verifying_key().to_bytes()),
            domain: old.domain,
        };
        let certificates = Certificates {
            bindings: stored
                .bindings
                .into_iter()
                .map(|signed| sign(signed.body, &anchor, key, MACHINE_BOUND_PURPOSE))
                .collect::<Result<_, _>>()?,
            unbindings: stored
                .unbindings
                .into_iter()
                .map(|signed| sign(signed.body, &anchor, key, MACHINE_UNBOUND_PURPOSE))
                .collect::<Result<_, _>>()?,
            root_rotated_proof: None,
        };
        let certificates = serde_json::to_vec(&certificates).map_err(EnclaveError::MetadataEncode)?;
        let anchor_bytes = serde_json::to_vec(&anchor).map_err(EnclaveError::MetadataEncode)?;
        let link = sign(
            RotationLink {
                old_public_key: old.public_key,
                new_public_key: anchor.public_key,
                domain: old.domain,
            },
            &old,
            old_key,
            ROTATION_LINK_PURPOSE,
        )?;
        let link_bytes = serde_json::to_vec(&link).map_err(EnclaveError::MetadataEncode)?;
        self.write(PENDING_CERTIFICATES, &certificates)?;
        self.write(PENDING_ROTATION_LINK, &link_bytes)?;
        self.write(PENDING_ANCHOR, &anchor_bytes)?;
        Ok(anchor)
    }

    /// Accepts a successor only through the current anchor's signed rotation link.
    pub(super) fn accept_rotation(
        &self,
        link: SignedBody<RotationLink>,
        anchor: Anchor,
        bindings: Vec<SignedBody<MachineBound>>,
        unbindings: Vec<SignedBody<MachineUnbound>>,
    ) -> Result<(), EnclaveError> {
        let live = self
            .certificate_anchor()?
            .ok_or(EnclaveError::CertificateAnchorMissing)?;
        if live.domain != anchor.domain
            || link.body.domain != live.domain
            || link.body.new_public_key != anchor.public_key
        {
            return Err(EnclaveError::CertificateAnchorMismatch);
        }
        let old = Anchor {
            public_key: link.body.old_public_key,
            domain: live.domain,
        };
        let link_bytes = serde_json::to_vec(&link).map_err(EnclaveError::MetadataEncode)?;
        VerifyingKey::from_bytes(&anchor.public_key.0).map_err(|_| EnclaveError::CertificateInvalid)?;
        for item in &bindings {
            verify(item, &anchor, MACHINE_BOUND_PURPOSE)?;
        }
        for item in &unbindings {
            verify(item, &anchor, MACHINE_UNBOUND_PURPOSE)?;
        }
        if live != old {
            if live != anchor
                || self
                    .read(ROTATION_LINK)?
                    .as_deref()
                    .map(|bytes| bytes.as_slice())
                    != Some(link_bytes.as_slice())
            {
                return Err(EnclaveError::CertificateAnchorMismatch);
            }
            verify(&link, &old, ROTATION_LINK_PURPOSE)?;
            return Ok(());
        }
        verify(&link, &live, ROTATION_LINK_PURPOSE)?;
        let stored = self.certificates()?;
        let certificates = serde_json::to_vec(&Certificates {
            bindings: bindings.clone(),
            unbindings: unbindings.clone(),
            root_rotated_proof: None,
        })
        .map_err(EnclaveError::MetadataEncode)?;
        let anchor_bytes = serde_json::to_vec(&anchor).map_err(EnclaveError::MetadataEncode)?;
        if stored
            .bindings
            .iter()
            .any(|item| verify(item, &live, MACHINE_BOUND_PURPOSE).is_err())
            || stored
                .unbindings
                .iter()
                .any(|item| verify(item, &live, MACHINE_UNBOUND_PURPOSE).is_err())
        {
            if self
                .read(PENDING_ROTATION_LINK)?
                .as_deref()
                .map(|bytes| bytes.as_slice())
                != Some(link_bytes.as_slice())
                || self
                    .read(PENDING_ANCHOR)?
                    .as_deref()
                    .map(|bytes| bytes.as_slice())
                    != Some(anchor_bytes.as_slice())
                || self
                    .read(PENDING_CERTIFICATES)?
                    .as_deref()
                    .map(|bytes| bytes.as_slice())
                    != Some(certificates.as_slice())
            {
                return Err(EnclaveError::CertificateInvalid);
            }
            self.promote_rotated_certificates(anchor.public_key.0)?;
            return self.delete_pending_certificates();
        }
        for item in &stored.bindings {
            verify(item, &live, MACHINE_BOUND_PURPOSE)?;
            if !bindings.iter().any(|next| next.body == item.body) {
                return Err(EnclaveError::CertificateInvalid);
            }
        }
        for item in &stored.unbindings {
            verify(item, &live, MACHINE_UNBOUND_PURPOSE)?;
            if !unbindings.iter().any(|next| next.body == item.body) {
                return Err(EnclaveError::CertificateInvalid);
            }
        }
        self.write(PENDING_CERTIFICATES, &certificates)?;
        self.write(PENDING_ROTATION_LINK, &link_bytes)?;
        self.write(PENDING_ANCHOR, &anchor_bytes)?;
        self.promote_rotated_certificates(anchor.public_key.0)?;
        self.delete_pending_certificates()
    }

    /// Copies both staged records to their live entries; pending records remain available for recovery.
    pub(super) fn promote_rotated_certificates(&self, expected_key: [u8; 32]) -> Result<(), EnclaveError> {
        let anchor_bytes = self
            .read(PENDING_ANCHOR)?
            .ok_or(EnclaveError::CertificateAnchorMissing)?;
        let certificate_bytes = self
            .read(PENDING_CERTIFICATES)?
            .ok_or(EnclaveError::CertificateAnchorMissing)?;
        let link_bytes = self
            .read(PENDING_ROTATION_LINK)?
            .ok_or(EnclaveError::CertificateAnchorMissing)?;
        let anchor: Anchor = serde_json::from_slice(&anchor_bytes).map_err(EnclaveError::MetadataDecode)?;
        let link: SignedBody<RotationLink> =
            serde_json::from_slice(&link_bytes).map_err(EnclaveError::MetadataDecode)?;
        if anchor.public_key.0 != expected_key {
            return Err(EnclaveError::CertificateAnchorMismatch);
        }
        let live = self
            .certificate_anchor()?
            .ok_or(EnclaveError::CertificateAnchorMissing)?;
        if live.domain != anchor.domain {
            return Err(EnclaveError::CertificateAnchorMismatch);
        }
        if link.body.new_public_key != anchor.public_key || link.body.domain != anchor.domain {
            return Err(EnclaveError::CertificateInvalid);
        }
        let old_anchor = Anchor {
            public_key: link.body.old_public_key,
            domain: link.body.domain,
        };
        if live.public_key != old_anchor.public_key && live.public_key != anchor.public_key {
            return Err(EnclaveError::CertificateAnchorMismatch);
        }
        verify(&link, &old_anchor, ROTATION_LINK_PURPOSE)?;
        let mut certificates: Certificates =
            serde_json::from_slice(&certificate_bytes).map_err(EnclaveError::MetadataDecode)?;
        for binding in &certificates.bindings {
            verify(binding, &anchor, MACHINE_BOUND_PURPOSE)?;
        }
        for unbinding in &certificates.unbindings {
            verify(unbinding, &anchor, MACHINE_UNBOUND_PURPOSE)?;
        }
        if let MechanismPhase::Rotating { root_rotated_proof, .. } = self.read_mechanism_state()?.phase {
            certificates.root_rotated_proof = root_rotated_proof;
        }
        let certificate_bytes = serde_json::to_vec(&certificates).map_err(EnclaveError::MetadataEncode)?;
        self.write(ROTATION_LINK, &link_bytes)?;
        self.write(CERTIFICATES, &certificate_bytes)?;
        self.write(ANCHOR, &anchor_bytes)
    }

    /// Removes staged records once the durable rotation index no longer needs them.
    pub(super) fn delete_pending_certificates(&self) -> Result<(), EnclaveError> {
        self.delete(PENDING_CERTIFICATES)?;
        self.delete(PENDING_ROTATION_LINK)?;
        self.delete(PENDING_ANCHOR)?;
        Ok(())
    }

    /// Removes the previous identity's certificate history before adoption.
    pub(super) fn clear_certificates_for_adoption(&self) -> Result<(), EnclaveError> {
        self.delete_pending_certificates()?;
        self.delete(CERTIFICATES)?;
        self.delete(ROTATION_LINK)?;
        self.delete(CREATOR_DESCRIPTOR)?;
        self.delete(ANCHOR)?;
        Ok(())
    }

    /// Verifies the entire batch before a single append-only store write.
    pub(super) fn import_certificates(
        &self,
        expected_user: UserId,
        bindings: Vec<SignedBody<MachineBound>>,
        unbindings: Vec<SignedBody<MachineUnbound>>,
    ) -> Result<(), EnclaveError> {
        let anchor = self
            .certificate_anchor()?
            .ok_or(EnclaveError::CertificateAnchorMissing)?;
        verify_certificates(&anchor, expected_user, &bindings, &unbindings)?;
        let mut stored = self.certificates()?;
        for signed in bindings {
            if !stored.bindings.contains(&signed) {
                stored.bindings.push(signed);
            }
        }
        for signed in unbindings {
            if !stored.unbindings.contains(&signed) {
                stored.unbindings.push(signed);
            }
        }
        let bytes = serde_json::to_vec(&stored).map_err(EnclaveError::MetadataEncode)?;
        self.write(CERTIFICATES, &bytes)
    }

    pub(super) fn certified_machines(
        &self,
        expected_user: UserId,
    ) -> Result<Vec<SignedBody<MachineBound>>, EnclaveError> {
        let anchor = self
            .certificate_anchor()?
            .ok_or(EnclaveError::CertificateAnchorMissing)?;
        let stored = self.certificates()?;
        for signed in &stored.bindings {
            verify(signed, &anchor, MACHINE_BOUND_PURPOSE)?;
        }
        for signed in &stored.unbindings {
            verify(signed, &anchor, MACHINE_UNBOUND_PURPOSE)?;
        }
        Ok(stored
            .bindings
            .into_iter()
            .filter(|binding| {
                binding.body.user == expected_user
                    && !stored.unbindings.iter().any(|revoked| {
                        revoked.body.user == binding.body.user && revoked.body.machine == binding.body.machine
                    })
            })
            .collect())
    }

    /// Returns the verified binding even after its machine has been unbound.
    pub(super) fn machine_binding(
        &self,
        machine_id: MachineId,
    ) -> Result<Option<SignedBody<MachineBound>>, EnclaveError> {
        let anchor = self
            .certificate_anchor()?
            .ok_or(EnclaveError::CertificateAnchorMissing)?;
        let stored = self.certificates()?;
        let mut found = None;
        for binding in stored.bindings {
            verify(&binding, &anchor, MACHINE_BOUND_PURPOSE)?;
            if binding.body.machine == machine_id {
                if found
                    .as_ref()
                    .is_some_and(|previous: &SignedBody<MachineBound>| {
                        previous.body.machine_key != binding.body.machine_key || previous.body.user != binding.body.user
                    })
                {
                    return Err(EnclaveError::CertificateInvalid);
                }
                found = Some(binding);
            }
        }
        Ok(found)
    }
}

fn sign<T: Serialize>(
    body: T,
    anchor: &Anchor,
    key: &SigningKey,
    purpose: &str,
) -> Result<SignedBody<T>, EnclaveError> {
    let mut preimage = Vec::from(purpose.as_bytes());
    preimage.extend_from_slice(anchor.domain.as_bytes());
    serde_json::to_writer(&mut preimage, &body).map_err(EnclaveError::CertificationEncode)?;
    Ok(SignedBody {
        body,
        signer: anchor.public_key,
        sig: key.sign(&preimage).to_bytes(),
    })
}

/// Verifies an anchor and every certificate without modifying local custody state.
pub(crate) fn verify_certificates(
    anchor: &Anchor,
    expected_user: UserId,
    bindings: &[SignedBody<MachineBound>],
    unbindings: &[SignedBody<MachineUnbound>],
) -> Result<(), EnclaveError> {
    VerifyingKey::from_bytes(&anchor.public_key.0).map_err(|_| EnclaveError::CertificateInvalid)?;
    for signed in bindings {
        if signed.body.user != expected_user {
            return Err(EnclaveError::CertificateInvalid);
        }
        verify(signed, anchor, MACHINE_BOUND_PURPOSE)?;
    }
    for signed in unbindings {
        if signed.body.user != expected_user {
            return Err(EnclaveError::CertificateInvalid);
        }
        verify(signed, anchor, MACHINE_UNBOUND_PURPOSE)?;
    }
    Ok(())
}

fn verify<T: Serialize>(signed: &SignedBody<T>, anchor: &Anchor, purpose: &str) -> Result<(), EnclaveError> {
    if signed.signer != anchor.public_key {
        return Err(EnclaveError::CertificateInvalid);
    }
    let key = VerifyingKey::from_bytes(&anchor.public_key.0).map_err(|_| EnclaveError::CertificateInvalid)?;
    let mut preimage = Vec::from(purpose.as_bytes());
    preimage.extend_from_slice(anchor.domain.as_bytes());
    serde_json::to_writer(&mut preimage, &signed.body).map_err(EnclaveError::CertificationEncode)?;
    key.verify_strict(&preimage, &Signature::from_bytes(&signed.sig))
        .map_err(|_| EnclaveError::CertificateInvalid)
}
