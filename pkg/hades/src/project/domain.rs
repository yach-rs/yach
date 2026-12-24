use aves::auth::AuthProjection;
use aves::bus::{BusRpcContext, EventBus};
use aves::runtime::{
    ConstructionFacade, DomainCallbacks, DomainDescriptorFactory, DomainFuture, dispatch_lifecycle_request,
};
use aves::utils::errors::SharedInfraError;

use crate::utils::events::YachBroadcast;

use super::handle;
use super::messages::{
    AcceptReceivedReviewFilesInput, AddReceivedReviewNoteInput, ProjectPrivilegedAcceptReceivedReviewFiles,
    ProjectPrivilegedAddReceivedReviewNote, ProjectPrivilegedReadReceivedReview,
    ProjectPrivilegedRetryReceivedReviewRegistration, ProjectPrivilegedSubmitReceivedReview, ReadReceivedReviewInput,
    ReceivedReviewFilesAcceptedOutput, ReceivedReviewNoteAddedOutput, ReceivedReviewReadOutput,
    ReceivedReviewRegistrationRetriedOutput, ReceivedReviewSubmittedOutput, RetryReceivedReviewRegistrationInput,
    SubmitReceivedReviewInput,
};
use super::messages::{
    AcknowledgeDelegatedTrialInput, ConfirmConnectionInput, ConnectionConfirmedOutput,
    ProjectPrivilegedAcknowledgeDelegatedTrial, ProjectPrivilegedConfirmConnection,
    ProjectPrivilegedReadDelegatedTrial, ReadDelegatedTrialInput,
};
use super::messages::{
    ApplyDirectMergeInput, CleanupDirectMergeInput, DirectMergeAppliedOutput, DirectMergeLocationPreparedOutput,
    PrepareDirectMergeLocationInput, ProjectPrivilegedApplyDirectMerge, ProjectPrivilegedCleanupDirectMerge,
    ProjectPrivilegedPrepareDirectMergeLocation, ProjectPrivilegedRollbackUnpinnedMergeLocation,
    RollbackUnpinnedMergeLocationInput, UnpinnedMergeLocationRolledBackOutput,
};
use super::messages::{
    ApplyTaskRevisionInput, ProjectPrivilegedApplyTaskRevision, ProjectPrivilegedRestoreTaskRevision,
    RestoreTaskRevisionInput, TaskRevisionAppliedOutput, TaskRevisionRestoredOutput,
};
use super::messages::{
    ApproveWorkspaceSetupCommandInput, BindProjectRootInput, CheckRecordDependencyInput, CommitBackStageInput,
    CurrentScriptsReadOutput, DelegatedStageLandedOutput, DelegationForFlowReadOutput, DelegationReviewReadOutput,
    DelegationUpdatedOutput, EnsureResearcherProjectInput, HandOffProjectTaskInput, LandExecutionInput,
    LandingColumnsReadOutput, LandingExecutedOutput, LaunchDelegatedStageInput, LaunchDelegatedTrialInput,
    ListMachineRemovalsInput, ListRotationDeliveriesInput, MachineRemovalStartedOutput, MachineRemovalsListedOutput,
    PairingAdoptionStagedOutput, ProjectBindingChangedOutput, ProjectBroadcast,
    ProjectPrivilegedApproveWorkspaceSetupCommand, ProjectPrivilegedBindProjectRoot,
    ProjectPrivilegedCheckRecordDependency, ProjectPrivilegedCommitBackStage, ProjectPrivilegedEnsureResearcherProject,
    ProjectPrivilegedHandOffProjectTask, ProjectPrivilegedLandExecution, ProjectPrivilegedLaunchDelegatedStage,
    ProjectPrivilegedLaunchDelegatedTrial, ProjectPrivilegedListMachineRemovals,
    ProjectPrivilegedListRotationDeliveries, ProjectPrivilegedReadCurrentScripts,
    ProjectPrivilegedReadDelegationForFlow, ProjectPrivilegedReadDelegationReview, ProjectPrivilegedReadLandingColumns,
    ProjectPrivilegedReadStageLanding, ProjectPrivilegedReadWorkLocation, ProjectPrivilegedResolveTicketCommit,
    ProjectPrivilegedSaveWorkspaceIntent, ProjectPrivilegedSetBuildLogDir, ProjectPrivilegedSetProjectLogo,
    ProjectPrivilegedSetWorkspaceCancelMode, ProjectPrivilegedStagePairingAdoption,
    ProjectPrivilegedStartMachineRemoval, ProjectPrivilegedUnbindProject, ProjectPrivilegedValidateProjectRoot,
    ProjectRequest, ProjectRequestPayload, ProjectRootValidatedOutput, ProjectSudoServicePrivilegeMapping,
    ProjectTaskHandedOffOutput, ReadCurrentScriptsInput, ReadDelegationForFlowInput, ReadDelegationReviewInput,
    ReadLandingColumnsInput, ReadStageLandingInput, ReadWorkLocationInput, RecordDependencyCheckedOutput,
    ResearcherProjectEnsuredOutput, ResolveTicketCommitInput, RotationDeliveriesListedOutput, SaveWorkspaceIntentInput,
    SetBuildLogDirInput, SetProjectLogoInput, SetWorkspaceCancelModeInput, StageCommittedBackOutput,
    StageLandingReadOutput, StagePairingAdoptionInput, StartMachineRemovalInput, TicketCommitResolvedOutput,
    UnbindProjectInput, ValidateProjectRootInput, WorkLocationReadOutput, WorkspaceCancelModeSetOutput,
    WorkspaceIntentSavedOutput, WorkspaceSetupApprovedOutput,
};
use super::messages::{
    ArchiveChangeRegisteredOutput, PrivateArchiveRegisteredOutput, ProjectPrivilegedRegisterArchiveChange,
    ProjectPrivilegedRegisterPrivateArchive, RegisterArchiveChangeInput, RegisterPrivateArchiveInput,
};
use super::messages::{
    BranchChangedOutput, CheckOutBranchInput, CreateBranchInput, DeleteBranchInput, ProjectPrivilegedCheckOutBranch,
    ProjectPrivilegedCreateBranch, ProjectPrivilegedDeleteBranch, ProjectPrivilegedSetComparisonBase,
    SetComparisonBaseInput,
};
use super::messages::{
    BuildAdmissionRecordedOutput, DispatchRemoteBuildInput, ProjectPrivilegedDispatchRemoteBuild,
    ProjectPrivilegedRecordBuildAdmission, ProjectPrivilegedRequestRemoteBuildCancel, RecordBuildAdmissionInput,
    RemoteBuildCancelRequestedOutput, RemoteBuildDispatchedOutput, RequestRemoteBuildCancelInput,
};
use super::messages::{
    BuildAuthorizationGrantedOutput, ExecutorDelegationsListedOutput, ListExecutorDelegationsInput,
    ProjectPrivilegedListExecutorDelegations, ProjectPrivilegedRequestBuildAuthorization,
    RequestBuildAuthorizationInput,
};
use super::messages::{CaptureTaskInput, ProjectPrivilegedCaptureTask, TaskCaptureAdmittedOutput};
use super::messages::{
    CleanupMergeBackInput, MergeBackCleanedUpOutput, MergeBackResultVerifiedOutput, MergeBackResultWrittenOutput,
    MergeBackWorktreePreparedOutput, PrepareMergeBackWorktreeInput, ProjectPrivilegedCleanupMergeBack,
    ProjectPrivilegedPrepareMergeBackWorktree, ProjectPrivilegedVerifyMergeBackResult,
    ProjectPrivilegedWriteMergeBackResult, VerifyMergeBackResultInput, WriteMergeBackResultInput,
};
use super::messages::{
    CollaboratorChangePublishedOutput, ProjectPrivilegedPublishCollaboratorChange, PublishCollaboratorChangeInput,
};
use super::messages::{
    CommitInstructionsSetOutput, ProjectPrivilegedSetCommitInstructions, SetCommitInstructionsInput,
};
use super::messages::{
    ImportPairedProfileInput, ListPairedProjectsInput, PairedProjectsListedOutput, ProfileImportedOutput,
    ProjectPrivilegedImportPairedProfile, ProjectPrivilegedListPairedProjects,
};
use super::messages::{
    InterruptDelegatedStageInput, LandDelegatedStageInput, ProjectPrivilegedInterruptDelegatedStage,
    ProjectPrivilegedLandDelegatedStage,
};
use super::messages::{
    LandedAttributionReadOutput, ProjectPrivilegedReadLandedAttribution, ReadLandedAttributionInput,
};
use super::messages::{
    LandedExecutionReleasedOutput, MergeBackEligibilityReadOutput, ProjectPrivilegedReadMergeBackEligibility,
    ProjectPrivilegedReleaseLandedExecution, ReadMergeBackEligibilityInput, ReleaseLandedExecutionInput,
};
use super::messages::{LandedFileReadOutput, ProjectPrivilegedReadLandedFile, ReadLandedFileInput};
use super::messages::{
    MissingResearcherSessionHandledOutput, ProjectPrivilegedReplaceMissingResearcherSession,
    ReplaceMissingResearcherSessionInput,
};
use super::messages::{
    PrepareStageReviewWorkspaceInput, ProjectPrivilegedPrepareStageReviewWorkspace, StageReviewWorkspacePreparedOutput,
};
use super::messages::{PreservedSourcePurgedOutput, ProjectPrivilegedPurgePreservedSource, PurgePreservedSourceInput};
use super::messages::{ProjectPrivilegedPromoteVaultNote, PromoteVaultNoteInput, VaultNotePromotedOutput};
use super::messages::{
    ProjectPrivilegedReadPublicationContext, ProjectPrivilegedReadPublicationRecords, PublicationContextReadOutput,
    PublicationRecordsReadOutput, ReadPublicationContextInput, ReadPublicationRecordsInput,
};
use super::messages::{
    ProjectPrivilegedReadReviewBasis, ProjectPrivilegedReadReviewFileDiff, ReadReviewBasisInput,
    ReadReviewFileDiffInput, ReviewBasisReadOutput, ReviewFileDiffReadOutput,
};
use super::messages::{
    ProjectPrivilegedReadTicketFileEvidence, ReadTicketFileEvidenceInput, TicketFileEvidenceReadOutput,
};
use super::messages::{ProjectPrivilegedSetProjectArchived, SetProjectArchivedInput};
use super::messages::{ProjectPrivilegedSetProjectVaultRoot, ProjectVaultRootSetOutput, SetProjectVaultRootInput};
use super::messages::{
    ProjectPrivilegedStartRuntime, ProjectPrivilegedStopRuntime, RuntimeStartedOutput, RuntimeStoppedOutput,
    StartRuntimeInput, StopRuntimeInput,
};
use super::types::ProjectError;

