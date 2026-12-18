//! Signed business transactions carried by the coordination host.

use aves::coordination::{
    CoordinationError, CoordinationEventId, DomainId, RegisteredTransaction, SignedBody, validate_validator_roster,
};
use iroh::{PublicKey, Signature};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::records_execution::{
    ChangeRegistered, ExecutionCancelled, ExecutionCreated, ExecutionLanded, Regenesis, SchemaActivated,
};
use super::records_identity::{
    OwnerRegistration, UserEncRotated, UserRegistered, UserRevoked, UserRootRotated, UserSuccessorLinked,
};
use super::records_machine::{MachineBound, MachineRegistered, MachineUnbound};
use super::records_membership::{
    Acceptance, ChainPolicyChanged, Invitation, MemberAuthorityUpdated, MemberMachineCertUpdate, MemberPowerChanged,
    MemberRemoved, MemberValidatorSplitChanged, MembershipDecision,
};
use super::records_sharing::{EnvelopeAddition, ShareGrantChanged, SharingNotice, StoryPublished, VerificationReport};

/// A signed record awaiting commitment.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum CoordinationTransaction {
    ChangeRegistered(SignedBody<ChangeRegistered>),
    SharingNotice(Box<SignedBody<SharingNotice>>),
    ShareGrantChanged(SignedBody<ShareGrantChanged>),
    StoryPublished(SignedBody<StoryPublished>),
    EnvelopeAddition(SignedBody<EnvelopeAddition>),
    VerificationReport(SignedBody<VerificationReport>),
    OwnerRegistration(SignedBody<OwnerRegistration>),
    Invitation(Box<SignedBody<Invitation>>),
    MembershipDecision(Box<SignedBody<MembershipDecision>>),
    MemberRemoved(SignedBody<MemberRemoved>),
    MemberPowerChanged(SignedBody<MemberPowerChanged>),
    MemberValidatorSplitChanged(SignedBody<MemberValidatorSplitChanged>),
    ChainPolicyChanged(SignedBody<ChainPolicyChanged>),
    Acceptance(Box<SignedBody<Acceptance>>),
    MemberMachineCertUpdate(Box<SignedBody<MemberMachineCertUpdate>>),
    MemberAuthorityUpdated(SignedBody<MemberAuthorityUpdated>),
    UserRegistered(SignedBody<UserRegistered>),
    UserEncRotated(SignedBody<UserEncRotated>),
    UserRootRotated(SignedBody<UserRootRotated>),
    UserSuccessorLinked(SignedBody<UserSuccessorLinked>),
    UserRevoked(SignedBody<UserRevoked>),
    MachineRegistered(SignedBody<MachineRegistered>),
    MachineBound(SignedBody<MachineBound>),
    MachineUnbound(SignedBody<MachineUnbound>),
    ExecutionCreated(SignedBody<ExecutionCreated>),
    ExecutionLanded(SignedBody<ExecutionLanded>),
    ExecutionCancelled(SignedBody<ExecutionCancelled>),
    SchemaActivated(SignedBody<SchemaActivated>),
    Regenesis(SignedBody<Regenesis>),
}

impl CoordinationTransaction {
    pub(super) fn body_json(&self) -> Result<String, CoordinationError> {
        match self {
            Self::ChangeRegistered(body) => serde_json::to_string(body),
            Self::SharingNotice(body) => serde_json::to_string(body),
            Self::ShareGrantChanged(body) => serde_json::to_string(body),
            Self::StoryPublished(body) => serde_json::to_string(body),
            Self::EnvelopeAddition(body) => serde_json::to_string(body),
            Self::VerificationReport(body) => serde_json::to_string(body),
            Self::OwnerRegistration(body) => serde_json::to_string(body),
            Self::Invitation(body) => serde_json::to_string(body),
            Self::MembershipDecision(body) => serde_json::to_string(body),
            Self::MemberRemoved(body) => serde_json::to_string(body),
            Self::MemberPowerChanged(body) => serde_json::to_string(body),
            Self::MemberValidatorSplitChanged(body) => serde_json::to_string(body),
            Self::ChainPolicyChanged(body) => serde_json::to_string(body),
            Self::Acceptance(body) => serde_json::to_string(body),
            Self::MemberMachineCertUpdate(body) => serde_json::to_string(body),
            Self::MemberAuthorityUpdated(body) => serde_json::to_string(body),
            Self::UserRegistered(body) => serde_json::to_string(body),
            Self::UserEncRotated(body) => serde_json::to_string(body),
            Self::UserRootRotated(body) => serde_json::to_string(body),
            Self::UserSuccessorLinked(body) => serde_json::to_string(body),
            Self::UserRevoked(body) => serde_json::to_string(body),
            Self::MachineRegistered(body) => serde_json::to_string(body),
            Self::MachineBound(body) => serde_json::to_string(body),
            Self::MachineUnbound(body) => serde_json::to_string(body),
            Self::ExecutionCreated(body) => serde_json::to_string(body),
            Self::ExecutionLanded(body) => serde_json::to_string(body),
            Self::ExecutionCancelled(body) => serde_json::to_string(body),
            Self::SchemaActivated(body) => serde_json::to_string(body),
            Self::Regenesis(body) => serde_json::to_string(body),
        }
        .map_err(|_| CoordinationError::Encoding)
    }

