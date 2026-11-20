use aves::auth::{AuthProjection, MachineIssuerId};
use aves::bus::EventBus;
use aves::runtime::{ConstructionFacade, DomainCallbacks, DomainDescriptorFactory, DomainFuture};
use aves::utils::errors::SharedInfraError;

use crate::utils::events::YachBroadcast;

use super::handle;
use super::messages::{
    AcknowledgeDelegatedTrialInput, ConfirmConnectionInput, ConnectionConfirmedOutput,
    ProjectPrivilegedAcknowledgeDelegatedTrial, ProjectPrivilegedConfirmConnection,
    ProjectPrivilegedReadDelegatedTrial, ReadDelegatedTrialInput,
};
use super::messages::{
    AddProjectCacheInput, BindProjectRootInput, CheckRecordDependencyInput, CommitBackStageInput,
    CurrentScriptsReadOutput, DelegatedStageLandedOutput, DelegationForFlowReadOutput, DelegationReviewReadOutput,
    DelegationUpdatedOutput, EnsureResearcherProjectInput, HandOffProjectTaskInput, LandExecutionInput,
    LandingColumnsReadOutput, LandingExecutedOutput, LaunchDelegatedStageInput, LaunchDelegatedTrialInput,
    ListMachineRemovalsInput, ListProjectCachesInput, ListRotationDeliveriesInput, MachineRemovalStartedOutput,
    MachineRemovalsListedOutput, PairingAdoptionStagedOutput, ProjectBindingChangedOutput, ProjectBroadcast,
    ProjectCacheAddedOutput, ProjectCacheRemovedOutput, ProjectCachesListedOutput, ProjectPrivilegedAddProjectCache,
    ProjectPrivilegedBindProjectRoot, ProjectPrivilegedCheckRecordDependency, ProjectPrivilegedCommitBackStage,
    ProjectPrivilegedEnsureResearcherProject, ProjectPrivilegedHandOffProjectTask, ProjectPrivilegedLandExecution,
    ProjectPrivilegedLaunchDelegatedStage, ProjectPrivilegedLaunchDelegatedTrial, ProjectPrivilegedListMachineRemovals,
    ProjectPrivilegedListProjectCaches, ProjectPrivilegedListRotationDeliveries, ProjectPrivilegedReadCurrentScripts,
    ProjectPrivilegedReadDelegationForFlow, ProjectPrivilegedReadDelegationReview, ProjectPrivilegedReadLandingColumns,
    ProjectPrivilegedReadStageLanding, ProjectPrivilegedReadWorkLocation, ProjectPrivilegedRemoveProjectCache,
    ProjectPrivilegedResolveTicketCommit, ProjectPrivilegedSaveWorkspaceIntent, ProjectPrivilegedSetProjectLogo,
    ProjectPrivilegedSetWorkspaceCancelMode, ProjectPrivilegedStagePairingAdoption,
    ProjectPrivilegedStartMachineRemoval, ProjectPrivilegedUnbindProject, ProjectPrivilegedValidateProjectRoot,
    ProjectRequest, ProjectRequestPayload, ProjectRootValidatedOutput, ProjectSudoServicePrivilegeMapping,
    ProjectTaskHandedOffOutput, ReadCurrentScriptsInput, ReadDelegationForFlowInput, ReadDelegationReviewInput,
    ReadLandingColumnsInput, ReadStageLandingInput, ReadWorkLocationInput, RecordDependencyCheckedOutput,
    RemoveProjectCacheInput, ResearcherProjectEnsuredOutput, ResolveTicketCommitInput, RotationDeliveriesListedOutput,
    SaveWorkspaceIntentInput, SetProjectLogoInput, SetWorkspaceCancelModeInput, StageCommittedBackOutput,
    StageLandingReadOutput, StagePairingAdoptionInput, StartMachineRemovalInput, TicketCommitResolvedOutput,
    UnbindProjectInput, ValidateProjectRootInput, WorkLocationReadOutput, WorkspaceCancelModeSetOutput,
    WorkspaceIntentSavedOutput,
};
use super::messages::{
    ApplyTaskRevisionInput, ProjectPrivilegedApplyTaskRevision, ProjectPrivilegedRestoreTaskRevision,
    RestoreTaskRevisionInput, TaskRevisionAppliedOutput, TaskRevisionRestoredOutput,
};
use super::messages::{
    InterruptDelegatedStageInput, LandDelegatedStageInput, ProjectPrivilegedInterruptDelegatedStage,
    ProjectPrivilegedLandDelegatedStage,
};
use super::messages::{
    PrepareStageReviewWorkspaceInput, ProjectPrivilegedPrepareStageReviewWorkspace, StageReviewWorkspacePreparedOutput,
};
use super::messages::{
    ProjectPrivilegedReadPublicationContext, ProjectPrivilegedReadPublicationRecords, PublicationContextReadOutput,
    PublicationRecordsReadOutput, ReadPublicationContextInput, ReadPublicationRecordsInput,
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
        ConfirmConnection => ConnectionConfirmed,
        ApplyTaskRevision => TaskRevisionApplied,
        RestoreTaskRevision => TaskRevisionRestored,
        EnsureResearcherProject => ResearcherProjectEnsured,
        ReadPublicationContext => PublicationContextRead,
        ReadPublicationRecords => PublicationRecordsRead,
        StartMachineRemoval => MachineRemovalStarted,
        ListMachineRemovals => MachineRemovalsListed,
        ListRotationDeliveries => RotationDeliveriesListed,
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
        ListProjectCaches => ProjectCachesListed,
        BindProjectRoot => ProjectBindingChanged,
        SetProjectLogo => ProjectBindingChanged,
        UnbindProject => ProjectBindingChanged,
        AddProjectCache => ProjectCacheAdded,
        RemoveProjectCache => ProjectCacheRemoved,
        ValidateProjectRoot => ProjectRootValidated,
        SaveWorkspaceIntent => WorkspaceIntentSaved,
        SetWorkspaceCancelMode => WorkspaceCancelModeSet,
        CommitBackStage => StageCommittedBack,
        PrepareStageReviewWorkspace => StageReviewWorkspacePrepared,
        ReadStageLanding => StageLandingRead,
        LandExecution => LandingExecuted,
        ReadWorkLocation => WorkLocationRead,
        ResolveTicketCommit => TicketCommitResolved,
        ReadLandingColumns => LandingColumnsRead,
        ReadCurrentScripts => CurrentScriptsRead,
        CheckRecordDependency => RecordDependencyChecked,
    }

    outbound ProjectBroadcast => ProjectBroadcast {
        MachineRemovalCompleted { machine } => MachineRemovalCompleted { machine },
        ProjectCreated { project_id } => ProjectCreated { project_id },
        ProjectRenamed { project_id, name } => ProjectRenamed { project_id, name },
        ProjectChanged { project_id } => ProjectChanged { project_id },
        GlobalCanvasChanged => GlobalCanvasChanged,
    }
}

