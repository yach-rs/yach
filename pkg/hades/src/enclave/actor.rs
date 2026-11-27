use std::time::{SystemTime, UNIX_EPOCH};

use aves::BroadcastAdapter;
use aves::bus::BusRpcContext;
use aves::coordination::{
    AUTHORITY_RULES_VERSION, ChainKind, DomainId, GenesisDescriptor, PublicKey, RegisteredTransaction, SignedBody,
    UserId, UserRootRotated,
};
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use ed25519_dalek::{Signer, SigningKey};
use serde::Serialize;
use tokio::sync::mpsc;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::utils::events::YachBroadcast;

use super::certificates::{Anchor, CreatorDescriptorState};
use super::cryptography::{CryptoError, EncryptedKeyBlob, check_blob_structure, decrypt_root_seed, encrypt_root_seed};
use super::fido::{self, Enrollment, FidoError};
use super::keystore::{MechanismPhase, MechanismState, ROOT_SEED_USER, ROOT_STATE_USER, RootKeyring};
use super::messages::{
    EnclaveBroadcast, EnclaveRequest, EnclaveRequestPayload, EnclaveResponse, PersonalBootstrap, RootRecord,
};
use super::types::{
    EnclaveError, MACHINE_BOUND_PURPOSE, MACHINE_UNBOUND_PURPOSE, ROOT_SEED_LEN, ROOT_STATE_VERSION, RootHolder,
    RootInconsistency, RootMechanism, RootMechanismKind, RootMetadata, RootStatus, RotationAction, RotationDecision,
    SecretString,
};
#[path = "credentials.rs"]
mod credentials;

const DEFAULT_PASSPHRASE_MECHANISM: &str = "Passphrase";

/// Loaded root. Only the signing key is kept; the public key is derived from it.
struct LoadedRoot {
    signing_key: SigningKey,
}

impl LoadedRoot {
    fn public_key(&self) -> [u8; 32] {
        self.signing_key.verifying_key().to_bytes()
    }

    /// Copies the seed into a zeroizing owner so it can be wrapped under a new passphrase.
    fn seed(&self) -> Zeroizing<[u8; ROOT_SEED_LEN]> {
        Zeroizing::new(self.signing_key.to_bytes())
    }
}

/// Custody state held in memory. Secret material exists only in the loaded variants.
enum RootState {
    Rootless,
    Plaintext(LoadedRoot),
    Locked { public_key: [u8; 32] },
    Unlocked(LoadedRoot),
}

/// Root record as stored in the keyring.
enum DurableRoot {
    Plaintext(LoadedRoot),
    Wrapped { public_key: [u8; 32] },
}

/// Sole owner of root custody state; serializes every request.
pub(super) struct Actor {
    keyring: RootKeyring,
    bus_context: BusRpcContext,
    state: RootState,
    requests: mpsc::Receiver<EnclaveRequest>,
    broadcasts: BroadcastAdapter<EnclaveBroadcast, YachBroadcast>,
}

impl Actor {
    pub(super) fn new(
        keyring: RootKeyring,
        bus_context: BusRpcContext,
        requests: mpsc::Receiver<EnclaveRequest>,
        broadcasts: BroadcastAdapter<EnclaveBroadcast, YachBroadcast>,
    ) -> Self {
        Self {
            keyring,
            bus_context,
            state: RootState::Rootless,
            requests,
            broadcasts,
        }
    }

    /// Answers one request, then publishes root state only after a successful custody change.
    pub(super) async fn handle_request(&mut self, request: EnclaveRequest) {
        let EnclaveRequest { payload, reply_to } = request;
        let trust_write = matches!(
            payload,
            EnclaveRequestPayload::SignMachineBinding { .. }
                | EnclaveRequestPayload::SignMachineUnbinding { .. }
                | EnclaveRequestPayload::AdoptCertificateAnchor { .. }
                | EnclaveRequestPayload::ImportMachineCertificates { .. }
                | EnclaveRequestPayload::AcceptRotation { .. }
                | EnclaveRequestPayload::RotateRoot { .. }
                | EnclaveRequestPayload::CreateRoot { .. }
                | EnclaveRequestPayload::MintPersonalDescriptor { .. }
                | EnclaveRequestPayload::SelectPersonalCreator { .. }
                | EnclaveRequestPayload::RecordObservedDescriptor { .. }
        );
        let result = self.handle_message(payload).await;
        let changed = result.as_ref().ok().and_then(root_state_broadcast);
        let trust_changed = trust_write && result.is_ok();
        let _ = reply_to.send(result);
        if trust_changed
            && self
                .broadcasts
                .send(EnclaveBroadcast::TrustChanged)
                .is_err()
        {
            tracing::warn!("Trust broadcast dropped; no listener is attached");
        }
        let Some(status) = changed else {
            return;
        };
        if self
            .broadcasts
            .send(EnclaveBroadcast::RootStateChanged { status })
            .is_err()
        {
            tracing::warn!("Root state broadcast dropped; no listener is attached");
        }
    }

