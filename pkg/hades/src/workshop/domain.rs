use aves::bus::EventBus;
use aves::config::BootDirectories;
use aves::runtime::{
    ConstructionFacade, DomainCallbacks, DomainDescriptorFactory, DomainFuture, ServicePublisher, ServiceReader,
    dispatch_lifecycle_request,
};
use aves::utils::errors::SharedInfraError;
use corv::{DiscussIdentityService, PolicyResolutionPort};

use super::handle;
use super::messages::{
    AcceptWorkshopTrialInput, ApplyLinkedPlacementInput, ApplyWorkshopPermissionVersionInput, ApproveProjectPatchInput,
    AttachWorkshopPermissionSetInput, CopyWorkInput, DetachWorkshopPermissionSetInput, DirectBriefStoredOutput,
    DismissProjectPatchInput, DismissStageDraftInput, DismissSuggestionInput, LinkWorkInput,
    LinkedPlacementAppliedOutput, PermissionAssignmentsReorderedOutput, PermissionSetAttachedOutput,
    PermissionSetDetachedOutput, PermissionVersionAppliedOutput, ProjectPatchAppliedOutput,
    ProjectPatchDismissedOutput, ReorderWorkshopPermissionAssignmentsInput, RunTrialInput, StageDraftDismissedOutput,
    StoreDirectBriefInput, SuggestionDismissedOutput, SwitchWorkInput, TrialStartedOutput, UnlinkWorkInput,
    WorkAcceptedOutput, WorkLinkedOutput, WorkshopBroadcast, WorkshopPrivilegedAcceptWorkshopTrial,
    WorkshopPrivilegedApplyLinkedPlacement, WorkshopPrivilegedApplyWorkshopPermissionVersion,
    WorkshopPrivilegedApproveProjectPatch, WorkshopPrivilegedAttachWorkshopPermissionSet, WorkshopPrivilegedCopyWork,
    WorkshopPrivilegedDetachWorkshopPermissionSet, WorkshopPrivilegedDismissProjectPatch,
    WorkshopPrivilegedDismissStageDraft, WorkshopPrivilegedDismissSuggestion, WorkshopPrivilegedLinkWork,
    WorkshopPrivilegedReorderWorkshopPermissionAssignments, WorkshopPrivilegedRunTrial,
    WorkshopPrivilegedStoreDirectBrief, WorkshopPrivilegedSwitchWork, WorkshopPrivilegedUnlinkWork, WorkshopRequest,
    WorkshopRequestPayload, WorkshopResponse, WorkshopSudoServicePrivilegeMapping,
};
use super::types::{StageNodeKinds, WorkshopError};
use crate::app::ProfileRoots;
use crate::project::ProjectSudoService;
use crate::user::UserSudoService;
use crate::utils::events::YachBroadcast;
use crate::utils::session_enqueue::SessionEnqueueHandle;

pub struct WorkshopDomain;

pub(super) struct WorkshopServices {
    pub(super) user: ServiceReader<dyn UserSudoService>,
    pub(super) project: ServiceReader<dyn ProjectSudoService>,
    pub(super) identity: ServiceReader<dyn DiscussIdentityService>,
    pub(super) publisher: ServicePublisher<dyn WorkshopSudoService>,
    pub(super) policy_port: ServicePublisher<dyn PolicyResolutionPort>,
}

aves::domain! {
    marker WorkshopDomain;
    request WorkshopRequestPayload => WorkshopResponse
    error = WorkshopError
    transport = WorkshopError
    transport_error_path = SharedInfraError
    target = "workshop";
    pub service WorkshopSudoService {
        StoreDirectBrief => DirectBriefStored,
        AttachWorkshopPermissionSet => PermissionSetAttached,
        DetachWorkshopPermissionSet => PermissionSetDetached,
        ApplyWorkshopPermissionVersion => PermissionVersionApplied,
        ReorderWorkshopPermissionAssignments => PermissionAssignmentsReordered,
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
        ApplyLinkedPlacement => LinkedPlacementApplied,
        DismissStageDraft => StageDraftDismissed,
    }
    outbound WorkshopResponse => WorkshopBroadcast {
        PermissionsChanged => Permissions,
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
            let boot = facade
                .reader::<BootDirectories>()
                .get()
                .expect("Config boot directories must be published");
            let roots = ProfileRoots::new(boot.data_dir.clone(), boot.cache_dir.clone());
            let bus_context = facade.root_context().clone();
            let services = WorkshopServices {
                user: facade.reader(),
                project: facade.reader(),
                identity: facade.reader(),
                publisher: facade.publisher(),
                policy_port: facade.publisher(),
            };
            let stage_node_kinds = facade
                .input::<StageNodeKinds>()
                .expect("Workshop requires the Flow node catalog at construction")
                .clone();
            let enqueue = facade
                .input::<SessionEnqueueHandle>()
                .cloned()
                .unwrap_or_default();
            let future = handle::new(
                facade.bus_mut(),
                roots,
                bus_context,
                services,
                stage_node_kinds,
                enqueue,
            );
            Box::pin(async move {
                let handler = future.await;
                tokio::spawn(async move { handler.run().await });
            })
        }
        DomainCallbacks {
            new: construct,
            start: |context| Box::pin(async move { wake(context, None).await }),
            stop: |_| Box::pin(async {}),
        }
    }
}

pub(crate) async fn wake(context: aves::bus::BusRpcContext, session_id: Option<corv::DiscussSessionId>) {
    let _ = dispatch_lifecycle_request::<WorkshopDomain, _, _, _>(context, |reply_to| WorkshopRequest {
        reply_to,
        payload: WorkshopRequestPayload::WakeDirectBriefs { session_id },
    })
    .await;
}
