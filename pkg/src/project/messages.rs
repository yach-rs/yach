use aves::bus::BusRpcContext;
use aves::flow::{FlowDefinition, FlowExecutionId, FlowId};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::oneshot;

use super::caches::{CacheMapping, CacheMode};
use super::canvas::ProjectCanvasContext;
use super::domain::ProjectDomain;
use super::scripts::{CanvasTab, ProjectCanvasScripts, ResolvedCanvasScript, ScriptSurface};
use super::types::{
    Project, ProjectCommitBack, ProjectError, ProjectLandingState, ProjectPermissionSet, ProjectRecordDependency,
    ProjectSlotDefinition, ProjectTaskView, ProjectTicketCommit, ProjectWorkspaceIntent,
};
use crate::project::workspace::{
    ProjectDirtyCount, ProjectGitHistory, ProjectRefComparison, RecordColumns, WorkspaceCancelMode,
};
use crate::ticket::TicketId;

/// Project actor request routed over the application bus.
pub struct ProjectRequest {
    pub payload: ProjectRequestPayload,
    pub reply_to: oneshot::Sender<Result<ProjectResponse, ProjectError>>,
}

/// Public project operations and an internal validation operation.
#[aves::bus_requests(
    marker = ProjectDomain,
    context = BusRpcContext,
    root_error = ProjectError,
    domain_error = ProjectError
)]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ProjectRequestPayload {
    #[operation(
        name = "createProject",
        kind = "mutation",
        response = ProjectCreatedOutput,
        response_variant = "ProjectCreated"
    )]
    CreateProject { root_path: String },
    #[operation(
        name = "renameProject",
        kind = "mutation",
        response = ProjectRenamedOutput,
        response_variant = "ProjectRenamed"
    )]
    RenameProject { project_id: String, name: String },
    #[operation(
        name = "listProjects",
        kind = "query",
        response = ProjectsListedOutput,
        response_variant = "ProjectsListed"
    )]
    ListProjects,
    #[operation(
        name = "getProject",
        kind = "query",
        response = ProjectFoundOutput,
        response_variant = "ProjectFound"
    )]
    GetProject { project_id: String },
    #[operation(
        name = "listProjectTickets",
        kind = "query",
        response = ProjectTicketsListedOutput,
        response_variant = "ProjectTicketsListed"
    )]
    ListProjectTickets { project_id: String },
    #[operation(name = "listProjectCaches", kind = "query", response = ProjectCachesListedOutput, response_variant = "ProjectCachesListed")]
    ListProjectCaches { project_id: String },
    #[privileged(reason = "Only the user may authorize a cache source")]
    #[serde(skip)]
    AddProjectCache {
        project_id: String,
        label: String,
        source: String,
        destination: String,
        mode: CacheMode,
    },
    #[privileged(reason = "Only the user may change authorized cache mappings")]
    #[serde(skip)]
    RemoveProjectCache { project_id: String, id: String },
    #[operation(name = "attachProjectTask", kind = "mutation", response = ProjectTaskAttachedOutput, response_variant = "ProjectTaskAttached")]
    AttachProjectTask {
        project_id: String,
        name: String,
        schedule: String,
        definition: FlowDefinition,
    },
    #[operation(name = "listProjectTasks", kind = "query", response = ProjectTasksListedOutput, response_variant = "ProjectTasksListed")]
    ListProjectTasks { project_id: String },
    #[operation(name = "readProjectGitHistory", kind = "query", response = ProjectGitHistoryReadOutput, response_variant = "ProjectGitHistoryRead")]
    ReadProjectGitHistory { project_id: String },
    #[operation(name = "getProjectCanvasContext", kind = "query", response = ProjectCanvasContextFoundOutput, response_variant = "ProjectCanvasContextFound")]
    GetProjectCanvasContext { project_id: String },
    #[operation(name = "compareProjectTicketRef", kind = "query", response = ProjectTicketRefComparedOutput, response_variant = "ProjectTicketRefCompared")]
    CompareProjectTicketRef { project_id: String, name: String },
    #[operation(name = "readProjectDirtyCount", kind = "query", response = ProjectDirtyCountReadOutput, response_variant = "ProjectDirtyCountRead")]
    ReadProjectDirtyCount { project_id: String },
    #[operation(name = "compareProjectUserCopy", kind = "query", response = ProjectUserCopyComparedOutput, response_variant = "ProjectUserCopyCompared")]
    CompareProjectUserCopy { project_id: String },
    #[operation(name = "upsertProjectSlotDefinition", kind = "mutation", response = ProjectSlotDefinitionUpsertedOutput, response_variant = "ProjectSlotDefinitionUpserted")]
    UpsertProjectSlotDefinition {
        project_id: String,
        name: String,
        schema: Value,
    },
    #[operation(name = "listProjectSlotDefinitions", kind = "query", response = ProjectSlotDefinitionsListedOutput, response_variant = "ProjectSlotDefinitionsListed")]
    ListProjectSlotDefinitions { project_id: String },
    #[operation(name = "upsertProjectSlotValue", kind = "mutation", response = ProjectSlotValueUpsertedOutput, response_variant = "ProjectSlotValueUpserted")]
    UpsertProjectSlotValue {
        project_id: String,
        name: String,
        value: Value,
    },
    #[operation(name = "listProjectSlotValues", kind = "query", response = ProjectSlotValuesListedOutput, response_variant = "ProjectSlotValuesListed")]
    ListProjectSlotValues { project_id: String },
    #[operation(name = "defineProjectPermissionSet", kind = "mutation", response = ProjectPermissionSetDefinedOutput, response_variant = "ProjectPermissionSetDefined")]
    DefineProjectPermissionSet {
        project_id: String,
        id: String,
        name: String,
    },
    #[operation(name = "listProjectPermissionSets", kind = "query", response = ProjectPermissionSetsListedOutput, response_variant = "ProjectPermissionSetsListed")]
    ListProjectPermissionSets { project_id: String },
    #[operation(name = "uploadGlobalCanvasScripts", kind = "mutation", response = GlobalCanvasScriptsUploadedOutput, response_variant = "GlobalCanvasScriptsUploaded")]
    UploadGlobalCanvasScripts {
        scripts: ProjectCanvasScripts,
        #[serde(default)]
        project_context: Option<ProjectCanvasContext>,
    },
    #[operation(name = "uploadProjectCanvasScripts", kind = "mutation", response = ProjectCanvasScriptsUploadedOutput, response_variant = "ProjectCanvasScriptsUploaded")]
    UploadProjectCanvasScripts {
        project_id: String,
        scripts: ProjectCanvasScripts,
    },
    #[operation(name = "uploadTicketCanvasScripts", kind = "mutation", response = TicketCanvasScriptsUploadedOutput, response_variant = "TicketCanvasScriptsUploaded")]
    UploadTicketCanvasScripts {
        project_id: String,
        ticket_id: TicketId,
        scripts: ProjectCanvasScripts,
    },
    #[operation(name = "resolveCanvasScript", kind = "query", response = CanvasScriptResolvedOutput, response_variant = "CanvasScriptResolved")]
    ResolveCanvasScript {
        project_id: Option<String>,
        tab: CanvasTab,
        surface: ScriptSurface,
        width: f64,
    },
    #[privileged(reason = "Project Git-root validation is internal domain authority")]
    #[serde(skip)]
    ValidateProjectRoot { root_path: String },
    #[privileged(reason = "Ticket creates the per-run Project-owned workspace intent")]
    #[serde(skip)]
    SaveWorkspaceIntent { intent: ProjectWorkspaceIntent },
    #[privileged(reason = "Ticket selects Archive before aborting a child Flow")]
    #[serde(skip)]
    SetWorkspaceCancelMode {
        flow_id: FlowId,
        cancel_mode: WorkspaceCancelMode,
    },
    #[privileged(reason = "Ticket commits a landed stage on gate opening")]
    #[serde(skip)]
    CommitBackStage {
        project_id: String,
        ticket_id: String,
        stage_number: u32,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    },
    #[privileged(reason = "Ticket reads durable stage landing evidence")]
    #[serde(skip)]
    ReadStageLanding {
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    },
    #[privileged(reason = "Ticket resolves a stage workspace and its project remote")]
    #[serde(skip)]
    ReadWorkLocation {
        project_id: String,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    },
    #[privileged(reason = "Ticket resolves its existing landed ref for reopening")]
    #[serde(skip)]
    ResolveTicketCommit {
        project_id: String,
        expected_commit: Option<String>,
    },
    #[privileged(reason = "Ticket reads Project-owned landing records for display")]
    #[serde(skip)]
    ReadLandingColumns {
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    },
    #[privileged(reason = "Ticket resolves current scripts when its record is unavailable")]
    #[serde(skip)]
    ReadCurrentScripts { project_id: String },
    #[privileged(reason = "Ticket verifies its recorded workspace dependencies")]
    #[serde(skip)]
    CheckRecordDependency {
        project_id: String,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
        expected_parent: Option<String>,
        work_state: Option<String>,
    },
}

