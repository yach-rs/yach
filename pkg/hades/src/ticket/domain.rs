use aves::bus::EventBus;
use aves::config::BootDirectories;
use aves::flow::NodeRegistrationSupply;
use aves::runtime::{ConstructionFacade, DomainCallbacks, DomainDescriptorFactory, DomainFuture, ServicePublisher};
use aves::utils::errors::SharedInfraError;

use crate::app::ProfileRoots;
use crate::utils::events::YachBroadcast;
use crate::utils::session_enqueue::SessionEnqueueHandle;

use super::handle;
use super::messages::{
    AddFileReviewNoteInput, FileReviewWrittenOutput, SetFileReviewAcceptanceInput, SubmitFileReviewInput,
    TicketPrivilegedAddFileReviewNote, TicketPrivilegedSetFileReviewAcceptance, TicketPrivilegedSubmitFileReview,
};
use super::messages::{
    AppendRemoteBuildOutputInput, BuildAdmissionConfirmedOutput, BuildAllowedMachineClearedOutput,
    BuildAllowedMachineSetOutput, BuildDefaultClearedOutput, BuildDefaultSetOutput, ClaimRemoteBuildRunInput,
    ClearBuildAllowedMachineInput, ClearBuildDefaultInput, ConfirmBuildAdmissionInput, FallbackBuildAsUserInput,
    FinishRemoteBuildInput, MarkRemoteBuildUnknownInput, PrepareRemoteExecutionInput, RemoteBuildFactsUpdatedOutput,
    RemoteBuildFinishedOutput, RemoteBuildOutputAppendedOutput, RemoteBuildRunClaimedOutput,
    RemoteBuildUnknownMarkedOutput, SetBuildAllowedMachineInput, SetBuildDefaultInput,
    TicketPrivilegedAppendRemoteBuildOutput, TicketPrivilegedClaimRemoteBuildRun,
    TicketPrivilegedClearBuildAllowedMachine, TicketPrivilegedClearBuildDefault, TicketPrivilegedConfirmBuildAdmission,
    TicketPrivilegedFallbackBuildAsUser, TicketPrivilegedFinishRemoteBuild, TicketPrivilegedMarkRemoteBuildUnknown,
    TicketPrivilegedPrepareRemoteExecution, TicketPrivilegedSetBuildAllowedMachine, TicketPrivilegedSetBuildDefault,
    TicketPrivilegedUpdateRemoteBuildFacts, UpdateRemoteBuildFactsInput,
};
use super::messages::{
    ApproveStageInput, ArchiveTicketInput, AuthorizeRemoteBuildInput, BuildGrantClearedOutput, BuildGrantSetOutput,
    BuildRunReadOutput, BuildRunsListedOutput, BuildStartedOutput, CancelInteractiveSessionInput, CancelTicketInput,
    CaptureLandingInput, CaptureTicketValuesInput, ClearBuildGrantInput, GetInteractiveSessionRootInput,
    GetJoinOutcomeInput, HandOverSessionInput, InteractiveFailureRecordedOutput, InteractiveSessionCancelledOutput,
    InteractiveSessionRootFoundOutput, InteractiveSessionStartedOutput, InteractiveSessionTickedOutput,
    IsJustDoItStageInput, JoinOutcomeFoundOutput, JoinOutcomeRecordedOutput, JustDoItStageCheckedOutput,
    LandingCapturedOutput, ListBuildRunsInput, ListProjectTicketIdsInput, ProjectTicketIdsListedOutput,
    ReadBuildRunInput, ReconcileSequencesInput, RecordInteractiveFailureInput, RecordJoinOutcomeInput,
    RecoverMissingStageInput, RemoteBuildAuthorizedOutput, RunBuildAsUserInput, SequencesReconciledOutput,
    SessionHandedOverOutput, SessionTakenBackOutput, SetBuildGrantInput, StageApprovedOutput, StageLaunchedOutput,
    StartInteractiveSessionInput, TakeBackSessionInput, TickInteractiveSessionInput, TicketArchiveRequestedOutput,
    TicketBroadcast, TicketCancellationRequestedOutput, TicketPrivilegedApproveStage, TicketPrivilegedArchiveTicket,
    TicketPrivilegedAuthorizeRemoteBuild, TicketPrivilegedCancelInteractiveSession, TicketPrivilegedCancelTicket,
    TicketPrivilegedCaptureLanding, TicketPrivilegedCaptureTicketValues, TicketPrivilegedClearBuildGrant,
    TicketPrivilegedGetInteractiveSessionRoot, TicketPrivilegedGetJoinOutcome, TicketPrivilegedHandOverSession,
    TicketPrivilegedIsJustDoItStage, TicketPrivilegedListBuildRuns, TicketPrivilegedListProjectTicketIds,
    TicketPrivilegedReadBuildRun, TicketPrivilegedReconcileSequences, TicketPrivilegedRecordInteractiveFailure,
    TicketPrivilegedRecordJoinOutcome, TicketPrivilegedRecoverMissingStage, TicketPrivilegedRunBuildAsUser,
    TicketPrivilegedSetBuildGrant, TicketPrivilegedStartInteractiveSession, TicketPrivilegedTakeBackSession,
    TicketPrivilegedTickInteractiveSession, TicketRequest, TicketRequestPayload, TicketSudoServicePrivilegeMapping,
    TicketValuesCapturedOutput,
};
use super::messages::{ArchivedTicketReadOutput, ReadArchivedTicketInput, TicketPrivilegedReadArchivedTicket};
use super::messages::{ArchivedTicketSharedOutput, ShareArchivedTicketInput, TicketPrivilegedShareArchivedTicket};
use super::messages::{ArchivedTicketsListedOutput, ListArchivedTicketsInput, TicketPrivilegedListArchivedTickets};
use super::messages::{BuildCancellationRequestedOutput, CancelBuildRunInput, TicketPrivilegedCancelBuildRun};
use super::messages::{
    GetRecordedSessionRootInput, RecordedSessionRootFoundOutput, TicketPrivilegedGetRecordedSessionRoot,
};
use super::messages::{ImportTicketHistoryInput, TicketHistoryImportedOutput, TicketPrivilegedImportTicketHistory};
use super::messages::{ListRunningBuildsInput, RunningBuildsListedOutput, TicketPrivilegedListRunningBuilds};
use super::messages::{
    MergeBackRerunOutput, MergeBackSessionResolvedOutput, RerunMergeBackInput, ResolveMergeBackSessionInput,
    SetTakeoffOverrideInput, TakeoffOverrideSetOutput, TicketPrivilegedRerunMergeBack,
    TicketPrivilegedResolveMergeBackSession, TicketPrivilegedSetTakeoffOverride,
};
use super::messages::{
    PublicationContextReadOutput, ReadPublicationContextInput, TicketPrivilegedReadPublicationContext,
};
use super::messages::{ReadTicketFileReviewInput, TicketFileReviewReadOutput, TicketPrivilegedReadTicketFileReview};
use super::messages::{ReadTicketFilesInput, TicketFilesReadOutput, TicketPrivilegedReadTicketFiles};
use super::messages::{ReadWorkbookMessageInput, TicketPrivilegedReadWorkbookMessage, WorkbookMessageReadOutput};
use super::types::TicketError;
use crate::gate::GateSudoService;
use corv::{DiscussIdentityService, DiscussStreamingService};

