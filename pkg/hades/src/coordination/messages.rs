use aves::bus::BusRpcContext;
use aves::coordination::{
    CoordinationEventId, CoordinationExecutionId, DomainId, Height, MachineId, SignedBody, UserId,
};
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

use super::domain::YachCoordinationDomain;
use super::machine_policy::SignableMachineRecord;
use super::records_execution::{
    ChangeRecord, ChangeRegistered, ExecutionCancelled, ExecutionCreated, ExecutionLanded, ExecutionRecord, Regenesis,
    SchemaActivated,
};
use super::records_identity::{
    OwnerRegistration, UserEncRotated, UserRecord, UserRegistered, UserRevoked, UserRootRotated, UserSuccessorLinked,
};
use super::records_machine::{MachineBound, MachineRecord, MachineRegistered, MachineUnbound};
use super::records_membership::{
    Acceptance, ChainPolicyChanged, ChainPolicyRecord, Invitation, InvitationRecord, MemberAuthority,
    MemberAuthorityUpdated, MemberMachineCertUpdate, MemberPowerChanged, MemberPowerRecord, MemberRecord,
    MemberRemoved, MemberValidatorSplitChanged, MemberValidatorSplitRecord, MembershipDecision,
};
use super::records_sharing::{
    EnvelopeAddition, PublicationRecord, ScopedPublicationKey, ShareGrantChanged, ShareScope, SharingNotice,
    SharingNoticeKey, SharingNoticeRecord, StoryPublished, VerificationReport,
};
use super::types::YachCoordinationError;

/// A request to the Yach coordination actor.
pub struct YachCoordinationRequest {
    pub payload: YachCoordinationRequestPayload,
    pub reply_to: oneshot::Sender<Result<YachCoordinationResponse, YachCoordinationError>>,
}

