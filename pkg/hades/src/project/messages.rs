use aves::auth::MachineIssuerId;
use aves::bus::BusRpcContext;
use aves::coordination::{
    BlobHash, CoordinationEventId, DomainId, InvitationId, MachineId, PublicKey, SignedBody, UserId,
};
use aves::flow::{FlowDefinition, FlowExecutionId, FlowId, FlowTimestamp};
use corv::{DiscussSessionId, SessionLaunchConfig};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::PathBuf;
use tokio::sync::oneshot;
use uuid::Uuid;

use super::canvas::ProjectCanvasContext;
use super::delegation::DelegationManifest;
use super::doc_inspector::ProjectVaultSelection;
use super::domain::ProjectDomain;
use super::received_reviews::{ReceivedReviewNote, ReceivedReviewSeen};
use super::remote_build::{AdmissionRecord, RemoteReportNotice};
use super::routine_sources::{
    AnnounceRoutineSourceAction, RoutineSourceKind, RoutineSourcePair, RoutineSourcePulse, RoutineSourceSelector,
};
use super::scripts::{CanvasTab, ProjectCanvasScripts, ScriptSurface};
use super::sonya_session::{EnsureMode, SonyaScope};
use super::transfer::PublishedRepositoryPack;
use super::types::{
    CaptureCompleter, FileEvidenceAttempt, LandedSnapshotBinding, ProjectError, ProjectMachineKind,
    ProjectWorkspaceIntent, SessionMessageDestination, SharingAcceptanceEvidence, SharingDecisionEvidence,
    SharingInvitationReceipt, SharingInvitationResponse,
};
use super::workbooks::{WorkbookFileRef, WorkbookFileRole, WorkbookLevel};
use crate::coordination::{
    ChangeRegistered, MachineBound, MachineUnbound, ScopedPublicationKey, ShareScope, SharingNoticeKey,
};
use crate::ticket::FileReviewVerdict;
use crate::utils::broadcast_selector::BroadcastSelector;

use crate::enclave::certificates::{Anchor, RotationLink};
use crate::project::workspace::WorkspaceCancelMode;
use crate::tasks::TaskId;
use crate::ticket::CollaboratorArtifact;
use crate::ticket::{BuildOutputFrame, BuildTarget, ProjectId, TicketId};
use crate::user::WorkshopRoom;

/// Project actor request routed over the application bus.
pub struct ProjectRequest {
    pub payload: ProjectRequestPayload,
    pub reply_to: oneshot::Sender<Result<ProjectResponse, ProjectError>>,
}

/// Terminal landing decision Ticket hands to Project for one execution.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum LandingOutcome {
    Accepted,
    Discarded,
}

/// Progress of the existing landed-workspace release boundary.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum LandedReleaseStatus {
    Released,
    NotYetReleased,
    Refused { reason: LandedReleaseRefusal },
}

/// Expected reasons a landed workspace cannot be released for merge-back.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum LandedReleaseRefusal {
    IdentityMismatch,
    IntentMissing,
    PhaseTipMoved,
}

/// A location Ticket records before applying a merge.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DirectMergeLocation {
    pub worktree_id: Uuid,
    pub managed_parent: PathBuf,
    pub worktree_path: PathBuf,
}

/// Topology of the direct return.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum DirectMergeShape {
    FastForward,
    Merge,
}

/// Result at the caller's pinned location.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum DirectMergeRefusal {
    CheckoutDirty,
    Unsafe,
    RefMoved,
    StateUnknown,
}

/// Result at the caller's pinned location.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum DirectMergeResult {
    Merged {
        tip: String,
        shape: DirectMergeShape,
        location: DirectMergeLocation,
    },
    UpToDate {
        tip: String,
        location: DirectMergeLocation,
    },
    #[serde(rename_all = "camelCase")]
    Conflict {
        location: DirectMergeLocation,
        destination_tip: String,
        phase_tip: String,
    },
    Refused {
        refusal: DirectMergeRefusal,
        location: DirectMergeLocation,
    },
}

/// Frozen execution disposition forwarded to the original executor for signing.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum DelegatedDisposition {
    Accepted {
        blob_uri: String,
        blob_hash: BlobHash,
        schema_version: u32,
    },
    Cancelled {
        retained_hash: BlobHash,
        discard_after: u64,
        expires_at: u64,
    },
}

/// Exact signed machine effect returned by the original executor.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SignedEffect {
    pub signed_bytes: Vec<u8>,
    pub event_id: CoordinationEventId,
}

/// The relationship explicitly selected for an authenticated machine.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ConnectionIntent {
    SameUser,
    Sharing,
}

/// A persisted association between a scope and Sonya's conversation.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SonyaScopeSession {
    pub scope: SonyaScope,
    pub provider: String,
    pub session_id: DiscussSessionId,
}

/// A durable Workshop researcher conversation.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ResearcherSession {
    pub researcher_id: String,
    pub name: String,
    pub session_id: DiscussSessionId,
    pub provider: String,
}

/// A running delegation executed by this machine.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ExecutorDelegation {
    pub delegation_id: Uuid,
    pub execution_id: FlowExecutionId,
    pub controller: MachineIssuerId,
    pub project_id: String,
}

// Keep the map's type arguments out of the bus macro's field splitting.
type BuildAnswers = BTreeMap<String, String>;

