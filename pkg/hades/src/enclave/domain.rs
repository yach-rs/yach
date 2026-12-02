use aves::bus::EventBus;
use aves::config::BootDirectories;
use aves::runtime::{ConstructionFacade, DomainCallbacks, DomainDescriptorFactory, DomainFuture, ServicePublisher};
use aves::utils::errors::SharedInfraError;

use crate::app::{ProfileRoots, YachStartOptions};
use crate::utils::events::YachBroadcast;

use super::RootRecordSignedOutput;
use super::handle;
use super::keystore::ROOT_SERVICE;
use super::messages::{
    AcceptRotationInput, AddFidoMechanismInput, AddPasswordMechanismInput, AdoptCertificateAnchorInput,
    CertificateAnchorAdoptedOutput, CertificateAnchorReadOutput, CertificateHistoryReadOutput,
    CertifiedMachinesReadOutput, CreateRootInput, EnclaveBroadcast, EnclavePrivilegedAcceptRotation,
    EnclavePrivilegedAddFidoMechanism, EnclavePrivilegedAddPasswordMechanism, EnclavePrivilegedAdoptCertificateAnchor,
    EnclavePrivilegedCreateRoot, EnclavePrivilegedImportMachineCertificates, EnclavePrivilegedLoadRoot,
    EnclavePrivilegedLockRoot, EnclavePrivilegedReadCertificateAnchor, EnclavePrivilegedReadCertificateHistory,
    EnclavePrivilegedReadCertifiedMachines, EnclavePrivilegedReadMachineBinding, EnclavePrivilegedReadRootState,
    EnclavePrivilegedReadRotationBundle, EnclavePrivilegedReadSonyaPublicKey, EnclavePrivilegedRemoveMechanism,
    EnclavePrivilegedRotateRoot, EnclavePrivilegedSignMachineBinding, EnclavePrivilegedSignMachineUnbinding,
    EnclavePrivilegedUnlockFidoRoot, EnclavePrivilegedUnlockRoot, EnclaveRequest, EnclaveRequestPayload,
    EnclaveSudoServicePrivilegeMapping, ImportMachineCertificatesInput, LoadRootInput, LockRootInput,
    MachineBindingReadOutput, MachineBindingSignedOutput, MachineCertificatesImportedOutput,
    MachineUnbindingSignedOutput, MechanismAddedOutput, MechanismRemovedOutput, ReadCertificateAnchorInput,
    ReadCertificateHistoryInput, ReadCertifiedMachinesInput, ReadMachineBindingInput, ReadRootStateInput,
    ReadRotationBundleInput, ReadSonyaPublicKeyInput, RemoveMechanismInput, RootCreatedOutput, RootLoadedOutput,
    RootLockedOutput, RootRotatedOutput, RootStateReadOutput, RootUnlockedOutput, RotateRootInput,
    RotationAcceptedOutput, RotationBundleReadOutput, SignMachineBindingInput, SignMachineUnbindingInput,
    SonyaPublicKeyReadOutput, UnlockFidoRootInput, UnlockRootInput,
};
use super::messages::{
    CreatorDescriptorStateReadOutput, EnclavePrivilegedMintPersonalDescriptor,
    EnclavePrivilegedReadCreatorDescriptorState, EnclavePrivilegedRecordObservedDescriptor,
    EnclavePrivilegedSelectPersonalCreator, MintPersonalDescriptorInput, ReadCreatorDescriptorStateInput,
    RecordObservedDescriptorInput, SelectPersonalCreatorInput,
};
use super::messages::{EnclavePrivilegedSignRootRecord, SignRootRecordInput};
use super::messages::{EnclavePrivilegedProbeSecurityKey, ProbeSecurityKeyInput, SecurityKeyProbedOutput};
use super::types::EnclaveError;

/// Marker for Yach's enclave root-custody domain.
pub struct EnclaveDomain;

aves::domain! {
    marker EnclaveDomain;

    request EnclaveRequestPayload => EnclaveResponse
    error = EnclaveError
    transport = EnclaveError
    transport_error_path = SharedInfraError
    target = "enclave";

    pub service EnclaveManagementService {
        MintPersonalDescriptor => CreatorDescriptorStateRead,
        SelectPersonalCreator => CreatorDescriptorStateRead,
        RecordObservedDescriptor => CreatorDescriptorStateRead,
        ReadCreatorDescriptorState => CreatorDescriptorStateRead,
        LoadRoot => RootLoaded,
        ReadRootState => RootStateRead,
        CreateRoot => RootCreated,
        UnlockRoot => RootUnlocked,
        UnlockFidoRoot => RootUnlocked,
        LockRoot => RootLocked,
        AddPasswordMechanism => MechanismAdded,
        ProbeSecurityKey => SecurityKeyProbed,
        AddFidoMechanism => MechanismAdded,
        RemoveMechanism => MechanismRemoved,
        RotateRoot => RootRotated,
        SignMachineBinding => MachineBindingSigned,
        SignMachineUnbinding => MachineUnbindingSigned,
        AdoptCertificateAnchor => CertificateAnchorAdopted,
        ReadCertificateAnchor => CertificateAnchorRead,
        ImportMachineCertificates => MachineCertificatesImported,
        ReadCertifiedMachines => CertifiedMachinesRead,
        ReadMachineBinding => MachineBindingRead,
        ReadSonyaPublicKey => SonyaPublicKeyRead,
        ReadCertificateHistory => CertificateHistoryRead,
        AcceptRotation => RotationAccepted,
        ReadRotationBundle => RotationBundleRead,
    }

    pub service EnclaveRootSigningService {
        SignRootRecord => RootRecordSigned,
    }

}

pub(super) use __Enclave_generated_routing::EnclaveGeneratedHandler;

impl DomainDescriptorFactory<EventBus<YachBroadcast>> for EnclaveDomain
where
    YachBroadcast: Clone + Send + 'static,
    EnclaveBroadcast: Into<YachBroadcast> + Clone + Send + 'static,
{
    fn callbacks() -> DomainCallbacks<EventBus<YachBroadcast>> {
        fn construct<'facade, 'bus>(
            facade: &'facade mut ConstructionFacade<'bus, EventBus<YachBroadcast>>,
        ) -> DomainFuture<'facade> {
            let service: ServicePublisher<dyn EnclaveManagementService> = facade.publisher();
            let signing: ServicePublisher<dyn EnclaveRootSigningService> = facade.publisher();
            let context = facade.root_context().clone();
            let directories = facade
                .reader::<BootDirectories>()
                .get()
                .expect("Config boot directories must be published");
            let keyring_service = ProfileRoots::keyring_service_for(&directories.data_dir, ROOT_SERVICE);
            let store = facade
                .input::<YachStartOptions>()
                .and_then(|options| options.credential_store.clone());
            let future = handle::new(facade.bus_mut(), service, signing, context, keyring_service, store);
            Box::pin(async move {
                let handler = future.await;
                tokio::spawn(async move { handler.run().await });
            })
        }
        DomainCallbacks {
            new: construct,
            start: |_| Box::pin(async {}),
            stop: |_| Box::pin(async {}),
        }
    }
}
