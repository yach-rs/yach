use std::collections::BTreeMap;

use aves::bus::BusRpcContext;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::oneshot;

use crate::ticket::{ProjectId, TicketId};

use super::domain::TaskDomain;
use super::types::{
    StageTask, StageTaskSetup, StageTasks, TaskEntryDependency, TaskError, TaskField, TaskId, TaskList, TaskListEntry,
    TaskListId, TaskPlanId, TaskProgress, TaskSchema, TaskSchemaId, TaskSetupIssue,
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
    SetTaskProgress { task_id: TaskId, progress: TaskProgress },
}

#[expect(
    clippy::disallowed_macros,
    reason = "Aves-generated protocol diagnostics use format!"
)]
mod responses {
    use super::{StageTask, StageTasks, TaskList, TaskSchema, TaskSetupIssue};
    use serde::{Deserialize, Serialize};

    /// Responses to Task actor requests.
    #[aves::bus_responses]
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub enum TaskResponse {
        TaskSchemaSaved { schema: TaskSchema },
        TaskListSaved { list: TaskList },
        TaskSchemaAttachmentsSet { schema: TaskSchema },
        TaskSchemasListed { schemas: Vec<TaskSchema> },
        TaskListsListed { lists: Vec<TaskList> },
        TaskSetupEligibilityChecked { issues: Vec<TaskSetupIssue> },
        StageTasksListed { tasks: StageTasks },
        StageTaskAdded { task: StageTask },
        TaskProgressSet { task: StageTask },
    }
}

pub use responses::{
    StageTaskAddedOutput, StageTasksListedOutput, TaskListSavedOutput, TaskListsListedOutput, TaskProgressSetOutput,
    TaskResponse, TaskSchemaAttachmentsSetOutput, TaskSchemaSavedOutput, TaskSchemasListedOutput,
    TaskSetupEligibilityCheckedOutput,
};

/// Outbound task changes.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum TaskBroadcast {
    TasksChanged { ticket_id: TicketId },
}