/// Marker for the durable ticket sequence domain.
pub struct TicketDomain;

aves::domain! {
    marker TicketDomain;
    request TicketRequestPayload => TicketResponse
    error = TicketError
    transport = TicketError
    transport_error_path = SharedInfraError
    target = "ticket";

    pub service TicketSudoService {
        ImportTicketHistory => TicketHistoryImported,
        ListArchivedTickets => ArchivedTicketsListed,
        ShareArchivedTicket => ArchivedTicketShared,
        ReadArchivedTicket => ArchivedTicketRead,
        ReadTicketFiles => TicketFilesRead,
        ReadTicketFileReview => TicketFileReviewRead,
        SetFileReviewAcceptance => FileReviewWritten,
        AddFileReviewNote => FileReviewWritten,
        SubmitFileReview => FileReviewWritten,
        SetTakeoffOverride => TakeoffOverrideSet,
        ResolveMergeBackSession => MergeBackSessionResolved,
        RerunMergeBack => MergeBackRerun,
        SetBuildGrant => BuildGrantSet,
        ClearBuildGrant => BuildGrantCleared,
        SetBuildDefault => BuildDefaultSet,
        ClearBuildDefault => BuildDefaultCleared,
        SetBuildAllowedMachine => BuildAllowedMachineSet,
        ClearBuildAllowedMachine => BuildAllowedMachineCleared,
        FallbackBuildAsUser => BuildStarted,
        ClaimRemoteBuildRun => RemoteBuildRunClaimed,
        UpdateRemoteBuildFacts => RemoteBuildFactsUpdated,
        AppendRemoteBuildOutput => RemoteBuildOutputAppended,
        FinishRemoteBuild => RemoteBuildFinished,
        MarkRemoteBuildUnknown => RemoteBuildUnknownMarked,
        ConfirmBuildAdmission => BuildAdmissionConfirmed,
        PrepareRemoteExecution => BuildStarted,
        ListBuildRuns => BuildRunsListed,
        ListRunningBuilds => RunningBuildsListed,
        ReadBuildRun => BuildRunRead,
        CancelBuildRun => BuildCancellationRequested,
        RunBuildAsUser => BuildStarted,
        AuthorizeRemoteBuild => RemoteBuildAuthorized,
        ReadPublicationContext => PublicationContextRead,
        ListProjectTicketIds => ProjectTicketIdsListed,
        IsJustDoItStage => JustDoItStageChecked,
        HandOverSession => SessionHandedOver,
        TakeBackSession => SessionTakenBack,
        RecordJoinOutcome => JoinOutcomeRecorded,
        GetJoinOutcome => JoinOutcomeFound,
        StartInteractiveSession => InteractiveSessionStarted,
        TickInteractiveSession => InteractiveSessionTicked,
        CancelInteractiveSession => InteractiveSessionCancelled,
        RecordInteractiveFailure => InteractiveFailureRecorded,
        GetInteractiveSessionRoot => InteractiveSessionRootFound,
        GetRecordedSessionRoot => RecordedSessionRootFound,
        CaptureTicketValues => TicketValuesCaptured,
        CaptureLanding => LandingCaptured,
        ReadWorkbookMessage => WorkbookMessageRead,
        RecoverMissingStage => StageLaunched,
        ApproveStage => StageApproved,
        CancelTicket => TicketCancellationRequested,
        ArchiveTicket => TicketArchiveRequested,
        ReconcileSequences => SequencesReconciled,
    }

    outbound TicketBroadcast => TicketBroadcast {
        TicketCreated { ticket_id, project_id } => TicketCreated { ticket_id, project_id },
        TicketChanged { ticket_id } => TicketChanged { ticket_id },
        TicketTagsChanged { ticket_id, tag, added } => TicketTagsChanged { ticket_id, tag, added },
        BuildRunChanged { ticket_id, run_id } => BuildRunChanged { ticket_id, run_id },
        SessionChanged { session_id } => SessionChanged { session_id },
    }
}

