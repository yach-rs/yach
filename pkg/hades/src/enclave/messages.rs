use aves::bus::BusRpcContext;
use aves::coordination::{DomainId, GenesisDescriptor, MachineId, PublicKey, SignedBody, UserId};
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;
use uuid::Uuid;

use crate::coordination::{
    ChainPolicyChanged, Invitation, MachineBound, MachineUnbound, MemberMachineCertUpdate, MemberPowerChanged,
    MemberRemoved, MemberValidatorSplitChanged, MembershipDecision, OwnerRegistration, SchemaActivated,
    ShareGrantChanged, UserRegistered,
};

use super::certificates::{Anchor, RotationLink};
use super::types::{EnclaveError, RotationDecision, SecretString};

/// Fixed root-authorized coordination records. Personal records use the anchor domain.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum PersonalBootstrap {
    UserRegistered(UserRegistered),
    MachineBound(MachineBound),
    GenesisDescriptor(GenesisDescriptor),
}

/// Closed set of records permitted to use the local root.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum RootRecord {
    PersonalBootstrap(PersonalBootstrap),
    /// Genesis for a collective chain owned by the held root.
    CollectiveGenesis(GenesisDescriptor),
    /// Registers the held root's user on a collective chain.
    CollectiveUserRegistered(UserRegistered),
    /// Certifies a machine on a collective chain.
    CollectiveMachineBound(MachineBound),
    OwnerRegistration(OwnerRegistration),
    Invitation(Box<Invitation>),
    MembershipDecision(Box<MembershipDecision>),
    MemberRemoved(MemberRemoved),
    MemberPowerChanged(MemberPowerChanged),
    ChainPolicyChanged(ChainPolicyChanged),
    SchemaActivated(SchemaActivated),
    ShareGrantChanged(ShareGrantChanged),
    MemberValidatorSplitChanged(MemberValidatorSplitChanged),
    MemberMachineCertification(Box<MemberMachineCertUpdate>),
}

/// Root-custody request routed to the enclave actor.
pub struct EnclaveRequest {
    pub payload: EnclaveRequestPayload,
    pub reply_to: oneshot::Sender<Result<EnclaveResponse, EnclaveError>>,
}

/// Privileged root-custody operations; none is exposed as a public RPC in this slice.
#[aves::bus_requests(
    marker = EnclaveDomain,
    context = BusRpcContext,
    root_error = EnclaveError,
    domain_error = EnclaveError
)]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum EnclaveRequestPayload {
    /// Mints only on the local creator when no paired peer requires explicit selection.
    #[privileged(reason = "Only native initialization may mint a personal descriptor")]
    #[serde(skip)]
    MintPersonalDescriptor {
        creator_machine: PublicKey,
        owner_user: UserId,
    },
    /// Records the owner's explicit choice of one creator.
    #[privileged(reason = "Only an explicit owner action may select the creator")]
    #[serde(skip)]
    SelectPersonalCreator {
        creator_machine: PublicKey,
        owner_user: UserId,
    },
    /// Pins a verified descriptor received from a paired machine.
    #[privileged(reason = "Only native pairing may record a personal descriptor")]
    #[serde(skip)]
    RecordObservedDescriptor { signed_bytes: Vec<u8> },
    /// Reads the local creator state.
    #[privileged(reason = "Only native consumers may read creator state")]
    #[serde(skip)]
    ReadCreatorDescriptorState,
    /// Signs a typed coordination record without exporting the root.
    #[privileged(reason = "Only native coordination consumers may request root signatures")]
    #[serde(skip)]
    SignRootRecord { domain: DomainId, record: RootRecord },
    #[privileged(reason = "Only the Yach runtime may load root custody state")]
    #[serde(skip)]
    LoadRoot,
    #[privileged(reason = "Only the Yach runtime may read root custody state")]
    #[serde(skip)]
    ReadRootState,
    /// `None` mints a plaintext root; `Some` wraps a new root under the passphrase.
    #[privileged(reason = "Only an explicit user action may mint a root")]
    #[serde(skip)]
    CreateRoot { passphrase: Option<SecretString> },
    #[privileged(reason = "Only an explicit user action may unlock a root")]
    #[serde(skip)]
    UnlockRoot {
        mechanism_id: Uuid,
        passphrase: SecretString,
    },
    #[privileged(reason = "Only an explicit user action may lock a root")]
    #[serde(skip)]
    LockRoot,
    #[privileged(reason = "Only an explicit user action may add an unlock passphrase")]
    #[serde(skip)]
    AddPasswordMechanism { label: String, passphrase: SecretString },
    /// Reads whether the connected security key needs a PIN; touches nothing on the key.
    #[privileged(reason = "Only the native interface may query the user's security key")]
    #[serde(skip)]
    ProbeSecurityKey,
    #[privileged(reason = "Only an explicit user action may add a security key")]
    #[serde(skip)]
    AddFidoMechanism { label: String, pin: Option<SecretString> },
    #[privileged(reason = "Only an explicit user action may unlock with a security key")]
    #[serde(skip)]
    UnlockFidoRoot {
        mechanism_id: Uuid,
        pin: Option<SecretString>,
    },
    #[privileged(reason = "Only an explicit user action may remove an unlock mechanism")]
    #[serde(skip)]
    RemoveMechanism { mechanism_id: Uuid },
    #[privileged(reason = "Only an explicit user action may rotate the root")]
    #[serde(skip)]
    RotateRoot { decisions: Vec<RotationDecision> },
    /// Signs a machine binding with the unlocked root; the root key never leaves the actor.
    #[privileged(reason = "Only an explicit user action may certify a machine with the root")]
    #[serde(skip)]
    SignMachineBinding { domain: DomainId, binding: MachineBound },
    /// Signs a machine unbinding with the unlocked root; the root key never leaves the actor.
    #[privileged(reason = "Only an explicit user action may revoke a machine with the root")]
    #[serde(skip)]
    SignMachineUnbinding {
        domain: DomainId,
        unbinding: MachineUnbound,
    },
    /// Installs public material supplied by the verified pairing adoption descriptor.
    #[privileged(reason = "Only an explicit user pairing action may adopt a trust anchor")]
    #[serde(skip)]
    AdoptCertificateAnchor { public_key: PublicKey, domain: DomainId },
    #[privileged(reason = "Only native pairing may read the certificate trust anchor")]
    #[serde(skip)]
    ReadCertificateAnchor,
    #[privileged(reason = "Only an explicit user pairing action may import certificates")]
    #[serde(skip)]
    ImportMachineCertificates {
        expected_user: UserId,
        bindings: Vec<SignedBody<MachineBound>>,
        unbindings: Vec<SignedBody<MachineUnbound>>,
    },
    #[privileged(reason = "Only native consumers may read certified machines")]
    #[serde(skip)]
    ReadCertifiedMachines { expected_user: UserId },
    #[privileged(reason = "Only native consumers may resolve a machine certificate")]
    #[serde(skip)]
    ReadMachineBinding { machine_id: MachineId },
    /// Returns the public half of the machine-local Sonya key, creating it if absent.
    #[privileged(reason = "Only native pairing may read the machine-local Sonya key")]
    #[serde(skip)]
    ReadSonyaPublicKey,
    #[privileged(reason = "Only native pairing may read the full certificate history")]
    #[serde(skip)]
    ReadCertificateHistory { user_id: UserId },
    #[privileged(reason = "Only native consumers may read the promoted certificate rotation")]
    #[serde(skip)]
    ReadRotationBundle,
    #[privileged(reason = "Only native consumers may apply a verified certificate rotation")]
    #[serde(skip)]
    AcceptRotation {
        link: SignedBody<RotationLink>,
        anchor: Anchor,
        bindings: Vec<SignedBody<MachineBound>>,
        unbindings: Vec<SignedBody<MachineUnbound>>,
    },
}