    /// Handles one root-custody operation. Key derivation runs on a blocking thread; keyring access stays here.
    pub(super) async fn handle_message(
        &mut self,
        payload: EnclaveRequestPayload,
    ) -> Result<EnclaveResponse, EnclaveError> {
        match payload {
            EnclaveRequestPayload::ReadCreatorDescriptorState => {
                let mut state = self.keyring.creator_descriptor_state()?;
                if matches!(state, CreatorDescriptorState::None) && self.has_admitted_peers().await? {
                    state = CreatorDescriptorState::CreatorSelectionRequired;
                }
                Ok(EnclaveResponse::CreatorDescriptorStateRead { state })
            }
            EnclaveRequestPayload::RecordObservedDescriptor { signed_bytes } => {
                let state = self
                    .keyring
                    .record_creator_descriptor(&signed_bytes, false)?;
                Ok(EnclaveResponse::CreatorDescriptorStateRead { state })
            }
            EnclaveRequestPayload::MintPersonalDescriptor {
                creator_machine,
                owner_user,
            } => {
                let state = self
                    .mint_personal_descriptor(creator_machine, owner_user, false)
                    .await?;
                Ok(EnclaveResponse::CreatorDescriptorStateRead { state })
            }
            EnclaveRequestPayload::SelectPersonalCreator {
                creator_machine,
                owner_user,
            } => {
                let state = self
                    .mint_personal_descriptor(creator_machine, owner_user, true)
                    .await?;
                Ok(EnclaveResponse::CreatorDescriptorStateRead { state })
            }
            EnclaveRequestPayload::SignRootRecord { domain, record } => Ok(EnclaveResponse::RootRecordSigned {
                signed_bytes: self.sign_root_record(domain, record)?,
            }),
            EnclaveRequestPayload::CreateCredential {
                display_name,
                origin,
                credential,
            } => Ok(EnclaveResponse::CredentialCreated {
                metadata: self.create_credential(display_name, origin, credential)?,
            }),
            EnclaveRequestPayload::RenameCredential { id, display_name } => Ok(EnclaveResponse::CredentialRenamed {
                metadata: self.rename_credential(id, display_name)?,
            }),
            EnclaveRequestPayload::ReplaceCredential { id, origin, credential } => {
                Ok(EnclaveResponse::CredentialReplaced {
                    metadata: self.replace_credential(id, origin, credential)?,
                })
            }
            EnclaveRequestPayload::DeleteCredential { id } => {
                self.delete_credential(id)?;
                Ok(EnclaveResponse::CredentialDeleted)
            }
            EnclaveRequestPayload::ListCredentials => Ok(EnclaveResponse::CredentialsListed {
                credentials: self.list_credentials()?,
            }),
            EnclaveRequestPayload::ListPublishingCredentials => Ok(EnclaveResponse::PublishingCredentialsListed {
                credentials: self.list_credentials()?,
            }),
            EnclaveRequestPayload::ResolvePublishingCredential { id, requested_url } => {
                Ok(EnclaveResponse::PublishingCredentialResolved {
                    credential: self.resolve_credential(id, &requested_url)?,
                })
            }
            EnclaveRequestPayload::LoadRoot => {
                if let Err(error) = self.reconcile_rotation() {
                    self.state = RootState::Rootless;
                    return Err(error);
                }
                if let Err(error) = self.reconcile_removal() {
                    self.state = RootState::Rootless;
                    return Err(error);
                }
                self.state = match self.read_root()? {
                    None => RootState::Rootless,
                    Some(DurableRoot::Plaintext(root)) => RootState::Plaintext(root),
                    // A wrapped root always loads locked; the passphrase is needed to unlock it.
                    Some(DurableRoot::Wrapped { public_key }) => RootState::Locked { public_key },
                };
                Ok(EnclaveResponse::RootLoaded { status: self.status() })
            }
            EnclaveRequestPayload::ReadRootState => {
                let durable = self.read_root()?;
                let status = self.observe(durable.as_ref());
                let mechanisms = self.keyring.read_mechanisms()?;
                Ok(EnclaveResponse::RootStateRead { status, mechanisms })
            }
            EnclaveRequestPayload::CreateRoot { passphrase: None } => {
                let root = self.create_root()?;
                let status = RootStatus::Plaintext {
                    public_key: root.public_key(),
                };
                self.state = RootState::Plaintext(root);
                Ok(EnclaveResponse::RootCreated { status })
            }
            EnclaveRequestPayload::CreateRoot {
                passphrase: Some(passphrase),
            } => {
                if self.read_root()?.is_some() {
                    return Err(EnclaveError::RootAlreadyExists);
                }
                let seed = mint_seed()?;
                let root = loaded_from_seed(&seed);
                let public_key = root.public_key();
                let blob = encrypt_seed(seed, &passphrase).await?;
                let mechanism = new_mechanism()?;
                self.create_certificate_anchor(public_key)?;
                if let Err(error) = self.persist_wrapped_root(&mechanism, &blob, public_key) {
                    if matches!(self.read_root(), Ok(None)) {
                        return Err(compensated(error, || self.keyring.remove_certificate_anchor()));
                    }
                    return Err(error);
                }
                let status = RootStatus::Unlocked { public_key };
                self.state = RootState::Unlocked(root);
                Ok(EnclaveResponse::RootCreated { status })
            }
            EnclaveRequestPayload::UnlockRoot {
                mechanism_id,
                passphrase,
            } => {
                let public_key = self.wrapped_public_key()?;
                let blob = self.wrapped_blob(mechanism_id, RootMechanismKind::Password)?;
                let seed = decrypt_seed(blob, &passphrase).await?;
                let root = loaded_from_seed(&seed);
                if root.public_key() != public_key {
                    return Err(EnclaveError::RootInconsistent {
                        reason: RootInconsistency::PublicKeyMismatch,
                    });
                }
                let status = RootStatus::Unlocked { public_key };
                self.state = RootState::Unlocked(root);
                Ok(EnclaveResponse::RootUnlocked { status })
            }
            EnclaveRequestPayload::LockRoot => match self.read_root()? {
                None => Err(EnclaveError::RootNotFound),
                // Plaintext custody cannot be locked; refusing keeps it from pretending to be locked.
                Some(DurableRoot::Plaintext(_)) => Err(EnclaveError::RootNotLockable),
                // Dropping the unlocked key is the lock; repeating it leaves the same state.
                Some(DurableRoot::Wrapped { public_key }) => {
                    self.state = RootState::Locked { public_key };
                    Ok(EnclaveResponse::RootLocked {
                        status: RootStatus::Locked { public_key },
                    })
                }
            },
            EnclaveRequestPayload::AddPasswordMechanism { label, passphrase } => {
                let (status, mechanism) = self.add_password_mechanism(label, &passphrase).await?;
                Ok(EnclaveResponse::MechanismAdded { status, mechanism })
            }
            EnclaveRequestPayload::AddFidoMechanism { label, pin } => {
                let (status, mechanism) = self.add_fido_mechanism(label, pin.as_ref()).await?;
                Ok(EnclaveResponse::MechanismAdded { status, mechanism })
            }
            EnclaveRequestPayload::UnlockFidoRoot { mechanism_id, pin } => {
                let public_key = self.wrapped_public_key()?;
                let blob = self.wrapped_blob(mechanism_id, RootMechanismKind::Fido2)?;
                let metadata = blob.fido.clone().ok_or_else(pending_refusal)?;
                let output = fido::unlock(metadata, pin.as_ref().map(SecretString::to_zeroizing))
                    .await
                    .map_err(EnclaveError::from)?;
                let status = self.unlock_fido_blob(public_key, blob, output).await?;
                Ok(EnclaveResponse::RootUnlocked { status })
            }
            EnclaveRequestPayload::SignMachineBinding { domain, binding } => {
                let signed = self.sign_body(MACHINE_BOUND_PURPOSE, domain, binding)?;
                self.keyring
                    .import_certificates(signed.body.user, vec![signed.clone()], Vec::new())?;
                Ok(EnclaveResponse::MachineBindingSigned { signed })
            }
            EnclaveRequestPayload::SignMachineUnbinding { domain, unbinding } => {
                let signed = self.sign_body(MACHINE_UNBOUND_PURPOSE, domain, unbinding)?;
                self.keyring
                    .import_certificates(signed.body.user, Vec::new(), vec![signed.clone()])?;
                Ok(EnclaveResponse::MachineUnbindingSigned { signed })
            }
            EnclaveRequestPayload::AdoptCertificateAnchor { public_key, domain } => {
                if self.read_root()?.is_some() {
                    return Err(EnclaveError::RootAlreadyExists);
                }
                self.keyring
                    .install_certificate_anchor(&Anchor { public_key, domain })?;
                Ok(EnclaveResponse::CertificateAnchorAdopted)
            }
            EnclaveRequestPayload::ReadCertificateAnchor => {
                let anchor = self
                    .keyring
                    .certificate_anchor()?
                    .ok_or(EnclaveError::CertificateAnchorMissing)?;
                Ok(EnclaveResponse::CertificateAnchorRead {
                    public_key: anchor.public_key,
                    domain: anchor.domain,
                })
            }
            EnclaveRequestPayload::ImportMachineCertificates {
                expected_user,
                bindings,
                unbindings,
            } => {
                self.keyring
                    .import_certificates(expected_user, bindings, unbindings)?;
                Ok(EnclaveResponse::MachineCertificatesImported)
            }
            EnclaveRequestPayload::ReadCertifiedMachines { expected_user } => {
                let bindings = self.keyring.certified_machines(expected_user)?;
                Ok(EnclaveResponse::CertifiedMachinesRead { bindings })
            }
            EnclaveRequestPayload::ReadMachineBinding { machine_id } => {
                let binding = self.keyring.machine_binding(machine_id)?;
                Ok(EnclaveResponse::MachineBindingRead { binding })
            }
            EnclaveRequestPayload::ReadSonyaPublicKey => {
                let public_key = self.sonya_public_key()?;
                Ok(EnclaveResponse::SonyaPublicKeyRead { public_key })
            }
            EnclaveRequestPayload::ReadCertificateHistory { user_id } => Ok(EnclaveResponse::CertificateHistoryRead {
                bundle: self.keyring.certificate_history(user_id)?,
            }),
            EnclaveRequestPayload::ReadRotationBundle => Ok(EnclaveResponse::RotationBundleRead {
                bundle: self.keyring.rotation_bundle()?,
            }),
            EnclaveRequestPayload::AcceptRotation {
                link,
                anchor,
                bindings,
                unbindings,
            } => {
                self.keyring
                    .accept_rotation(link, anchor, bindings, unbindings)?;
                Ok(EnclaveResponse::RotationAccepted)
            }
            EnclaveRequestPayload::RemoveMechanism { mechanism_id } => {
                let status = self.remove_mechanism(mechanism_id).await?;
                Ok(EnclaveResponse::MechanismRemoved { status })
            }
            EnclaveRequestPayload::RotateRoot { decisions } => {
                let status = self.rotate_root(decisions).await?;
                Ok(EnclaveResponse::RootRotated { status })
            }
        }
    }

    /// Signs the immutable personal descriptor only after checking the local creator and peer state.
    async fn mint_personal_descriptor(
        &self,
        creator_machine: PublicKey,
        owner_user: UserId,
        explicit: bool,
    ) -> Result<CreatorDescriptorState, EnclaveError> {
        let state = self.keyring.creator_descriptor_state()?;
        if !matches!(
            state,
            CreatorDescriptorState::None | CreatorDescriptorState::CreatorSelectionRequired
        ) {
            if let CreatorDescriptorState::Created { descriptor } | CreatorDescriptorState::Joined { descriptor } =
                &state
            {
                let signed: SignedBody<GenesisDescriptor> =
                    serde_json::from_slice(&descriptor.signed_bytes).map_err(EnclaveError::MetadataDecode)?;
                if signed.body.creator_machine != creator_machine {
                    return Err(EnclaveError::CreatorMachineMismatch);
                }
                if signed.body.owner_user != owner_user {
                    return Err(EnclaveError::CreatorOwnerMismatch);
                }
            }
            return Ok(state);
        }
        let status = dispatch_read_machine_status(&self.bus_context, ReadMachineStatusInput {})
            .await
            .map_err(|_| EnclaveError::PeerStatusUnavailable)?
            .status;
        let key = gix::ObjectId::from_hex(status.transport_identity.to_string().as_bytes())
            .map_err(|_| EnclaveError::CreatorMachineMismatch)?;
        let local = PublicKey(
            key.as_bytes()
                .try_into()
                .map_err(|_| EnclaveError::CreatorMachineMismatch)?,
        );
        if !explicit && creator_machine != local {
            return Err(EnclaveError::CreatorMachineMismatch);
        }
        if !explicit && !status.peers.admitted_remote_machines.is_empty() {
            return Err(EnclaveError::CreatorSelectionRequired);
        }
        let anchor = self
            .keyring
            .certificate_anchor()?
            .ok_or(EnclaveError::CertificateAnchorMissing)?;
        let body = GenesisDescriptor {
            domain: anchor.domain,
            kind: ChainKind::Personal,
            owner_user,
            owner_root: anchor.public_key,
            creator_machine,
            initial_roster: vec![(creator_machine, 1)],
            rules_version: AUTHORITY_RULES_VERSION,
        };
        let bytes = self.sign_root_record(
            anchor.domain,
            RootRecord::PersonalBootstrap(PersonalBootstrap::GenesisDescriptor(body)),
        )?;
        self.keyring
            .record_creator_descriptor(&bytes, creator_machine == local)
    }

