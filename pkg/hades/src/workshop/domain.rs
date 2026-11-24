use aves::bus::EventBus;
use aves::config::ConfigDirectory;
use aves::runtime::{
    ConstructionFacade, DomainCallbacks, DomainDescriptorFactory, DomainFuture, ServicePublisher, ServiceReader,
};
use aves::utils::errors::SharedInfraError;
use corv::DiscussIdentityService;

use super::handle;
use super::messages::{
    AcceptWorkshopTrialInput, ApplyLinkedPlacementInput, ApproveProjectPatchInput, ContextLaunchRecordedOutput,
    ContextLaunchSessionRecordedOutput, CopyWorkInput, DelegatedContextMaterializedOutput, DismissProjectPatchInput,
    DismissStageDraftInput, DismissSuggestionInput, LinkWorkInput, LinkedPlacementAppliedOutput,
    MaterializeDelegatedContextInput, ProjectPatchAppliedOutput, ProjectPatchDismissedOutput, RecordContextLaunchInput,
    RecordContextLaunchSessionInput, RunTrialInput, SaveStageSetInput, StageDraftDismissedOutput, StageSetSavedOutput,
    SuggestionDismissedOutput, SwitchWorkInput, TrialStartedOutput, UnlinkWorkInput, WorkAcceptedOutput,
    WorkLinkedOutput, WorkshopBroadcast, WorkshopPrivilegedAcceptWorkshopTrial, WorkshopPrivilegedApplyLinkedPlacement,
    WorkshopPrivilegedApproveProjectPatch, WorkshopPrivilegedCopyWork, WorkshopPrivilegedDismissProjectPatch,
    WorkshopPrivilegedDismissStageDraft, WorkshopPrivilegedDismissSuggestion, WorkshopPrivilegedLinkWork,
    WorkshopPrivilegedMaterializeDelegatedContext, WorkshopPrivilegedRecordContextLaunch,
    WorkshopPrivilegedRecordContextLaunchSession, WorkshopPrivilegedRunTrial, WorkshopPrivilegedSaveStageSet,
    WorkshopPrivilegedSwitchWork, WorkshopPrivilegedUnlinkWork, WorkshopRequest, WorkshopRequestPayload,
    WorkshopResponse, WorkshopSudoServicePrivilegeMapping,
};
use super::types::{StageNodeKinds, WorkshopError};
use crate::project::ProjectSudoService;
use crate::user::UserSudoService;
use crate::utils::events::YachBroadcast;

pub struct WorkshopDomain;

pub(super) struct WorkshopServices {
    pub(super) user: ServiceReader<dyn UserSudoService>,
    pub(super) project: ServiceReader<dyn ProjectSudoService>,
    pub(super) identity: ServiceReader<dyn DiscussIdentityService>,
    pub(super) publisher: ServicePublisher<dyn WorkshopSudoService>,
}

aves::domain! {
    marker WorkshopDomain;
    request WorkshopRequestPayload => WorkshopResponse
    error = WorkshopError
    transport = WorkshopError
    transport_error_path = SharedInfraError
    target = "workshop";
    pub service WorkshopSudoService {
        DismissSuggestion => SuggestionDismissed,
        RunTrial => TrialStarted,
        // --- acceptance (subtask 07) ---
        AcceptWorkshopTrial => WorkAccepted,
        // --- project patch (subtask 13) ---
        ApproveProjectPatch => ProjectPatchApplied,
        DismissProjectPatch => ProjectPatchDismissed,
        // --- links (subtask 07) ---
        LinkWork => WorkLinked,
        CopyWork => WorkLinked,
        UnlinkWork => WorkLinked,
        SwitchWork => WorkLinked,
        RecordContextLaunch => ContextLaunchRecorded,
        RecordContextLaunchSession => ContextLaunchSessionRecorded,
        MaterializeDelegatedContext => DelegatedContextMaterialized,
        ApplyLinkedPlacement => LinkedPlacementApplied,
        SaveStageSet => StageSetSaved,
        DismissStageDraft => StageDraftDismissed,
    }
    outbound WorkshopResponse => WorkshopBroadcast {
        TrialsChanged => Trials,
        WorkChanged => Work,
        LinksChanged => Links,
        SuggestionsChanged => Suggestions,
        DraftsChanged => Drafts,
    }
}

impl From<SharedInfraError> for WorkshopError {
    fn from(error: SharedInfraError) -> Self {
        match error {
            SharedInfraError::ChannelSend { .. } => Self::ChannelSend,
            SharedInfraError::ChannelRecv { .. }
            | SharedInfraError::OneshotReplyTimeout { .. }
            | SharedInfraError::OneshotReplyMissing { .. } => Self::ChannelReceive,
        }
    }
}

pub(super) use __Workshop_generated_routing::WorkshopGeneratedHandler;

impl DomainDescriptorFactory<EventBus<YachBroadcast>> for WorkshopDomain {
    fn callbacks() -> DomainCallbacks<EventBus<YachBroadcast>> {
        fn construct<'facade, 'bus>(
            facade: &'facade mut ConstructionFacade<'bus, EventBus<YachBroadcast>>,
        ) -> DomainFuture<'facade> {
            let config_dir = facade
                .input::<ConfigDirectory>()
                .expect("Workshop requires a configuration directory")
                .0
                .clone();
            let bus_context = facade.root_context().clone();
            let services = WorkshopServices {
                user: facade.reader(),
                project: facade.reader(),
                identity: facade.reader(),
                publisher: facade.publisher(),
            };
            let stage_node_kinds = facade
                .input::<StageNodeKinds>()
                .expect("Workshop requires the Flow node catalog at construction")
                .clone();
            let future = handle::new(facade.bus_mut(), config_dir, bus_context, services, stage_node_kinds);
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