/// Bind pack requests to the authenticated peer before forwarding them to the actor.
pub(super) fn authorize_project_request(
    payload: &ProjectRequestPayload,
    projection: &AuthProjection,
) -> Result<(), ProjectError> {
    if let ProjectRequestPayload::ReadPairingBundle {
        requester,
        machine_key,
        encryption_key,
        ..
    } = payload
    {
        let issuer = machine_key
            .to_string()
            .parse::<MachineIssuerId>()
            .map_err(|_| ProjectError::PeerIdentityMismatch)?;
        if requester != &projection.issuer || issuer != projection.issuer || encryption_key != machine_key {
            return Err(ProjectError::PeerIdentityMismatch);
        }
    }
    if let ProjectRequestPayload::FetchRepositoryPack { requester, .. }
    | ProjectRequestPayload::ListDelegatedExecutionRecords { requester, .. }
    | ProjectRequestPayload::OpenDelegatedExecutionRecord { requester, .. } = payload
        && requester != &projection.issuer
    {
        return Err(ProjectError::PeerIdentityMismatch);
    }
    if let ProjectRequestPayload::AdoptProjectTask { controller, .. }
    | ProjectRequestPayload::DelegateFlow { controller, .. }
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
    | ProjectRequestPayload::ReadSharedRecipientEnvelope { requester, .. } = payload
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
            start: |_| Box::pin(async {}),
            stop: |_| Box::pin(async {}),
        }
    }
}
