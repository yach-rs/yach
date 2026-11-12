mod actor;
mod agent_project;
mod sonya_session;
pub(crate) use agent_project::ensure_sonya_project;
pub(crate) use sonya_session::{bootstrap_nudges, ensure_project_sonya_session, ensure_welcome_session};
pub(crate) mod caches;
pub(crate) mod canvas;
mod domain;
mod handle;
pub(crate) mod knowledge_summary;
mod messages;
#[cfg(test)]
pub(super) use messages::{ProjectRequest, ProjectRequestPayload, ProjectResponse};
mod scripts;
mod tasks;
mod types;
pub(crate) mod workspace;
pub use workspace::RecordColumns;
pub use workspace::{ProjectDirtyCount, ProjectGitHistory, ProjectRefComparison};

pub use canvas::CanvasErrorReason;
pub use domain::{ProjectDomain, ProjectSudoService};
#[cfg(test)]
type TestService = std::sync::Arc<dyn ProjectSudoService>;

#[cfg(test)]
pub(super) fn unavailable_test_service() -> TestService {
    let (service, receiver) = domain::ProjectSudoServiceImpl::channel(1);
    drop(receiver);
    service
}

pub(crate) use messages::CheckRecordDependencyInput;
pub(crate) use messages::ResolveTicketCommitInput;
pub(crate) use messages::{
    AddProjectCacheInput, ListProjectCachesInput, RemoveProjectCacheInput, dispatch_list_project_caches,
};
pub(crate) use messages::{
    CommitBackStageInput, ReadStageLandingInput, ReadWorkLocationInput, SaveWorkspaceIntentInput,
    SetWorkspaceCancelModeInput,
};
pub(crate) use messages::{
    CreateProjectInput, GetProjectInput, ListProjectsInput, dispatch_create_project, dispatch_get_project,
    dispatch_list_projects,
};
pub use messages::{GetProjectCanvasContextInput, dispatch_get_project_canvas_context};
pub use messages::{
    ListProjectPermissionSetsInput, ListProjectSlotDefinitionsInput, ProjectBroadcast,
    dispatch_list_project_permission_sets, dispatch_list_project_slot_definitions,
    project_operation_descriptors_with_root_error,
};
pub use messages::{ListProjectTasksInput, dispatch_list_project_tasks};
pub(crate) use messages::{ReadCurrentScriptsInput, ReadLandingColumnsInput};
pub(crate) use messages::{ResolveCanvasScriptInput, dispatch_resolve_canvas_script};
pub use scripts::ProjectCanvasScripts;
pub(crate) use scripts::{CanvasTab, ResolvedCanvasScript, ScriptSurface};
pub use types::ProjectMachineKind;
pub(crate) use types::{Project, ProjectLandingState, ProjectWorkspaceIntent};
pub use types::{
    ProjectError, ProjectRecordDependency, ProjectSlotDefinition, ProjectTaskOutcome, ProjectTaskView,
    ProjectTicketCommit, validate_slot_value,
};

const CREATE_PROJECT_SQL: &str = include_str!("queries/create_project.sql");
const GET_PROJECT_SQL: &str = include_str!("queries/get_project.sql");
const LIST_PROJECTS_SQL: &str = include_str!("queries/list_projects.sql");
const RENAME_PROJECT_SQL: &str = include_str!("queries/rename_project.sql");