    /// Creates the machine-local key once; only its public half leaves the enclave.
    fn sonya_public_key(&self) -> Result<PublicKey, EnclaveError> {
        const SONYA_KEY: &str = "sonya-key-v1";
        let seed = match self.keyring.read(SONYA_KEY)? {
            Some(bytes) => {
                let seed: [u8; ROOT_SEED_LEN] =
                    bytes
                        .as_slice()
                        .try_into()
                        .map_err(|_| EnclaveError::RootInconsistent {
                            reason: RootInconsistency::SeedLength,
                        })?;
                Zeroizing::new(seed)
            }
            None => {
                let seed = mint_seed()?;
                self.keyring.write(SONYA_KEY, seed.as_slice())?;
                seed
            }
        };
        Ok(PublicKey(SigningKey::from_bytes(&seed).verifying_key().to_bytes()))
    }

    /// Returns the held key only if it still matches the durable root.
    fn unlocked_signing_key(&self) -> Result<&SigningKey, EnclaveError> {
        match (&self.state, self.read_root()?) {
            (RootState::Unlocked(root), Some(DurableRoot::Wrapped { public_key }))
                if public_key == root.public_key() =>
            {
                Ok(&root.signing_key)
            }
            _ => Err(EnclaveError::RootNotUnlocked),
        }
    }

    /// Signs only the closed record set after checking custody, anchor, domain and embedded signer keys.
    fn sign_root_record(&self, domain: DomainId, record: RootRecord) -> Result<Vec<u8>, EnclaveError> {
        let personal = matches!(&record, RootRecord::PersonalBootstrap(_));
        if self.keyring.read_mechanism_state()?.phase != MechanismPhase::Stable {
            return Err(EnclaveError::RootSigningTransitionPending);
        }
        let durable = self.read_root()?;
        let key = match (&self.state, durable) {
            (_, None) => return Err(EnclaveError::RootNotFound),
            (RootState::Plaintext(held), Some(DurableRoot::Plaintext(stored)))
                if personal && held.public_key() == stored.public_key() =>
            {
                &held.signing_key
            }
            (RootState::Unlocked(held), Some(DurableRoot::Wrapped { public_key }))
                if held.public_key() == public_key =>
            {
                &held.signing_key
            }
            (RootState::Plaintext(held), Some(DurableRoot::Plaintext(stored)))
                if held.public_key() == stored.public_key() =>
            {
                return Err(EnclaveError::RootSigningPlaintext);
            }
            (RootState::Locked { .. } | RootState::Rootless, Some(DurableRoot::Wrapped { .. })) => {
                return Err(EnclaveError::RootSigningLocked);
            }
            _ => return Err(EnclaveError::CertificateAnchorMismatch),
        };
        let anchor = self
            .keyring
            .certificate_anchor()?
            .ok_or(EnclaveError::CertificateAnchorMissing)?;
        if anchor.public_key.0 != key.verifying_key().to_bytes() || (domain == anchor.domain) != personal {
            return Err(EnclaveError::CertificateAnchorMismatch);
        }
        match record {
            RootRecord::PersonalBootstrap(PersonalBootstrap::UserRegistered(body)) => {
                if body.root_key != anchor.public_key {
                    return Err(EnclaveError::CertificateAnchorMismatch);
                }
                Self::sign_root_body(key, domain, body)
            }
            RootRecord::PersonalBootstrap(PersonalBootstrap::MachineBound(body)) => {
                Self::sign_root_body(key, domain, body)
            }
            RootRecord::PersonalBootstrap(PersonalBootstrap::GenesisDescriptor(body)) => {
                if body.domain != domain || body.owner_root != anchor.public_key || body.kind != ChainKind::Personal {
                    return Err(EnclaveError::CertificateAnchorMismatch);
                }
                Self::sign_root_body(key, domain, body)
            }
            RootRecord::CollectiveGenesis(body) => {
                if body.domain != domain || body.owner_root != anchor.public_key || body.kind != ChainKind::Collective {
                    return Err(EnclaveError::CertificateAnchorMismatch);
                }
                Self::sign_root_body(key, domain, body)
            }
            RootRecord::CollectiveUserRegistered(body) => {
                if body.root_key != anchor.public_key {
                    return Err(EnclaveError::CertificateAnchorMismatch);
                }
                Self::sign_root_body(key, domain, body)
            }
            RootRecord::CollectiveMachineBound(body) => Self::sign_root_body(key, domain, body),
            RootRecord::OwnerRegistration(body) => {
                if body.domain != domain || body.root != anchor.public_key {
                    return Err(EnclaveError::CertificateAnchorMismatch);
                }
                Self::sign_root_body(key, domain, body)
            }
            RootRecord::Invitation(body) if body.domain == domain => Self::sign_root_body(key, domain, *body),
            RootRecord::MembershipDecision(body) if body.domain == domain => Self::sign_root_body(key, domain, *body),
            RootRecord::MemberRemoved(body) if body.domain == domain => Self::sign_root_body(key, domain, body),
            RootRecord::MemberPowerChanged(body) if body.domain == domain => Self::sign_root_body(key, domain, body),
            RootRecord::ChainPolicyChanged(body) if body.domain == domain => Self::sign_root_body(key, domain, body),
            RootRecord::SchemaActivated(body) => Self::sign_root_body(key, domain, body),
            RootRecord::ShareGrantChanged(body) if body.domain == domain => Self::sign_root_body(key, domain, body),
            RootRecord::MemberValidatorSplitChanged(body) if body.domain == domain => {
                Self::sign_root_body(key, domain, body)
            }
            RootRecord::MemberMachineCertification(body)
                if body.domain == domain && body.proof.certificate.signer == anchor.public_key =>
            {
                Self::sign_root_body(key, domain, *body)
            }
            _ => Err(EnclaveError::CertificateAnchorMismatch),
        }
    }

    fn sign_root_body<T: Serialize + RegisteredTransaction>(
        key: &SigningKey,
        domain: DomainId,
        body: T,
    ) -> Result<Vec<u8>, EnclaveError> {
        let mut preimage = Vec::from(T::PURPOSE.as_bytes());
        preimage.extend_from_slice(domain.as_bytes());
        serde_json::to_writer(&mut preimage, &body).map_err(EnclaveError::CertificationEncode)?;
        let signed = SignedBody {
            body,
            signer: PublicKey(key.verifying_key().to_bytes()),
            sig: key.sign(&preimage).to_bytes(),
        };
        serde_json::to_vec(&signed).map_err(EnclaveError::CertificationEncode)
    }

    /// Signs one certification body with the unlocked root. The preimage is the purpose label, then the
    /// chain domain, then the body's JSON, matching Aves's `verify_body` recipe.
    fn sign_body<T: Serialize>(&self, purpose: &str, domain: DomainId, body: T) -> Result<SignedBody<T>, EnclaveError> {
        let key = self.unlocked_signing_key()?;
        let anchor = self
            .keyring
            .certificate_anchor()?
            .ok_or(EnclaveError::CertificateAnchorMissing)?;
        if anchor.domain != domain || anchor.public_key.0 != key.verifying_key().to_bytes() {
            return Err(EnclaveError::CertificateAnchorMismatch);
        }
        let mut preimage = Vec::from(purpose.as_bytes());
        preimage.extend_from_slice(domain.as_bytes());
        serde_json::to_writer(&mut preimage, &body).map_err(EnclaveError::CertificationEncode)?;
        let sig = key.sign(&preimage).to_bytes();
        Ok(SignedBody {
            body,
            signer: PublicKey(key.verifying_key().to_bytes()),
            sig,
        })
    }

    fn status(&self) -> RootStatus {
        match &self.state {
            RootState::Rootless => RootStatus::Rootless,
            RootState::Plaintext(root) => RootStatus::Plaintext {
                public_key: root.public_key(),
            },
            RootState::Locked { public_key } => RootStatus::Locked {
                public_key: *public_key,
            },
            RootState::Unlocked(root) => RootStatus::Unlocked {
                public_key: root.public_key(),
            },
        }
    }

