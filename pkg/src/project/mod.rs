mod actor;
mod agent_project;
mod canvas_context;
mod delegation_ops;
mod local_binding;
mod machine_ops;
mod move_here;
mod my_day_task;
mod sonya_session;
pub(crate) use agent_project::ensure_sonya_project;
pub(crate) use my_day_task::ensure_my_day_task;
pub(crate) use sonya_session::{EnsureMode, SonyaScope};
pub(crate) use sonya_session::{bootstrap_nudges, ensure_researcher_session, project_sonya_provider};
pub(crate) mod caches;
pub(crate) mod canvas;
pub mod delegation;
mod domain;
mod handle;
pub(crate) mod knowledge_summary;
mod messages;
mod records;
mod remote_records;
mod removal;
mod shared_records;
pub(crate) use shared_records::{ReceivedAttestation, ReceivedCacheState, ReceivedStory, ReceivedStoryNotice};
mod rotation_delivery;
pub use removal::RemovalStatus;
mod schema_history;
#[cfg(test)]
pub(super) use messages::{ProjectRequest, ProjectRequestPayload, ProjectResponse};
pub(crate) use schema_history::{ProjectSchemaSnapshot, read_active_schema_snapshot};
mod scripts;
mod settings_ops;
mod stage_review;
mod task_handoff;
mod task_revision;
mod tasks;
pub(crate) mod transfer;
mod types;
pub(crate) mod workspace;
mod workspace_ops;
pub use records::{ExecutionDisposition, ProjectExecutionRecord, PublicationAttestation, PublicationSnapshot};
pub use workspace::RecordColumns;
pub use workspace::{ProjectDirtyCount, ProjectGitHistory, ProjectRefComparison};

pub use canvas::CanvasErrorReason;
pub use delegation::{DelegationError, client::DelegationClientError, launch::ReceiverPreparationError};
pub use domain::{ProjectDomain, ProjectSudoService};
pub(crate) use messages::{
    EnsureSonyaScopeSessionInput, GetSonyaScopeForSessionInput, ListSonyaScopeSessionsInput, SonyaScopeSession,
    dispatch_ensure_sonya_scope_session, dispatch_get_sonya_scope_for_session, dispatch_list_sonya_scope_sessions,
};
pub use messages::{ReadPublicationContextInput, ReadPublicationRecordsInput};
pub use transfer::{FetchError, TransferError};
pub use workspace::WorkspaceError;
#[cfg(test)]
type TestService = std::sync::Arc<dyn ProjectSudoService>;

#[cfg(test)]
pub(super) fn unavailable_test_service() -> TestService {
    let (service, receiver) = domain::ProjectSudoServiceImpl::channel(1);
    drop(receiver);
    service
}

