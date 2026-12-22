use std::collections::BTreeMap;

use aves::bus::BusRpcContext;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::oneshot;

use crate::ticket::{ProjectId, TicketId};

use super::domain::TaskDomain;
use super::types::{
    StageTask, StageTaskDetail, StageTaskSetup, StageTasks, TaskCompleter, TaskEntryDependency, TaskError, TaskField,
    TaskFileDeclaration, TaskId, TaskList, TaskListEntry, TaskListId, TaskPlanId, TaskProgress, TaskSchema,
    TaskSchemaCaptureField, TaskSchemaId, TaskSetupIssue,
};

type TaskPayload = BTreeMap<String, Value>;

/// Task actor request routed over the application bus.
pub struct TaskRequest {
    pub payload: TaskRequestPayload,
    pub reply_to: oneshot::Sender<Result<TaskResponse, TaskError>>,
}

/// Task catalog and stage operations.
#[aves::bus_requests(marker = TaskDomain, context = BusRpcContext, root_error = TaskError, domain_error = TaskError)]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum TaskRequestPayload {
    /// The user selects a file list for capture on the current revision.
    #[privileged(reason = "only the user may designate a schema revision's capture field")]
    #[serde(skip)]
    SetTaskSchemaCaptureField {
        schema_id: TaskSchemaId,
        field_name: Option<String>,
    },
    /// Read the user-only current revision designations.
    #[privileged(reason = "only the user may designate a schema revision's capture field")]
    #[serde(skip)]
    ListTaskSchemaCaptureFields {},
    /// Read declarations for Ticket's file aggregate, derived from user-only capture designations.
    #[privileged(reason = "only Ticket's file aggregate may read paths derived from capture designations")]
    #[serde(skip)]
    ReadTicketFileDeclarations { ticket_id: TicketId },
    /// Create or revise a task schema; omit id to create one.
    #[operation(name = "saveTaskSchema", kind = "mutation", response = TaskSchemaSavedOutput, response_variant = "TaskSchemaSaved")]
    SaveTaskSchema {
        id: Option<TaskSchemaId>,
        name: String,
        fields: Vec<TaskField>,
    },
    /// Create or revise a predefined task list; omit id to create one.
    #[operation(name = "saveTaskList", kind = "mutation", response = TaskListSavedOutput, response_variant = "TaskListSaved")]
    SaveTaskList {
        id: Option<TaskListId>,
        name: String,
        schema_id: TaskSchemaId,
        entries: Vec<TaskListEntry>,
        dependencies: Vec<TaskEntryDependency>,
    },
    /// Remove a task schema with its revisions and project attachments; refused while a task list uses it.
    /// Stage plans keep their own pinned copy, so running tickets are unaffected.
    #[operation(name = "deleteTaskSchema", kind = "mutation", response = TaskSchemaDeletedOutput, response_variant = "TaskSchemaDeleted")]
    DeleteTaskSchema { schema_id: TaskSchemaId },
    /// Remove a predefined task list with its revisions. Stage plans keep their own pinned copy.
    #[operation(name = "deleteTaskList", kind = "mutation", response = TaskListDeletedOutput, response_variant = "TaskListDeleted")]
    DeleteTaskList { list_id: TaskListId },
    /// Replace the projects attached to a task schema.
    #[operation(name = "setTaskSchemaAttachments", kind = "mutation", response = TaskSchemaAttachmentsSetOutput, response_variant = "TaskSchemaAttachmentsSet")]
    SetTaskSchemaAttachments {
        schema_id: TaskSchemaId,
        project_ids: Vec<ProjectId>,
    },
    /// List the current task schemas and their attachments.
    #[operation(name = "listTaskSchemas", kind = "query", response = TaskSchemasListedOutput, response_variant = "TaskSchemasListed")]
    ListTaskSchemas {},
    /// List the current predefined task lists.
    #[operation(name = "listTaskLists", kind = "query", response = TaskListsListedOutput, response_variant = "TaskListsListed")]
    ListTaskLists {},
    /// Check setup eligibility for a project; an empty issues list means eligible.
    #[operation(name = "checkTaskSetupEligibility", kind = "query", response = TaskSetupEligibilityCheckedOutput, response_variant = "TaskSetupEligibilityChecked")]
    CheckTaskSetupEligibility {
        project_id: ProjectId,
        setups: Vec<StageTaskSetup>,
    },
    /// List a ticket stage's pinned plan, tasks, and dependencies.
    #[operation(name = "listStageTasks", kind = "query", response = StageTasksListedOutput, response_variant = "StageTasksListed")]
    ListStageTasks { ticket_id: TicketId, stage_number: u32 },
    /// Add a dynamic task. Obtain planId from listStageTasks; payload fields must match the stage's schema.
    #[operation(name = "addStageTask", kind = "mutation", response = StageTaskAddedOutput, response_variant = "StageTaskAdded")]
    AddStageTask {
        ticket_id: TicketId,
        stage_number: u32,
        plan_id: TaskPlanId,
        title: String,
        #[serde(default)]
        payload: TaskPayload,
        #[serde(default)]
        depends_on: Vec<TaskId>,
    },
    /// Set a task's communicated progress.
    #[operation(name = "setTaskProgress", kind = "mutation", response = TaskProgressSetOutput, response_variant = "TaskProgressSet")]
    SetTaskProgress {
        task_id: TaskId,
        progress: TaskProgress,
        #[serde(default)]
        superseded_by: Option<TaskId>,
    },
    /// Completion attributed by the authenticated ingress, never by a client.
    #[serde(skip)]
    AttributedCompletion {
        task_id: TaskId,
        superseded_by: Option<TaskId>,
        completer: Option<TaskCompleter>,
    },
    /// Read one task. When its Workbooks field names any of the project's workbooks, the response carries the
    /// full text of their docs and exemplars; read these before starting the task.
    #[operation(name = "getStageTask", kind = "query", response = StageTaskReadOutput, response_variant = "StageTaskRead")]
    GetStageTask { task_id: TaskId },
    /// Replace a task's field values; they must match the stage's pinned schema.
    #[operation(name = "setTaskPayload", kind = "mutation", response = TaskPayloadSetOutput, response_variant = "TaskPayloadSet")]
    SetTaskPayload { task_id: TaskId, payload: TaskPayload },
    /// Correct an existing dynamic task before its phase starts. Supplied fields replace their previous values.
    #[operation(name = "editTask", kind = "mutation", response = TaskEditedOutput, response_variant = "TaskEdited")]
    EditTask {
        task_id: TaskId,
        title: Option<String>,
        payload: Option<TaskPayload>,
        depends_on: Option<Vec<TaskId>>,
    },
    /// Count tasks on active tickets that name a project workbook.
    #[operation(name = "countWorkbookReferences", kind = "query", response = WorkbookReferencesCountedOutput, response_variant = "WorkbookReferencesCounted")]
    CountWorkbookReferences { workbook_id: String },
}

