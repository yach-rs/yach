use aves::coordination::{DomainId, InvitationId, MachineId, PublicKey, RegisteredTransaction, SignedBody, UserId};
use serde::{Deserialize, Serialize};
use specta::Type;

use super::records_identity::{OwnerRegistration, UserRootRotated};
use super::records_machine::{MachineBound, MachineUnbound};

/// A source-domain root certificate; it is evidence, not a collective transaction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct MemberIdentityProof {
    pub source_domain: DomainId,
    pub certificate: SignedBody<MachineBound>,
}

/// An owner invitation pinned to a user's root and source machine certificate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct Invitation {
    pub domain: DomainId,
    pub invitation: InvitationId,
    pub revision: u64,
    pub target_user: UserId,
    pub target_root: PublicKey,
    pub proof: MemberIdentityProof,
}

impl RegisteredTransaction for Invitation {
    const PURPOSE: &'static str = "aves/coordination/record/invitation/v1";
}

/// The invited machine's acceptance of an invitation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct Acceptance {
    pub domain: DomainId,
    pub invitation: InvitationId,
    pub revision: u64,
    pub proof: MemberIdentityProof,
}

impl RegisteredTransaction for Acceptance {
    const PURPOSE: &'static str = "aves/coordination/record/acceptance/v1";
}

/// The owner's decision on a particular invitation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct MembershipDecision {
    pub domain: DomainId,
    pub invitation: InvitationId,
    pub revision: u64,
    pub approved: bool,
    pub member: UserId,
    pub root: PublicKey,
    pub proof: MemberIdentityProof,
}

impl RegisteredTransaction for MembershipDecision {
    const PURPOSE: &'static str = "aves/coordination/record/membership-decision/v1";
}

/// Owner-authorized removal of a member.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct MemberRemoved {
    pub domain: DomainId,
    pub member: UserId,
    pub revision: u64,
    pub previous_revision: u64,
}

impl RegisteredTransaction for MemberRemoved {
    const PURPOSE: &'static str = "aves/coordination/record/member-removed/v1";
}

/// Owner-assigned total voting power for a member; zero means nonvalidator.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct MemberPowerChanged {
    pub domain: DomainId,
    pub member: UserId,
    pub revision: u64,
    pub previous_revision: u64,
    pub total: u64,
}

impl RegisteredTransaction for MemberPowerChanged {
    const PURPOSE: &'static str = "aves/coordination/record/member-power-changed/v1";
}

/// A certified machine's relative share of its member's voting power.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct ValidatorSplitPart {
    pub machine: MachineId,
    pub parts: u64,
}

/// A member's allocation of its owner-assigned total among certified machines.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct MemberValidatorSplitChanged {
    pub domain: DomainId,
    pub member: UserId,
    pub revision: u64,
    pub previous_revision: u64,
    pub splits: Vec<ValidatorSplitPart>,
}

impl RegisteredTransaction for MemberValidatorSplitChanged {
    const PURPOSE: &'static str = "aves/coordination/record/member-validator-split-changed/v1";
}

/// Owner-authorized version of the fixed chain authority rules.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct ChainPolicyChanged {
    pub domain: DomainId,
    pub version: u32,
    pub previous_version: u32,
    pub rules_version: u32,
}

impl RegisteredTransaction for ChainPolicyChanged {
    const PURPOSE: &'static str = "aves/coordination/record/chain-policy-changed/v1";
}

/// Machine-signed possession proof for a member certificate update.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct MemberMachineSelfRegistration {
    pub domain: DomainId,
    pub member: UserId,
    pub machine: MachineId,
    pub machine_key: PublicKey,
    pub revision: u64,
}

impl RegisteredTransaction for MemberMachineSelfRegistration {
    const PURPOSE: &'static str = "aves/coordination/record/member-machine-self-registration/v1";
}

/// Root-certified member-machine update with an independent machine possession proof.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct MemberMachineCertUpdate {
    pub domain: DomainId,
    pub member: UserId,
    pub machine: MachineId,
    pub revision: u64,
    pub previous_revision: u64,
    pub registration: SignedBody<MemberMachineSelfRegistration>,
    pub proof: MemberIdentityProof,
}

impl RegisteredTransaction for MemberMachineCertUpdate {
    const PURPOSE: &'static str = "aves/coordination/record/member-machine-cert-update/v1";
}

/// An authenticated source-domain authority event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub enum SourceProof {
    MachineBound(SignedBody<MachineBound>),
    MachineUnbound(SignedBody<MachineUnbound>),
    UserRootRotated(SignedBody<UserRootRotated>),
}

/// Ordered source proofs relayed by a currently certified member machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct MemberAuthorityUpdated {
    pub domain: DomainId,
    pub member: UserId,
    pub source_domain: DomainId,
    pub previous_revision: u64,
    pub new_revision: u64,
    pub proofs: Vec<SourceProof>,
}

impl RegisteredTransaction for MemberAuthorityUpdated {
    const PURPOSE: &'static str = "aves/coordination/record/member-authority-updated/v1";
}

/// Current verified member authority and retained proof revisions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct MemberAuthority {
    pub root: PublicKey,
    pub certified_machines: Vec<MachineBound>,
    pub proof_revision: u64,
    pub history: Vec<SignedBody<MemberAuthorityUpdated>>,
}

/// Committed membership status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub enum MemberStatus {
    Active,
    Removed,
}

/// Committed member identity and its pinned source proof.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct MemberRecord {
    pub member: UserId,
    pub status: MemberStatus,
    pub revision: u64,
    pub root: PublicKey,
    pub proof: MemberIdentityProof,
}

/// Committed invitation and its optional acceptance and owner decision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct InvitationRecord {
    pub invitation: Invitation,
    pub acceptance: Option<Acceptance>,
    pub decision: Option<MembershipDecision>,
}

/// Committed total power assignment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct MemberPowerRecord {
    pub member: UserId,
    pub revision: u64,
    pub total: u64,
}

/// Committed relative machine allocation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct MemberValidatorSplitRecord {
    pub member: UserId,
    pub revision: u64,
    pub splits: Vec<ValidatorSplitPart>,
}

/// Committed authority policy version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct ChainPolicyRecord {
    pub version: u32,
    pub rules_version: u32,
}

/// Retains each logical revision so retries and conflicts remain distinguishable after updates.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum OwnerAction {
    Registration(OwnerRegistration),
    Invitation(Invitation),
    Decision(MembershipDecision),
    Removal(MemberRemoved),
    Power(MemberPowerChanged),
    Policy(ChainPolicyChanged),
    Acceptance(Acceptance),
    Split(MemberValidatorSplitChanged),
    Certificate(Box<MemberMachineCertUpdate>),
}