    /// Reports the durable record, refining a wrapped root by whether this actor holds it unlocked.
    fn observe(&self, durable: Option<&DurableRoot>) -> RootStatus {
        match durable {
            None => RootStatus::Rootless,
            Some(DurableRoot::Plaintext(root)) => RootStatus::Plaintext {
                public_key: root.public_key(),
            },
            Some(DurableRoot::Wrapped { public_key }) => match &self.state {
                RootState::Unlocked(root) if root.public_key() == *public_key => RootStatus::Unlocked {
                    public_key: *public_key,
                },
                _ => RootStatus::Locked {
                    public_key: *public_key,
                },
            },
        }
    }

    /// Reads and verifies the root record without minting. Missing entries mean no record.
    /// A pending mechanism transition refuses every read: it is never reported as Rootless.
    /// A wrapped root is accepted only after every indexed blob is present and structurally valid;
    /// no key derivation runs here.
    fn read_root(&self) -> Result<Option<DurableRoot>, EnclaveError> {
        let metadata = self.read_metadata()?;
        let seed = self.keyring.read(ROOT_SEED_USER)?;
        let state = self.keyring.read_mechanism_state()?;
        if state.phase != MechanismPhase::Stable {
            return Err(pending_refusal());
        }
        let mechanisms = state.mechanisms;
        match (metadata, seed) {
            (None, None) => {
                if mechanisms.is_empty() {
                    Ok(None)
                } else {
                    Err(EnclaveError::RootInconsistent {
                        reason: RootInconsistency::MechanismWithoutMetadata,
                    })
                }
            }
            (None, Some(_)) => Err(EnclaveError::RootInconsistent {
                reason: RootInconsistency::SeedWithoutMetadata,
            }),
            (Some(metadata), seed) => match (metadata.holder, seed) {
                (RootHolder::Plaintext, Some(seed)) => {
                    // Plaintext custody never shares its record with passphrase mechanisms.
                    if !mechanisms.is_empty() {
                        return Err(EnclaveError::RootInconsistent {
                            reason: RootInconsistency::MechanismWithPlaintextRoot,
                        });
                    }
                    load_plaintext(&metadata, &seed).map(|root| Some(DurableRoot::Plaintext(root)))
                }
                (RootHolder::Plaintext, None) => Err(EnclaveError::RootInconsistent {
                    reason: RootInconsistency::MetadataWithoutSeed,
                }),
                (RootHolder::WrappedLocked, Some(_)) => Err(EnclaveError::RootInconsistent {
                    reason: RootInconsistency::UnexpectedPlaintextSeed,
                }),
                (RootHolder::WrappedLocked, None) => {
                    if mechanisms.is_empty() {
                        return Err(EnclaveError::RootInconsistent {
                            reason: RootInconsistency::MetadataWithoutSeed,
                        });
                    }
                    self.validate_wrapped_blobs(&mechanisms)?;
                    Ok(Some(DurableRoot::Wrapped {
                        public_key: metadata.public_key,
                    }))
                }
                (RootHolder::WrappedUnlocked, _) => Err(EnclaveError::RootHolderUnsupported),
            },
        }
    }

    /// Reads the public root metadata, if present, without judging its pairing with other records.
    fn read_metadata(&self) -> Result<Option<RootMetadata>, EnclaveError> {
        match self.keyring.read(ROOT_STATE_USER)? {
            Some(bytes) => decode_metadata(&bytes).map(Some),
            None => Ok(None),
        }
    }

    /// Confirms every indexed wrapped blob exists and has a supported version and structure.
    /// Missing or undecodable blobs surface as the keyring read errors; this never derives a key.
    fn validate_wrapped_blobs(&self, mechanisms: &[RootMechanism]) -> Result<(), EnclaveError> {
        for mechanism in mechanisms {
            let blob = self.keyring.read_wrapped_seed(mechanism.id)?;
            if (mechanism.kind == RootMechanismKind::Fido2) != blob.fido.is_some()
                || blob
                    .fido
                    .as_ref()
                    .is_some_and(|metadata| !metadata.is_valid())
            {
                return Err(EnclaveError::RootInconsistent {
                    reason: RootInconsistency::MechanismBlobInvalid,
                });
            }
            check_blob_structure(&blob).map_err(|error| EnclaveError::RootInconsistent {
                reason: match error {
                    CryptoError::UnsupportedVersion => RootInconsistency::UnsupportedVersion,
                    _ => RootInconsistency::MechanismBlobInvalid,
                },
            })?;
        }
        Ok(())
    }

    /// Returns the public key of a wrapped root, refusing when no wrapped root exists.
    fn wrapped_public_key(&self) -> Result<[u8; 32], EnclaveError> {
        match self.read_root()? {
            None => Err(EnclaveError::RootNotFound),
            Some(DurableRoot::Plaintext(_)) => Err(EnclaveError::RootNotUnlockable),
            Some(DurableRoot::Wrapped { public_key }) => Ok(public_key),
        }
    }

    /// Reads the wrapped seed for an indexed mechanism; an unindexed ID is refused.
    fn wrapped_blob(&self, id: Uuid, kind: RootMechanismKind) -> Result<EncryptedKeyBlob, EnclaveError> {
        let mechanism = self
            .keyring
            .read_mechanisms()?
            .into_iter()
            .find(|mechanism| mechanism.id == id)
            .ok_or(EnclaveError::MechanismNotFound)?;
        if mechanism.kind != kind {
            return Err(EnclaveError::MechanismKindMismatch);
        }
        self.keyring.read_wrapped_seed(id)
    }

    /// Mints a new plaintext root only when no record of any kind exists.
    /// Writes the seed before metadata; a failed metadata write removes only the seed this call wrote.
    fn create_root(&self) -> Result<LoadedRoot, EnclaveError> {
        if self.read_root()?.is_some() {
            return Err(EnclaveError::RootAlreadyExists);
        }
        let seed = mint_seed()?;
        let root = loaded_from_seed(&seed);
        let public_key = root.public_key();

        self.create_certificate_anchor(public_key)?;

        if let Err(error) = self.keyring.write(ROOT_SEED_USER, seed.as_slice()) {
            return Err(compensated(error, || self.keyring.remove_certificate_anchor()));
        }
        let metadata = RootMetadata {
            version: ROOT_STATE_VERSION,
            holder: RootHolder::Plaintext,
            public_key,
        };
        let written = serde_json::to_vec(&metadata)
            .map_err(EnclaveError::MetadataEncode)
            .and_then(|bytes| self.keyring.write(ROOT_STATE_USER, &bytes));
        if let Err(error) = written {
            if self.keyring.delete(ROOT_SEED_USER).is_err() || self.keyring.remove_certificate_anchor().is_err() {
                tracing::error!("Root seed compensation failed after metadata write failure");
                return Err(EnclaveError::CreateCompensationFailed);
            }
            return Err(error);
        }
        Ok(root)
    }

    fn create_certificate_anchor(&self, public_key: [u8; 32]) -> Result<(), EnclaveError> {
        if self.keyring.certificate_anchor()?.is_some() {
            return Err(EnclaveError::CertificateAnchorMismatch);
        }
        let mut domain = [0; 32];
        getrandom::fill(&mut domain).map_err(|_| EnclaveError::EntropyUnavailable)?;
        self.keyring.install_certificate_anchor(&Anchor {
            public_key: PublicKey(public_key),
            domain: DomainId(domain),
        })
    }