#[expect(
    clippy::disallowed_macros,
    reason = "Aves-generated protocol diagnostics use format!"
)]
mod responses {
    use super::{
        StageTask, StageTaskDetail, StageTasks, TaskFileDeclaration, TaskList, TaskListId, TaskSchema,
        TaskSchemaCaptureField, TaskSchemaId, TaskSetupIssue,
    };
    use serde::{Deserialize, Serialize};

    /// Responses to Task actor requests.
    #[aves::bus_responses]
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub enum TaskResponse {
        TaskSchemaCaptureFieldSet {},
        TaskSchemaCaptureFieldsListed {
            fields: Vec<TaskSchemaCaptureField>,
        },
        TicketFileDeclarationsRead {
            declarations: Vec<TaskFileDeclaration>,
            omitted_paths: u32,
        },
        TaskSchemaSaved {
            schema: TaskSchema,
        },
        TaskListSaved {
            list: TaskList,
        },
        TaskSchemaAttachmentsSet {
            schema: TaskSchema,
        },
        TaskSchemaDeleted {
            schema_id: TaskSchemaId,
        },
        TaskListDeleted {
            list_id: TaskListId,
        },
        TaskSchemasListed {
            schemas: Vec<TaskSchema>,
        },
        TaskListsListed {
            lists: Vec<TaskList>,
        },
        TaskSetupEligibilityChecked {
            issues: Vec<TaskSetupIssue>,
        },
        StageTasksListed {
            tasks: StageTasks,
        },
        StageTaskAdded {
            task: StageTask,
        },
        TaskProgressSet {
            task: StageTask,
        },
        StageTaskRead {
            detail: StageTaskDetail,
        },
        TaskPayloadSet {
            task: StageTask,
        },
        TaskEdited {
            task: StageTask,
        },
        WorkbookReferencesCounted {
            count: u64,
        },
    }
}

pub use responses::{
    StageTaskAddedOutput, StageTaskReadOutput, StageTasksListedOutput, TaskEditedOutput, TaskListDeletedOutput,
    TaskListSavedOutput, TaskListsListedOutput, TaskPayloadSetOutput, TaskProgressSetOutput, TaskResponse,
    TaskSchemaAttachmentsSetOutput, TaskSchemaCaptureFieldSetOutput, TaskSchemaCaptureFieldsListedOutput,
    TaskSchemaDeletedOutput, TaskSchemaSavedOutput, TaskSchemasListedOutput, TaskSetupEligibilityCheckedOutput,
    TicketFileDeclarationsReadOutput, WorkbookReferencesCountedOutput,
};

/// Outbound task changes.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum TaskBroadcast {
    TasksChanged {
        ticket_id: TicketId,
    },
    /// A task schema, a task list or a schema's project attachments changed.
    SchemasChanged,
}