impl From<SharedInfraError> for TicketError {
    fn from(error: SharedInfraError) -> Self {
        match error {
            SharedInfraError::ChannelSend {
                target_domain,
                operation,
                cause,
            } => Self::ChannelSend {
                target_domain,
                operation,
                cause,
            },
            SharedInfraError::ChannelRecv {
                target_domain,
                operation,
                cause,
            }
            | SharedInfraError::OneshotReplyMissing {
                target_domain,
                operation,
                cause,
            } => Self::ChannelRecv {
                target_domain,
                operation,
                cause,
            },
            SharedInfraError::OneshotReplyTimeout {
                target_domain,
                operation,
                timeout,
            } => Self::ChannelRecv {
                target_domain,
                operation,
                cause: timeout,
            },
        }
    }
}

pub(super) use __Ticket_generated_routing::TicketGeneratedHandler;

impl DomainDescriptorFactory<EventBus<YachBroadcast>> for TicketDomain {
    fn callbacks() -> DomainCallbacks<EventBus<YachBroadcast>> {
        fn construct<'facade, 'bus>(
            facade: &'facade mut ConstructionFacade<'bus, EventBus<YachBroadcast>>,
        ) -> DomainFuture<'facade> {
            let boot = facade
                .reader::<BootDirectories>()
                .get()
                .expect("Config boot directories must be published");
            let roots = ProfileRoots::new(boot.data_dir.clone(), boot.cache_dir.clone());
            let bus_context = facade.root_context().clone();
            let registrations = facade
                .input::<NodeRegistrationSupply>()
                .expect("Ticket requires a configuration directory.")
                .clone();
            let service: ServicePublisher<dyn TicketSudoService> = facade.publisher();
            let gate = facade.reader::<dyn GateSudoService>();
            let discuss = facade.reader::<dyn DiscussStreamingService>();
            let identity = facade.reader::<dyn DiscussIdentityService>();
            let project = facade.reader::<dyn crate::project::ProjectSudoService>();
            let documents = facade.reader::<dyn crate::documents::DocumentsSudoService>();
            let tasks = facade.reader::<dyn crate::tasks::TaskSudoService>();
            let debate_lifecycle = facade.reader::<dyn corv::DebateNodeLifecycleService>();
            let debate_operator = facade.reader::<dyn corv::DebateOperatorService>();
            let enqueue = facade
                .input::<SessionEnqueueHandle>()
                .cloned()
                .unwrap_or_default();
            let future = handle::new(
                facade.bus_mut(),
                roots,
                bus_context,
                service,
                registrations,
                handle::DiscussServices {
                    identity,
                    debate_lifecycle,
                    debate_operator,
                    enqueue,
                },
                handle::ServiceReaders {
                    gate,
                    discuss,
                    project,
                    documents: Some(documents),
                    tasks: Some(tasks),
                },
            );
            Box::pin(async move {
                let handler = future.await;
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