    /// Builds replacement wraps before committing the recoverable rotation intent.
    async fn rotate_root(&mut self, decisions: Vec<RotationDecision>) -> Result<RootStatus, EnclaveError> {
        let old_key = self.unlocked_signing_key()?.clone();
        let old_seed = Zeroizing::new(old_key.to_bytes());
        let old_public_key = old_key.verifying_key().to_bytes();
        let old = self.keyring.read_mechanisms()?;
        let mut seen = std::collections::HashSet::new();
        if decisions.len() != old.len()
            || decisions.iter().any(|decision| {
                !seen.insert(decision.mechanism_id) || !old.iter().any(|item| item.id == decision.mechanism_id)
            })
            || decisions
                .iter()
                .all(|decision| matches!(&decision.action, RotationAction::Remove))
        {
            return Err(EnclaveError::RootInconsistent {
                reason: RootInconsistency::MechanismTransitionMismatch,
            });
        }
        for decision in &decisions {
            let mechanism = old
                .iter()
                .find(|item| item.id == decision.mechanism_id)
                .ok_or(EnclaveError::MechanismNotFound)?;
            match (&decision.action, mechanism.kind) {
                (RotationAction::UpdatePassword(secret), RootMechanismKind::Password) if secret.0.is_empty() => {
                    return Err(EnclaveError::PassphraseEmpty);
                }
                (RotationAction::UpdatePassword(_), RootMechanismKind::Password)
                | (RotationAction::UpdateFido { .. }, RootMechanismKind::Fido2)
                | (RotationAction::Remove, _) => {}
                _ => return Err(EnclaveError::MechanismKindMismatch),
            }
        }
        let seed = mint_seed()?;
        let root = loaded_from_seed(&seed);
        let new_public_key = root.public_key();
        let mut replacements = Vec::new();
        let mut blobs = Vec::new();
        for decision in decisions {
            let original = old
                .iter()
                .find(|item| item.id == decision.mechanism_id)
                .ok_or(EnclaveError::MechanismNotFound)?;
            let blob = match decision.action {
                RotationAction::Remove => continue,
                RotationAction::UpdatePassword(secret) => encrypt_seed(root.seed(), &secret).await?,
                RotationAction::UpdateFido { pin } => {
                    let previous = self.keyring.read_wrapped_seed(original.id)?;
                    let metadata = previous.fido.clone().ok_or_else(pending_refusal)?;
                    let output = fido::unlock(metadata.clone(), pin.as_ref().map(SecretString::to_zeroizing))
                        .await
                        .map_err(EnclaveError::from)?;
                    let old_seed = decrypt_secret(previous, output.as_slice())
                        .await
                        .map_err(|error| fido_decrypt_error(error, RootMechanismKind::Fido2))?;
                    if loaded_from_seed(&old_seed).public_key() != old_public_key {
                        return Err(EnclaveError::RootInconsistent {
                            reason: RootInconsistency::PublicKeyMismatch,
                        });
                    }
                    let mut blob = encrypt_secret(root.seed(), output.as_slice()).await?;
                    blob.fido = Some(metadata);
                    blob
                }
            };
            let mut replacement = original.clone();
            replacement.id = Uuid::new_v4();
            blobs.push((replacement.id, blob));
            replacements.push(replacement);
        }
        let old_ids = old.iter().map(|item| item.id).collect::<Vec<_>>();
        let root_rotated_proof = match self.keyring.creator_descriptor_state()? {
            CreatorDescriptorState::Created { descriptor } | CreatorDescriptorState::Joined { descriptor } => {
                let signed: SignedBody<GenesisDescriptor> =
                    serde_json::from_slice(&descriptor.signed_bytes).map_err(EnclaveError::MetadataDecode)?;
                let anchor = self
                    .keyring
                    .certificate_anchor()?
                    .ok_or(EnclaveError::CertificateAnchorMissing)?;
                if signed.body.domain != anchor.domain || anchor.public_key.0 != old_public_key {
                    return Err(EnclaveError::CertificateAnchorMismatch);
                }
                let effective_at = u64::try_from(now_seconds()?).map_err(|_| EnclaveError::ClockUnavailable)?;
                Some(Self::sign_root_body(
                    &old_key,
                    anchor.domain,
                    UserRootRotated {
                        user: signed.body.owner_user,
                        previous_root: PublicKey(old_public_key),
                        new_root: PublicKey(new_public_key),
                        effective_at,
                    },
                )?)
            }
            CreatorDescriptorState::Conflict { .. } => return Err(EnclaveError::CreatorDescriptorConflict),
            CreatorDescriptorState::None | CreatorDescriptorState::CreatorSelectionRequired => None,
        };
        let phase = MechanismPhase::Rotating {
            old_public_key,
            new_public_key,
            new_ids: replacements.clone(),
            old_ids: old_ids.clone(),
            root_rotated_proof,
        };
        self.keyring
            .write_mechanism_state(&MechanismState { phase, mechanisms: old })?;
        let result = (|| {
            for (id, blob) in &blobs {
                self.keyring.write_wrapped_seed(*id, blob)?;
            }
            self.keyring
                .stage_credentials(&old_seed, old_public_key, &seed, new_public_key)?;
            let anchor = self
                .keyring
                .certificate_anchor()?
                .ok_or(EnclaveError::CertificateAnchorMissing)?;
            if anchor.public_key.0 != old_public_key {
                return Err(EnclaveError::CertificateAnchorMismatch);
            }
            self.keyring
                .stage_rotated_certificates(&old_key, &root.signing_key)?;
            let metadata = RootMetadata {
                version: ROOT_STATE_VERSION,
                holder: RootHolder::WrappedLocked,
                public_key: new_public_key,
            };
            self.keyring.write(
                ROOT_STATE_USER,
                &serde_json::to_vec(&metadata).map_err(EnclaveError::MetadataEncode)?,
            )?;
            self.keyring.promote_rotated_certificates(new_public_key)?;
            self.keyring.write_mechanism_state(&MechanismState {
                phase: MechanismPhase::Retiring {
                    old_ids: old_ids.clone(),
                },
                mechanisms: replacements.clone(),
            })?;
            self.finish_rotation(&old_ids, &replacements)
        })();
        if let Err(error) = result {
            self.state = RootState::Rootless;
            return Err(error);
        }
        self.state = RootState::Unlocked(root);
        Ok(RootStatus::Unlocked {
            public_key: new_public_key,
        })
    }

    fn finish_rotation(&self, old_ids: &[Uuid], mechanisms: &[RootMechanism]) -> Result<(), EnclaveError> {
        self.validate_non_last_recovery(mechanisms)?;
        let metadata = self.read_metadata()?.ok_or_else(pending_refusal)?;
        self.keyring
            .retain_credential_generation(metadata.public_key)?;
        for id in old_ids {
            self.keyring.delete_wrapped_seed(*id)?;
        }
        self.keyring.delete_pending_certificates()?;
        self.keyring.write_mechanisms(mechanisms)
    }

    /// Resolves a rotation without generating or requiring any secret key.
    fn reconcile_rotation(&self) -> Result<(), EnclaveError> {
        let state = self.keyring.read_mechanism_state()?;
        match state.phase {
            MechanismPhase::Rotating {
                old_public_key,
                new_public_key,
                new_ids,
                old_ids,
                ..
            } => {
                let metadata = self.read_metadata()?.ok_or_else(pending_refusal)?;
                if metadata.holder != RootHolder::WrappedLocked {
                    return Err(pending_refusal());
                }
                if metadata.public_key == old_public_key {
                    self.validate_non_last_recovery(&state.mechanisms)?;
                    self.keyring
                        .retain_credential_generation(metadata.public_key)?;
                    let anchor = self
                        .keyring
                        .certificate_anchor()?
                        .ok_or(EnclaveError::CertificateAnchorMissing)?;
                    if anchor.public_key.0 != old_public_key {
                        return Err(EnclaveError::CertificateAnchorMismatch);
                    }
                    for item in &new_ids {
                        self.keyring.delete_wrapped_seed(item.id)?;
                    }
                    self.keyring.delete_pending_certificates()?;
                    self.keyring.write_mechanisms(&state.mechanisms)
                } else if metadata.public_key == new_public_key {
                    self.validate_non_last_recovery(&new_ids)?;
                    self.keyring.promote_rotated_certificates(new_public_key)?;
                    self.keyring.write_mechanism_state(&MechanismState {
                        phase: MechanismPhase::Retiring {
                            old_ids: old_ids.clone(),
                        },
                        mechanisms: new_ids.clone(),
                    })?;
                    self.finish_rotation(&old_ids, &new_ids)
                } else {
                    Err(EnclaveError::RootInconsistent {
                        reason: RootInconsistency::PublicKeyMismatch,
                    })
                }
            }
            MechanismPhase::Retiring { old_ids } => self.finish_rotation(&old_ids, &state.mechanisms),
            _ => Ok(()),
        }
    }

    /// Adds a passphrase mechanism. A durable Migrating phase is resumed first; otherwise a plaintext root
    /// is wrapped and an unlocked wrapped root gains one appended mechanism. Never mints a root.
    async fn add_password_mechanism(
        &mut self,
        label: String,
        passphrase: &SecretString,
    ) -> Result<(RootStatus, RootMechanism), EnclaveError> {
        let label = label.trim().to_owned();
        if label.is_empty() {
            return Err(EnclaveError::MechanismLabelEmpty);
        }
        if passphrase.0.is_empty() {
            return Err(EnclaveError::PassphraseEmpty);
        }
        if let MechanismPhase::Migrating { mechanism_id } = self.keyring.read_mechanism_state()?.phase {
            return self
                .resume_migration(mechanism_id, passphrase.0.as_bytes(), RootMechanismKind::Password)
                .await;
        }
        match self.read_root()? {
            None => Err(EnclaveError::RootNotFound),
            Some(DurableRoot::Plaintext(root)) => self.migrate_plaintext(root, label, passphrase).await,
            Some(DurableRoot::Wrapped { public_key }) => self.append_mechanism(public_key, label, passphrase).await,
        }
    }