/// Public project operations and an internal validation operation.
#[aves::bus_requests(
    marker = ProjectDomain,
    context = BusRpcContext,
    root_error = ProjectError,
    domain_error = ProjectError
)]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ProjectRequestPayload {
    /// Publish only the reduced collaborator artifact assembled by Ticket.
    #[privileged(reason = "only the internal archive lifecycle may publish collaborator artifacts")]
    #[serde(skip)]
    PublishCollaboratorChange { artifact: CollaboratorArtifact },
    /// Purge preserved staging only after the ticket artifact is indexed.
    #[privileged(reason = "only the internal archive lifecycle may purge staging")]
    #[serde(skip)]
    PurgePreservedSource { ticket_id: TicketId },
    /// Prepare and retain the owner's private archive change.
    #[privileged(reason = "only internal archive lifecycle may register private changes")]
    #[serde(skip)]
    RegisterPrivateArchive {
        ticket_id: TicketId,
        content_digest: String,
        change_id: Uuid,
        format_version: u32,
    },
    /// Persist a change association and enqueue chain registration.
    #[privileged(reason = "only internal archive lifecycle may register changes")]
    #[serde(skip)]
    RegisterArchiveChange {
        ticket_id: TicketId,
        kind: String,
        content_digest: String,
        record: ChangeRegistered,
    },
    /// Read the immutable file from the current stage landing.
    #[privileged(reason = "Only the user's viewer may read landed file content")]
    #[serde(skip)]
    ReadLandedFile {
        ticket_id: TicketId,
        stage_number: u32,
        path: PathBuf,
    },
    /// Attribute a viewer snapshot only when it carries its landed source binding.
    #[privileged(reason = "Only the user's file viewer may read landed task attribution")]
    #[serde(skip)]
    ReadLandedAttribution {
        ticket_id: TicketId,
        stage_number: u32,
        path: PathBuf,
        snapshot: String,
        binding: Option<LandedSnapshotBinding>,
    },
    /// Read the recorded landed basis or one bound running attempt.
    #[privileged(reason = "Only the user's viewer may read landed review content")]
    #[serde(skip)]
    ReadReviewBasis {
        ticket_id: TicketId,
        project_id: String,
        attempts: Vec<FileEvidenceAttempt>,
    },
    /// Read a path only for a pair issued by the ticket's review basis.
    #[privileged(reason = "Only the user's viewer may read landed review content")]
    #[serde(skip)]
    ReadReviewFileDiff {
        ticket_id: TicketId,
        project_id: String,
        path: String,
        base_commit: String,
        landed_commit: String,
        running: Option<FileEvidenceAttempt>,
    },
    /// Queue a text message to an eligible session in the caller's project.
    #[operation(name = "queueSessionMessage", kind = "mutation", response = SessionMessageResultOutput, response_variant = "SessionMessageResult")]
    QueueSessionMessage {
        text: String,
        destination: SessionMessageDestination,
    },
    /// Caller facts bound by the request adapter, never supplied by an agent.
    #[serde(skip)]
    AttributedQueueSessionMessage {
        issuer: MachineIssuerId,
        subject: String,
        text: String,
        destination: SessionMessageDestination,
    },
    /// Reserve or launch the scope's conversation; the provider is pinned on creation.
    #[operation(name = "ensureSonyaScopeSession", kind = "mutation", response = SonyaScopeSessionEnsuredOutput, response_variant = "SonyaScopeSessionEnsured")]
    EnsureSonyaScopeSession {
        scope: SonyaScope,
        mode: EnsureMode,
        provider: String,
        tooling: SessionLaunchConfig,
    },
    /// Prepare the first-touch Hello World ticket and launch its current stage.
    #[operation(name = "prepareHelloWorld", kind = "mutation", response = HelloWorldPreparedOutput, response_variant = "HelloWorldPrepared")]
    PrepareHelloWorld {},
    /// List all current scope associations.
    #[operation(name = "listSonyaScopeSessions", kind = "query", response = SonyaScopeSessionsListedOutput, response_variant = "SonyaScopeSessionsListed")]
    ListSonyaScopeSessions {},
    /// List durable Workshop researcher conversations.
    #[operation(name = "listResearcherSessions", kind = "query", response = ResearcherSessionsListedOutput, response_variant = "ResearcherSessionsListed")]
    ListResearcherSessions {},
    /// Find the owning scope for a conversation, if associated.
    #[operation(name = "getSonyaScopeForSession", kind = "query", response = SonyaScopeForSessionFoundOutput, response_variant = "SonyaScopeForSessionFound")]
    GetSonyaScopeForSession { session_id: DiscussSessionId },
    #[operation(name = "enableProjectSharing", kind = "mutation", response = ProjectSharingReadOutput, response_variant = "ProjectSharingRead")]
    EnableProjectSharing { project_id: String },
    #[operation(name = "readProjectSharing", kind = "query", response = ProjectSharingReadOutput, response_variant = "ProjectSharingRead")]
    ReadProjectSharing { project_id: String },
    #[operation(name = "inviteSharingMember", kind = "mutation", response = SharingMemberInvitedOutput, response_variant = "SharingMemberInvited")]
    InviteSharingMember {
        project_id: String,
        expected_peer: MachineIssuerId,
    },
    #[operation(name = "listSharingAcceptances", kind = "query", response = SharingAcceptancesListedOutput, response_variant = "SharingAcceptancesListed")]
    ListSharingAcceptances { project_id: String },
    #[operation(name = "decideSharingMember", kind = "mutation", response = SharingMemberDecisionOutput, response_variant = "SharingMemberDecision")]
    DecideSharingMember {
        project_id: String,
        invitation_id: InvitationId,
        target_user: UserId,
        approve: bool,
    },
    #[operation(name = "removeSharingMember", kind = "mutation", response = SharingMemberRemovedOutput, response_variant = "SharingMemberRemoved")]
    RemoveSharingMember { project_id: String, member: UserId },
    #[operation(name = "setMemberPower", kind = "mutation", response = SharingMemberPowerSetOutput, response_variant = "SharingMemberPowerSet")]
    SetMemberPower {
        project_id: String,
        member: UserId,
        total: u64,
    },
    #[operation(name = "setChainPolicy", kind = "mutation", response = SharingChainPolicySetOutput, response_variant = "SharingChainPolicySet")]
    SetChainPolicy { project_id: String, rules_version: u32 },
    #[operation(name = "registerMemberMachine", kind = "mutation", response = MemberMachineRegisteredOutput, response_variant = "MemberMachineRegistered")]
    RegisterMemberMachine { project_id: String },
    #[operation(name = "setMyValidatorSplit", kind = "mutation", response = MyValidatorSplitSetOutput, response_variant = "MyValidatorSplitSet")]
    SetMyValidatorSplit {
        project_id: String,
        parts: Vec<(MachineId, u32)>,
    },
    #[operation(name = "readMyCollectiveParticipation", kind = "query", response = MyCollectiveParticipationReadOutput, response_variant = "MyCollectiveParticipationRead")]
    ReadMyCollectiveParticipation { project_id: String },
    #[operation(name = "setShareGrant", kind = "mutation", response = ShareGrantSetOutput, response_variant = "ShareGrantSet")]
    SetShareGrant {
        project_id: String,
        recipient: UserId,
        scope: ShareScope,
        revoke: bool,
    },
    /// Discover committed collaborator changes currently granted to the authenticated machine.
    #[operation(name = "listSharedChanges", kind = "query", response = SharedChangesListedOutput, response_variant = "SharedChangesListed")]
    ListSharedChanges {
        collective_domain: DomainId,
        requester: MachineIssuerId,
    },
    /// Open a committed collaborator change descriptor.
    #[operation(name = "openSharedChange", kind = "query", response = SharedChangeOpenedOutput, response_variant = "SharedChangeOpened")]
    OpenSharedChange {
        collective_domain: DomainId,
        change_id: Uuid,
        requester: MachineIssuerId,
    },
    /// Read the committed recipient envelope for a collaborator change.
    #[operation(name = "readSharedChangeEnvelope", kind = "query", response = SharedChangeEnvelopeReadOutput, response_variant = "SharedChangeEnvelopeRead")]
    ReadSharedChangeEnvelope {
        collective_domain: DomainId,
        change_id: Uuid,
        requester: MachineIssuerId,
    },
    #[operation(name = "listSharedStories", kind = "query", response = SharedStoriesListedOutput, response_variant = "SharedStoriesListed")]
    ListSharedStories {
        collective_domain: DomainId,
        requester: MachineIssuerId,
    },
    #[operation(name = "openSharedStory", kind = "query", response = SharedStoryOpenedOutput, response_variant = "SharedStoryOpened")]
    OpenSharedStory {
        requester: MachineIssuerId,
        key: ScopedPublicationKey,
    },
    #[operation(name = "readSharedRecipientEnvelope", kind = "query", response = SharedRecipientEnvelopeReadOutput, response_variant = "SharedRecipientEnvelopeRead")]
    ReadSharedRecipientEnvelope {
        requester: MachineIssuerId,
        key: ScopedPublicationKey,
        record_root: BlobHash,
    },
    #[operation(name = "listReceivedStories", kind = "query", response = ReceivedStoriesListedOutput, response_variant = "ReceivedStoriesListed")]
    ListReceivedStories { project_id: String },
    #[operation(name = "listReceivedStoryNotices", kind = "query", response = ReceivedStoryNoticesListedOutput, response_variant = "ReceivedStoryNoticesListed")]
    ListReceivedStoryNotices,
    #[operation(name = "dismissReceivedStoryNotice", kind = "mutation", response = ReceivedStoryNoticeDismissedOutput, response_variant = "ReceivedStoryNoticeDismissed")]
    DismissReceivedStoryNotice {
        key: ScopedPublicationKey,
        execution_id: FlowExecutionId,
    },
    #[operation(name = "openReceivedStory", kind = "query", response = ReceivedStoryOpenedOutput, response_variant = "ReceivedStoryOpened")]
    OpenReceivedStory {
        key: ScopedPublicationKey,
        execution_id: FlowExecutionId,
    },
    #[operation(name = "deleteReceivedStory", kind = "mutation", response = ReceivedStoryDeletedOutput, response_variant = "ReceivedStoryDeleted")]
    DeleteReceivedStory {
        key: ScopedPublicationKey,
        execution_id: FlowExecutionId,
    },
    /// Read local received-review state.
    #[privileged(reason = "received review drafts are available only to the user")]
    #[serde(skip)]
    ReadReceivedReview { domain: DomainId, change_id: Uuid },
    /// Accept received files and optionally add file notes.
    #[privileged(reason = "only the user may review received changes")]
    #[serde(skip)]
    AcceptReceivedReviewFiles {
        domain: DomainId,
        change_id: Uuid,
        seen: ReceivedReviewSeen,
        paths: Vec<String>,
        note: Option<String>,
    },
    /// Add an anchored note to a received review.
    #[privileged(reason = "only the user may review received changes")]
    #[serde(skip)]
    AddReceivedReviewNote {
        domain: DomainId,
        change_id: Uuid,
        seen: ReceivedReviewSeen,
        note: ReceivedReviewNote,
    },
    /// Submit a received review.
    #[privileged(reason = "only the user may submit received reviews")]
    #[serde(skip)]
    SubmitReceivedReview {
        domain: DomainId,
        change_id: Uuid,
        seen: ReceivedReviewSeen,
        verdict: FileReviewVerdict,
        summary: String,
    },
    /// Retry a refused received-review registration.
    #[privileged(reason = "only the user may retry received-review registration")]
    #[serde(skip)]
    RetryReceivedReviewRegistration { registration_id: Uuid },
    /// List collaborator changes available in a shared project.
    #[operation(name = "listReceivedChanges", kind = "query", response = ReceivedChangesListedOutput, response_variant = "ReceivedChangesListed")]
    ListReceivedChanges { project_id: String },
    /// Fetch and verify a collaborator change.
    #[operation(name = "openReceivedChange", kind = "query", response = ReceivedChangeOpenedOutput, response_variant = "ReceivedChangeOpened")]
    OpenReceivedChange { project_id: String, change_id: Uuid },
    /// Read the verified collaborator artifact.
    #[operation(name = "readReceivedChange", kind = "query", response = ReceivedChangeReadOutput, response_variant = "ReceivedChangeRead")]
    ReadReceivedChange { project_id: String, change_id: Uuid },
    /// Dismiss a collaborator change notice.
    #[operation(name = "dismissReceivedChangeNotice", kind = "mutation", response = ReceivedChangeNoticeDismissedOutput, response_variant = "ReceivedChangeNoticeDismissed")]
    DismissReceivedChangeNotice { project_id: String, change_id: Uuid },
    /// Delete a locally cached collaborator change.
    #[operation(name = "deleteReceivedChange", kind = "mutation", response = ReceivedChangeDeletedOutput, response_variant = "ReceivedChangeDeleted")]
    DeleteReceivedChange { project_id: String, change_id: Uuid },
    #[operation(name = "readSharingIdentity", kind = "query", response = SharingIdentityReadOutput, response_variant = "SharingIdentityRead")]
    ReadSharingIdentity,
    #[operation(name = "deliverSharingInvitation", kind = "mutation", response = SharingInvitationDeliveredOutput, response_variant = "SharingInvitationDelivered")]
    DeliverSharingInvitation { receipt: SharingInvitationReceipt },
    #[operation(name = "deliverSharingDecision", kind = "mutation", response = SharingDecisionDeliveredOutput, response_variant = "SharingDecisionDelivered")]
    DeliverSharingDecision {
        owner_peer: MachineIssuerId,
        decision: SharingDecisionEvidence,
    },
    #[operation(name = "submitSharingAcceptance", kind = "mutation", response = SharingAcceptanceSubmittedOutput, response_variant = "SharingAcceptanceSubmitted")]
    SubmitSharingAcceptance {
        requester: MachineIssuerId,
        acceptance: SharingAcceptanceEvidence,
    },
    #[operation(name = "readAddressedSharingStatus", kind = "query", response = AddressedSharingStatusReadOutput, response_variant = "AddressedSharingStatusRead")]
    ReadAddressedSharingStatus {
        requester: MachineIssuerId,
        domain: DomainId,
        target_user: UserId,
        invitation_id: InvitationId,
    },
    #[operation(name = "respondToSharingInvitation", kind = "mutation", response = SharingInvitationRespondedOutput, response_variant = "SharingInvitationResponded")]
    RespondToSharingInvitation {
        notice_key: SharingNoticeKey,
        expected_revision: i64,
        response: SharingInvitationResponse,
    },
    #[operation(name = "listSharingReceipts", kind = "query", response = SharingReceiptsListedOutput, response_variant = "SharingReceiptsListed")]
    ListSharingReceipts {},
    /// Authenticated caller attribution added by Project's request adapter, never by the client.
    #[serde(skip)]
    AttributedSharingResponse {
        issuer: MachineIssuerId,
        notice_key: SharingNoticeKey,
        expected_revision: i64,
        response: SharingInvitationResponse,
    },
    #[privileged(reason = "Only local user actions may select and confirm a pairing relationship")]
    #[serde(skip)]
    ConfirmConnection {
        peer: MachineIssuerId,
        intent: ConnectionIntent,
    },
    #[privileged(reason = "Only the Workshop domain may provision its application-owned researcher projects")]
    #[serde(skip)]
    EnsureResearcherProject { room: WorkshopRoom },
    #[privileged(reason = "Only the local Discuss bridge may report a definitively missing provider session")]
    #[serde(skip)]
    ReplaceMissingResearcherSession { session_id: DiscussSessionId },
    #[operation(name = "readPairingBundle", kind = "mutation", response = PairingBundleReadOutput, response_variant = "PairingBundleRead")]
    ReadPairingBundle {
        requester: MachineIssuerId,
        machine_key: PublicKey,
        encryption_key: PublicKey,
        sonya_key: PublicKey,
    },
    #[privileged(reason = "Only a confirmed local pairing action may stage identity adoption")]
    #[serde(skip)]
    StagePairingAdoption { source_machine: MachineIssuerId },
    /// Start the local post-pair import; this never changes the pairing exchange.
    #[privileged(reason = "Only the user may import a paired profile")]
    #[serde(skip)]
    ImportPairedProfile {
        peer: MachineIssuerId,
        mappings: Vec<super::profile_history_transfer::ProjectMapping>,
    },
    /// Read projects available from a confirmed same-user peer before selecting mappings.
    #[privileged(reason = "Only the user's import screen reads a paired machine's projects")]
    #[serde(skip)]
    #[operation(name = "listPairedProjects", kind = "query", response = PairedProjectsListedOutput, response_variant = "PairedProjectsListed")]
    ListPairedProjects { peer: MachineIssuerId },
    #[privileged(reason = "Only an explicit user action may remove a machine")]
    #[serde(skip)]
    StartMachineRemoval { machine: MachineIssuerId },
    #[privileged(reason = "Only local settings may inspect machine removal progress")]
    #[serde(skip)]
    ListMachineRemovals,
    #[privileged(reason = "Only local settings may inspect rotation delivery progress")]
    #[serde(skip)]
    ListRotationDeliveries,
    #[privileged(reason = "Project's startup work begins only when the runtime starts the domain")]
    #[serde(skip)]
    StartRuntime,
    #[privileged(reason = "Project's runtime stops its source workers")]
    #[serde(skip)]
    StopRuntime,
    #[operation(name = "applyMachineUnbinding", kind = "mutation", response = MachineUnbindingAppliedOutput, response_variant = "MachineUnbindingApplied")]
    ApplyMachineUnbinding { unbinding: SignedBody<MachineUnbound> },
    #[operation(name = "applyRotatedCertificates", kind = "mutation", response = RotatedCertificatesAppliedOutput, response_variant = "RotatedCertificatesApplied")]
    ApplyRotatedCertificates {
        link: SignedBody<RotationLink>,
        anchor: Anchor,
        bindings: Vec<SignedBody<MachineBound>>,
        unbindings: Vec<SignedBody<MachineUnbound>>,
    },
    #[operation(name = "createProject", kind = "mutation", response = ProjectCreatedOutput, response_variant = "ProjectCreated")]
    CreateProject { root_path: String },
    #[operation(name = "registerKnownProject", kind = "mutation", response = KnownProjectRegisteredOutput, response_variant = "KnownProjectRegistered")]
    RegisterKnownProject {
        project_id: String,
        name: String,
        machine_kind: ProjectMachineKind,
        comparison_base: Option<String>,
    },
    #[privileged(reason = "Only the user may authorize a project root on this machine")]
    #[serde(skip)]
    BindProjectRoot {
        project_id: String,
        root_path: Option<PathBuf>,
    },
    #[privileged(reason = "Only the user may choose the project's logo on this machine")]
    #[serde(skip)]
    SetProjectLogo {
        project_id: String,
        logo_path: Option<PathBuf>,
    },
    #[privileged(reason = "Only the user may choose where build logs are written")]
    #[serde(skip)]
    SetBuildLogDir {
        project_id: String,
        log_dir: Option<String>,
    },
    #[privileged(reason = "Only the user may remove a machine-local project binding")]
    #[serde(skip)]
    UnbindProject { project_id: String },
    #[privileged(reason = "Only the user may archive or restore a project on this machine")]
    #[serde(skip)]
    SetProjectArchived { project_id: String, archived: bool },
    #[privileged(reason = "Only the user may switch the branch checked out in the project folder")]
    #[serde(skip)]
    CheckOutBranch { project_id: String, branch: String },
    #[privileged(reason = "Only the user may create and check out a branch in the project folder")]
    #[serde(skip)]
    CreateBranch {
        project_id: String,
        branch: String,
        from: String,
    },
    #[privileged(reason = "Only the user may delete a branch in the project folder")]
    #[serde(skip)]
    DeleteBranch { project_id: String, branch: String },
    #[privileged(reason = "Only the user may change the project's comparison base")]
    #[serde(skip)]
    SetComparisonBase { project_id: String, branch: Option<String> },
    #[operation(
        name = "renameProject",
        kind = "mutation",
        response = ProjectRenamedOutput,
        response_variant = "ProjectRenamed"
    )]
    RenameProject { project_id: String, name: String },
    /// Saves the project's one top-to-bottom ticket order; tickets not named follow it in listing order.
    #[operation(
        name = "setProjectTicketOrder",
        kind = "mutation",
        response = ProjectTicketOrderSetOutput,
        response_variant = "ProjectTicketOrderSet"
    )]
    SetProjectTicketOrder {
        project_id: String,
        ticket_ids: Vec<TicketId>,
    },
    /// The project's saved ticket order, archived tickets left out.
    #[operation(
        name = "listProjectTicketOrder",
        kind = "query",
        response = ProjectTicketOrderListedOutput,
        response_variant = "ProjectTicketOrderListed"
    )]
    ListProjectTicketOrder { project_id: String },
    #[operation(
        name = "listProjects",
        kind = "query",
        response = ProjectsListedOutput,
        response_variant = "ProjectsListed"
    )]
    ListProjects,
    /// List ordinary project identities without local paths for same-user transfer.
    #[operation(name = "listKnownProjects", kind = "query", response = KnownProjectsListedOutput, response_variant = "KnownProjectsListed")]
    ListKnownProjects,
    /// Read only portable preferences for a paired profile transfer.
    #[operation(name = "readPortableSettings", kind = "query", response = PortableSettingsReadOutput, response_variant = "PortableSettingsRead")]
    ReadPortableSettings {},
    #[operation(
        name = "getProject",
        kind = "query",
        response = ProjectFoundOutput,
        response_variant = "ProjectFound"
    )]
    GetProject { project_id: String },
    /// Read the host's saved project logo without including it in project listings.
    #[operation(name = "readLogo", kind = "query", response = ProjectLogoReadOutput, response_variant = "ProjectLogoRead")]
    ReadLogo { project_id: String },
    /// Read the project's commit-message guidance.
    #[operation(name = "getCommitInstructions", kind = "query", response = CommitInstructionsReadOutput, response_variant = "CommitInstructionsRead")]
    GetCommitInstructions { project_id: String },
    /// Save commit-message guidance; empty text clears it.
    #[privileged(reason = "Only the user may change project commit instructions")]
    #[serde(skip)]
    SetCommitInstructions { project_id: String, text: String },
    /// Read the machine-local vault registration without opening it.
    #[operation(name = "getProjectVault", kind = "query", response = ProjectVaultFoundOutput, response_variant = "ProjectVaultFound")]
    GetProjectVault { project_id: String },
    /// Preview applicable instruction files for a project folder.
    #[operation(name = "listProjectInstructions", kind = "query", response = ProjectInstructionsListedOutput, response_variant = "ProjectInstructionsListed")]
    ListProjectInstructions {
        project_id: String,
        folder: Option<PathBuf>,
    },
    /// Read one project instruction file.
    #[operation(name = "readProjectInstruction", kind = "query", response = ProjectInstructionReadOutput, response_variant = "ProjectInstructionRead")]
    ReadProjectInstruction { project_id: String, path: PathBuf },
    /// List workbooks: omit both filters for every global and project workbook, set `level` and/or `projectId` to
    /// narrow. Each file carries its size, and files that can no longer be read are marked broken.
    #[operation(name = "listWorkbooks", kind = "query", response = WorkbooksListedOutput, response_variant = "WorkbooksListed")]
    ListWorkbooks {
        #[serde(default)]
        level: Option<WorkbookLevel>,
        #[serde(default)]
        project_id: Option<String>,
    },
    /// Create (omit workbookId) or edit a workbook: name `projectId` for a project workbook, omit it for a global
    /// one. Docs give a vault location (omit `vault` for the personal vault) and a vault-relative path; exemplars give
    /// a project location and a path relative to that project's folder (a project workbook's own project only).
    /// Files are replaced in the given order.
    #[operation(name = "saveWorkbook", kind = "mutation", response = WorkbookSavedOutput, response_variant = "WorkbookSaved")]
    SaveWorkbook {
        #[serde(default)]
        project_id: Option<String>,
        #[serde(default)]
        workbook_id: Option<Uuid>,
        name: String,
        #[serde(default)]
        description: String,
        #[serde(default)]
        files: Vec<WorkbookFileRef>,
    },
    /// Delete a global or project workbook; tasks naming it then resolve to nothing.
    #[operation(name = "deleteWorkbook", kind = "mutation", response = WorkbookDeletedOutput, response_variant = "WorkbookDeleted")]
    DeleteWorkbook { workbook_id: Uuid },
    /// Set which workbooks hold one vault document, among one project's workbooks (or every global and project
    /// workbook when omitted).
    #[operation(name = "setDocumentWorkbooks", kind = "mutation", response = DocumentWorkbooksSetOutput, response_variant = "DocumentWorkbooksSet")]
    SetDocumentWorkbooks {
        #[serde(default)]
        project_id: Option<String>,
        #[serde(default)]
        vault: Option<String>,
        path: String,
        workbook_ids: Vec<Uuid>,
    },
    /// Return the full text of every file behind the given workbook ids, each file once. Global workbooks always
    /// resolve; project workbooks only when `projectId` names their project.
    #[operation(name = "resolveWorkbooks", kind = "query", response = WorkbooksResolvedOutput, response_variant = "WorkbooksResolved")]
    ResolveWorkbooks {
        #[serde(default)]
        project_id: Option<String>,
        workbook_ids: Vec<String>,
    },
    /// Map a picked absolute path onto a workbook file: docs inside a known vault, exemplars inside the named
    /// project's folder (any project's when omitted).
    #[operation(name = "locateWorkbookFile", kind = "query", response = WorkbookFileLocatedOutput, response_variant = "WorkbookFileLocated")]
    LocateWorkbookFile {
        #[serde(default)]
        project_id: Option<String>,
        role: WorkbookFileRole,
        path: PathBuf,
    },
    /// Inspect a document retrieved from the selected vault.
    #[operation(name = "inspectProjectDoc", kind = "query", response = ProjectDocInspectedOutput, response_variant = "ProjectDocInspected")]
    InspectProjectDoc {
        project_id: String,
        vault: ProjectVaultSelection,
        path: PathBuf,
    },
    /// Copy a note to the other vault as an explicit user action.
    #[privileged(reason = "Only the user may promote a note between vaults")]
    #[serde(skip)]
    PromoteVaultNote {
        project_id: String,
        source: ProjectVaultSelection,
        path: String,
        target: ProjectVaultSelection,
    },
    /// Only the user may change the project vault location.
    #[privileged(reason = "Only the user may select a project vault root")]
    #[serde(skip)]
    SetProjectVaultRoot { project_id: String, root: Option<PathBuf> },
    /// Authorizes a build for the authenticated assigned executor.
    #[operation(name = "authorizeBuildRun", kind = "mutation", response = BuildRunAuthorizedOutput, response_variant = "BuildRunAuthorized")]
    AuthorizeBuildRun {
        requester: MachineIssuerId,
        delegation_id: Uuid,
        execution_id: FlowExecutionId,
        build_id: Option<Uuid>,
        build_name: Option<String>,
        #[serde(default)]
        session_id: Option<DiscussSessionId>,
        #[serde(default)]
        answers: BuildAnswers,
        #[serde(default)]
        target: Option<BuildTarget>,
    },
    /// Admit an authority record at the executor.
    #[operation(name = "admitRemoteBuild", kind = "mutation", response = RemoteBuildAdmittedOutput, response_variant = "RemoteBuildAdmitted")]
    AdmitRemoteBuild { requester: String, record: AdmissionRecord },
    /// Confirm the authority's admission state.
    #[operation(name = "confirmRemoteBuildAdmission", kind = "query", response = RemoteBuildAdmissionConfirmedOutput, response_variant = "RemoteBuildAdmissionConfirmed")]
    ConfirmRemoteBuildAdmission { requester: String, run_id: Uuid },
    /// Begin staging a previously admitted build.
    #[operation(name = "beginRemoteBuildStaging", kind = "mutation", response = RemoteBuildStagingBegunOutput, response_variant = "RemoteBuildStagingBegun")]
    BeginRemoteBuildStaging { requester: String, run_id: Uuid },
    /// Append a workspace staging chunk.
    #[operation(name = "stageRemoteBuildChunk", kind = "mutation", response = RemoteBuildChunkStagedOutput, response_variant = "RemoteBuildChunkStaged")]
    StageRemoteBuildChunk {
        requester: String,
        run_id: Uuid,
        offset: u64,
        bytes: Vec<u8>,
    },
    /// Complete workspace staging.
    #[operation(name = "completeRemoteBuildStaging", kind = "mutation", response = RemoteBuildStagingCompletedOutput, response_variant = "RemoteBuildStagingCompleted")]
    CompleteRemoteBuildStaging {
        requester: String,
        run_id: Uuid,
        total_length: u64,
        digest: String,
    },
    /// Start a staged build.
    #[operation(name = "startRemoteBuild", kind = "mutation", response = RemoteBuildStartedOutput, response_variant = "RemoteBuildStarted")]
    StartRemoteBuild { requester: String, run_id: Uuid },
    /// Abandon a staged build.
    #[operation(name = "abandonRemoteBuild", kind = "mutation", response = RemoteBuildAbandonedOutput, response_variant = "RemoteBuildAbandoned")]
    AbandonRemoteBuild { requester: String, run_id: Uuid },
    /// Read a build and its output streams.
    #[operation(name = "readRemoteBuild", kind = "query", response = RemoteBuildReadOutput, response_variant = "RemoteBuildRead")]
    ReadRemoteBuild {
        requester: String,
        run_id: Uuid,
        stdout_from: u64,
        stderr_from: u64,
        limit: u32,
    },
    /// Request cancellation of a build.
    #[operation(name = "cancelRemoteBuild", kind = "mutation", response = RemoteBuildCancelAnsweredOutput, response_variant = "RemoteBuildCancelAnswered")]
    CancelRemoteBuild { requester: String, run_id: Uuid },
    /// Release a completed build.
    #[operation(name = "releaseRemoteBuild", kind = "mutation", response = RemoteBuildReleasedOutput, response_variant = "RemoteBuildReleased")]
    ReleaseRemoteBuild { requester: String, run_id: Uuid },
    /// Report output and state to the authority.
    #[operation(name = "reportRemoteBuild", kind = "mutation", response = RemoteBuildReportedOutput, response_variant = "RemoteBuildReported")]
    ReportRemoteBuild {
        requester: String,
        run_id: Uuid,
        frames: Vec<BuildOutputFrame>,
        notice: Option<RemoteReportNotice>,
    },
    /// Run a build in the delegated source workspace.
    #[operation(name = "runDelegatedWorkspaceBuild", kind = "mutation", response = DelegatedWorkspaceBuildAcceptedOutput, response_variant = "DelegatedWorkspaceBuildAccepted")]
    RunDelegatedWorkspaceBuild { requester: String, record: AdmissionRecord },
    /// List machines available as build targets.
    #[operation(name = "listBuildTargets", kind = "query", response = BuildTargetsListedOutput, response_variant = "BuildTargetsListed")]
    ListBuildTargets {},
    #[privileged(reason = "Ticket records authoritative build admission")]
    #[serde(skip)]
    RecordBuildAdmission { record: AdmissionRecord },
    #[privileged(reason = "Ticket dispatches an admitted build")]
    #[serde(skip)]
    DispatchRemoteBuild {
        run_id: Uuid,
        #[serde(default)]
        record: Option<AdmissionRecord>,
    },
    #[privileged(reason = "Ticket requests cancellation of an admitted build")]
    #[serde(skip)]
    RequestRemoteBuildCancel { run_id: Uuid },
    /// Admit a capture from the controller of an adopted execution.
    #[operation(name = "captureDelegatedTask", kind = "mutation", response = TaskCaptureAdmittedOutput, response_variant = "TaskCaptureAdmitted")]
    CaptureDelegatedTask {
        controller: MachineIssuerId,
        delegation_id: Uuid,
        execution_id: FlowExecutionId,
        ticket_id: TicketId,
        stage_number: u32,
        task_id: TaskId,
        paths: Vec<PathBuf>,
        subject: String,
        owners: Vec<String>,
        completer: Option<CaptureCompleter>,
    },
    #[privileged(reason = "Ticket correlates callers to this executor's active delegations")]
    #[serde(skip)]
    ListExecutorDelegations {},
    #[privileged(reason = "Ticket requests live authorization from the delegation controller")]
    #[serde(skip)]
    RequestBuildAuthorization {
        delegation_id: Uuid,
        execution_id: FlowExecutionId,
        build_id: Option<Uuid>,
        build_name: Option<String>,
        #[serde(default)]
        session_id: Option<DiscussSessionId>,
        #[serde(default)]
        answers: BuildAnswers,
        #[serde(default)]
        target: Option<BuildTarget>,
    },
    /// Publishes a pack only for the requester and roots in the frozen delegation grant.
    #[operation(name = "fetchRepositoryPack", kind = "mutation", response = RepositoryPackPublishedOutput, response_variant = "RepositoryPackPublished")]
    FetchRepositoryPack {
        delegation_id: Uuid,
        transfer_id: Uuid,
        requester: MachineIssuerId,
        wants: Vec<String>,
        haves: Vec<String>,
    },
    #[operation(name = "delegateFlow", kind = "mutation", response = DelegationUpdatedOutput, response_variant = "DelegationUpdated")]
    DelegateFlow {
        controller: MachineIssuerId,
        delegation_id: Uuid,
        manifest: DelegationManifest,
        transfer_id: Uuid,
        descriptor: PublishedRepositoryPack,
    },
    #[privileged(reason = "Ticket dispatches its explicitly placed stage")]
    #[serde(skip)]
    LaunchDelegatedStage {
        project_id: String,
        ticket_id: String,
        stage: u32,
        executor: MachineIssuerId,
        flow_id: FlowId,
        definition: FlowDefinition,
        base_commit: String,
        delegation_id: Uuid,
        interactive_launch: Option<corv::SessionLaunchConfig>,
        interactive_subject: Option<crate::ticket::CapabilitySubject>,
        interactive_initial_prompt: Option<String>,
        /// `project | ticket | step` name for the executor's interactive session.
        session_name: Option<String>,
    },
    #[privileged(reason = "Workshop dispatches a disposable trial")]
    #[serde(skip)]
    LaunchDelegatedTrial {
        project_id: String,
        trial_id: Uuid,
        executor: MachineIssuerId,
        flow_id: FlowId,
        definition: FlowDefinition,
        base_commit: String,
        delegation_id: Uuid,
    },
    #[privileged(reason = "Workshop reads its delegated trial")]
    #[serde(skip)]
    ReadDelegatedTrial {
        delegation_id: Uuid,
        executor: MachineIssuerId,
    },
    #[privileged(reason = "Workshop acknowledges its delegated trial")]
    #[serde(skip)]
    AcknowledgeDelegatedTrial {
        delegation_id: Uuid,
        executor: MachineIssuerId,
    },
    #[privileged(reason = "Ticket hands a landing decision to the delegated executor")]
    #[serde(skip)]
    LandDelegatedStage {
        delegation_id: Uuid,
        executor: MachineIssuerId,
        decision: LandingOutcome,
        #[serde(default)]
        disposition: Option<DelegatedDisposition>,
        #[serde(default)]
        commit_message: Option<String>,
    },
    #[privileged(reason = "Ticket interrupts its delegated stage")]
    #[serde(skip)]
    InterruptDelegatedStage {
        delegation_id: Uuid,
        executor: MachineIssuerId,
    },
    #[privileged(reason = "Ticket reads the availability of a delegated review")]
    #[serde(skip)]
    ReadDelegationReview { delegation_id: Uuid },
    #[privileged(reason = "Ticket resolves delegated execution facts on the receiver")]
    #[serde(skip)]
    ReadDelegationForFlow { flow_id: FlowId },
    #[operation(name = "readDelegation", kind = "query", response = DelegationUpdatedOutput, response_variant = "DelegationUpdated")]
    ReadDelegation {
        controller: MachineIssuerId,
        delegation_id: Uuid,
    },
    #[operation(name = "acknowledgeDelegationResult", kind = "mutation", response = DelegationUpdatedOutput, response_variant = "DelegationUpdated")]
    AcknowledgeDelegationResult {
        controller: MachineIssuerId,
        delegation_id: Uuid,
    },
    #[operation(name = "interruptDelegation", kind = "mutation", response = DelegationUpdatedOutput, response_variant = "DelegationUpdated")]
    InterruptDelegation {
        controller: MachineIssuerId,
        delegation_id: Uuid,
    },
    #[operation(name = "landDelegation", kind = "mutation", response = DelegatedStageLandedOutput, response_variant = "DelegatedStageLanded")]
    LandDelegation {
        controller: MachineIssuerId,
        delegation_id: Uuid,
        decision: LandingOutcome,
        disposition: DelegatedDisposition,
    },
    #[operation(
        name = "listProjectTickets",
        kind = "query",
        response = ProjectTicketsListedOutput,
        response_variant = "ProjectTicketsListed"
    )]
    ListProjectTickets { project_id: String },
    #[operation(
        name = "listWorkspaceSetup",
        kind = "query",
        response = WorkspaceSetupListedOutput,
        response_variant = "WorkspaceSetupListed"
    )]
    ListWorkspaceSetup { project_id: String },
    #[privileged(reason = "Only the user may approve a command that runs in every workspace")]
    #[serde(skip)]
    ApproveWorkspaceSetupCommand { project_id: String, command: String },
    #[operation(name = "attachProjectRoutine", kind = "mutation", response = ProjectTaskAttachedOutput, response_variant = "ProjectTaskAttached")]
    AttachProjectTask {
        project_id: String,
        name: String,
        schedule: String,
        #[serde(default, rename = "eventSelector")]
        event_selector: Option<BroadcastSelector>,
        #[serde(default, rename = "source", skip_serializing_if = "Option::is_none")]
        source: Option<RoutineSourceSelector>,
        definition: FlowDefinition,
    },
    #[privileged(reason = "Only an approved Workshop link may revise a project task")]
    #[serde(skip)]
    ApplyTaskRevision {
        project_id: String,
        task_flow_id: FlowId,
        expected_revision: i64,
        definition: FlowDefinition,
        schedule: String,
        #[serde(default, rename = "eventSelector")]
        event_selector: Option<BroadcastSelector>,
        #[serde(default, rename = "source", skip_serializing_if = "Option::is_none")]
        source: Option<RoutineSourceSelector>,
    },
    #[privileged(reason = "Only an approved Workshop link may restore a project task")]
    #[serde(skip)]
    RestoreTaskRevision {
        project_id: String,
        task_flow_id: FlowId,
        revision: i64,
        schedule: String,
        #[serde(default, rename = "eventSelector")]
        event_selector: Option<BroadcastSelector>,
        #[serde(default, rename = "source", skip_serializing_if = "Option::is_none")]
        source: Option<RoutineSourceSelector>,
    },
    #[operation(name = "adoptProjectRoutine", kind = "mutation", response = TaskAdoptedOutput, response_variant = "TaskAdopted")]
    AdoptProjectTask {
        controller: MachineIssuerId,
        project_id: String,
        task_id: FlowId,
        definition: FlowDefinition,
        schedule: String,
        #[serde(default, rename = "eventSelector")]
        event_selector: Option<BroadcastSelector>,
        #[serde(default, rename = "source", skip_serializing_if = "Option::is_none")]
        source: Option<RoutineSourceSelector>,
        next_fire_at: Option<FlowTimestamp>,
        last_fired_at: Option<FlowTimestamp>,
        fence_generation: u64,
    },
    /// Announce a source binding to its receiving machine.
    #[operation(name = "announceProjectRoutineSource", kind = "mutation", response = RoutineSourceAnnouncedOutput, response_variant = "RoutineSourceAnnounced")]
    AnnounceProjectRoutineSource {
        requester: MachineIssuerId,
        routine_id: FlowId,
        source: RoutineSourceSelector,
        pair: RoutineSourcePair,
        action: AnnounceRoutineSourceAction,
    },
    /// Admit one event against its pinned routine source binding.
    #[operation(name = "fireProjectRoutineSource", kind = "mutation", response = RoutineSourceFiredOutput, response_variant = "RoutineSourceFired")]
    FireProjectRoutineSource {
        requester: MachineIssuerId,
        routine_id: FlowId,
        source_id: String,
        event_id: String,
        pair: RoutineSourcePair,
        pulse: RoutineSourcePulse,
    },
    /// Discover source identities on the selected receiving machine.
    #[operation(name = "discoverProjectRoutineSources", kind = "query", response = RoutineSourcesDiscoveredOutput, response_variant = "RoutineSourcesDiscovered")]
    DiscoverProjectRoutineSources {
        requester: MachineIssuerId,
        kind: RoutineSourceKind,
        #[serde(default)]
        target: Option<MachineIssuerId>,
    },
    #[operation(name = "listProjectRoutines", kind = "query", response = ProjectTasksListedOutput, response_variant = "ProjectTasksListed")]
    ListProjectTasks { project_id: String },
    #[privileged(reason = "Only the user may move a scheduled task to another machine")]
    #[serde(skip)]
    HandOffProjectTask {
        project_id: String,
        task_id: FlowId,
        target: MachineIssuerId,
    },
    #[operation(name = "listExecutionRecords", kind = "query", response = ExecutionRecordsListedOutput, response_variant = "ExecutionRecordsListed")]
    ListExecutionRecords { project_id: String },
    #[operation(name = "openExecutionRecord", kind = "query", response = ExecutionRecordOpenedOutput, response_variant = "ExecutionRecordOpened")]
    OpenExecutionRecord {
        project_id: String,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    },
    #[operation(name = "listDelegatedExecutionRecords", kind = "query", response = DelegatedExecutionRecordsListedOutput, response_variant = "DelegatedExecutionRecordsListed")]
    ListDelegatedExecutionRecords {
        project_id: String,
        requester: MachineIssuerId,
        offset: u32,
    },
    #[operation(name = "openDelegatedExecutionRecord", kind = "mutation", response = DelegatedExecutionRecordOpenedOutput, response_variant = "DelegatedExecutionRecordOpened")]
    OpenDelegatedExecutionRecord {
        project_id: String,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
        requester: MachineIssuerId,
    },
    #[operation(name = "readProjectGitHistory", kind = "query", response = ProjectGitHistoryReadOutput, response_variant = "ProjectGitHistoryRead")]
    ReadProjectGitHistory { project_id: String },
    #[operation(name = "getProjectCanvasContext", kind = "query", response = ProjectCanvasContextFoundOutput, response_variant = "ProjectCanvasContextFound")]
    GetProjectCanvasContext { project_id: String },
    #[operation(name = "readProjectChecks", kind = "query", response = ProjectChecksReadOutput, response_variant = "ProjectChecksRead")]
    ReadProjectChecks { project_id: String },
    #[operation(name = "compareProjectTicketRef", kind = "query", response = ProjectTicketRefComparedOutput, response_variant = "ProjectTicketRefCompared")]
    CompareProjectTicketRef { project_id: String, name: String },
    #[operation(name = "readProjectDirtyCount", kind = "query", response = ProjectDirtyCountReadOutput, response_variant = "ProjectDirtyCountRead")]
    ReadProjectDirtyCount { project_id: String },
    #[operation(name = "compareProjectUserCopy", kind = "query", response = ProjectUserCopyComparedOutput, response_variant = "ProjectUserCopyCompared")]
    CompareProjectUserCopy { project_id: String },
    #[operation(name = "upsertProjectSlotDefinition", kind = "mutation", response = ProjectSlotDefinitionUpsertedOutput, response_variant = "ProjectSlotDefinitionUpserted")]
    UpsertProjectSlotDefinition {
        project_id: String,
        name: String,
        schema: Value,
    },
    #[operation(name = "listProjectSlotDefinitions", kind = "query", response = ProjectSlotDefinitionsListedOutput, response_variant = "ProjectSlotDefinitionsListed")]
    ListProjectSlotDefinitions { project_id: String },
    #[operation(name = "upsertProjectSlotValue", kind = "mutation", response = ProjectSlotValueUpsertedOutput, response_variant = "ProjectSlotValueUpserted")]
    UpsertProjectSlotValue {
        project_id: String,
        name: String,
        value: Value,
    },
    #[operation(name = "listProjectSlotValues", kind = "query", response = ProjectSlotValuesListedOutput, response_variant = "ProjectSlotValuesListed")]
    ListProjectSlotValues { project_id: String },
    #[operation(name = "uploadGlobalCanvasScripts", kind = "mutation", response = GlobalCanvasScriptsUploadedOutput, response_variant = "GlobalCanvasScriptsUploaded")]
    UploadGlobalCanvasScripts {
        scripts: ProjectCanvasScripts,
        #[serde(default)]
        project_context: Option<ProjectCanvasContext>,
    },
    #[operation(name = "uploadProjectCanvasScripts", kind = "mutation", response = ProjectCanvasScriptsUploadedOutput, response_variant = "ProjectCanvasScriptsUploaded")]
    UploadProjectCanvasScripts {
        project_id: String,
        scripts: ProjectCanvasScripts,
    },
    #[operation(name = "uploadTicketCanvasScripts", kind = "mutation", response = TicketCanvasScriptsUploadedOutput, response_variant = "TicketCanvasScriptsUploaded")]
    UploadTicketCanvasScripts {
        project_id: String,
        ticket_id: TicketId,
        scripts: ProjectCanvasScripts,
    },
    #[operation(name = "resolveCanvasScript", kind = "query", response = CanvasScriptResolvedOutput, response_variant = "CanvasScriptResolved")]
    ResolveCanvasScript {
        project_id: Option<String>,
        tab: CanvasTab,
        surface: ScriptSurface,
        width: f64,
    },
    #[privileged(reason = "Project Git-root validation is internal domain authority")]
    #[serde(skip)]
    ValidateProjectRoot { root_path: String },
    #[privileged(reason = "Ticket creates the per-run Project-owned workspace intent")]
    #[serde(skip)]
    SaveWorkspaceIntent {
        intent: ProjectWorkspaceIntent,
        #[serde(default)]
        if_absent: bool,
    },
    #[privileged(reason = "Ticket selects Archive before aborting a child Flow")]
    #[serde(skip)]
    SetWorkspaceCancelMode {
        flow_id: FlowId,
        cancel_mode: WorkspaceCancelMode,
    },
    #[privileged(reason = "Ticket commits a landed stage on gate opening")]
    #[serde(skip)]
    CommitBackStage {
        project_id: String,
        ticket_id: String,
        stage_number: u32,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    },
    #[privileged(reason = "Ticket reads the frozen landing identity")]
    #[serde(skip)]
    ReadMergeBackEligibility { ticket_id: TicketId, stage_number: u32 },
    #[privileged(reason = "Ticket drives the existing workspace release boundary")]
    #[serde(skip)]
    ReleaseLandedExecution {
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    },
    #[privileged(reason = "Ticket prepares a direct merge location")]
    #[serde(skip)]
    PrepareDirectMergeLocation {
        project_id: String,
        ticket_id: String,
        stage_number: u32,
        worktree_id: Uuid,
        destination: String,
        destination_override: Option<String>,
        recorded_takeoff_branch: Option<String>,
    },
    #[privileged(reason = "Ticket applies a direct merge at its pinned location")]
    #[serde(skip)]
    ApplyDirectMerge {
        project_id: String,
        location: DirectMergeLocation,
        destination: String,
        phase: String,
        destination_tip: String,
        phase_tip: String,
        message: Option<String>,
    },
    #[privileged(reason = "Ticket rolls back an unpinned merge location")]
    #[serde(skip)]
    RollbackUnpinnedMergeLocation {
        project_id: String,
        location: DirectMergeLocation,
    },
    #[privileged(reason = "Ticket cleans up its direct merge")]
    #[serde(skip)]
    CleanupDirectMerge {
        project_id: String,
        ticket_id: String,
        stage_number: u32,
        attempt_id: Uuid,
        worktree_id: Uuid,
        managed_parent: Option<PathBuf>,
        recorded_phase_ref_oid: Option<String>,
    },
    #[privileged(reason = "Ticket coordinates merge-back workspaces")]
    #[serde(skip)]
    PrepareMergeBackWorktree {
        project_id: String,
        ticket_id: String,
        stage_number: u32,
        attempt_id: Uuid,
        worktree_id: Uuid,
        managed_parent: Option<PathBuf>,
        destination_override: Option<String>,
        recorded_takeoff_branch: Option<String>,
        #[serde(default)]
        location: Option<DirectMergeLocation>,
        #[serde(default)]
        pinned_destination_tip: Option<String>,
        #[serde(default)]
        pinned_phase_tip: Option<String>,
    },
    #[privileged(reason = "Ticket records merge-back results")]
    #[serde(skip)]
    WriteMergeBackResult {
        project_id: String,
        ticket_id: String,
        stage_number: u32,
        attempt_id: Uuid,
        worktree_id: Uuid,
        managed_parent: PathBuf,
        commit: String,
    },
    #[privileged(reason = "Ticket verifies merge-back results")]
    #[serde(skip)]
    VerifyMergeBackResult {
        project_id: String,
        ticket_id: String,
        stage_number: u32,
        attempt_id: Uuid,
        worktree_id: Uuid,
        managed_parent: PathBuf,
        manual_return: Option<(String, String)>,
    },
    #[privileged(reason = "Ticket releases recorded merge-back work")]
    #[serde(skip)]
    CleanupMergeBack {
        project_id: String,
        ticket_id: String,
        stage_number: u32,
        attempt_id: Uuid,
        worktree_id: Uuid,
        managed_parent: Option<PathBuf>,
        recorded_phase_ref_oid: Option<String>,
    },
    #[privileged(reason = "Ticket hands the gate's landing decision to Project")]
    #[serde(skip)]
    LandExecution {
        execution_id: FlowExecutionId,
        outcome: LandingOutcome,
        #[serde(default)]
        commit_message: Option<String>,
    },
    #[privileged(reason = "Ticket prepares stage review workspaces from durable execution facts")]
    #[serde(skip)]
    PrepareStageReviewWorkspace {
        project_id: String,
        ticket_id: String,
        stage_number: u32,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    },
    #[privileged(reason = "Ticket reads durable stage landing evidence")]
    #[serde(skip)]
    ReadStageLanding {
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    },
    /// Read Project-owned file evidence for a ticket's attempts.
    #[privileged(reason = "only Ticket's ticket-wide file aggregate reads this evidence")]
    #[serde(skip)]
    ReadTicketFileEvidence {
        project_id: String,
        ticket_id: String,
        attempts: Vec<FileEvidenceAttempt>,
        declared_paths: Vec<String>,
    },
    #[privileged(reason = "Publishing verifies its execution workspace and local repository")]
    #[serde(skip)]
    ReadPublicationContext {
        flow_id: FlowId,
        execution_id: FlowExecutionId,
        execution_root: PathBuf,
        project_id: ProjectId,
    },
    #[privileged(reason = "Publishing reads frozen local source records")]
    #[serde(skip)]
    ReadPublicationRecords {
        flow_id: FlowId,
        execution_id: FlowExecutionId,
        execution_root: PathBuf,
        project_id: ProjectId,
    },
    /// Admits a best-effort capture for a completed stage task.
    #[privileged(reason = "Only the Task domain may request internal task capture")]
    #[serde(skip)]
    CaptureTask {
        ticket_id: TicketId,
        stage_number: u32,
        task_id: TaskId,
        paths: Vec<PathBuf>,
        subject: String,
        owners: Vec<String>,
        completer: Option<CaptureCompleter>,
    },
    #[privileged(reason = "Ticket resolves a stage workspace and its project remote")]
    #[serde(skip)]
    ReadWorkLocation {
        project_id: String,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    },
    #[privileged(reason = "Ticket resolves its existing landed ref for reopening")]
    #[serde(skip)]
    ResolveTicketCommit {
        project_id: String,
        expected_commit: Option<String>,
    },
    #[privileged(reason = "Ticket reads Project-owned landing records for display")]
    #[serde(skip)]
    ReadLandingColumns {
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    },
    #[privileged(reason = "Ticket resolves current scripts when its record is unavailable")]
    #[serde(skip)]
    ReadCurrentScripts { project_id: String },
    #[privileged(reason = "Ticket verifies its recorded workspace dependencies")]
    #[serde(skip)]
    CheckRecordDependency {
        project_id: String,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
        expected_parent: Option<String>,
        work_state: Option<String>,
    },
}