/// Marker for Yach's project and handed-over repository domain.
pub struct ProjectDomain;

aves::domain! {
    marker ProjectDomain;

    request ProjectRequestPayload => ProjectResponse
    error = ProjectError
    transport = ProjectError
    transport_error_path = SharedInfraError
    target = "project";

    authorization_hook = authorize_project_request;

    pub service ProjectSudoService {
        ReadReceivedReview => ReceivedReviewRead,
        AcceptReceivedReviewFiles => ReceivedReviewFilesAccepted,
        AddReceivedReviewNote => ReceivedReviewNoteAdded,
        SubmitReceivedReview => ReceivedReviewSubmitted,
        RetryReceivedReviewRegistration => ReceivedReviewRegistrationRetried,
        PublishCollaboratorChange => CollaboratorChangePublished,
        PurgePreservedSource => PreservedSourcePurged,
        RegisterPrivateArchive => PrivateArchiveRegistered,
        RegisterArchiveChange => ArchiveChangeRegistered,
        ReadLandedFile => LandedFileRead,
        ReadLandedAttribution => LandedAttributionRead,
        ReadReviewBasis => ReviewBasisRead,
        ReadReviewFileDiff => ReviewFileDiffRead,
        ConfirmConnection => ConnectionConfirmed,
        ApplyTaskRevision => TaskRevisionApplied,
        RestoreTaskRevision => TaskRevisionRestored,
        EnsureResearcherProject => ResearcherProjectEnsured,
        ReplaceMissingResearcherSession => MissingResearcherSessionHandled,
        ReadPublicationContext => PublicationContextRead,
        ReadPublicationRecords => PublicationRecordsRead,
        StartMachineRemoval => MachineRemovalStarted,
        ListMachineRemovals => MachineRemovalsListed,
        ListRotationDeliveries => RotationDeliveriesListed,
        StartRuntime => RuntimeStarted,
        StopRuntime => RuntimeStopped,
        HandOffProjectTask => ProjectTaskHandedOff,
        LaunchDelegatedStage => DelegationUpdated,
        LaunchDelegatedTrial => DelegationUpdated,
        ReadDelegatedTrial => DelegationUpdated,
        AcknowledgeDelegatedTrial => DelegationUpdated,
        LandDelegatedStage => DelegatedStageLanded,
        InterruptDelegatedStage => DelegationUpdated,
        ReadDelegationReview => DelegationReviewRead,
        ReadDelegationForFlow => DelegationForFlowRead,
        StagePairingAdoption => PairingAdoptionStaged,
        ImportPairedProfile => ProfileImported,
        ListPairedProjects => PairedProjectsListed,
        BindProjectRoot => ProjectBindingChanged,
        SetProjectLogo => ProjectBindingChanged,
        SetBuildLogDir => ProjectBindingChanged,
        SetProjectVaultRoot => ProjectVaultRootSet,
        PromoteVaultNote => VaultNotePromoted,
        UnbindProject => ProjectBindingChanged,
        SetProjectArchived => ProjectBindingChanged,
        CheckOutBranch => BranchChanged,
        CreateBranch => BranchChanged,
        DeleteBranch => BranchChanged,
        SetComparisonBase => BranchChanged,
        ApproveWorkspaceSetupCommand => WorkspaceSetupApproved,
        SetCommitInstructions => CommitInstructionsSet,
        ValidateProjectRoot => ProjectRootValidated,
        SaveWorkspaceIntent => WorkspaceIntentSaved,
        SetWorkspaceCancelMode => WorkspaceCancelModeSet,
        CommitBackStage => StageCommittedBack,
        ReadMergeBackEligibility => MergeBackEligibilityRead,
        ReleaseLandedExecution => LandedExecutionReleased,
        PrepareDirectMergeLocation => DirectMergeLocationPrepared,
        ApplyDirectMerge => DirectMergeApplied,
        RollbackUnpinnedMergeLocation => UnpinnedMergeLocationRolledBack,
        CleanupDirectMerge => MergeBackCleanedUp,
        PrepareMergeBackWorktree => MergeBackWorktreePrepared,
        WriteMergeBackResult => MergeBackResultWritten,
        VerifyMergeBackResult => MergeBackResultVerified,
        CleanupMergeBack => MergeBackCleanedUp,
        PrepareStageReviewWorkspace => StageReviewWorkspacePrepared,
        ReadStageLanding => StageLandingRead,
        ReadTicketFileEvidence => TicketFileEvidenceRead,
        LandExecution => LandingExecuted,
        ReadWorkLocation => WorkLocationRead,
        CaptureTask => TaskCaptureAdmitted,
        ListExecutorDelegations => ExecutorDelegationsListed,
        RequestBuildAuthorization => BuildAuthorizationGranted,
        RecordBuildAdmission => BuildAdmissionRecorded,
        DispatchRemoteBuild => RemoteBuildDispatched,
        RequestRemoteBuildCancel => RemoteBuildCancelRequested,
        ResolveTicketCommit => TicketCommitResolved,
        ReadLandingColumns => LandingColumnsRead,
        ReadCurrentScripts => CurrentScriptsRead,
        CheckRecordDependency => RecordDependencyChecked,
    }

    outbound ProjectBroadcast => ProjectBroadcast {
        MachineTrustConfirmed => MachineTrustConfirmed,
        MachineRemovalCompleted { machine } => MachineRemovalCompleted { machine },
        ProjectCreated { project_id } => ProjectCreated { project_id },
        ProjectRenamed { project_id, name } => ProjectRenamed { project_id, name },
        ProjectChanged { project_id } => ProjectChanged { project_id },
        ReceivedReviewChanged { project_id, change_id } => ReceivedReviewChanged { project_id, change_id },
        TicketOrderChanged { project_id } => TicketOrderChanged { project_id },
        TicketEvidenceChanged { ticket_id } => TicketEvidenceChanged { ticket_id },
        GlobalCanvasChanged => GlobalCanvasChanged,
    }
}