    /// Enrolls a device, or resumes the already recorded FIDO migration without making another credential.
    async fn add_fido_mechanism(
        &mut self,
        label: String,
        pin: Option<&SecretString>,
    ) -> Result<(RootStatus, RootMechanism), EnclaveError> {
        let label = label.trim().to_owned();
        if label.is_empty() {
            return Err(EnclaveError::MechanismLabelEmpty);
        }
        let pending = self.keyring.read_mechanism_state()?;
        if let MechanismPhase::Migrating { mechanism_id } = pending.phase {
            let mechanism = pending
                .mechanisms
                .iter()
                .find(|item| item.id == mechanism_id)
                .ok_or(EnclaveError::MechanismNotFound)?;
            if mechanism.kind != RootMechanismKind::Fido2 {
                return Err(EnclaveError::MechanismKindMismatch);
            }
            let blob = self.keyring.read_wrapped_seed(mechanism_id)?;
            let metadata = blob.fido.ok_or_else(pending_refusal)?;
            let output = fido::unlock(metadata, pin.map(SecretString::to_zeroizing))
                .await
                .map_err(EnclaveError::from)?;
            return self
                .resume_migration(mechanism_id, output.as_slice(), RootMechanismKind::Fido2)
                .await;
        }
        match self.read_root()? {
            None => return Err(EnclaveError::RootNotFound),
            Some(DurableRoot::Wrapped { public_key }) => match &self.state {
                RootState::Unlocked(root) if root.public_key() == public_key => {}
                _ => return Err(EnclaveError::RootNotUnlocked),
            },
            Some(DurableRoot::Plaintext(_)) => {}
        }
        let enrollment = fido::enroll(fido::RP_ID.to_owned(), pin.map(SecretString::to_zeroizing))
            .await
            .map_err(EnclaveError::from)?;
        self.persist_fido_enrollment(label, enrollment).await
    }

    /// Persists the wrap before its index, so every durable FIDO migration has its credential metadata.
    async fn persist_fido_enrollment(
        &mut self,
        label: String,
        enrollment: Enrollment,
    ) -> Result<(RootStatus, RootMechanism), EnclaveError> {
        let (root, migrating) = match self.read_root()? {
            None => return Err(EnclaveError::RootNotFound),
            Some(DurableRoot::Plaintext(root)) => (root, true),
            Some(DurableRoot::Wrapped { public_key }) => match &self.state {
                RootState::Unlocked(root) if root.public_key() == public_key => (loaded_from_seed(&root.seed()), false),
                _ => return Err(EnclaveError::RootNotUnlocked),
            },
        };
        let public_key = root.public_key();
        let original = self.keyring.read_mechanisms()?;
        let mut blob = encrypt_secret(root.seed(), enrollment.output.as_slice()).await?;
        blob.fido = Some(enrollment.metadata);
        let mechanism = RootMechanism {
            id: Uuid::new_v4(),
            label,
            created_at: now_seconds()?,
            kind: RootMechanismKind::Fido2,
        };
        if let Err(error) = self.keyring.write_wrapped_seed(mechanism.id, &blob) {
            return Err(compensated(error, || self.keyring.delete_wrapped_seed(mechanism.id)));
        }
        let mut mechanisms = original.clone();
        mechanisms.push(mechanism.clone());
        let state = MechanismState {
            phase: if migrating {
                MechanismPhase::Migrating {
                    mechanism_id: mechanism.id,
                }
            } else {
                MechanismPhase::Stable
            },
            mechanisms,
        };
        if let Err(error) = self.keyring.write_mechanism_state(&state) {
            return Err(compensated(error, || {
                self.restore_index(&original)
                    .and_then(|()| self.keyring.delete_wrapped_seed(mechanism.id))
            }));
        }
        if migrating && let Err(error) = self.complete_pending(&state.mechanisms, None, mechanism.id, public_key) {
            self.state = RootState::Rootless;
            return Err(error);
        }
        self.state = RootState::Unlocked(root);
        Ok((RootStatus::Unlocked { public_key }, mechanism))
    }

    async fn unlock_fido_blob(
        &mut self,
        public_key: [u8; 32],
        blob: EncryptedKeyBlob,
        output: Zeroizing<[u8; 32]>,
    ) -> Result<RootStatus, EnclaveError> {
        let seed = decrypt_secret(blob, output.as_slice())
            .await
            .map_err(|error| fido_decrypt_error(error, RootMechanismKind::Fido2))?;
        let root = loaded_from_seed(&seed);
        if root.public_key() != public_key {
            return Err(EnclaveError::RootInconsistent {
                reason: RootInconsistency::PublicKeyMismatch,
            });
        }
        self.state = RootState::Unlocked(root);
        Ok(RootStatus::Unlocked { public_key })
    }

    /// Wraps the already-unlocked seed under another passphrase and appends it to the stable index.
    /// The new blob is written before the index is appended; a failed append restores the original index
    /// before the new blob is removed.
    async fn append_mechanism(
        &mut self,
        public_key: [u8; 32],
        label: String,
        passphrase: &SecretString,
    ) -> Result<(RootStatus, RootMechanism), EnclaveError> {
        let seed = match &self.state {
            RootState::Unlocked(root) if root.public_key() == public_key => root.seed(),
            _ => return Err(EnclaveError::RootNotUnlocked),
        };

        let original = self.keyring.read_mechanisms()?;
        let blob = encrypt_seed(seed, passphrase).await?;
        let mechanism = RootMechanism {
            id: Uuid::new_v4(),
            label,
            created_at: now_seconds()?,
            kind: RootMechanismKind::Password,
        };
        if let Err(error) = self.keyring.write_wrapped_seed(mechanism.id, &blob) {
            return Err(compensated(error, || self.keyring.delete_wrapped_seed(mechanism.id)));
        }

        let mut appended = original.clone();
        appended.push(mechanism.clone());
        if let Err(error) = self.keyring.write_mechanisms(&appended) {
            let undo = || {
                self.restore_index(&original)
                    .and_then(|()| self.keyring.delete_wrapped_seed(mechanism.id))
            };
            return Err(compensated(error, undo));
        }
        Ok((RootStatus::Unlocked { public_key }, mechanism))
    }

    /// Wraps a plaintext seed under a passphrase and retires the plaintext entry. The Migrating phase is
    /// recorded before any wrapped data; a failure after that point keeps a resumable pending index.
    async fn migrate_plaintext(
        &mut self,
        root: LoadedRoot,
        label: String,
        passphrase: &SecretString,
    ) -> Result<(RootStatus, RootMechanism), EnclaveError> {
        let mechanism = RootMechanism {
            id: Uuid::new_v4(),
            label,
            created_at: now_seconds()?,
            kind: RootMechanismKind::Password,
        };
        let blob = encrypt_seed(root.seed(), passphrase).await?;
        let pending = MechanismState {
            phase: MechanismPhase::Migrating {
                mechanism_id: mechanism.id,
            },
            mechanisms: vec![mechanism.clone()],
        };
        if let Err(error) = self.keyring.write_mechanism_state(&pending) {
            return Err(compensated(error, || {
                self.keyring
                    .write_mechanism_state(&MechanismState::default())
            }));
        }

        let public_key = root.public_key();
        if let Err(error) = self.complete_pending(&pending.mechanisms, Some(&blob), mechanism.id, public_key) {
            self.state = RootState::Rootless;
            return Err(error);
        }
        self.state = RootState::Unlocked(root);
        Ok((RootStatus::Unlocked { public_key }, mechanism))
    }

    /// Finishes a durable Migrating phase under the supplied passphrase. A stored blob is opened and is
    /// authoritative; without one, the remaining plaintext seed is wrapped. Nothing is written until the
    /// passphrase verifies, and a failure after that keeps the pending index.
    async fn resume_migration(
        &mut self,
        mechanism_id: Uuid,
        secret: &[u8],
        kind: RootMechanismKind,
    ) -> Result<(RootStatus, RootMechanism), EnclaveError> {
        let pending = self.keyring.read_mechanism_state()?;
        let mechanism = pending
            .mechanisms
            .iter()
            .find(|mechanism| mechanism.id == mechanism_id)
            .ok_or(EnclaveError::MechanismNotFound)?;
        if mechanism.kind != kind {
            return Err(EnclaveError::MechanismKindMismatch);
        }
        let metadata = self.read_metadata()?;
        let seed = self.keyring.read(ROOT_SEED_USER)?;
        let (root, blob) = match self.keyring.read_wrapped_seed_if_present(mechanism_id)? {
            Some(stored) => {
                let seed = decrypt_secret(stored, secret)
                    .await
                    .map_err(|error| fido_decrypt_error(error, kind))?;
                (loaded_from_seed(&seed), None)
            }
            None => {
                if kind == RootMechanismKind::Fido2 {
                    return Err(pending_refusal());
                }
                let Some(seed) = &seed else {
                    return Err(pending_refusal());
                };
                let metadata = metadata.as_ref().ok_or(EnclaveError::RootInconsistent {
                    reason: RootInconsistency::SeedWithoutMetadata,
                })?;
                if metadata.holder != RootHolder::Plaintext {
                    return Err(EnclaveError::RootInconsistent {
                        reason: RootInconsistency::UnexpectedPlaintextSeed,
                    });
                }
                let root = load_plaintext(metadata, seed)?;
                let blob = encrypt_secret(root.seed(), secret).await?;
                (root, Some(blob))
            }
        };

        if let Some(seed) = &seed {
            let metadata = metadata.as_ref().ok_or(EnclaveError::RootInconsistent {
                reason: RootInconsistency::SeedWithoutMetadata,
            })?;
            load_plaintext(metadata, seed)?;
        }
        let public_key = root.public_key();
        if metadata
            .as_ref()
            .is_some_and(|metadata| metadata.public_key != public_key)
        {
            return Err(EnclaveError::RootInconsistent {
                reason: RootInconsistency::PublicKeyMismatch,
            });
        }

        if let Err(error) = self.complete_pending(&pending.mechanisms, blob.as_ref(), mechanism_id, public_key) {
            self.state = RootState::Rootless;
            return Err(error);
        }
        let mechanism = pending
            .mechanisms
            .iter()
            .find(|mechanism| mechanism.id == mechanism_id)
            .cloned()
            .ok_or(EnclaveError::MechanismNotFound)?;
        self.state = RootState::Unlocked(root);
        Ok((RootStatus::Unlocked { public_key }, mechanism))
    }

