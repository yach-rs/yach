//! Enclave root custody. OS-keyring storage behind the enclave bus domain.

use std::path::Path;

use crate::app::ProfileRoots;

mod actor;
pub mod certificates;
mod cryptography;
mod domain;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod fido;
mod handle;
mod keystore;
mod messages;
mod types;

pub use domain::{EnclaveDomain, EnclaveManagementService, EnclaveRootSigningService};
pub use messages::{
    AcceptRotationInput, AddFidoMechanismInput, AddPasswordMechanismInput, CreateRootInput, EnclaveBroadcast,
    ImportMachineCertificatesInput, LoadRootInput, LockRootInput, MintPersonalDescriptorInput, PersonalBootstrap,
    ProbeSecurityKeyInput, ReadCertificateAnchorInput, ReadCertificateHistoryInput, ReadCertifiedMachinesInput,
    ReadCreatorDescriptorStateInput, ReadMachineBindingInput, ReadRootStateInput, ReadRotationBundleInput,
    ReadSonyaPublicKeyInput, RemoveMechanismInput, RootRecord, RootRecordSignedOutput, RotateRootInput,
    SelectPersonalCreatorInput, SignMachineBindingInput, SignMachineUnbindingInput, SignRootRecordInput,
    UnlockFidoRootInput, UnlockRootInput,
};
pub use types::{
    EnclaveError, RootMechanism, RootMechanismKind, RootStatus, RotationAction, RotationDecision, SecretString,
    SecurityKeyStatus,
};

#[cfg(any(test, feature = "test-support"))]
pub fn rootless_test_service(runtime: &tokio::runtime::Handle) -> std::sync::Arc<dyn EnclaveManagementService> {
    use self::domain::EnclaveManagementServiceImpl;
    use self::messages::{EnclaveRequestPayload, EnclaveResponse};

    let (service, mut requests) = EnclaveManagementServiceImpl::channel(8);
    runtime.spawn(async move {
        while let Some(request) = requests.recv().await {
            let response = match request.payload {
                EnclaveRequestPayload::ReadRootState => EnclaveResponse::RootStateRead {
                    status: RootStatus::Rootless,
                    mechanisms: vec![],
                },
                _ => panic!("unexpected enclave request"),
            };
            let _ = request.reply_to.send(Ok(response));
        }
    });
    service
}

#[cfg(test)]
pub(super) fn personal_chain_test_service(
    status: RootStatus,
    descriptor: certificates::CreatorDescriptorState,
    bundle: certificates::PairingBundle,
    sonya: aves::coordination::PublicKey,
) -> std::sync::Arc<dyn EnclaveManagementService> {
    use self::domain::EnclaveManagementServiceImpl;
    use self::messages::{EnclaveRequestPayload, EnclaveResponse};

    let (service, mut requests) = EnclaveManagementServiceImpl::channel(8);
    tokio::spawn(async move {
        while let Some(request) = requests.recv().await {
            let response = match request.payload {
                EnclaveRequestPayload::ReadRootState => EnclaveResponse::RootStateRead {
                    status,
                    mechanisms: vec![],
                },
                EnclaveRequestPayload::ReadCreatorDescriptorState => EnclaveResponse::CreatorDescriptorStateRead {
                    state: descriptor.clone(),
                },
                EnclaveRequestPayload::ReadCertificateHistory { .. } => {
                    EnclaveResponse::CertificateHistoryRead { bundle: bundle.clone() }
                }
                EnclaveRequestPayload::ReadSonyaPublicKey => EnclaveResponse::SonyaPublicKeyRead { public_key: sonya },
                EnclaveRequestPayload::ImportMachineCertificates { .. } => EnclaveResponse::MachineCertificatesImported,
                _ => panic!("unexpected enclave request"),
            };
            let _ = request.reply_to.send(Ok(response));
        }
    });
    service
}

