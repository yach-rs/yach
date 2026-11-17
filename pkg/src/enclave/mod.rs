//! Enclave root custody. OS-keyring storage behind the enclave bus domain.

mod actor;
pub(crate) mod certificates;
mod cryptography;
mod domain;
mod fido;
mod handle;
mod keystore;
mod messages;
mod types;

pub(crate) use domain::{
    EnclaveCredentialService, EnclaveDomain, EnclaveManagementService, EnclavePublishingCredentialsService,
};
pub(crate) use messages::{
    AcceptRotationInput, AddFidoMechanismInput, AddPasswordMechanismInput, CreateCredentialInput, CreateRootInput,
    DeleteCredentialInput, EnclaveBroadcast, ImportMachineCertificatesInput, ListCredentialsInput,
    ListPublishingCredentialsInput, LoadRootInput, LockRootInput, ReadCertificateAnchorInput,
    ReadCertificateHistoryInput, ReadCertifiedMachinesInput, ReadMachineBindingInput, ReadRootStateInput,
    ReadRotationBundleInput, ReadSonyaPublicKeyInput, RemoveMechanismInput, RenameCredentialInput,
    ReplaceCredentialInput, ResolvePublishingCredentialInput, RotateRootInput, SignMachineBindingInput,
    SignMachineUnbindingInput, UnlockFidoRootInput, UnlockRootInput,
};
pub(crate) use types::{
    CredentialKind, CredentialMetadata, EnclaveError, HttpsCredential, HttpsOrigin, RootMechanism, RootMechanismKind,
    RootStatus, RotationAction, RotationDecision, SecretString,
};

#[cfg(test)]
pub(super) fn rootless_test_service(runtime: &tokio::runtime::Handle) -> std::sync::Arc<dyn EnclaveManagementService> {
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
pub(crate) fn publishing_credentials_test_service(
    credentials: Vec<CredentialMetadata>,
) -> std::sync::Arc<dyn EnclavePublishingCredentialsService> {
    use self::domain::EnclavePublishingCredentialsServiceImpl;
    use self::messages::{EnclaveRequestPayload, EnclaveResponse};

    let (service, mut requests) = EnclavePublishingCredentialsServiceImpl::channel(8);
    tokio::spawn(async move {
        while let Some(request) = requests.recv().await {
            let response = match request.payload {
                EnclaveRequestPayload::ListPublishingCredentials => Ok(EnclaveResponse::PublishingCredentialsListed {
                    credentials: credentials.clone(),
                }),
                EnclaveRequestPayload::ResolvePublishingCredential { .. } => Err(EnclaveError::CredentialNotFound),
                _ => panic!("unexpected enclave request"),
            };
            let _ = request.reply_to.send(response);
        }
    });
    service
}

/// Keyring access used while adoption runs before the enclave actor starts.
pub(crate) struct AdoptionKeyring(keystore::RootKeyring);

impl AdoptionKeyring {
    /// Creates native keyring access for pre-actor adoption; construction is infallible, but later operations can fail.
    pub(crate) fn native() -> Self {
        Self(keystore::RootKeyring::with_store(None))
    }

    #[cfg(test)]
    pub(super) fn isolated(store: std::sync::Arc<keyring_core::api::CredentialStore>) -> Self {
        Self(keystore::RootKeyring::with_store(Some(store)))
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
            .import_certificates(bundle.user_id, bundle.bindings.clone(), bundle.unbindings.clone())
    }
}
