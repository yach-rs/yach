use std::collections::BTreeMap;
use std::path::PathBuf;

use aves::auth::MachineIssuerId;
use aves::flow::{FlowExecutionId, FlowId};
use aves::machine::ContentEnvelope;
use corv::DiscussSessionId;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::coordination::{ChangeRecord, InvitationRecord};
use crate::enclave::certificates::PairingBundle;
use crate::project::transfer::PublishedRepositoryPack;
use crate::project::workspace::{ProjectDirtyCount, ProjectGitHistory, ProjectRefComparison, RecordColumns};
use crate::ticket::{BuildOmission, BuildOutputFrame, BuildOutputLengths, TicketDetail, TicketId};
use crate::workshop::BuildStep;

use super::canvas::ProjectCanvasContext;
use super::delegation::DelegationRecord;
use super::doc_inspector::DocInspection;
use super::instructions::{InstructionInventory, ProjectText};
use super::messages::{
    DirectMergeLocation, DirectMergeResult, ExecutorDelegation, LandedReleaseStatus, ResearcherSession, SignedEffect,
    SonyaScopeSession,
};
use super::profile_transfer::ProfileImportSummary;
use super::received_changes::ReceivedChange;
use super::received_reviews::{
    ReceivedFileReview, ReceivedReviewDraft, ReceivedReviewRegistration, ReceivedReviewWriteOutcome,
};
use super::records::{
    DelegatedExecutionRecord, ProjectExecutionRecord, PublicationSnapshot, SharedStory, SharedStoryDescriptor,
};
use super::remote_build::{
    AdmissionHandoff, AdmissionRecord, AdmissionState, BuildTargetMachine, CancelAnswer, RemoteBuildState,
    RemoteOutcome,
};
use super::removal::RemovalStatus;
use super::routine_sources::{
    RoutineSourceAnnounceOutcome, RoutineSourceDiscovery, RoutineSourceFireOutcome, RoutineSourcePair,
    RoutineTaskActivationState,
};
use super::scripts::{ProjectCanvasScripts, ResolvedCanvasScript};
use super::shared_records::{ReceivedStory, ReceivedStoryNotice, ReceivedStoryRecord};
use super::sonya_session::SonyaScope;
use super::types::KnownTransferProject;
use super::types::{
    CommitInstructions, FileEvidenceAttempt, LandedLineAttribution, LandedSnapshotBinding,
    MemberMachineCertificationState, Project, ProjectChecksRead, ProjectCommitBack, ProjectLandingState,
    ProjectMyCollectiveParticipation, ProjectRecordDependency, ProjectSharingNotice, ProjectSharingState,
    ProjectSlotDefinition, ProjectTaskView, ProjectTicketCommit, PublicationProjectContext, ReviewBasisState,
    ReviewDiffOutcome, SessionMessageReply, SharingIdentityProof, SharingReceipt, StageReviewWorkspace,
    TicketFileEvidence,
};
use super::workbooks::{ResolvedWorkbooks, Workbook, WorkbookFileRef};
use super::workspace::WorkspaceSetupCommand;
use crate::ticket::CollaboratorArtifact;
use crate::ticket::FileReviewCoverage;

