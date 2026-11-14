use aves::auth::MachineIssuerId;
use aves::coordination::{EncKey, MachineBound, MachineId, MachineUnbound, PublicKey};
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use aves::runtime::ServiceReader;

use crate::application_runtime::adoption::persist_pairing_bundle;
use crate::enclave::certificates::{PairingBill, PairingProfile};
use crate::enclave::{
    EnclaveManagementService, ReadCertificateAnchorInput, ReadCertificateHistoryInput, ReadMachineBindingInput,
    ReadRootStateInput, ReadSonyaPublicKeyInput, RootStatus, SignMachineBindingInput,
};
use crate::user::{
    GetUserPublicIdentityInput, GetUserStateInput, dispatch_get_user_public_identity, dispatch_get_user_state,
};

use super::actor::Actor;
use super::messages::{ProjectResponse, ReadPairingBundleInput};
use super::types::ProjectError;

impl Actor {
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
        let key =
            gix::ObjectId::from_hex(issuer.to_string().as_bytes()).map_err(|_| ProjectError::MachineUnbindingFailed)?;
        let bytes: [u8; 32] = key
            .as_bytes()
            .try_into()
            .map_err(|_| ProjectError::MachineUnbindingFailed)?;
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
        let issuer = machine_key
            .to_string()
            .parse::<MachineIssuerId>()
            .map_err(|_| ProjectError::PeerIdentityMismatch)?;
        if issuer != requester || encryption_key != machine_key {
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
        bundle.profile = PairingProfile {
            display_name: state.display_name,
            avatar_letter: state.avatar_letter,
            sonya_project_id: state.sonya_project_id,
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
            .map_err(|_| ProjectError::PairingFailed)?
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