#[expect(
    clippy::disallowed_macros,
    reason = "Aves-generated protocol diagnostics use format!"
)]
mod responses {
    use super::{
        CacheMapping, Project, ProjectCanvasContext, ProjectCanvasScripts, ProjectCommitBack, ProjectDirtyCount,
        ProjectGitHistory, ProjectLandingState, ProjectPermissionSet, ProjectRecordDependency, ProjectRefComparison,
        ProjectSlotDefinition, ProjectTaskView, ProjectTicketCommit, RecordColumns, ResolvedCanvasScript,
    };
    use aves::flow::FlowId;
    use serde::{Deserialize, Serialize};
    use serde_json::Value;
    use std::collections::BTreeMap;
    use uuid::Uuid;

    /// Responses to Project actor requests.
    #[aves::bus_responses]
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub enum ProjectResponse {
        ProjectCreated {
            project: Project,
        },
        ProjectRenamed {
            project: Project,
        },
        ProjectsListed {
            projects: Vec<Project>,
        },
        ProjectFound {
            project: Project,
        },
        ProjectTicketsListed {
            ticket_ids: Vec<String>,
        },
        ProjectCacheAdded {
            mapping: CacheMapping,
        },
        ProjectCachesListed {
            mappings: Vec<CacheMapping>,
        },
        ProjectCacheRemoved,
        ProjectTaskAttached {
            flow_id: FlowId,
            trigger_id: Uuid,
        },
        ProjectTasksListed {
            tasks: Vec<ProjectTaskView>,
        },
        ProjectGitHistoryRead {
            history: ProjectGitHistory,
        },
        ProjectCanvasContextFound {
            context: ProjectCanvasContext,
        },
        ProjectTicketRefCompared {
            comparison: ProjectRefComparison,
        },
        ProjectDirtyCountRead {
            count: ProjectDirtyCount,
        },
        ProjectUserCopyCompared {
            comparison: ProjectRefComparison,
        },
        ProjectSlotDefinitionUpserted {
            definition: ProjectSlotDefinition,
        },
        ProjectSlotDefinitionsListed {
            definitions: Vec<ProjectSlotDefinition>,
        },
        ProjectSlotValueUpserted {
            name: String,
            value: Value,
        },
        ProjectSlotValuesListed {
            values: BTreeMap<String, Value>,
        },
        ProjectPermissionSetDefined {
            permission_set: ProjectPermissionSet,
        },
        ProjectPermissionSetsListed {
            permission_sets: Vec<ProjectPermissionSet>,
        },
        GlobalCanvasScriptsUploaded,
        ProjectCanvasScriptsUploaded,
        TicketCanvasScriptsUploaded,
        CanvasScriptResolved {
            result: ResolvedCanvasScript,
        },
        ProjectRootValidated {
            name: String,
            root_path: String,
        },
        WorkspaceIntentSaved,
        WorkspaceCancelModeSet,
        StageCommittedBack {
            result: ProjectCommitBack,
        },
        StageLandingRead {
            state: ProjectLandingState,
        },
        WorkLocationRead {
            workspace_path: Option<String>,
            remote_url: Option<String>,
        },
        TicketCommitResolved {
            commit: ProjectTicketCommit,
        },
        LandingColumnsRead {
            columns: Option<RecordColumns>,
        },
        CurrentScriptsRead {
            scripts: Option<ProjectCanvasScripts>,
        },
        RecordDependencyChecked {
            state: ProjectRecordDependency,
        },
    }
}