pub use super::message_responses::{
    AddressedSharingStatusReadOutput, ArchiveChangeRegisteredOutput, BranchChangedOutput, BuildAdmissionRecordedOutput,
    BuildAuthorizationGrantedOutput, BuildRunAuthorizedOutput, BuildTargetsListedOutput, CanvasScriptResolvedOutput,
    CollaboratorChangePublishedOutput, CommitInstructionsReadOutput, CommitInstructionsSetOutput,
    ConnectionConfirmedOutput, CurrentScriptsReadOutput, DelegatedExecutionRecordOpenedOutput,
    DelegatedExecutionRecordsListedOutput, DelegatedStageLandedOutput, DelegatedWorkspaceBuildAcceptedOutput,
    DelegationForFlowReadOutput, DelegationReviewReadOutput, DelegationUpdatedOutput, DirectMergeAppliedOutput,
    DirectMergeLocationPreparedOutput, DocumentWorkbooksSetOutput, ExecutionRecordOpenedOutput,
    ExecutionRecordsListedOutput, ExecutorDelegationsListedOutput, GlobalCanvasScriptsUploadedOutput,
    HelloWorldPreparedOutput, KnownProjectRegisteredOutput, KnownProjectsListedOutput, LandedAttributionReadOutput,
    LandedExecutionReleasedOutput, LandedFileReadOutput, LandingColumnsReadOutput, LandingExecutedOutput,
    MachineRemovalStartedOutput, MachineRemovalsListedOutput, MachineUnbindingAppliedOutput,
    MemberMachineRegisteredOutput, MergeBackCleanedUpOutput, MergeBackEligibilityReadOutput,
    MergeBackResultVerifiedOutput, MergeBackResultWrittenOutput, MergeBackWorktreePreparedOutput,
    MissingResearcherSessionHandledOutput, MyCollectiveParticipationReadOutput, MyValidatorSplitSetOutput,
    PairedProjectsListedOutput, PairingAdoptionStagedOutput, PairingBundleReadOutput, PortableSettingsReadOutput,
    PreservedSourcePurgedOutput, PrivateArchiveRegisteredOutput, ProfileImportedOutput, ProjectBindingChangedOutput,
    ProjectCanvasContextFoundOutput, ProjectCanvasScriptsUploadedOutput, ProjectChecksReadOutput, ProjectCreatedOutput,
    ProjectDirtyCountReadOutput, ProjectDocInspectedOutput, ProjectFoundOutput, ProjectGitHistoryReadOutput,
    ProjectInstructionReadOutput, ProjectInstructionsListedOutput, ProjectLogoReadOutput, ProjectRenamedOutput,
    ProjectResponse, ProjectRootValidatedOutput, ProjectSharingReadOutput, ProjectSlotDefinitionUpsertedOutput,
    ProjectSlotDefinitionsListedOutput, ProjectSlotValueUpsertedOutput, ProjectSlotValuesListedOutput,
    ProjectTaskAttachedOutput, ProjectTaskHandedOffOutput, ProjectTasksListedOutput, ProjectTicketOrderListedOutput,
    ProjectTicketOrderSetOutput, ProjectTicketRefComparedOutput, ProjectTicketsListedOutput,
    ProjectUserCopyComparedOutput, ProjectVaultFoundOutput, ProjectVaultRootSetOutput, ProjectsListedOutput,
    PublicationContextReadOutput, PublicationRecordsReadOutput, ReceivedChangeDeletedOutput,
    ReceivedChangeNoticeDismissedOutput, ReceivedChangeOpenedOutput, ReceivedChangeReadOutput,
    ReceivedChangesListedOutput, ReceivedReviewFilesAcceptedOutput, ReceivedReviewNoteAddedOutput,
    ReceivedReviewReadOutput, ReceivedReviewRegistrationRetriedOutput, ReceivedReviewSubmittedOutput,
    ReceivedStoriesListedOutput, ReceivedStoryDeletedOutput, ReceivedStoryNoticeDismissedOutput,
    ReceivedStoryNoticesListedOutput, ReceivedStoryOpenedOutput, RecordDependencyCheckedOutput,
    RemoteBuildAbandonedOutput, RemoteBuildAdmissionConfirmedOutput, RemoteBuildAdmittedOutput,
    RemoteBuildCancelAnsweredOutput, RemoteBuildCancelRequestedOutput, RemoteBuildChunkStagedOutput,
    RemoteBuildDispatchedOutput, RemoteBuildReadOutput, RemoteBuildReleasedOutput, RemoteBuildReportedOutput,
    RemoteBuildStagingBegunOutput, RemoteBuildStagingCompletedOutput, RemoteBuildStartedOutput,
    RepositoryPackPublishedOutput, ResearcherProjectEnsuredOutput, ResearcherSessionsListedOutput,
    ReviewBasisReadOutput, ReviewFileDiffReadOutput, RotatedCertificatesAppliedOutput, RotationDeliveriesListedOutput,
    RoutineSourceAnnouncedOutput, RoutineSourceFiredOutput, RoutineSourcesDiscoveredOutput, RuntimeStartedOutput,
    RuntimeStoppedOutput, SessionMessageResultOutput, ShareGrantSetOutput, SharedChangeEnvelopeReadOutput,
    SharedChangeOpenedOutput, SharedChangesListedOutput, SharedRecipientEnvelopeReadOutput, SharedStoriesListedOutput,
    SharedStoryOpenedOutput, SharingAcceptanceSubmittedOutput, SharingAcceptancesListedOutput,
    SharingChainPolicySetOutput, SharingDecisionDeliveredOutput, SharingIdentityReadOutput,
    SharingInvitationDeliveredOutput, SharingInvitationRespondedOutput, SharingMemberDecisionOutput,
    SharingMemberInvitedOutput, SharingMemberPowerSetOutput, SharingMemberRemovedOutput, SharingReceiptsListedOutput,
    SonyaScopeForSessionFoundOutput, SonyaScopeSessionEnsuredOutput, SonyaScopeSessionsListedOutput,
    StageCommittedBackOutput, StageLandingReadOutput, StageReviewWorkspacePreparedOutput, TaskAdoptedOutput,
    TaskCaptureAdmittedOutput, TaskRevisionAppliedOutput, TaskRevisionRestoredOutput,
    TicketCanvasScriptsUploadedOutput, TicketCommitResolvedOutput, TicketFileEvidenceReadOutput,
    UnpinnedMergeLocationRolledBackOutput, VaultNotePromotedOutput, WorkLocationReadOutput, WorkbookDeletedOutput,
    WorkbookFileLocatedOutput, WorkbookSavedOutput, WorkbooksListedOutput, WorkbooksResolvedOutput,
    WorkspaceCancelModeSetOutput, WorkspaceIntentSavedOutput, WorkspaceSetupApprovedOutput, WorkspaceSetupListedOutput,
};

/// Project state changes for application-local observers.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ProjectBroadcast {
    /// Peer trust and its grants have been recorded locally.
    MachineTrustConfirmed,
    /// This machine revoked the peer locally; delivery to other peers is independent.
    MachineRemovalCompleted {
        machine: MachineId,
    },
    ProjectCreated {
        project_id: String,
    },
    ProjectRenamed {
        project_id: String,
        name: String,
    },
    /// Project-owned configuration changed; consumers should reread it.
    ProjectChanged {
        project_id: String,
    },
    /// The project's saved ticket order changed.
    TicketOrderChanged {
        project_id: String,
    },
    /// Project-owned file evidence for a ticket changed.
    TicketEvidenceChanged {
        ticket_id: String,
    },
    /// A received review registration changed its durable state or outcome.
    ReceivedReviewChanged {
        project_id: String,
        change_id: Uuid,
    },
    /// User-level canvas defaults changed.
    GlobalCanvasChanged,
}