    pub(super) fn event_id(&self) -> Result<CoordinationEventId, CoordinationError> {
        serde_json::to_vec(self)
            .map(|bytes| CoordinationEventId::from_bytes(Sha256::digest(bytes).into()))
            .map_err(|_| CoordinationError::Encoding)
    }

    pub(super) fn verify_signature(&self, domain: DomainId) -> Result<(), CoordinationError> {
        match self {
            Self::ChangeRegistered(body) if body.body.domain == domain => verify_body(domain, body),
            Self::SharingNotice(body) if body.body.domain == domain => verify_body(domain, body),
            Self::ShareGrantChanged(body) if body.body.domain == domain => verify_body(domain, body),
            Self::StoryPublished(body) if body.body.key.domain == domain => verify_body(domain, body),
            Self::EnvelopeAddition(body) if body.body.key.domain == domain => verify_body(domain, body),
            Self::VerificationReport(body) if body.body.domain == domain => verify_body(domain, body),
            Self::OwnerRegistration(body) if body.body.domain == domain => verify_body(domain, body),
            Self::Invitation(body) if body.body.domain == domain => verify_body(domain, body),
            Self::MembershipDecision(body) if body.body.domain == domain => verify_body(domain, body),
            Self::MemberRemoved(body) if body.body.domain == domain => verify_body(domain, body),
            Self::MemberPowerChanged(body) if body.body.domain == domain => verify_body(domain, body),
            Self::MemberValidatorSplitChanged(body) if body.body.domain == domain => verify_body(domain, body),
            Self::ChainPolicyChanged(body) if body.body.domain == domain => verify_body(domain, body),
            Self::Acceptance(body) if body.body.domain == domain => verify_body(domain, body),
            Self::MemberMachineCertUpdate(body) if body.body.domain == domain => verify_body(domain, body),
            Self::MemberAuthorityUpdated(body) if body.body.domain == domain => verify_body(domain, body),
            Self::ChangeRegistered(_)
            | Self::SharingNotice(_)
            | Self::ShareGrantChanged(_)
            | Self::StoryPublished(_)
            | Self::EnvelopeAddition(_)
            | Self::VerificationReport(_)
            | Self::OwnerRegistration(_)
            | Self::Invitation(_)
            | Self::MembershipDecision(_)
            | Self::MemberRemoved(_)
            | Self::MemberPowerChanged(_)
            | Self::MemberValidatorSplitChanged(_)
            | Self::ChainPolicyChanged(_)
            | Self::Acceptance(_)
            | Self::MemberMachineCertUpdate(_)
            | Self::MemberAuthorityUpdated(_) => Err(CoordinationError::SignatureInvalid),
            Self::UserRegistered(body) => verify_body(domain, body),
            Self::UserEncRotated(body) => verify_body(domain, body),
            Self::UserRootRotated(body) => verify_body(domain, body),
            Self::UserSuccessorLinked(body) => verify_body(domain, body),
            Self::UserRevoked(body) => verify_body(domain, body),
            Self::MachineRegistered(body) => verify_body(domain, body),
            Self::MachineBound(body) => verify_body(domain, body),
            Self::MachineUnbound(body) => verify_body(domain, body),
            Self::ExecutionCreated(body) => verify_body(domain, body),
            Self::ExecutionLanded(body) => verify_body(domain, body),
            Self::ExecutionCancelled(body) => verify_body(domain, body),
            Self::SchemaActivated(body) => verify_body(domain, body),
            Self::Regenesis(body) => verify_body(domain, body),
        }
    }

    pub(super) fn validate_payload(&self) -> Result<(), CoordinationError> {
        match self {
            Self::SchemaActivated(signed) => {
                serde_json::from_str::<Value>(&signed.body.schema).map_err(|_| CoordinationError::InvalidJson)?;
            }
            Self::Regenesis(signed) => {
                validate_validator_roster(&signed.body.validators.0)?;
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn from_payload(payload: &Value) -> Result<Self, CoordinationError> {
        serde_json::from_value(payload.clone()).map_err(|_| CoordinationError::InvalidJson)
    }

    pub(super) fn to_payload(&self) -> Result<Value, CoordinationError> {
        serde_json::to_value(self).map_err(|_| CoordinationError::Encoding)
    }
}

pub(super) fn verify_body<T: Serialize + RegisteredTransaction>(
    domain: DomainId,
    signed: &SignedBody<T>,
) -> Result<(), CoordinationError> {
    let mut preimage = Vec::new();
    preimage.extend_from_slice(T::PURPOSE.as_bytes());
    preimage.extend_from_slice(domain.as_bytes());
    serde_json::to_writer(&mut preimage, &signed.body).map_err(|_| CoordinationError::Encoding)?;
    let key = PublicKey::from_bytes(&signed.signer.0).map_err(|_| CoordinationError::SignatureInvalid)?;
    key.verify(&preimage, &Signature::from_bytes(&signed.sig))
        .map_err(|_| CoordinationError::SignatureInvalid)
}