pub use responses::{
    CanvasScriptResolvedOutput, CurrentScriptsReadOutput, GlobalCanvasScriptsUploadedOutput, LandingColumnsReadOutput,
    ProjectCacheAddedOutput, ProjectCacheRemovedOutput, ProjectCachesListedOutput, ProjectCanvasContextFoundOutput,
    ProjectCanvasScriptsUploadedOutput, ProjectCreatedOutput, ProjectDirtyCountReadOutput, ProjectFoundOutput,
    ProjectGitHistoryReadOutput, ProjectPermissionSetDefinedOutput, ProjectPermissionSetsListedOutput,
    ProjectRenamedOutput, ProjectResponse, ProjectRootValidatedOutput, ProjectSlotDefinitionUpsertedOutput,
    ProjectSlotDefinitionsListedOutput, ProjectSlotValueUpsertedOutput, ProjectSlotValuesListedOutput,
    ProjectTaskAttachedOutput, ProjectTasksListedOutput, ProjectTicketRefComparedOutput, ProjectTicketsListedOutput,
    ProjectUserCopyComparedOutput, ProjectsListedOutput, RecordDependencyCheckedOutput, StageCommittedBackOutput,
    StageLandingReadOutput, TicketCanvasScriptsUploadedOutput, TicketCommitResolvedOutput, WorkLocationReadOutput,
    WorkspaceCancelModeSetOutput, WorkspaceIntentSavedOutput,
};

/// Project state changes for application-local observers.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ProjectBroadcast {
    ProjectCreated {
        project_id: String,
    },
    ProjectRenamed {
        project_id: String,
        name: String,
    },
    /// Project-owned configuration changed; consumers should reread it.
    ProjectChanged {
        project_id: String,
    },
    /// User-level canvas defaults changed.
    GlobalCanvasChanged,
}