/// Bind pack requests to the authenticated peer before forwarding them to the actor.
pub(super) fn authorize_project_request(
    payload: &ProjectRequestPayload,
    projection: &AuthProjection,
) -> Result<(), ProjectError> {
    if let ProjectRequestPayload::AdmitRemoteBuild { requester, .. }
    | ProjectRequestPayload::ConfirmRemoteBuildAdmission { requester, .. }
    | ProjectRequestPayload::BeginRemoteBuildStaging { requester, .. }
    | ProjectRequestPayload::StageRemoteBuildChunk { requester, .. }
    | ProjectRequestPayload::CompleteRemoteBuildStaging { requester, .. }
    | ProjectRequestPayload::StartRemoteBuild { requester, .. }
    | ProjectRequestPayload::AbandonRemoteBuild { requester, .. }
    | ProjectRequestPayload::ReadRemoteBuild { requester, .. }
    | ProjectRequestPayload::CancelRemoteBuild { requester, .. }
    | ProjectRequestPayload::ReleaseRemoteBuild { requester, .. }
    | ProjectRequestPayload::ReportRemoteBuild { requester, .. }
    | ProjectRequestPayload::RunDelegatedWorkspaceBuild { requester, .. } = payload
        && requester != &projection.issuer.to_string()
    {
        return Err(ProjectError::PeerIdentityMismatch);
    }
    if let ProjectRequestPayload::ReadPairingBundle {
        requester,
        machine_key,
        encryption_key,
        ..
    } = payload
        && (requester != &projection.issuer
            || &machine_key.0 != projection.issuer.public_key().as_bytes()
            || encryption_key != machine_key)
    {
        return Err(ProjectError::PeerIdentityMismatch);
    }
    if let ProjectRequestPayload::FetchRepositoryPack { requester, .. }
    | ProjectRequestPayload::AuthorizeBuildRun { requester, .. }
    | ProjectRequestPayload::AnnounceProjectRoutineSource { requester, .. }
    | ProjectRequestPayload::FireProjectRoutineSource { requester, .. }
    | ProjectRequestPayload::DiscoverProjectRoutineSources { requester, .. }
    | ProjectRequestPayload::ListDelegatedExecutionRecords { requester, .. }
    | ProjectRequestPayload::OpenDelegatedExecutionRecord { requester, .. } = payload
        && requester != &projection.issuer
    {
        return Err(ProjectError::PeerIdentityMismatch);
    }
    if let ProjectRequestPayload::AdoptProjectTask { controller, .. }
    | ProjectRequestPayload::DelegateFlow { controller, .. }
    | ProjectRequestPayload::CaptureDelegatedTask { controller, .. }
    | ProjectRequestPayload::ReadDelegation { controller, .. }
    | ProjectRequestPayload::AcknowledgeDelegationResult { controller, .. }
    | ProjectRequestPayload::InterruptDelegation { controller, .. }
    | ProjectRequestPayload::LandDelegation { controller, .. } = payload
        && controller != &projection.issuer
    {
        return Err(ProjectError::PeerIdentityMismatch);
    }
    if let ProjectRequestPayload::ListSharedStories { requester, .. }
    | ProjectRequestPayload::OpenSharedStory { requester, .. }
    | ProjectRequestPayload::ReadSharedRecipientEnvelope { requester, .. }
    | ProjectRequestPayload::ListSharedChanges { requester, .. }
    | ProjectRequestPayload::OpenSharedChange { requester, .. }
    | ProjectRequestPayload::ReadSharedChangeEnvelope { requester, .. } = payload
        && requester != &projection.issuer
    {
        return Err(ProjectError::PeerIdentityMismatch);
    }
    if let ProjectRequestPayload::SubmitSharingAcceptance { requester, .. }
    | ProjectRequestPayload::ReadAddressedSharingStatus { requester, .. } = payload
        && requester != &projection.issuer
    {
        return Err(ProjectError::PeerIdentityMismatch);
    }
    if let ProjectRequestPayload::DeliverSharingInvitation { receipt } = payload
        && receipt.owner_peer_id != projection.issuer
    {
        return Err(ProjectError::PeerIdentityMismatch);
    }
    if let ProjectRequestPayload::DeliverSharingDecision { owner_peer, .. } = payload
        && owner_peer != &projection.issuer
    {
        return Err(ProjectError::PeerIdentityMismatch);
    }
    Ok(())
}

