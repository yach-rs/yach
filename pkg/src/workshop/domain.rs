use aves::bus::EventBus;
use aves::config::ConfigDirectory;
use aves::runtime::{ConstructionFacade, DomainCallbacks, DomainDescriptorFactory, DomainFuture};
use aves::utils::errors::SharedInfraError;

use super::handle;
use super::messages::{
    AcceptWorkshopTrialInput, ApplyLinkedPlacementInput, ApproveProjectPatchInput, ContextLaunchRecordedOutput,
    ContextLaunchSessionRecordedOutput, CopyWorkInput, DelegatedContextMaterializedOutput, DismissProjectPatchInput,
    DismissSuggestionInput, IntentStartedOutput, LinkWorkInput, LinkedPlacementAppliedOutput,
    MaterializeDelegatedContextInput, ProjectPatchAppliedOutput, ProjectPatchDismissedOutput, RecordContextLaunchInput,
    RecordContextLaunchSessionInput, RunTrialInput, StartIntentInput, StartSuggestedIntentInput,
    SuggestionDismissedOutput, SwitchWorkInput, TrialStartedOutput, UnlinkWorkInput, WorkAcceptedOutput,
    WorkLinkedOutput, WorkshopBroadcast, WorkshopPrivilegedAcceptWorkshopTrial, WorkshopPrivilegedApplyLinkedPlacement,
    WorkshopPrivilegedApproveProjectPatch, WorkshopPrivilegedCopyWork, WorkshopPrivilegedDismissProjectPatch,
    WorkshopPrivilegedDismissSuggestion, WorkshopPrivilegedLinkWork, WorkshopPrivilegedMaterializeDelegatedContext,
    WorkshopPrivilegedRecordContextLaunch, WorkshopPrivilegedRecordContextLaunchSession, WorkshopPrivilegedRunTrial,
    WorkshopPrivilegedStartIntent, WorkshopPrivilegedStartSuggestedIntent, WorkshopPrivilegedSwitchWork,
    WorkshopPrivilegedUnlinkWork, WorkshopRequest, WorkshopRequestPayload, WorkshopResponse,
    WorkshopSudoServicePrivilegeMapping,
};
use super::types::WorkshopError;
use crate::application_ui::labels::workshop as labels;
use crate::project::ProjectSudoService;
use crate::user::UserSudoService;
use crate::utils::events::YachBroadcast;

pub struct WorkshopDomain;

aves::domain! {
    marker WorkshopDomain;
    request WorkshopRequestPayload => WorkshopResponse
    error = WorkshopError
    transport = WorkshopError
    transport_error_path = SharedInfraError
    target = "workshop";
    pub service WorkshopSudoService {
        StartIntent => IntentStarted,
        StartSuggestedIntent => IntentStarted,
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
    }
    outbound WorkshopResponse => WorkshopBroadcast {
        IntentsChanged => Intents,
        TrialsChanged => Trials,
        WorkChanged => Work,
        LinksChanged => Links,
        SuggestionsChanged => Suggestions,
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
                .expect(labels::CONFIG_DIRECTORY_REQUIRED)
                .0
                .clone();
            let bus_context = facade.root_context().clone();
            let user = facade.reader::<dyn UserSudoService>();
            let project = facade.reader::<dyn ProjectSudoService>();
            let identity = facade.reader::<dyn corv::DiscussIdentityService>();
            let service = facade.publisher::<dyn WorkshopSudoService>();
            let future = handle::new(
                facade.bus_mut(),
                config_dir,
                bus_context,
                user,
                project,
                identity,
                service,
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