/// Typed operations on Yach coordination records.
#[aves::bus_requests(marker = YachCoordinationDomain, context = BusRpcContext, root_error = YachCoordinationError, domain_error = YachCoordinationError)]
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum YachCoordinationRequestPayload {
    #[operation(name = "submitChangeRegistered", kind = "mutation", response = TransactionSubmittedOutput, response_variant = "TransactionSubmitted")]
    SubmitChangeRegistered {
        domain: DomainId,
        record: SignedBody<ChangeRegistered>,
    },
    #[operation(name = "listChanges", kind = "query", response = ChangesOutput, response_variant = "Changes")]
    ListChanges { domain: DomainId },
    #[operation(name = "getChange", kind = "query", response = ChangeOutput, response_variant = "Change")]
    GetChange { domain: DomainId, change_id: [u8; 16] },
    /// Machine-key signing is restricted to trusted application services.
    #[privileged(reason = "Machine-key signing is security authority")]
    #[operation(name = "signMachineRecord", kind = "mutation", response = SignedMachineRecordOutput, response_variant = "SignedMachineRecord")]
    #[serde(skip)]
    SignMachineRecord {
        domain: DomainId,
        record: SignableMachineRecord,
    },
    #[operation(name = "submitShareGrantChanged", kind = "mutation", response = TransactionSubmittedOutput, response_variant = "TransactionSubmitted")]
    SubmitShareGrantChanged {
        domain: DomainId,
        record: SignedBody<ShareGrantChanged>,
    },
    #[operation(name = "submitStoryPublished", kind = "mutation", response = TransactionSubmittedOutput, response_variant = "TransactionSubmitted")]
    SubmitStoryPublished {
        domain: DomainId,
        record: SignedBody<StoryPublished>,
    },
    #[operation(name = "submitEnvelopeAddition", kind = "mutation", response = TransactionSubmittedOutput, response_variant = "TransactionSubmitted")]
    SubmitEnvelopeAddition {
        domain: DomainId,
        record: SignedBody<EnvelopeAddition>,
    },
    #[operation(name = "submitVerificationReport", kind = "mutation", response = TransactionSubmittedOutput, response_variant = "TransactionSubmitted")]
    SubmitVerificationReport {
        domain: DomainId,
        record: SignedBody<VerificationReport>,
    },
    #[operation(name = "listShareGrants", kind = "query", response = ShareGrantsOutput, response_variant = "ShareGrants")]
    ListShareGrants {
        domain: DomainId,
        scope: Option<ShareScope>,
        recipient: Option<UserId>,
    },
    #[operation(name = "listPublications", kind = "query", response = PublicationsOutput, response_variant = "Publications")]
    ListPublications { domain: DomainId },
    #[operation(name = "getPublication", kind = "query", response = PublicationOutput, response_variant = "Publication")]
    GetPublication {
        domain: DomainId,
        key: ScopedPublicationKey,
    },
    #[operation(name = "listEnvelopeAdditions", kind = "query", response = EnvelopeAdditionsOutput, response_variant = "EnvelopeAdditions")]
    ListEnvelopeAdditions {
        domain: DomainId,
        key: ScopedPublicationKey,
    },
    #[operation(name = "listVerificationReports", kind = "query", response = VerificationReportsOutput, response_variant = "VerificationReports")]
    ListVerificationReports { domain: DomainId },
    #[operation(name = "registerCollectiveOwner", kind = "mutation", response = TransactionSubmittedOutput, response_variant = "TransactionSubmitted")]
    RegisterCollectiveOwner {
        domain: DomainId,
        record: SignedBody<OwnerRegistration>,
    },
    #[operation(name = "submitInvitation", kind = "mutation", response = TransactionSubmittedOutput, response_variant = "TransactionSubmitted")]
    SubmitInvitation {
        domain: DomainId,
        record: SignedBody<Invitation>,
    },
    #[operation(name = "submitMembershipDecision", kind = "mutation", response = TransactionSubmittedOutput, response_variant = "TransactionSubmitted")]
    SubmitMembershipDecision {
        domain: DomainId,
        record: SignedBody<MembershipDecision>,
    },
    #[operation(name = "submitSharingNotice", kind = "mutation", response = TransactionSubmittedOutput, response_variant = "TransactionSubmitted")]
    SubmitSharingNotice {
        domain: DomainId,
        record: SignedBody<SharingNotice>,
    },
    #[operation(name = "listSharingNotices", kind = "query", response = SharingNoticesOutput, response_variant = "SharingNotices")]
    ListSharingNotices { domain: DomainId, target_user: UserId },
    #[operation(name = "getSharingNotice", kind = "query", response = SharingNoticeOutput, response_variant = "SharingNotice")]
    GetSharingNotice { domain: DomainId, key: SharingNoticeKey },
    #[operation(name = "submitMemberRemoved", kind = "mutation", response = TransactionSubmittedOutput, response_variant = "TransactionSubmitted")]
    SubmitMemberRemoved {
        domain: DomainId,
        record: SignedBody<MemberRemoved>,
    },
    #[operation(name = "submitMemberPowerChanged", kind = "mutation", response = TransactionSubmittedOutput, response_variant = "TransactionSubmitted")]
    SubmitMemberPowerChanged {
        domain: DomainId,
        record: SignedBody<MemberPowerChanged>,
    },
    #[operation(name = "submitMemberValidatorSplitChanged", kind = "mutation", response = TransactionSubmittedOutput, response_variant = "TransactionSubmitted")]
    SubmitMemberValidatorSplitChanged {
        domain: DomainId,
        record: SignedBody<MemberValidatorSplitChanged>,
    },
    #[operation(name = "submitChainPolicyChanged", kind = "mutation", response = TransactionSubmittedOutput, response_variant = "TransactionSubmitted")]
    SubmitChainPolicyChanged {
        domain: DomainId,
        record: SignedBody<ChainPolicyChanged>,
    },
    #[operation(name = "submitAcceptance", kind = "mutation", response = TransactionSubmittedOutput, response_variant = "TransactionSubmitted")]
    SubmitAcceptance {
        domain: DomainId,
        record: SignedBody<Acceptance>,
    },
    #[operation(name = "submitMemberMachineCertUpdate", kind = "mutation", response = TransactionSubmittedOutput, response_variant = "TransactionSubmitted")]
    SubmitMemberMachineCertUpdate {
        domain: DomainId,
        record: SignedBody<MemberMachineCertUpdate>,
    },
    #[operation(name = "submitMemberAuthorityUpdated", kind = "mutation", response = TransactionSubmittedOutput, response_variant = "TransactionSubmitted")]
    SubmitMemberAuthorityUpdated {
        domain: DomainId,
        record: SignedBody<MemberAuthorityUpdated>,
    },
    #[operation(name = "getMemberAuthority", kind = "query", response = MemberAuthorityOutput, response_variant = "MemberAuthority")]
    GetMemberAuthority { domain: DomainId, member: UserId },
    #[operation(name = "listMembers", kind = "query", response = MembersOutput, response_variant = "Members")]
    ListMembers { domain: DomainId },
    #[operation(name = "listInvitationsForUser", kind = "query", response = InvitationsOutput, response_variant = "Invitations")]
    ListInvitationsForUser { domain: DomainId, target_user: UserId },
    #[operation(name = "getMemberPower", kind = "query", response = MemberPowerOutput, response_variant = "MemberPower")]
    GetMemberPower { domain: DomainId, member: UserId },
    #[operation(name = "getChainPolicy", kind = "query", response = ChainPolicyOutput, response_variant = "ChainPolicy")]
    GetChainPolicy { domain: DomainId },
    #[operation(name = "registerUser", kind = "mutation", response = TransactionSubmittedOutput, response_variant = "TransactionSubmitted")]
    RegisterUser {
        domain: DomainId,
        record: SignedBody<UserRegistered>,
    },
    #[operation(name = "rotateUserEncryptionKey", kind = "mutation", response = TransactionSubmittedOutput, response_variant = "TransactionSubmitted")]
    RotateUserEncryptionKey {
        domain: DomainId,
        record: SignedBody<UserEncRotated>,
    },
    #[operation(name = "rotateUserRootKey", kind = "mutation", response = TransactionSubmittedOutput, response_variant = "TransactionSubmitted")]
    RotateUserRootKey {
        domain: DomainId,
        record: SignedBody<UserRootRotated>,
    },
    #[operation(name = "linkUserSuccessor", kind = "mutation", response = TransactionSubmittedOutput, response_variant = "TransactionSubmitted")]
    LinkUserSuccessor {
        domain: DomainId,
        record: SignedBody<UserSuccessorLinked>,
    },
    #[operation(name = "revokeUser", kind = "mutation", response = TransactionSubmittedOutput, response_variant = "TransactionSubmitted")]
    RevokeUser {
        domain: DomainId,
        record: SignedBody<UserRevoked>,
    },
    #[operation(name = "registerMachine", kind = "mutation", response = TransactionSubmittedOutput, response_variant = "TransactionSubmitted")]
    RegisterMachine {
        domain: DomainId,
        record: SignedBody<MachineRegistered>,
    },
    #[operation(name = "bindMachine", kind = "mutation", response = TransactionSubmittedOutput, response_variant = "TransactionSubmitted")]
    BindMachine {
        domain: DomainId,
        record: SignedBody<MachineBound>,
    },
    #[operation(name = "unbindMachine", kind = "mutation", response = TransactionSubmittedOutput, response_variant = "TransactionSubmitted")]
    UnbindMachine {
        domain: DomainId,
        record: SignedBody<MachineUnbound>,
    },
    #[operation(name = "createExecution", kind = "mutation", response = TransactionSubmittedOutput, response_variant = "TransactionSubmitted")]
    CreateExecution {
        domain: DomainId,
        record: SignedBody<ExecutionCreated>,
    },
    #[operation(name = "landExecution", kind = "mutation", response = TransactionSubmittedOutput, response_variant = "TransactionSubmitted")]
    LandExecution {
        domain: DomainId,
        record: SignedBody<ExecutionLanded>,
    },
    #[operation(name = "cancelExecution", kind = "mutation", response = TransactionSubmittedOutput, response_variant = "TransactionSubmitted")]
    CancelExecution {
        domain: DomainId,
        record: SignedBody<ExecutionCancelled>,
    },
    #[operation(name = "activateSchema", kind = "mutation", response = TransactionSubmittedOutput, response_variant = "TransactionSubmitted")]
    ActivateSchema {
        domain: DomainId,
        record: SignedBody<SchemaActivated>,
    },
    #[operation(name = "regenesis", kind = "mutation", response = TransactionSubmittedOutput, response_variant = "TransactionSubmitted")]
    Regenesis {
        domain: DomainId,
        record: SignedBody<Regenesis>,
    },
    #[operation(name = "getUser", kind = "query", response = UserOutput, response_variant = "User")]
    GetUser { domain: DomainId, user: UserId },
    #[operation(name = "getMachine", kind = "query", response = MachineOutput, response_variant = "Machine")]
    GetMachine { domain: DomainId, machine: MachineId },
    #[operation(name = "listMachines", kind = "query", response = MachinesListOutput, response_variant = "MachinesList")]
    ListMachines { domain: DomainId },
    #[operation(name = "getExecution", kind = "query", response = ExecutionOutput, response_variant = "Execution")]
    GetExecution {
        domain: DomainId,
        execution: CoordinationExecutionId,
    },
    #[operation(name = "listExecutions", kind = "query", response = ExecutionsListOutput, response_variant = "ExecutionsList")]
    ListExecutions { domain: DomainId },
    #[operation(name = "getSchema", kind = "query", response = SchemaOutput, response_variant = "Schema")]
    GetSchema { domain: DomainId, at: Height },
    #[operation(name = "getSchemaHistory", kind = "query", response = SchemaHistoryOutput, response_variant = "SchemaHistory")]
    GetSchemaHistory { domain: DomainId },
    #[operation(name = "getRegenesis", kind = "query", response = RegenesisOutput, response_variant = "Regenesis")]
    GetRegenesis { domain: DomainId },
}

