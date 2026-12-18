use aves::coordination::{
    BlobHash, CoordinationExecutionId, CoordinationFlowId, DomainId, GenesisDescriptor, GenesisFingerprint, Height,
    InvitationId, MachineId, PublicKey, RecordHash, RegisteredTransaction, SignedBody, UserId,
};
use serde::{Deserialize, Serialize};
use specta::Type;

use super::records_execution::EnvelopeRef;
use super::records_machine::MachineBound;
use super::records_membership::{Invitation, MembershipDecision};

/// Stable address of a sharing notice on the recipient's personal chain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct SharingNoticeKey {
    pub collective_domain: DomainId,
    pub invitation: InvitationId,
    pub target_user: UserId,
}

/// The recipient's response to an invitation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub enum SharingResponse {
    /// The recipient accepts the invitation.
    Accept,
    /// The recipient dismisses the invitation.
    Dismiss,
}

/// The owner's decision on membership.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub enum SharingDecision {
    /// The owner approved membership.
    Approved,
    /// The owner denied membership.
    Denied,
}

/// Current state of an addressed notice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub enum SharingNoticeState {
    /// The invitation has been received.
    Invited,
    /// The recipient recorded a response.
    Responded(SharingResponse),
    /// The owner recorded a decision.
    Decided(SharingDecision),
}

/// Public, authenticated bootstrap references for the collective.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct SharingBootstrap {
    pub descriptor_ref: BlobHash,
    pub descriptor: SignedBody<GenesisDescriptor>,
    pub genesis_fingerprint: GenesisFingerprint,
    pub expected_snapshot_hash: RecordHash,
    pub owner: UserId,
    pub owner_root: PublicKey,
}

/// Machine-signed personal-chain receipt containing collective evidence, never a foreign transaction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct SharingNotice {
    pub domain: DomainId,
    pub key: SharingNoticeKey,
    pub revision: u64,
    pub state: SharingNoticeState,
    pub response: Option<SharingResponse>,
    pub invitation: SignedBody<Invitation>,
    pub decision: Option<SignedBody<MembershipDecision>>,
    pub bootstrap: SharingBootstrap,
}

/// Latest committed notice body and the machine signer retained by Coordination.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct SharingNoticeRecord {
    pub notice: SharingNotice,
    /// Absent only for legacy snapshots created before signer retention was added.
    pub signer: Option<PublicKey>,
}

impl RegisteredTransaction for SharingNotice {
    const PURPOSE: &'static str = "aves/coordination/record/sharing-notice/v1";
}

/// Owner-qualified identity of one deliberately published story version.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, Type, schemars::JsonSchema,
)]
pub struct ScopedPublicationKey {
    pub domain: DomainId,
    pub origin_owner_user: UserId,
    pub source_project_id: [u8; 16],
    pub source_ticket_id: [u8; 16],
    pub operation_id: [u8; 16],
}

/// Scope of a grant in the granting user's namespace.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, Type, schemars::JsonSchema,
)]
pub enum ShareScope {
    Ticket([u8; 16]),
    Project([u8; 16]),
}

/// Root-authorized grant revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct ShareGrantChanged {
    pub domain: DomainId,
    pub grantor: UserId,
    pub recipient: UserId,
    pub scope: ShareScope,
    pub revision: u64,
    pub previous_revision: u64,
    pub active: bool,
}
impl RegisteredTransaction for ShareGrantChanged {
    const PURPOSE: &'static str = "aves/coordination/record/share-grant-changed/v1";
}

/// An opaque envelope location and integrity digest, never wrap material.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct PublicationEnvelopeRef {
    pub record_root: BlobHash,
    pub recipient: UserId,
    pub target_machine: MachineId,
    pub certificate_revision: u64,
    pub envelope_ref: String,
    pub envelope_digest: RecordHash,
}

/// Original verification evidence, or explicit absence of evidence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub enum RecordAttestation {
    Unattested,
    Reported {
        report: Box<SignedBody<VerificationReport>>,
        source_proof: Box<SignedBody<MachineBound>>,
    },
}

/// One frozen record descriptor and its opaque recipient references.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct PublishedRecordRef {
    pub source_flow_id: CoordinationFlowId,
    pub source_execution_id: CoordinationExecutionId,
    pub stage_number: u32,
    pub root: BlobHash,
    pub format_version: u32,
    pub attestation: RecordAttestation,
    pub envelopes: Vec<EnvelopeRef>,
}

/// Immutable ordered story records and their opaque recipient envelope references.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct StoryPublished {
    pub key: ScopedPublicationKey,
    pub publisher: MachineId,
    pub records: Vec<PublishedRecordRef>,
    /// SHA-256 of the JSON serialization of the ordered record list.
    pub digest: RecordHash,
}
impl RegisteredTransaction for StoryPublished {
    const PURPOSE: &'static str = "aves/coordination/record/story-published/v1";
}

/// Adds an opaque envelope reference to a committed publication.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct EnvelopeAddition {
    pub key: ScopedPublicationKey,
    pub publisher: MachineId,
    pub envelope: PublicationEnvelopeRef,
}
impl RegisteredTransaction for EnvelopeAddition {
    const PURPOSE: &'static str = "aves/coordination/record/envelope-addition/v1";
}

/// Machine-signed evidence references for one exact execution and work state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct VerificationReport {
    pub domain: DomainId,
    pub user: UserId,
    pub work_id: String,
    pub flow_id: CoordinationFlowId,
    pub execution_id: CoordinationExecutionId,
    pub revision: u64,
    pub work_state_id: String,
    pub parquet_root: BlobHash,
    pub reporting_machine: MachineId,
    pub agent_correlation: Option<String>,
    pub node_correlation: Option<String>,
    pub check_ref: Option<String>,
    pub environment_ref: Option<String>,
    pub policy_ref: Option<String>,
}
impl RegisteredTransaction for VerificationReport {
    const PURPOSE: &'static str = "aves/coordination/record/verification-report/v1";
}

/// A publication and its original committed height.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, schemars::JsonSchema)]
pub struct PublicationRecord {
    pub publication: StoryPublished,
    pub height: Height,
}
