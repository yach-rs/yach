use aves::bus::EventBus;
use aves::runtime::{ConstructionFacade, DomainCallbacks, DomainDescriptorFactory, DomainFuture, ServicePublisher};
use aves::utils::errors::SharedInfraError;

use crate::utils::events::YachBroadcast;

use super::handle;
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
    EnclavePrivilegedSignSonyaAuthority, EnclavePrivilegedUnlockFidoRoot, EnclavePrivilegedUnlockRoot, EnclaveRequest,
    EnclaveRequestPayload, EnclaveResponse, EnclaveSudoServicePrivilegeMapping, ImportMachineCertificatesInput,
    LoadRootInput, LockRootInput, MachineBindingReadOutput, MachineBindingSignedOutput,
    MachineCertificatesImportedOutput, MachineUnbindingSignedOutput, MechanismAddedOutput, MechanismRemovedOutput,
    ReadCertificateAnchorInput, ReadCertificateHistoryInput, ReadCertifiedMachinesInput, ReadMachineBindingInput,
    ReadRootStateInput, ReadRotationBundleInput, ReadSonyaPublicKeyInput, RemoveMechanismInput, RootCreatedOutput,
    RootLoadedOutput, RootLockedOutput, RootRotatedOutput, RootStateReadOutput, RootUnlockedOutput, RotateRootInput,
    RotationAcceptedOutput, RotationBundleReadOutput, SignMachineBindingInput, SignMachineUnbindingInput,
    SignSonyaAuthorityInput, SonyaAuthoritySignedOutput, SonyaPublicKeyReadOutput, UnlockFidoRootInput,
    UnlockRootInput,
};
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
        LoadRoot => RootLoaded,
        ReadRootState => RootStateRead,
        CreateRoot => RootCreated,
        UnlockRoot => RootUnlocked,
        UnlockFidoRoot => RootUnlocked,
        LockRoot => RootLocked,
        AddPasswordMechanism => MechanismAdded,
        AddFidoMechanism => MechanismAdded,
        RemoveMechanism => MechanismRemoved,
        RotateRoot => RootRotated,
        SignMachineBinding => MachineBindingSigned,
        SignMachineUnbinding => MachineUnbindingSigned,
        SignSonyaAuthority => SonyaAuthoritySigned,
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

    outbound EnclaveResponse => EnclaveBroadcast {
        RootLoaded { status } => RootStateChanged { status },
        RootCreated { status } => RootStateChanged { status },
        RootUnlocked { status } => RootStateChanged { status },
        RootLocked { status } => RootStateChanged { status },
        MechanismAdded { status, .. } => RootStateChanged { status },
        MechanismRemoved { status } => RootStateChanged { status },
        RootRotated { status } => RootStateChanged { status },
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
            let context = facade.root_context().clone();
            let future = handle::new(facade.bus_mut(), service, context);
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