#[cfg(test)]
pub(super) fn descriptor_test_service(
    state: certificates::CreatorDescriptorState,
) -> std::sync::Arc<dyn EnclaveManagementService> {
    use self::domain::EnclaveManagementServiceImpl;
    use self::messages::{EnclaveRequestPayload, EnclaveResponse};

    let (service, mut requests) = EnclaveManagementServiceImpl::channel(8);
    tokio::spawn(async move {
        while let Some(request) = requests.recv().await {
            let response = match request.payload {
                EnclaveRequestPayload::ReadCreatorDescriptorState => {
                    EnclaveResponse::CreatorDescriptorStateRead { state: state.clone() }
                }
                _ => panic!("unexpected enclave request"),
            };
            let _ = request.reply_to.send(Ok(response));
        }
    });
    service
}

#[cfg(test)]
pub(crate) fn certificate_anchor_test_service(
    domain: aves::coordination::DomainId,
) -> std::sync::Arc<dyn EnclaveManagementService> {
    use self::domain::EnclaveManagementServiceImpl;
    use self::messages::{EnclaveRequestPayload, EnclaveResponse};

    let (service, mut requests) = EnclaveManagementServiceImpl::channel(8);
    tokio::spawn(async move {
        while let Some(request) = requests.recv().await {
            let response = match request.payload {
                EnclaveRequestPayload::ReadCertificateAnchor => EnclaveResponse::CertificateAnchorRead {
                    public_key: aves::coordination::PublicKey([1; 32]),
                    domain,
                },
                _ => panic!("unexpected enclave request"),
            };
            let _ = request.reply_to.send(Ok(response));
        }
    });
    service
}

/// Keyring access used while adoption runs before the enclave actor starts.
pub(crate) struct AdoptionKeyring(keystore::RootKeyring);

impl AdoptionKeyring {
    /// Creates native keyring access for pre-actor adoption; construction is infallible, but later operations can fail.
    pub(crate) fn native(data_dir: &Path, store: Option<std::sync::Arc<keyring_core::api::CredentialStore>>) -> Self {
        let service = ProfileRoots::keyring_service_for(data_dir, keystore::ROOT_SERVICE);
        Self(keystore::RootKeyring::with_store(service, store))
    }

    #[cfg(test)]
    pub(super) fn isolated(store: std::sync::Arc<keyring_core::api::CredentialStore>) -> Self {
        Self(keystore::RootKeyring::with_store(
            "yach.enclave".to_owned(),
            Some(store),
        ))
    }

    /// Clears the previous identity's root custody and certificate records.
    pub(crate) fn clear(&self) -> Result<(), EnclaveError> {
        self.0.clear_root_for_adoption()?;
        self.0.clear_certificates_for_adoption()
    }

    /// Installs the verified public anchor and imports the pairing history.
    pub(crate) fn import(&self, bundle: &certificates::PairingBundle) -> Result<(), EnclaveError> {
        self.0.install_certificate_anchor(&bundle.anchor)?;
        self.0
            .import_certificates(bundle.user_id, bundle.bindings.clone(), bundle.unbindings.clone())?;
        if let Some(bytes) = &bundle.creator_descriptor
            && matches!(
                self.0.record_creator_descriptor(bytes, false)?,
                certificates::CreatorDescriptorState::Conflict { .. }
            )
        {
            return Err(EnclaveError::CreatorDescriptorConflict);
        }
        Ok(())
    }

    /// Preserve and compare a same-domain pin before the adoption reset.
    pub(crate) fn check_existing_descriptor(&self, bundle: &certificates::PairingBundle) -> Result<bool, EnclaveError> {
        let Some(anchor) = self.0.certificate_anchor()? else {
            return Ok(false);
        };
        if anchor.domain != bundle.anchor.domain {
            return Ok(false);
        }
        if anchor != bundle.anchor {
            return Err(EnclaveError::CertificateAnchorMismatch);
        }
        if let Some(bytes) = &bundle.creator_descriptor
            && matches!(
                self.0.record_creator_descriptor(bytes, false)?,
                certificates::CreatorDescriptorState::Conflict { .. }
            )
        {
            return Err(EnclaveError::CreatorDescriptorConflict);
        }
        Ok(true)
    }

    pub(crate) fn clear_root_only(&self) -> Result<(), EnclaveError> {
        self.0.clear_root_for_adoption()
    }
}
