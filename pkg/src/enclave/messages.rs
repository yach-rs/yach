use aves::bus::BusRpcContext;
use aves::coordination::{DomainId, MachineBound, MachineId, MachineUnbound, PublicKey, SignedBody, UserId};
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;
use uuid::Uuid;

use crate::gate::SonyaAuthorityChange;

use super::certificates::{Anchor, RotationLink};
use super::types::{EnclaveError, RotationDecision, SecretString};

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
    /// Signs exactly one local Sonya policy change, never arbitrary bytes.
    #[privileged(reason = "Only an explicit user action may authorize Sonya policy")]
    #[serde(skip)]
    SignSonyaAuthority { change: SonyaAuthorityChange },
}

#[expect(
    clippy::disallowed_macros,
    reason = "Aves-generated protocol diagnostics use format!"
)]
mod responses {
    use super::super::types::{RootMechanism, RootStatus};
    use crate::enclave::certificates::{PairingBundle, RotationBundle};
    use crate::gate::SonyaAuthorityChange;
    use aves::coordination::{DomainId, MachineBound, MachineUnbound, PublicKey, SignedBody};
    use serde::{Deserialize, Serialize};

    /// Responses to root-custody requests.
    #[aves::bus_responses]
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub enum EnclaveResponse {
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
        SonyaAuthoritySigned {
            authorization: SignedBody<SonyaAuthorityChange>,
        },
    }
}

pub use responses::{
    CertificateAnchorAdoptedOutput, CertificateAnchorReadOutput, CertificateHistoryReadOutput,
    CertifiedMachinesReadOutput, EnclaveResponse, MachineBindingReadOutput, MachineBindingSignedOutput,
    MachineCertificatesImportedOutput, MachineUnbindingSignedOutput, MechanismAddedOutput, MechanismRemovedOutput,
    RootCreatedOutput, RootLoadedOutput, RootLockedOutput, RootRotatedOutput, RootStateReadOutput, RootUnlockedOutput,
    RotationAcceptedOutput, RotationBundleReadOutput, SonyaAuthoritySignedOutput, SonyaPublicKeyReadOutput,
};

/// Outbound-only root custody events.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum EnclaveBroadcast {
    /// Root custody status changed after a successful load, creation, unlock, or lock.
    RootStateChanged { status: super::types::RootStatus },
}