    /// Records the Migrating phase, writes the blob, then finishes. A failure before the blob is durable
    /// restores the empty index; a later failure keeps the pending index so a retry can resume.
    fn persist_wrapped_root(
        &self,
        mechanism: &RootMechanism,
        blob: &EncryptedKeyBlob,
        public_key: [u8; 32],
    ) -> Result<(), EnclaveError> {
        let pending = MechanismState {
            phase: MechanismPhase::Migrating {
                mechanism_id: mechanism.id,
            },
            mechanisms: vec![mechanism.clone()],
        };
        if let Err(error) = self.keyring.write_mechanism_state(&pending) {
            return Err(compensated(error, || {
                self.keyring
                    .write_mechanism_state(&MechanismState::default())
            }));
        }
        if let Err(error) = self.keyring.write_wrapped_seed(mechanism.id, blob) {
            let undo = || {
                self.keyring
                    .delete_wrapped_seed(mechanism.id)
                    .and_then(|()| {
                        self.keyring
                            .write_mechanism_state(&MechanismState::default())
                    })
            };
            return Err(compensated(error, undo));
        }
        self.complete_pending(&pending.mechanisms, None, mechanism.id, public_key)
    }

    /// Runs the steps after a durable Migrating phase: blob (when given), metadata, plaintext seed removal,
    /// then the stable index. Each step is safe to repeat, so a retry resumes wherever a failure stopped.
    fn complete_pending(
        &self,
        mechanisms: &[RootMechanism],
        blob: Option<&EncryptedKeyBlob>,
        mechanism_id: Uuid,
        public_key: [u8; 32],
    ) -> Result<(), EnclaveError> {
        if let Some(blob) = blob {
            self.keyring.write_wrapped_seed(mechanism_id, blob)?;
        }
        self.finish_wrapped(mechanisms, public_key)
    }

    /// Writes wrapped metadata, removes any plaintext seed, then publishes the stable index.
    fn finish_wrapped(&self, mechanisms: &[RootMechanism], public_key: [u8; 32]) -> Result<(), EnclaveError> {
        let metadata = RootMetadata {
            version: ROOT_STATE_VERSION,
            holder: RootHolder::WrappedLocked,
            public_key,
        };
        let bytes = serde_json::to_vec(&metadata).map_err(EnclaveError::MetadataEncode)?;
        self.keyring.write(ROOT_STATE_USER, &bytes)?;
        self.keyring.delete(ROOT_SEED_USER).map(|_| ())?;
        self.keyring.write_mechanism_state(&MechanismState {
            phase: MechanismPhase::Stable,
            mechanisms: mechanisms.to_vec(),
        })
    }

    /// Reads whether any remote machine is admitted. A failed read refuses; it is never treated as no peers.
    async fn has_admitted_peers(&self) -> Result<bool, EnclaveError> {
        let output = dispatch_read_machine_status(&self.bus_context, ReadMachineStatusInput {})
            .await
            .map_err(|_| EnclaveError::PeerStatusUnavailable)?;
        Ok(!output.status.peers.admitted_remote_machines.is_empty())
    }

    /// Removes one mechanism from an unlocked wrapped root. Removing the last one requires no admitted peer and
    /// turns the same seed back into the plaintext root. The Removing phase is persisted before any deletion.
    async fn remove_mechanism(&mut self, mechanism_id: Uuid) -> Result<RootStatus, EnclaveError> {
        let public_key = match self.read_root()? {
            None => return Err(EnclaveError::RootNotFound),
            Some(DurableRoot::Plaintext(_)) => return Err(EnclaveError::MechanismNotFound),
            Some(DurableRoot::Wrapped { public_key }) => public_key,
        };
        let seed = match &self.state {
            RootState::Unlocked(root) if root.public_key() == public_key => root.seed(),
            _ => return Err(EnclaveError::RootNotUnlocked),
        };
        let list = self.keyring.read_mechanisms()?;
        if !list.iter().any(|mechanism| mechanism.id == mechanism_id) {
            return Err(EnclaveError::MechanismNotFound);
        }
        let is_last = list.len() == 1;
        if is_last && self.has_admitted_peers().await? {
            return Err(EnclaveError::LastMechanismHasPeers);
        }

        self.keyring.write_mechanism_state(&MechanismState {
            phase: MechanismPhase::Removing { mechanism_id },
            mechanisms: list.clone(),
        })?;
        let outcome = if is_last {
            self.remove_last(mechanism_id, &seed, public_key)
        } else {
            self.remove_one(mechanism_id, &list, public_key)
        };
        match outcome {
            Ok(status) => {
                if is_last {
                    self.state = RootState::Plaintext(loaded_from_seed(&seed));
                }
                Ok(status)
            }
            Err(error) => {
                self.state = RootState::Rootless;
                Err(error)
            }
        }
    }

    /// Deletes the target blob, then publishes the stable list without it. Other wraps stay untouched.
    fn remove_one(
        &self,
        mechanism_id: Uuid,
        list: &[RootMechanism],
        public_key: [u8; 32],
    ) -> Result<RootStatus, EnclaveError> {
        self.keyring.delete_wrapped_seed(mechanism_id)?;
        let remaining: Vec<RootMechanism> = list
            .iter()
            .filter(|mechanism| mechanism.id != mechanism_id)
            .cloned()
            .collect();
        self.keyring.write_mechanism_state(&MechanismState {
            phase: MechanismPhase::Stable,
            mechanisms: remaining,
        })?;
        Ok(RootStatus::Unlocked { public_key })
    }

    /// Writes the plaintext seed first, so the sole wrap is never deleted before a plaintext copy exists.
    fn remove_last(
        &self,
        mechanism_id: Uuid,
        seed: &Zeroizing<[u8; ROOT_SEED_LEN]>,
        public_key: [u8; 32],
    ) -> Result<RootStatus, EnclaveError> {
        self.keyring.write(ROOT_SEED_USER, seed.as_slice())?;
        self.finish_last_removal(mechanism_id, public_key)?;
        Ok(RootStatus::Plaintext { public_key })
    }

    /// Writes plaintext metadata, deletes the last wrap, then publishes the empty stable index.
    /// Each step is safe to repeat once the plaintext seed is durable.
    fn finish_last_removal(&self, mechanism_id: Uuid, public_key: [u8; 32]) -> Result<(), EnclaveError> {
        let metadata = RootMetadata {
            version: ROOT_STATE_VERSION,
            holder: RootHolder::Plaintext,
            public_key,
        };
        let bytes = serde_json::to_vec(&metadata).map_err(EnclaveError::MetadataEncode)?;
        self.keyring.write(ROOT_STATE_USER, &bytes)?;
        self.keyring.delete_wrapped_seed(mechanism_id)?;
        self.keyring
            .write_mechanism_state(&MechanismState::default())
    }

    /// Checks the wrapped metadata and every surviving blob before a non-last recovery deletes anything.
    /// Refusals are typed and leave the target blob and index untouched.
    fn validate_non_last_recovery(&self, remaining: &[RootMechanism]) -> Result<(), EnclaveError> {
        let metadata = self
            .read_metadata()?
            .ok_or(EnclaveError::RootInconsistent {
                reason: RootInconsistency::MechanismWithoutMetadata,
            })?;
        match metadata.holder {
            RootHolder::WrappedLocked => {}
            RootHolder::Plaintext => {
                return Err(EnclaveError::RootInconsistent {
                    reason: RootInconsistency::MechanismWithPlaintextRoot,
                });
            }
            RootHolder::WrappedUnlocked => return Err(EnclaveError::RootHolderUnsupported),
        }
        if self.keyring.read(ROOT_SEED_USER)?.is_some() {
            return Err(EnclaveError::RootInconsistent {
                reason: RootInconsistency::UnexpectedPlaintextSeed,
            });
        }
        self.validate_wrapped_blobs(remaining)
    }

