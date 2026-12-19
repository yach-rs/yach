use aves::auth::messages::{PairPeerInput, ReadPeerGrantsInput, RevokePeerInput, SetPeerRelationshipInput};
use aves::auth::{
    AvesAuthError, MachineIssuerId, NativeProtocol, OperationGrants, PeerGrants, QualifiedOperation, RelationshipKey,
};
use aves::coordination::{EncKey, MachineId, PublicKey, SignedBody};
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use aves::runtime::ServiceReader;
use aves::utils::database::connect_database;

use crate::coordination::{MachineBound, MachineUnbound, SourceProof};
use crate::enclave::certificates::{PairingBill, PairingProfile};
use crate::enclave::{
    EnclaveManagementService, ImportMachineCertificatesInput, ReadCertificateAnchorInput, ReadCertificateHistoryInput,
    ReadMachineBindingInput, ReadRootStateInput, ReadSonyaPublicKeyInput, RootStatus, SignMachineBindingInput,
};
use crate::user::{
    BillNumber, GetUserPublicIdentityInput, GetUserStateInput, dispatch_get_user_public_identity,
    dispatch_get_user_state,
};
use crate::utils::database::open_local_db;
use crate::utils::pair::persist_pairing_bundle;

use super::actor::Actor;
use super::messages::{ConnectionIntent, ProjectBroadcast, ProjectResponse, ReadPairingBundleInput};
use super::types::ProjectError;

pub(super) const READ_PAIRING_INTENT_SQL: &str = include_str!("queries/read_pairing_intent.sql");
const RECORD_PAIRING_INTENT_SQL: &str = include_str!("queries/record_pairing_intent.sql");
const MARK_PAIRING_CANDIDATE_SQL: &str = include_str!("queries/mark_pairing_candidate.sql");
const COMPLETE_PAIRING_GRANT_SQL: &str = include_str!("queries/complete_pairing_grant.sql");
const LIST_PENDING_PAIRING_INTENTS_SQL: &str = include_str!("queries/list_pending_pairing_intents.sql");

impl Actor {
    pub(super) async fn apply_machine_unbinding(
        &self,
        unbinding: SignedBody<MachineUnbound>,
    ) -> Result<ProjectResponse, ProjectError> {
        let identity = dispatch_get_user_public_identity(&self.context, GetUserPublicIdentityInput {})
            .await
            .map_err(|error| ProjectError::UnbindingUser(Box::new(error)))?
            .identity;
        let user = identity.user_id.ok_or(ProjectError::MachineUserMissing)?;
        let enclave = self
            .enclave
            .as_ref()
            .and_then(ServiceReader::get)
            .ok_or(ProjectError::MachineUnbindingFailed)?;
        let machine = unbinding.body.machine;
        enclave
            .import_machine_certificates(ImportMachineCertificatesInput {
                expected_user: user,
                bindings: Vec::new(),
                unbindings: vec![unbinding],
            })
            .await
            .map_err(|error| ProjectError::UnbindingEnclave(Box::new(error)))?;
        let binding = enclave
            .read_machine_binding(ReadMachineBindingInput { machine_id: machine })
            .await
            .map_err(|error| ProjectError::UnbindingEnclave(Box::new(error)))?
            .binding;
        let issuer = binding
            .map(|binding| {
                if binding.body.user != user {
                    return Err(ProjectError::MachineUnbindingFailed);
                }
                iroh::PublicKey::from_bytes(&binding.body.machine_key.0)
                    .map(MachineIssuerId::from)
                    .map_err(ProjectError::UnbindingIssuer)
            })
            .transpose()?;
        super::delegation::mark_machine_removed(&self.config_dir, machine, issuer.as_ref())
            .await
            .map_err(|error| ProjectError::UnbindingJournal(Box::new(error)))?;
        if let Some(issuer) = issuer {
            self.revoke_local_machine(machine, issuer).await?;
        }
        if self.sharing_bootstrap_descriptors.is_some() {
            Actor::reconcile_owner_sharing_grants(
                self.config_dir.clone(),
                self.context.clone(),
                self.auth.as_ref().and_then(ServiceReader::get),
                self.sharing_bootstrap_descriptors.clone(),
                false,
            )
            .await?;
        }
        Ok(ProjectResponse::MachineUnbindingApplied)
    }