/// Responses to Project actor requests.
#[aves::bus_responses]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ProjectResponse {
    PortableSettingsRead {
        sections: BTreeMap<String, Value>,
    },
    ProfileImported {
        summary: ProfileImportSummary,
    },
    CollaboratorChangePublished {
        change_id: Uuid,
        state: String,
    },
    /// Project-owned preserved staging was purged.
    PreservedSourcePurged {},
    PrivateArchiveRegistered {},
    ArchiveChangeRegistered {},
    LandedFileRead {
        content: String,
        binding: LandedSnapshotBinding,
    },
    LandedAttributionRead {
        lines: Vec<LandedLineAttribution>,
        binding: Option<LandedSnapshotBinding>,
    },
    ReviewBasisRead {
        basis: ReviewBasisState,
        verified_attempt: Option<FileEvidenceAttempt>,
    },
    ReviewFileDiffRead {
        outcome: ReviewDiffOutcome,
    },
    SessionMessageResult {
        result: SessionMessageReply,
    },
    HelloWorldPrepared {
        ticket_id: TicketId,
    },
    SonyaScopeSessionEnsured {
        session_id: DiscussSessionId,
        provider: String,
        deferred: bool,
    },
    SonyaScopeSessionsListed {
        sessions: Vec<SonyaScopeSession>,
    },
    ResearcherSessionsListed {
        sessions: Vec<ResearcherSession>,
    },
    SonyaScopeForSessionFound {
        scope: Option<SonyaScope>,
    },
    ProjectSharingRead {
        state: ProjectSharingState,
    },
    SharingMemberInvited {
        invitation: InvitationRecord,
    },
    SharingAcceptancesListed {
        acceptances: Vec<InvitationRecord>,
    },
    SharingMemberDecision {
        committed_height: u64,
    },
    SharingMemberRemoved {
        committed_height: u64,
        copies_notice: ProjectSharingNotice,
    },
    SharingMemberPowerSet {
        committed_height: u64,
    },
    SharingChainPolicySet {
        committed_height: u64,
    },
    MemberMachineRegistered {
        certification: MemberMachineCertificationState,
    },
    MyValidatorSplitSet {
        state: ProjectMyCollectiveParticipation,
    },
    MyCollectiveParticipationRead {
        state: ProjectMyCollectiveParticipation,
    },
    ShareGrantSet {
        committed_height: Option<u64>,
    },
    SharedChangesListed {
        changes: Vec<ChangeRecord>,
    },
    SharedChangeOpened {
        change: ChangeRecord,
    },
    SharedChangeEnvelopeRead {
        envelope_reference: Vec<u8>,
        envelope_digest: Vec<u8>,
        envelope_bytes: Vec<u8>,
    },
    SharedStoriesListed {
        stories: Vec<SharedStory>,
    },
    SharedStoryOpened {
        story: SharedStoryDescriptor,
    },
    SharedRecipientEnvelopeRead {
        envelope_reference: Vec<u8>,
        envelope_digest: Vec<u8>,
        envelope_bytes: Vec<u8>,
    },
    ReceivedStoriesListed {
        stories: Vec<ReceivedStory>,
    },
    ReceivedStoryNoticesListed {
        notices: Vec<ReceivedStoryNotice>,
    },
    ReceivedStoryNoticeDismissed,
    ReceivedStoryOpened {
        record: ReceivedStoryRecord,
    },
    ReceivedStoryDeleted,
    ReceivedReviewRead {
        draft: ReceivedReviewDraft,
        coverage: FileReviewCoverage,
        submitted: Vec<(Uuid, ReceivedFileReview)>,
        registrations: Vec<ReceivedReviewRegistration>,
        committed_height: u64,
        artifact_digest: String,
        paths: Vec<super::received_reviews::ReceivedPathEntry>,
        artifact: crate::ticket::CollaboratorArtifact,
    },
    ReceivedReviewFilesAccepted {
        outcome: ReceivedReviewWriteOutcome,
    },
    ReceivedReviewNoteAdded {
        outcome: ReceivedReviewWriteOutcome,
    },
    ReceivedReviewSubmitted {
        outcome: ReceivedReviewWriteOutcome,
    },
    ReceivedReviewRegistrationRetried {
        registration: ReceivedReviewRegistration,
    },
    ReceivedChangesListed {
        changes: Vec<ReceivedChange>,
    },
    ReceivedChangeOpened {
        artifact: CollaboratorArtifact,
    },
    ReceivedChangeRead {
        artifact: CollaboratorArtifact,
    },
    ReceivedChangeNoticeDismissed,
    ReceivedChangeDeleted,
    SharingIdentityRead {
        proof: SharingIdentityProof,
    },
    SharingInvitationDelivered,
    SharingDecisionDelivered,
    SharingAcceptanceSubmitted,
    AddressedSharingStatusRead {
        status: Option<InvitationRecord>,
    },
    SharingInvitationResponded {
        revision: i64,
    },
    SharingReceiptsListed {
        receipts: Vec<SharingReceipt>,
    },
    ConnectionConfirmed,
    ResearcherProjectEnsured {
        project: Project,
    },
    MissingResearcherSessionHandled,
    PublicationContextRead {
        context: PublicationProjectContext,
    },
    PublicationRecordsRead {
        snapshot: PublicationSnapshot,
    },
    MachineRemovalStarted,
    MachineRemovalsListed {
        removals: Vec<RemovalStatus>,
    },
    RotationDeliveriesListed {
        pending_peers: Vec<String>,
    },
    RuntimeStarted,
    RuntimeStopped,
    PairingBundleRead {
        bundle: PairingBundle,
    },
    PairingAdoptionStaged,
    MachineUnbindingApplied,
    RotatedCertificatesApplied,
    ProjectCreated {
        project: Project,
    },
    KnownProjectRegistered {
        project: Project,
    },
    ProjectRenamed {
        project: Project,
    },
    ProjectTicketOrderSet {
        ticket_ids: Vec<TicketId>,
    },
    ProjectTicketOrderListed {
        ticket_ids: Vec<TicketId>,
    },
    ProjectBindingChanged {
        project: Project,
    },
    ProjectsListed {
        projects: Vec<Project>,
    },
    KnownProjectsListed {
        projects: Vec<KnownTransferProject>,
    },
    PairedProjectsListed {
        projects: Vec<KnownTransferProject>,
    },
    ProjectFound {
        project: Project,
    },
    ProjectLogoRead {
        png: Option<Vec<u8>>,
    },
    CommitInstructionsRead {
        instructions: CommitInstructions,
    },
    CommitInstructionsSet,
    ProjectVaultFound {
        vault_id: String,
        root: PathBuf,
        exists: bool,
    },
    ProjectVaultRootSet,
    BranchChanged,
    ProjectInstructionsListed {
        inventory: InstructionInventory,
    },
    ProjectInstructionRead {
        document: ProjectText,
    },
    WorkbooksListed {
        workbooks: Vec<Workbook>,
    },
    WorkbookSaved {
        workbook: Workbook,
    },
    WorkbookDeleted,
    DocumentWorkbooksSet,
    WorkbooksResolved {
        resolved: ResolvedWorkbooks,
    },
    WorkbookFileLocated {
        file: WorkbookFileRef,
    },
    ProjectDocInspected {
        inspection: DocInspection,
    },
    VaultNotePromoted {
        path: String,
    },
    RepositoryPackPublished {
        pack: PublishedRepositoryPack,
    },
    ExecutorDelegationsListed {
        delegations: Vec<ExecutorDelegation>,
    },
    BuildAuthorizationGranted {
        build_id: Uuid,
        build_name: String,
        steps: Vec<BuildStep>,
        workspace: PathBuf,
        log_dir: Option<String>,
        admission: Option<AdmissionRecord>,
        #[serde(default)]
        existing_run_id: Option<Uuid>,
    },
    BuildRunAuthorized {
        build_id: Option<Uuid>,
        build_name: String,
        steps: Vec<BuildStep>,
        admission: Option<AdmissionRecord>,
        #[serde(default)]
        existing_run_id: Option<Uuid>,
    },
    RemoteBuildAdmitted,
    RemoteBuildAdmissionConfirmed {
        state: AdmissionState,
    },
    RemoteBuildStagingBegun,
    RemoteBuildChunkStaged {
        held: u64,
    },
    RemoteBuildStagingCompleted {
        workspace_identity: String,
    },
    RemoteBuildStarted,
    RemoteBuildAbandoned,
    RemoteBuildRead {
        state: RemoteBuildState,
        outcome: Option<RemoteOutcome>,
        frames: Vec<BuildOutputFrame>,
        lengths: BuildOutputLengths,
        #[serde(default)]
        output_complete: Option<bool>,
        #[serde(default)]
        omissions: Vec<BuildOmission>,
    },
    RemoteBuildCancelAnswered {
        answer: CancelAnswer,
    },
    RemoteBuildReleased,
    RemoteBuildReported {
        held: BuildOutputLengths,
    },
    DelegatedWorkspaceBuildAccepted,
    BuildAdmissionRecorded {
        handoff: AdmissionHandoff,
    },
    RemoteBuildDispatched,
    RemoteBuildCancelRequested {
        answer: CancelAnswer,
    },
    BuildTargetsListed {
        machines: Vec<BuildTargetMachine>,
    },
    DelegationUpdated {
        record: DelegationRecord,
    },
    DelegatedStageLanded {
        record: DelegationRecord,
        signed_effect: Option<SignedEffect>,
    },
    DelegationReviewRead {
        available: bool,
    },
    DelegationForFlowRead {
        record: Option<DelegationRecord>,
        delegation_id: Option<Uuid>,
    },
    ProjectTicketsListed {
        ticket_ids: Vec<String>,
    },
    WorkspaceSetupListed {
        commands: Vec<WorkspaceSetupCommand>,
    },
    WorkspaceSetupApproved,
    TaskAdopted {
        #[serde(default)]
        prepared: Option<RoutineSourcePair>,
    },
    TaskRevisionApplied {
        applied_revision: i64,
        trigger_id: Uuid,
    },
    TaskRevisionRestored,
    ProjectTaskAttached {
        flow_id: FlowId,
        trigger_id: Uuid,
        #[serde(default)]
        activation_state: Option<RoutineTaskActivationState>,
    },
    ProjectTaskHandedOff,
    RoutineSourceAnnounced {
        outcome: RoutineSourceAnnounceOutcome,
    },
    RoutineSourceFired {
        outcome: RoutineSourceFireOutcome,
    },
    RoutineSourcesDiscovered {
        machine: String,
        discovery: RoutineSourceDiscovery,
    },
    ProjectTasksListed {
        tasks: Vec<ProjectTaskView>,
    },
    ExecutionRecordsListed {
        records: Vec<ProjectExecutionRecord>,
        unavailable_peers: Vec<MachineIssuerId>,
        truncated: bool,
    },
    ExecutionRecordOpened {
        columns: RecordColumns,
        detail: Option<TicketDetail>,
    },
    DelegatedExecutionRecordsListed {
        records: Vec<DelegatedExecutionRecord>,
        next_offset: Option<u32>,
    },
    DelegatedExecutionRecordOpened {
        record: DelegatedExecutionRecord,
        additional_envelopes: Vec<ContentEnvelope>,
    },
    ProjectGitHistoryRead {
        history: ProjectGitHistory,
    },
    ProjectCanvasContextFound {
        context: ProjectCanvasContext,
    },
    ProjectChecksRead {
        checks: ProjectChecksRead,
    },
    ProjectTicketRefCompared {
        comparison: ProjectRefComparison,
    },
    ProjectDirtyCountRead {
        count: ProjectDirtyCount,
    },
    ProjectUserCopyCompared {
        comparison: ProjectRefComparison,
    },
    ProjectSlotDefinitionUpserted {
        definition: ProjectSlotDefinition,
    },
    ProjectSlotDefinitionsListed {
        definitions: Vec<ProjectSlotDefinition>,
    },
    ProjectSlotValueUpserted {
        name: String,
        value: Value,
    },
    ProjectSlotValuesListed {
        values: BTreeMap<String, Value>,
    },
    GlobalCanvasScriptsUploaded,
    ProjectCanvasScriptsUploaded,
    TicketCanvasScriptsUploaded,
    CanvasScriptResolved {
        result: ResolvedCanvasScript,
    },
    ProjectRootValidated {
        name: String,
        root_path: String,
    },
    WorkspaceIntentSaved,
    WorkspaceCancelModeSet,
    StageCommittedBack {
        result: ProjectCommitBack,
    },
    MergeBackEligibilityRead {
        eligible: bool,
        execution_id: Option<FlowExecutionId>,
    },
    LandedExecutionReleased {
        status: LandedReleaseStatus,
    },
    DirectMergeLocationPrepared {
        location: DirectMergeLocation,
        destination: String,
        destination_tip: String,
        phase_ref_oid: String,
        created: bool,
    },
    DirectMergeApplied {
        result: DirectMergeResult,
    },
    UnpinnedMergeLocationRolledBack,
    MergeBackWorktreePrepared {
        worktree_path: PathBuf,
        managed_parent: PathBuf,
        destination: String,
        destination_tip: String,
        phase_ref_oid: String,
    },
    MergeBackResultWritten,
    MergeBackResultVerified {
        commit: String,
        destination: Option<String>,
    },
    MergeBackCleanedUp {
        phase_ref_deleted: bool,
        phase_ref_moved: bool,
        worktree_released: bool,
    },
    StageReviewWorkspacePrepared {
        workspace: StageReviewWorkspace,
    },
    StageLandingRead {
        state: ProjectLandingState,
    },
    TicketFileEvidenceRead {
        evidence: TicketFileEvidence,
    },
    LandingExecuted,
    TaskCaptureAdmitted,
    WorkLocationRead {
        workspace_path: Option<String>,
        remote_url: Option<String>,
    },
    TicketCommitResolved {
        commit: ProjectTicketCommit,
    },
    LandingColumnsRead {
        columns: Option<RecordColumns>,
    },
    CurrentScriptsRead {
        scripts: Option<ProjectCanvasScripts>,
    },
    RecordDependencyChecked {
        state: ProjectRecordDependency,
    },
}
