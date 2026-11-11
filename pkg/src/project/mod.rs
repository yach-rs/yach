mod actor;
pub(crate) mod canvas;
mod domain;
mod handle;
mod messages;
mod scripts;
mod types;
pub(crate) mod workspace;
pub use workspace::RecordColumns;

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
    CommitBackStageInput, ReadStageLandingInput, ReadWorkLocationInput, SaveWorkspaceIntentInput,
    SetWorkspaceCancelModeInput,
};
pub(crate) use messages::{
    CreateProjectInput, GetProjectInput, ListProjectsInput, dispatch_create_project, dispatch_get_project,
    dispatch_list_projects,
};
pub use messages::{
    ListProjectPermissionSetsInput, ListProjectSlotDefinitionsInput, ProjectBroadcast,
    dispatch_list_project_permission_sets, dispatch_list_project_slot_definitions,
    project_operation_descriptors_with_root_error,
};
pub(crate) use messages::{ReadCurrentScriptsInput, ReadLandingColumnsInput};
pub use scripts::ProjectCanvasScripts;
pub(crate) use types::{Project, ProjectLandingState, ProjectWorkspaceIntent};
pub use types::{
    ProjectError, ProjectRecordDependency, ProjectSlotDefinition, ProjectTicketCommit, validate_slot_value,
};

pub(crate) const PROJECTS_SQL: &str = include_str!("queries/0010_projects.sql");
pub(crate) const PROJECT_SLOTS_PERMISSIONS_SQL: &str = include_str!("queries/0013_project_slots_permissions.sql");
pub(crate) const PROJECT_CANVAS_SCRIPTS_SQL: &str = include_str!("queries/0014_canvas_scripts.sql");
const CREATE_PROJECT_SQL: &str = include_str!("queries/create_project.sql");
const GET_PROJECT_SQL: &str = include_str!("queries/get_project.sql");
const LIST_PROJECTS_SQL: &str = include_str!("queries/list_projects.sql");
const RENAME_PROJECT_SQL: &str = include_str!("queries/rename_project.sql");
