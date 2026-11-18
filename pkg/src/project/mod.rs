mod actor;
mod agent_project;
mod canvas_context;
mod delegation_ops;
mod machine_ops;
mod move_here;
mod sonya_session;
pub(crate) use agent_project::ensure_sonya_project;
pub(crate) use sonya_session::{
    bootstrap_nudges, ensure_project_sonya_session, ensure_welcome_session, project_sonya_provider,
    project_sonya_sessions, start_reconciliation_session,
};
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
mod tasks;
pub(crate) mod transfer;
mod types;
pub(crate) mod workspace;
pub use records::{ExecutionDisposition, ProjectExecutionRecord};
pub use workspace::RecordColumns;
pub use workspace::{ProjectDirtyCount, ProjectGitHistory, ProjectRefComparison};

pub use canvas::CanvasErrorReason;
pub use delegation::{DelegationError, client::DelegationClientError, launch::ReceiverPreparationError};
pub use domain::{ProjectDomain, ProjectSudoService};
pub use messages::ReadPublicationContextInput;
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
pub(crate) use messages::HandOffProjectTaskInput;
pub use messages::LandingOutcome;
pub(crate) use messages::LaunchDelegatedStageInput;
pub(crate) use messages::PrepareStageReviewWorkspaceInput;
pub(crate) use messages::ReadDelegationForFlowInput;
pub(crate) use messages::ReadDelegationReviewInput;
pub(crate) use messages::ResolveTicketCommitInput;
pub(crate) use messages::StagePairingAdoptionInput;
pub(crate) use messages::{AddProjectCacheInput, ListProjectCachesInput, RemoveProjectCacheInput};
pub(crate) use messages::{
    CreateProjectInput, GetProjectInput, ListProjectsInput, dispatch_create_project, dispatch_get_project,
    dispatch_list_projects,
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
pub(crate) use messages::{ReadCurrentScriptsInput, ReadLandingColumnsInput};
pub(crate) use messages::{ResolveCanvasScriptInput, dispatch_resolve_canvas_script};
pub(crate) use scripts::{CanvasTab, ResolvedCanvasScript, ScriptSurface};
pub use scripts::{CanvasTabScripts, CapturedCanvasScripts, ProjectCanvasScripts, ProjectFlyoverSection};
pub use types::ProjectMachineKind;
pub(crate) use types::StageReviewWorkspace;
pub(crate) use types::{Project, ProjectLandingState, ProjectWorkspaceIntent};
pub use types::{
    ProjectError, ProjectRecordDependency, ProjectSlotDefinition, ProjectTaskOutcome, ProjectTaskView,
    ProjectTicketCommit, validate_slot_value,
};

const CREATE_PROJECT_SQL: &str = include_str!("queries/create_project.sql");
const GET_PROJECT_SQL: &str = include_str!("queries/get_project.sql");
const LIST_PROJECTS_SQL: &str = include_str!("queries/list_projects.sql");
const RENAME_PROJECT_SQL: &str = include_str!("queries/rename_project.sql");