    async fn revoke_local_machine(&self, machine: MachineId, issuer: MachineIssuerId) -> Result<(), ProjectError> {
        let auth = self
            .auth
            .as_ref()
            .and_then(ServiceReader::get)
            .ok_or(ProjectError::MachineUnbindingFailed)?;
        auth.revoke_peer(RevokePeerInput { peer: issuer.clone() })
            .await
            .map_err(ProjectError::UnbindingAuth)?;
        super::delegation::revoke_machine_readers(&self.config_dir, &issuer)
            .await
            .map_err(|error| ProjectError::UnbindingJournal(Box::new(error)))?;
        let _ = self
            .broadcasts
            .send(ProjectBroadcast::MachineRemovalCompleted { machine })
            .await;
        Ok(())
    }

    /// Resume only already-confirmed peers; a pending first contact still requires the user's confirmation.
    pub(super) async fn recover_pairing_grants(&self) -> Result<(), ProjectError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(LIST_PENDING_PAIRING_INTENTS_SQL, ())
            .await?;
        let mut pending = Vec::new();
        while let Some(row) = rows.next().await? {
            let id: String = row.get(0)?;
            let value: String = row.get(1)?;
            let peer = id
                .parse::<MachineIssuerId>()
                .map_err(|_| ProjectError::PairingFailed)?;
            let intent = match value.as_str() {
                "same_user" => ConnectionIntent::SameUser,
                "sharing" => ConnectionIntent::Sharing,
                _ => return Err(ProjectError::PairingFailed),
            };
            pending.push((peer, intent));
        }
        drop(rows);
        if pending.is_empty() {
            return Ok(());
        }
        let auth = self
            .auth
            .as_ref()
            .and_then(ServiceReader::get)
            .ok_or(ProjectError::PairingFailed)?;
        for (peer, intent) in pending {
            if auth
                .read_peer_grants(ReadPeerGrantsInput { peer: peer.clone() })
                .await
                .is_ok()
            {
                self.confirm_connection(peer, intent).await?;
            }
        }
        Ok(())
    }
    /// Confirms exactly the peer and relationship selected locally; retries never reconfirm.
    pub(super) async fn confirm_connection(
        &self,
        peer: MachineIssuerId,
        intent: ConnectionIntent,
    ) -> Result<ProjectResponse, ProjectError> {
        let value = match intent {
            ConnectionIntent::SameUser => "same_user",
            ConnectionIntent::Sharing => "sharing",
        };
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let id = peer.to_string();
        connection
            .execute(RECORD_PAIRING_INTENT_SQL, (id.as_str(), value))
            .await?;
        let mut rows = connection
            .query(READ_PAIRING_INTENT_SQL, (id.as_str(),))
            .await?;
        let row = rows.next().await?.ok_or(ProjectError::PairingFailed)?;
        let stored: String = row.get(0)?;
        if stored != value {
            return Err(ProjectError::PairingFailed);
        }
        drop(rows);
        let auth = self
            .auth
            .as_ref()
            .and_then(ServiceReader::get)
            .ok_or(ProjectError::PairingFailed)?;
        match auth
            .read_peer_grants(ReadPeerGrantsInput { peer: peer.clone() })
            .await
        {
            Ok(_) => {}
            Err(AvesAuthError::PeerNotTrusted) => {
                auth.pair_peer(PairPeerInput { peer: peer.clone() })
                    .await
                    .map_err(|_| ProjectError::PairingFailed)?;
            }
            Err(_) => return Err(ProjectError::PairingFailed),
        }
        if intent == ConnectionIntent::SameUser {
            connection
                .execute(MARK_PAIRING_CANDIDATE_SQL, (id.as_str(),))
                .await?;
            auth.set_peer_relationship(SetPeerRelationshipInput {
                peer,
                relationship: RelationshipKey("same_user".to_owned()),
                grants: Some(PeerGrants::full()),
            })
            .await
            .map_err(|_| ProjectError::PairingFailed)?;
        } else if let Some(descriptors) = &self.sharing_bootstrap_descriptors {
            self.apply_sharing_bootstrap(peer, descriptors).await?;
        }
        connection
            .execute(COMPLETE_PAIRING_GRANT_SQL, (id.as_str(), value))
            .await?;
        let _ = self
            .broadcasts
            .send(ProjectBroadcast::MachineTrustConfirmed)
            .await;
        Ok(ProjectResponse::ConnectionConfirmed)
    }

    /// Applies the compiled sharing handshake allowlist, never a remote-supplied list.
    pub(super) async fn apply_sharing_bootstrap(
        &self,
        peer: MachineIssuerId,
        descriptors: &[QualifiedOperation],
    ) -> Result<(), ProjectError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let id = peer.to_string();
        let mut rows = connection
            .query(READ_PAIRING_INTENT_SQL, (id.as_str(),))
            .await?;
        let row = rows.next().await?.ok_or(ProjectError::PairingFailed)?;
        let intent: String = row.get(0)?;
        if intent != "sharing" {
            return Err(ProjectError::PairingFailed);
        }
        let auth = self
            .auth
            .as_ref()
            .and_then(ServiceReader::get)
            .ok_or(ProjectError::PairingFailed)?;
        let grants = PeerGrants {
            protocols: [NativeProtocol::Bus].into_iter().collect(),
            operations: OperationGrants::Only(descriptors.iter().cloned().collect()),
        };
        auth.set_peer_relationship(SetPeerRelationshipInput {
            peer,
            relationship: RelationshipKey("sharing_bootstrap".to_owned()),
            grants: Some(grants),
        })
        .await
        .map_err(|_| ProjectError::PairingFailed)?;
        Ok(())
    }

    pub(super) async fn start_machine_removal(&self, issuer: MachineIssuerId) -> Result<ProjectResponse, ProjectError> {
        let identity = dispatch_get_user_public_identity(&self.context, GetUserPublicIdentityInput {})
            .await
            .map_err(|_| ProjectError::MachineUnbindingFailed)?
            .identity;
        let user = identity.user_id.ok_or(ProjectError::MachineUserMissing)?;
        if !identity
            .machine
            .peers
            .admitted_remote_machines
            .contains(&issuer.to_string())
        {
            return Err(ProjectError::MachineUnbindingFailed);
        }
        let bytes = *issuer.public_key().as_bytes();
        let machine = MachineId(bytes);
        let enclave = self
            .enclave
            .as_ref()
            .and_then(ServiceReader::get)
            .ok_or(ProjectError::MachineUnbindingFailed)?;
        let binding = enclave
            .read_machine_binding(ReadMachineBindingInput { machine_id: machine })
            .await
            .map_err(|_| ProjectError::MachineUnbindingFailed)?
            .binding
            .ok_or(ProjectError::MachineUnbindingFailed)?;
        if binding.body.user != user || binding.body.machine_key.0 != bytes {
            return Err(ProjectError::MachineUnbindingFailed);
        }
        let effective_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| ProjectError::Clock)?
            .as_secs();
        let body = MachineUnbound {
            user,
            machine,
            effective_at,
            compromised_from: None,
        };
        let peers: Vec<String> = identity
            .machine
            .peers
            .admitted_remote_machines
            .into_iter()
            .filter(|peer| peer != &issuer.to_string())
            .collect();
        super::removal::create_intent(&self.config_dir, &body, &peers).await?;
        super::delegation::mark_machine_removed(&self.config_dir, machine, Some(&issuer))
            .await
            .map_err(|error| ProjectError::UnbindingJournal(Box::new(error)))?;
        self.revoke_local_machine(machine, issuer).await?;
        Ok(ProjectResponse::MachineRemovalStarted)
    }

    /// Certifies only an admitted requester and returns the complete public history.
    pub(super) async fn read_pairing_bundle(
        &self,
        requester: MachineIssuerId,
        machine_key: PublicKey,
        encryption_key: PublicKey,
        sonya_key: PublicKey,
    ) -> Result<ProjectResponse, ProjectError> {
        if &machine_key.0 != requester.public_key().as_bytes() || encryption_key != machine_key {
            return Err(ProjectError::PeerIdentityMismatch);
        }
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(READ_PAIRING_INTENT_SQL, (requester.to_string(),))
            .await?;
        let candidate = match rows.next().await? {
            Some(row) => row.get::<String>(0)? == "same_user" && row.get::<i64>(1)? == 1,
            None => false,
        };
        if !candidate {
            return Err(ProjectError::PeerIdentityMismatch);
        }
        let status = dispatch_read_machine_status(&self.context, ReadMachineStatusInput {})
            .await
            .map_err(|_| ProjectError::PairingFailed)?
            .status;
        if !status
            .peers
            .admitted_remote_machines
            .iter()
            .any(|peer| peer.parse::<MachineIssuerId>().ok().as_ref() == Some(&requester))
        {
            return Err(ProjectError::PeerIdentityMismatch);
        }
        let state = dispatch_get_user_state(&self.context, GetUserStateInput {})
            .await
            .map_err(|_| ProjectError::PairingFailed)?
            .state;
        let user_id = state.public_id.ok_or(ProjectError::PairingFailed)?;
        let enclave = self
            .enclave
            .as_ref()
            .and_then(ServiceReader::get)
            .ok_or(ProjectError::PairingFailed)?;
        let anchor = enclave
            .read_certificate_anchor(ReadCertificateAnchorInput {})
            .await
            .map_err(|_| ProjectError::PairingFailed)?;
        enclave
            .sign_machine_binding(SignMachineBindingInput {
                domain: anchor.domain,
                binding: MachineBound {
                    user: user_id,
                    machine: MachineId(machine_key.0),
                    machine_key,
                    sonya_key,
                    enc_key: EncKey(encryption_key.0),
                    enc_epoch: 0,
                },
            })
            .await
            .map_err(|_| ProjectError::PairingFailed)?;
        let mut bundle = enclave
            .read_certificate_history(ReadCertificateHistoryInput { user_id })
            .await
            .map_err(|_| ProjectError::PairingFailed)?
            .bundle;
        if let Some(binding) = bundle
            .bindings
            .iter()
            .find(|binding| binding.body.machine == MachineId(machine_key.0))
        {
            super::actor::submit_member_authority_proofs(
                &self.config_dir,
                &self.context,
                self.machine_signing.clone(),
                anchor.domain,
                user_id,
                vec![SourceProof::MachineBound(binding.clone())],
            )
            .await?;
        }
        bundle.profile = PairingProfile {
            display_name: state.display_name,
            avatar_letter: state.avatar_letter,
            sonya_project_id: state.sonya_project_id,
            approval_evidence: Some(
                state
                    .bills
                    .iter()
                    .any(|bill| bill.number == BillNumber::Bill02Approval),
            ),
            bills: state
                .bills
                .into_iter()
                .map(|bill| PairingBill {
                    number: bill.number,
                    reason: bill.reason,
                    earned_at: bill.earned_at,
                })
                .collect(),
        };
        Ok(ProjectResponse::PairingBundleRead { bundle })
    }

    /// Fetches and verifies the confirmed peer's history before publishing the restart handoff.
    pub(super) async fn stage_pairing_adoption(
        &self,
        source_machine: MachineIssuerId,
    ) -> Result<ProjectResponse, ProjectError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(READ_PAIRING_INTENT_SQL, (source_machine.to_string(),))
            .await?;
        let allowed = match rows.next().await? {
            Some(row) => {
                row.get::<String>(0)? == "same_user" && row.get::<i64>(1)? == 1 && row.get::<String>(2)? == "complete"
            }
            None => false,
        };
        if !allowed {
            return Err(ProjectError::PeerIdentityMismatch);
        }
        let status = dispatch_read_machine_status(&self.context, ReadMachineStatusInput {})
            .await
            .map_err(|_| ProjectError::PairingFailed)?
            .status;
        let requester = status.transport_identity;
        let key = gix::ObjectId::from_hex(requester.to_string().as_bytes()).map_err(|_| ProjectError::PairingFailed)?;
        let machine_key = PublicKey(
            key.as_bytes()
                .try_into()
                .map_err(|_| ProjectError::PairingFailed)?,
        );
        let enclave = self
            .enclave
            .as_ref()
            .and_then(ServiceReader::get)
            .ok_or(ProjectError::PairingFailed)?;
        let sonya_key = enclave
            .read_sonya_public_key(ReadSonyaPublicKeyInput {})
            .await
            .map_err(|_| ProjectError::PairingFailed)?
            .public_key;
        let peer = self
            .delegation_peer
            .as_ref()
            .ok_or(ProjectError::PairingFailed)?;
        let bundle = peer
            .read_pairing_bundle(
                source_machine.clone(),
                ReadPairingBundleInput {
                    requester,
                    machine_key,
                    encryption_key: machine_key,
                    sonya_key,
                },
            )
            .await
            .map_err(|error| ProjectError::PairingBundleUnavailable(Box::new(error)))?
            .bundle;
        if !bundle.bindings.iter().any(|binding| {
            binding.body.user == bundle.user_id
                && binding.body.machine == MachineId(machine_key.0)
                && binding.body.machine_key == machine_key
                && binding.body.enc_key == EncKey(machine_key.0)
                && binding.body.sonya_key == sonya_key
        }) {
            return Err(ProjectError::PairingFailed);
        }
        persist_pairing_bundle(&self.config_dir, source_machine, &bundle).map_err(|_| ProjectError::PairingFailed)?;
        Ok(ProjectResponse::PairingAdoptionStaged)
    }

    /// Reads root custody state through the late-bound enclave service; absence or failure is unknown, never Rootless.
    pub(super) async fn read_root_status(
        enclave: Option<ServiceReader<dyn EnclaveManagementService>>,
    ) -> Option<RootStatus> {
        let service = enclave.as_ref().and_then(ServiceReader::get)?;
        service
            .read_root_state(ReadRootStateInput {})
            .await
            .ok()
            .map(|output| output.status)
    }
}