impl From<SharedInfraError> for ProjectError {
    fn from(error: SharedInfraError) -> Self {
        match error {
            SharedInfraError::ChannelSend { .. } => Self::ChannelSend,
            SharedInfraError::ChannelRecv { .. }
            | SharedInfraError::OneshotReplyTimeout { .. }
            | SharedInfraError::OneshotReplyMissing { .. } => Self::ChannelReceive,
        }
    }
}

pub(super) use __Project_generated_routing::ProjectGeneratedHandler;

impl DomainDescriptorFactory<EventBus<YachBroadcast>> for ProjectDomain
where
    YachBroadcast: Clone + Send + 'static,
    ProjectBroadcast: Into<YachBroadcast> + Clone + Send + 'static,
{
    fn callbacks() -> DomainCallbacks<EventBus<YachBroadcast>> {
        fn construct<'facade, 'bus>(
            facade: &'facade mut ConstructionFacade<'bus, EventBus<YachBroadcast>>,
        ) -> DomainFuture<'facade>
        where
            YachBroadcast: Clone + Send + 'static,
            ProjectBroadcast: Into<YachBroadcast> + Clone + Send + 'static,
        {
            Box::pin(async move {
                let handler = handle::new(facade).await;
                tokio::spawn(async move { handler.run().await });
            })
        }
        DomainCallbacks {
            new: construct,
            start: |context| Box::pin(start(context)),
            stop: |context| Box::pin(stop(context)),
        }
    }
}

/// Releases Project's startup work, which sends on the bus, once every domain is registered.
async fn start(context: BusRpcContext) {
    let _ = dispatch_lifecycle_request::<ProjectDomain, _, _, _>(context, |reply_to| ProjectRequest {
        reply_to,
        payload: ProjectRequestPayload::StartRuntime,
    })
    .await;
}

async fn stop(context: BusRpcContext) {
    let _ = dispatch_lifecycle_request::<ProjectDomain, _, _, _>(context, |reply_to| ProjectRequest {
        reply_to,
        payload: ProjectRequestPayload::StopRuntime,
    })
    .await;
}