pub use messages::BindProjectRootInput;
pub(crate) use messages::CheckRecordDependencyInput;
pub(crate) use messages::EnsureResearcherProjectInput;
pub(crate) use messages::HandOffProjectTaskInput;
pub use messages::LandingOutcome;
pub(crate) use messages::LaunchDelegatedStageInput;
pub(crate) use messages::LaunchDelegatedTrialInput;
pub(crate) use messages::PrepareStageReviewWorkspaceInput;
pub(crate) use messages::ReadDelegationForFlowInput;
pub(crate) use messages::ReadDelegationReviewInput;
pub(crate) use messages::ResolveTicketCommitInput;
pub use messages::SetProjectLogoInput;
pub(crate) use messages::StagePairingAdoptionInput;
pub(crate) use messages::{AcknowledgeDelegatedTrialInput, ReadDelegatedTrialInput};
pub(crate) use messages::{AddProjectCacheInput, ListProjectCachesInput, RemoveProjectCacheInput};
pub(crate) use messages::{ApplyTaskRevisionInput, RestoreTaskRevisionInput};
pub(crate) use messages::{CompareProjectUserCopyInput, dispatch_compare_project_user_copy};
pub(crate) use messages::{ConfirmConnectionInput, ConnectionIntent};
pub(crate) use messages::{
    CreateProjectInput, GetProjectInput, ListProjectsInput, dispatch_create_project, dispatch_get_project,
    dispatch_list_projects,
};
pub use messages::{
    DecideSharingMemberInput, InviteSharingMemberInput, ListSharingAcceptancesInput,
    ReadMyCollectiveParticipationInput, RegisterMemberMachineInput, RemoveSharingMemberInput, SetChainPolicyInput,
    SetMemberPowerInput, SetMyValidatorSplitInput, SetShareGrantInput, dispatch_decide_sharing_member,
    dispatch_invite_sharing_member, dispatch_list_sharing_acceptances, dispatch_read_my_collective_participation,
    dispatch_register_member_machine, dispatch_remove_sharing_member, dispatch_set_chain_policy,
    dispatch_set_member_power, dispatch_set_my_validator_split, dispatch_set_share_grant,
};
pub(crate) use messages::{
    DismissReceivedStoryNoticeInput, ListReceivedStoriesInput, ListReceivedStoryNoticesInput, OpenReceivedStoryInput,
    dispatch_dismiss_received_story_notice, dispatch_list_received_stories, dispatch_list_received_story_notices,
    dispatch_open_received_story,
};
pub use messages::{
    EnableProjectSharingInput, ReadProjectSharingInput, dispatch_enable_project_sharing, dispatch_read_project_sharing,
};
pub use messages::{GetProjectCanvasContextInput, dispatch_get_project_canvas_context};
pub(crate) use messages::{InterruptDelegatedStageInput, LandDelegatedStageInput};
pub(crate) use messages::{
    LandExecutionInput, ReadStageLandingInput, ReadWorkLocationInput, SaveWorkspaceIntentInput,
    SetWorkspaceCancelModeInput,
};
pub use messages::{
    ListExecutionRecordsInput, OpenExecutionRecordInput, dispatch_list_execution_records,
    dispatch_open_execution_record,
};
pub(crate) use messages::{ListMachineRemovalsInput, ListRotationDeliveriesInput, StartMachineRemovalInput};
pub use messages::{
    ListProjectPermissionSetsInput, ListProjectSlotDefinitionsInput, ProjectBroadcast,
    dispatch_list_project_permission_sets, dispatch_list_project_slot_definitions,
    project_operation_descriptors_with_root_error,
};
pub use messages::{ListProjectTasksInput, dispatch_list_project_tasks};
pub(crate) use messages::{ListSharingReceiptsInput, dispatch_list_sharing_receipts};
pub use messages::{ReadProjectChecksInput, dispatch_read_project_checks};
pub(crate) use messages::{RespondToSharingInvitationInput, dispatch_respond_to_sharing_invitation};
pub(crate) use types::SharingInvitationResponse;
// --- tasks apply (subtask 09) ---
pub(crate) use messages::{AttachProjectTaskInput, dispatch_attach_project_task};
// --- project patch (subtask 13) ---
pub(crate) use messages::{
    ListProjectSlotValuesInput, UpsertProjectSlotValueInput, dispatch_list_project_slot_values,
    dispatch_upsert_project_slot_value,
};
pub(crate) use messages::{ListProjectTicketsInput, dispatch_list_project_tickets};
pub(crate) use messages::{ReadCurrentScriptsInput, ReadLandingColumnsInput};
pub(crate) use messages::{ResolveCanvasScriptInput, dispatch_resolve_canvas_script};
pub(crate) use scripts::{CanvasTab, ResolvedCanvasScript, ScriptSurface};
pub use scripts::{CanvasTabScripts, CapturedCanvasScripts, ProjectCanvasScripts, ProjectFlyoverSection};
pub(crate) use types::StageReviewWorkspace;
pub use types::{
    MemberMachineCertificationState, MemberParticipationStatus, ProjectChecksRead, ProjectMachineKind,
    ProjectMyCollectiveParticipation, ProjectSharingState,
};
pub(crate) use types::{Project, ProjectLandingState, ProjectWorkspaceIntent};
pub use types::{
    ProjectError, ProjectRecordDependency, ProjectSlotDefinition, ProjectTaskOutcome, ProjectTaskView,
    ProjectTicketCommit, validate_slot_value,
};
pub(crate) use types::{SharingReceipt, SharingReceiptPhase, SharingReceiptResponseState};

const CREATE_PROJECT_SQL: &str = include_str!("queries/create_project.sql");
const GET_PROJECT_SQL: &str = include_str!("queries/get_project.sql");
const LIST_PROJECTS_SQL: &str = include_str!("queries/list_projects.sql");
const RENAME_PROJECT_SQL: &str = include_str!("queries/rename_project.sql");