/// Typed signing input, identical to the generated privileged input.
pub type SignMachineRecordTypedInput = SignMachineRecordInput;

#[expect(
    clippy::disallowed_macros,
    reason = "Aves-generated protocol diagnostics use format!"
)]
mod responses {
    use super::{
        ChainPolicyRecord, ChangeRecord, CoordinationEventId, EnvelopeAddition, ExecutionRecord, InvitationRecord,
        MachineRecord, MemberAuthority, MemberPowerRecord, MemberRecord, MemberValidatorSplitRecord, PublicationRecord,
        Regenesis, SchemaActivated, ShareGrantChanged, SharingNoticeRecord, UserRecord, VerificationReport,
    };
    use serde::{Deserialize, Serialize};

    /// Responses from Yach coordination operations.
    #[aves::bus_responses]
    #[derive(Clone, Debug, Serialize, Deserialize)]
    pub enum YachCoordinationResponse {
        Changes {
            records: Vec<ChangeRecord>,
        },
        Change {
            record: Option<ChangeRecord>,
        },
        SignedMachineRecord {
            signed_bytes: Vec<u8>,
            event_id: CoordinationEventId,
        },
        ShareGrants {
            records: Vec<ShareGrantChanged>,
        },
        Publications {
            records: Vec<PublicationRecord>,
        },
        Publication {
            record: Option<PublicationRecord>,
        },
        EnvelopeAdditions {
            records: Vec<EnvelopeAddition>,
        },
        VerificationReports {
            records: Vec<VerificationReport>,
        },
        TransactionSubmitted {
            event_id: CoordinationEventId,
        },
        Members {
            records: Vec<MemberRecord>,
        },
        MemberAuthority {
            authority: Option<MemberAuthority>,
        },
        Invitations {
            records: Vec<InvitationRecord>,
        },
        SharingNotices {
            records: Vec<SharingNoticeRecord>,
        },
        SharingNotice {
            record: Option<SharingNoticeRecord>,
        },
        MemberPower {
            power: Option<MemberPowerRecord>,
            split: Option<MemberValidatorSplitRecord>,
        },
        ChainPolicy {
            policy: Option<ChainPolicyRecord>,
        },
        User {
            record: Option<UserRecord>,
        },
        Machine {
            record: Option<MachineRecord>,
        },
        MachinesList {
            records: Vec<MachineRecord>,
        },
        Execution {
            record: Option<ExecutionRecord>,
        },
        ExecutionsList {
            records: Vec<ExecutionRecord>,
        },
        Schema {
            record: Option<SchemaActivated>,
        },
        SchemaHistory {
            records: Vec<SchemaActivated>,
        },
        Regenesis {
            record: Option<Regenesis>,
        },
    }
}

pub use responses::{
    ChainPolicyOutput, ChangeOutput, ChangesOutput, EnvelopeAdditionsOutput, ExecutionOutput, ExecutionsListOutput,
    InvitationsOutput, MachineOutput, MachinesListOutput, MemberAuthorityOutput, MemberPowerOutput, MembersOutput,
    PublicationOutput, PublicationsOutput, RegenesisOutput, SchemaHistoryOutput, SchemaOutput, ShareGrantsOutput,
    SharingNoticeOutput, SharingNoticesOutput, SignedMachineRecordOutput, TransactionSubmittedOutput, UserOutput,
    VerificationReportsOutput, YachCoordinationResponse,
};

/// Signed bytes and their durable event identity.
pub type CoordinationSigned = SignedMachineRecordOutput;
