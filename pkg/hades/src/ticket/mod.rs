mod actor;
pub(crate) mod approve;
mod archive;
mod archived;
mod arrangement;
mod build_attribution;
mod build_grants;
mod build_remote;
mod build_runs;
mod build_store;
mod capabilities;
mod capture;
mod commit_message;
mod completion;
pub(crate) mod compose;
mod decisions;
mod domain;
mod engine;
mod handle;
mod interactive_node;
mod join_results;
mod launch;
mod merge_back_compose;
mod merge_back_node;
mod merge_back_terminal;
mod messages;
mod my_work;
mod placement;
#[expect(
    clippy::disallowed_macros,
    reason = "Agent prompts are model input, not interface text"
)]
mod prompts;
mod queries;
mod read_model;
mod reconcile;
mod record_levels;
mod review;
mod session;
mod session_tooling;
mod settle;
mod shape;
mod storage_error;
mod tags;
mod types;
mod values;

pub use build_grants::BuildGrantDeny;
pub use capabilities::{CAPABILITIES_SECTION, CapabilitySettings, CapabilityStore};
pub(crate) use compose::configure_graph_agents;
#[cfg(feature = "qa")]
pub use compose::single_node as qa_single_node;
pub use compose::{InstructionEligibility, instruction_eligibility, interactive_child};
pub use messages::AuthorizeRemoteBuildInput;
pub use messages::{
    BuildGrantsListedOutput, ClearBuildGrantInput, ListBuildGrantsInput, SetBuildGrantInput, dispatch_list_build_grants,
};
pub use messages::{
    BuildRunReadOutput, ListBuildRunsInput, ListRunningBuildsInput, ReadBuildRunInput, RunBuildAsUserInput,
    RunningBuildsListedOutput,
};
pub use messages::{CreateTicketInput, dispatch_create_ticket};
pub use messages::{ListTicketsInput, dispatch_list_tickets};
pub use messages::{RefreshStageBaseInput, dispatch_refresh_stage_base};
pub use messages::{RenameStageInput, dispatch_rename_stage};
pub use messages::{ResolveSessionStageInput, SessionStageResolvedOutput, dispatch_resolve_session_stage};
pub(crate) use read_model::StageReceipts;
pub use read_model::{TicketCanvasScripts, archived_detail};
pub(crate) use session_tooling::compose_project_chat_tooling;
pub use types::BuildGrant;
pub(crate) use types::BuildNameMatch;
pub use types::{BuildFailure, BuildRun, BuildRunState, DEFAULT_BUILD_LOG_DIR, build_log_paths};
pub use types::{
    CloseReason, CurrentFactText, LandingNote, LaunchFailure, PlatformPermission, RecordNote, ReopenReason,
    ReopenSource, StageLandingState, TicketSessionIdentity,
};
pub(crate) use values::canvas_fields;

pub use capabilities::CapabilitySubject;
pub use capabilities::{PermissionEffect, PermissionOperation, PermissionRule, PermissionSet};
pub use messages::{
    AddPermissionSetInput, ListPermissionSetsInput, PermissionSetsListedOutput, ResolveCapabilityAssignmentInput,
    ResolveProjectCapabilitiesInput, SetCapabilityAssignmentInput, SetGlobalCapabilityReferencesInput,
    SetPermissionRulesInput, dispatch_add_permission_set, dispatch_list_permission_sets,
    dispatch_resolve_capability_assignment, dispatch_resolve_project_capabilities, dispatch_set_capability_assignment,
    dispatch_set_global_capability_references, dispatch_set_permission_rules,
};
pub use domain::{TicketDomain, TicketSudoService};
pub use messages::ReadPublicationContextInput;
pub use messages::{
    ApproveStageInput, ArchiveTicketInput, CancelTicketInput, CaptureLandingInput, CaptureTicketValuesInput,
    CreateJustDoItInput, CurrentGateTargetInput, GetInteractiveSessionRootInput, GetJoinOutcomeInput,
    GetSessionDriverInput, GetTicketDetailInput, GetTicketInput, HandOverSessionInput, IsJustDoItStageInput,
    LaunchCurrentStageInput, ListArchivedTicketSessionsInput, ListProjectTicketIdsInput, ListTicketSessionsInput,
    ListTicketViewsInput, ReadSessionTicketStateInput, ReconcileSequencesInput, RecordInteractiveFailureInput,
    RenameTicketInput, RequestMessagingApprovalInput, RerunMergeBackInput, ResolveMergeBackSessionInput,
    RetryReviewInput, SetStagePlacementInput, SetTakeoffOverrideInput, SetUpcomingStagesInput, TakeBackSessionInput,
    TicketBroadcast, UpcomingStageEntry, dispatch_create_just_do_it, dispatch_current_gate_target,
    dispatch_get_session_driver, dispatch_get_ticket, dispatch_get_ticket_detail, dispatch_launch_current_stage,
    dispatch_list_archived_ticket_sessions, dispatch_list_ticket_sessions, dispatch_list_ticket_views,
    dispatch_read_session_ticket_state, dispatch_rename_ticket, dispatch_request_messaging_approval,
    dispatch_retry_review, dispatch_set_stage_placement, dispatch_set_upcoming_stages,
    ticket_operation_descriptors_with_root_error,
};
pub use read_model::{
    CurrentFactKind, GateReadView, ReconciliationStatus, ReviewPurpose, ReviewStatus, StagePlacementView, TicketDetail,
    TicketReadView,
};
pub use record_levels::RecordDisplayLevel;
pub use session::{SessionDriver, SessionStageResolution};
pub use storage_error::TicketStorageError;
pub use types::TicketEntry;
pub use types::{
    ApprovalBehavior, ChildSource, CommitMessageState, CommitPreparation, CommitPreparationProvider, EntryStatus, FinishedStage, InteractiveConfig,
    InteractiveSessionState, MergeBackConfig, MergeBackState, ProjectId, SequenceDefinition, StageDefinition,
    StageTakeoffRecord, StageWorkspace, Ticket, TicketError, TicketId, TicketState, WorkshopProvenance,
};

#[cfg(any(test, feature = "test-support"))]
mod test_support;
#[cfg(any(test, feature = "test-support"))]
pub use test_support::{
    TicketRequest, TicketRequestPayload, TicketResponse, test_service_channel, unavailable_test_service,
};