    /// Finishes or rolls back a persisted Removing intent during load. Never mints a root.
    /// Non-last intent is validated, then finished; last intent with no plaintext seed rolls back;
    /// with a plaintext seed it finishes.
    fn reconcile_removal(&self) -> Result<(), EnclaveError> {
        let state = self.keyring.read_mechanism_state()?;
        let MechanismPhase::Removing { mechanism_id } = state.phase else {
            return Ok(());
        };
        if state.mechanisms.len() > 1 {
            let remaining: Vec<RootMechanism> = state
                .mechanisms
                .into_iter()
                .filter(|mechanism| mechanism.id != mechanism_id)
                .collect();
            self.validate_non_last_recovery(&remaining)?;
            self.keyring.delete_wrapped_seed(mechanism_id)?;
            return self.keyring.write_mechanism_state(&MechanismState {
                phase: MechanismPhase::Stable,
                mechanisms: remaining,
            });
        }
        let Some(seed) = self.keyring.read(ROOT_SEED_USER)? else {
            // No destructive step ran for the last mechanism, so the intent is rolled back.
            return self.keyring.write_mechanism_state(&MechanismState {
                phase: MechanismPhase::Stable,
                mechanisms: state.mechanisms,
            });
        };
        let metadata = self
            .read_metadata()?
            .ok_or(EnclaveError::RootInconsistent {
                reason: RootInconsistency::SeedWithoutMetadata,
            })?;
        let root = load_plaintext(&metadata, &seed)?;
        self.finish_last_removal(mechanism_id, root.public_key())
    }

    /// Leaves the index equal to `original`. A read-back that already matches needs no write.
    fn restore_index(&self, original: &[RootMechanism]) -> Result<(), EnclaveError> {
        let state = self.keyring.read_mechanism_state()?;
        if state.phase == MechanismPhase::Stable && state.mechanisms == original {
            return Ok(());
        }
        self.keyring.write_mechanisms(original)
    }
}

/// Refusal for any durable transition that is not yet complete. The root is not reported as absent.
fn pending_refusal() -> EnclaveError {
    EnclaveError::RootInconsistent {
        reason: RootInconsistency::MechanismTransitionPending,
    }
}

/// Runs an undo for a write that just failed; a failed undo is reported in place of the original error.
fn compensated(error: EnclaveError, undo: impl FnOnce() -> Result<(), EnclaveError>) -> EnclaveError {
    match undo() {
        Ok(()) => error,
        Err(_) => {
            tracing::error!("Wrapped root compensation failed after a write failure");
            EnclaveError::CreateCompensationFailed
        }
    }
}

/// Wraps the seed under the passphrase on a blocking thread, keeping CPU-heavy key derivation off the runtime.
async fn encrypt_seed(
    seed: Zeroizing<[u8; ROOT_SEED_LEN]>,
    passphrase: &SecretString,
) -> Result<EncryptedKeyBlob, EnclaveError> {
    let passphrase = passphrase.to_zeroizing();
    let blob = tokio::task::spawn_blocking(move || encrypt_root_seed(&seed, passphrase.as_bytes()))
        .await
        .map_err(|_| EnclaveError::KeyWrapFailed)?;
    blob.map_err(EnclaveError::from)
}

/// Opens a wrapped seed under the passphrase on a blocking thread.
async fn decrypt_seed(
    blob: EncryptedKeyBlob,
    passphrase: &SecretString,
) -> Result<Zeroizing<[u8; ROOT_SEED_LEN]>, EnclaveError> {
    let passphrase = passphrase.to_zeroizing();
    let seed = tokio::task::spawn_blocking(move || decrypt_root_seed(&blob, passphrase.as_bytes()))
        .await
        .map_err(|_| EnclaveError::KeyWrapFailed)?;
    seed.map_err(EnclaveError::from)
}

/// Runs the same wrapping construction on raw FIDO output or passphrase bytes.
async fn encrypt_secret(seed: Zeroizing<[u8; ROOT_SEED_LEN]>, secret: &[u8]) -> Result<EncryptedKeyBlob, EnclaveError> {
    let secret = Zeroizing::new(secret.to_vec());
    tokio::task::spawn_blocking(move || encrypt_root_seed(&seed, &secret))
        .await
        .map_err(|_| EnclaveError::KeyWrapFailed)?
        .map_err(EnclaveError::from)
}

async fn decrypt_secret(blob: EncryptedKeyBlob, secret: &[u8]) -> Result<Zeroizing<[u8; ROOT_SEED_LEN]>, EnclaveError> {
    let secret = Zeroizing::new(secret.to_vec());
    tokio::task::spawn_blocking(move || decrypt_root_seed(&blob, &secret))
        .await
        .map_err(|_| EnclaveError::KeyWrapFailed)?
        .map_err(EnclaveError::from)
}

fn fido_decrypt_error(error: EnclaveError, kind: RootMechanismKind) -> EnclaveError {
    if kind == RootMechanismKind::Fido2 && matches!(error, EnclaveError::WrongPassphrase) {
        EnclaveError::FidoUnlockFailed
    } else {
        error
    }
}

impl From<FidoError> for EnclaveError {
    fn from(error: FidoError) -> Self {
        match error {
            FidoError::DeviceUnavailable => Self::FidoDeviceUnavailable,
            FidoError::HmacSecretUnsupported => Self::FidoUnsupported,
            FidoError::CapabilityCheck => Self::FidoCapabilityCheck,
            FidoError::CredentialCreate => Self::FidoCredentialCreate,
            FidoError::AttestationInvalid => Self::FidoCredentialInvalid,
            FidoError::Assertion => Self::FidoAssertion,
            FidoError::OutputMissing => Self::FidoOutputMissing,
            FidoError::OutputEchoedSalt => Self::FidoOutputEchoedSalt,
            FidoError::Entropy => Self::EntropyUnavailable,
            FidoError::BlockingTask(_) => Self::FidoBlockingTask,
        }
    }
}

fn mint_seed() -> Result<Zeroizing<[u8; ROOT_SEED_LEN]>, EnclaveError> {
    let mut seed = Zeroizing::new([0u8; ROOT_SEED_LEN]);
    getrandom::fill(seed.as_mut_slice()).map_err(|_| EnclaveError::EntropyUnavailable)?;
    Ok(seed)
}

fn loaded_from_seed(seed: &[u8; ROOT_SEED_LEN]) -> LoadedRoot {
    LoadedRoot {
        signing_key: SigningKey::from_bytes(seed),
    }
}

fn new_mechanism() -> Result<RootMechanism, EnclaveError> {
    Ok(RootMechanism {
        id: Uuid::new_v4(),
        label: DEFAULT_PASSPHRASE_MECHANISM.to_owned(),
        created_at: now_seconds()?,
        kind: RootMechanismKind::Password,
    })
}

fn now_seconds() -> Result<i64, EnclaveError> {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| EnclaveError::ClockUnavailable)?
        .as_secs();
    i64::try_from(seconds).map_err(|_| EnclaveError::ClockUnavailable)
}

fn root_state_broadcast(response: &EnclaveResponse) -> Option<RootStatus> {
    match response {
        EnclaveResponse::RootLoaded { status }
        | EnclaveResponse::RootCreated { status }
        | EnclaveResponse::RootUnlocked { status }
        | EnclaveResponse::RootLocked { status }
        | EnclaveResponse::MechanismAdded { status, .. }
        | EnclaveResponse::MechanismRemoved { status }
        | EnclaveResponse::RootRotated { status } => Some(*status),
        _ => None,
    }
}

/// Rejects unknown versions and holders this build does not implement.
fn decode_metadata(bytes: &[u8]) -> Result<RootMetadata, EnclaveError> {
    let metadata: RootMetadata = serde_json::from_slice(bytes).map_err(EnclaveError::MetadataDecode)?;
    if metadata.version != ROOT_STATE_VERSION {
        return Err(EnclaveError::RootInconsistent {
            reason: RootInconsistency::UnsupportedVersion,
        });
    }
    if metadata.holder == RootHolder::WrappedUnlocked {
        return Err(EnclaveError::RootHolderUnsupported);
    }
    Ok(metadata)
}

/// Derives the signing key from the stored seed and checks it against the recorded public key.
fn load_plaintext(metadata: &RootMetadata, seed: &[u8]) -> Result<LoadedRoot, EnclaveError> {
    let seed: Zeroizing<[u8; ROOT_SEED_LEN]> =
        Zeroizing::new(
            <[u8; ROOT_SEED_LEN]>::try_from(seed).map_err(|_| EnclaveError::RootInconsistent {
                reason: RootInconsistency::SeedLength,
            })?,
        );
    let root = loaded_from_seed(&seed);
    if root.public_key() != metadata.public_key {
        return Err(EnclaveError::RootInconsistent {
            reason: RootInconsistency::PublicKeyMismatch,
        });
    }
    Ok(root)
}

/// Serves requests in arrival order until the sender side closes.
pub(super) async fn run_actor(mut actor: Actor) {
    while let Some(request) = actor.requests.recv().await {
        actor.handle_request(request).await;
    }
}

#[cfg(test)]
mod tests;