#[expect(
    clippy::disallowed_macros,
    reason = "Aves-generated protocol diagnostics use format!"
)]
mod responses {
    use super::super::types::{RootMechanism, RootStatus, SecurityKeyStatus};
    use crate::coordination::{MachineBound, MachineUnbound};
    use crate::enclave::certificates::{CreatorDescriptorState, PairingBundle, RotationBundle};
    use aves::coordination::{DomainId, PublicKey, SignedBody};
    use serde::{Deserialize, Serialize};

    /// Responses to root-custody requests.
    #[aves::bus_responses]
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub enum EnclaveResponse {
        CreatorDescriptorStateRead {
            state: CreatorDescriptorState,
        },
        RootRecordSigned {
            signed_bytes: Vec<u8>,
        },
        RootLoaded {
            status: RootStatus,
        },
        RootStateRead {
            status: RootStatus,
            mechanisms: Vec<RootMechanism>,
        },
        RootCreated {
            status: RootStatus,
        },
        RootUnlocked {
            status: RootStatus,
        },
        RootLocked {
            status: RootStatus,
        },
        MechanismAdded {
            status: RootStatus,
            mechanism: RootMechanism,
        },
        SecurityKeyProbed {
            status: SecurityKeyStatus,
        },
        MechanismRemoved {
            status: RootStatus,
        },
        RootRotated {
            status: RootStatus,
        },
        MachineBindingSigned {
            signed: SignedBody<MachineBound>,
        },
        MachineUnbindingSigned {
            signed: SignedBody<MachineUnbound>,
        },
        CertificateAnchorAdopted,
        CertificateAnchorRead {
            public_key: PublicKey,
            domain: DomainId,
        },
        MachineCertificatesImported,
        CertifiedMachinesRead {
            bindings: Vec<SignedBody<MachineBound>>,
        },
        MachineBindingRead {
            binding: Option<SignedBody<MachineBound>>,
        },
        SonyaPublicKeyRead {
            public_key: PublicKey,
        },
        CertificateHistoryRead {
            bundle: PairingBundle,
        },
        RotationBundleRead {
            bundle: Option<RotationBundle>,
        },
        RotationAccepted,
    }
}

pub use responses::{
    CertificateAnchorAdoptedOutput, CertificateAnchorReadOutput, CertificateHistoryReadOutput,
    CertifiedMachinesReadOutput, CreatorDescriptorStateReadOutput, EnclaveResponse, MachineBindingReadOutput,
    MachineBindingSignedOutput, MachineCertificatesImportedOutput, MachineUnbindingSignedOutput, MechanismAddedOutput,
    MechanismRemovedOutput, RootCreatedOutput, RootLoadedOutput, RootLockedOutput, RootRecordSignedOutput,
    RootRotatedOutput, RootStateReadOutput, RootUnlockedOutput, RotationAcceptedOutput, RotationBundleReadOutput,
    SecurityKeyProbedOutput, SonyaPublicKeyReadOutput,
};

/// Outbound-only root custody events.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum EnclaveBroadcast {
    /// Root custody status changed after a successful load, creation, unlock, or lock.
    RootStateChanged { status: super::types::RootStatus },
    /// Certificates, the trust anchor, the Sonya key or the personal descriptor changed.
    TrustChanged,
}
