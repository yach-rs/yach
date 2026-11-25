use std::path::PathBuf;

use tokio::sync::mpsc;

use super::messages::{
    AddStageTaskInput, CheckTaskSetupEligibilityInput, ListStageTasksInput, SaveTaskListInput, SaveTaskSchemaInput,
    SetTaskProgressInput, SetTaskSchemaAttachmentsInput, TaskBroadcast, TaskRequest, TaskRequestPayload, TaskResponse,
};
use super::types::TaskError;

/// Sequential owner of task catalog and stage requests.
pub(super) struct TaskActor {
    pub(super) config_dir: PathBuf,
    pub(super) broadcasts: mpsc::Sender<TaskBroadcast>,
}

impl TaskActor {
    pub(super) fn new(config_dir: PathBuf, broadcasts: mpsc::Sender<TaskBroadcast>) -> Self {
        Self { config_dir, broadcasts }
    }

    pub(super) async fn run(self, mut requests: mpsc::Receiver<TaskRequest>) {
        while let Some(request) = requests.recv().await {
            let result = self.handle_message(request.payload).await;
            let _ = request.reply_to.send(result);
        }
    }

    async fn handle_message(&self, payload: TaskRequestPayload) -> Result<TaskResponse, TaskError> {
        match payload {
            TaskRequestPayload::SaveTaskSchema { id, name, fields } => {
                let schema = self
                    .save_task_schema(SaveTaskSchemaInput { id, name, fields })
                    .await?;
                Ok(TaskResponse::TaskSchemaSaved { schema })
            }
            TaskRequestPayload::SaveTaskList {
                id,
                name,
                schema_id,
                entries,
                dependencies,
            } => {
                let list = self
                    .save_task_list(SaveTaskListInput {
                        id,
                        name,
                        schema_id,
                        entries,
                        dependencies,
                    })
                    .await?;
                Ok(TaskResponse::TaskListSaved { list })
            }
            TaskRequestPayload::SetTaskSchemaAttachments { schema_id, project_ids } => {
                let schema = self
                    .set_task_schema_attachments(SetTaskSchemaAttachmentsInput { schema_id, project_ids })
                    .await?;
                Ok(TaskResponse::TaskSchemaAttachmentsSet { schema })
            }
            TaskRequestPayload::ListTaskSchemas {} => {
                let schemas = self.list_task_schemas().await?;
                Ok(TaskResponse::TaskSchemasListed { schemas })
            }
            TaskRequestPayload::ListTaskLists {} => {
                let lists = self.list_task_lists().await?;
                Ok(TaskResponse::TaskListsListed { lists })
            }
            TaskRequestPayload::CheckTaskSetupEligibility { project_id, setups } => {
                let issues = self
                    .check_task_setup_eligibility(CheckTaskSetupEligibilityInput { project_id, setups })
                    .await?;
                Ok(TaskResponse::TaskSetupEligibilityChecked { issues })
            }
            TaskRequestPayload::ListStageTasks {
                ticket_id,
                stage_number,
            } => {
                let tasks = self
                    .list_stage_tasks(ListStageTasksInput {
                        ticket_id,
                        stage_number,
                    })
                    .await?;
                Ok(TaskResponse::StageTasksListed { tasks })
            }
            TaskRequestPayload::AddStageTask {
                ticket_id,
                stage_number,
                plan_id,
                title,
                payload,
                depends_on,
            } => {
                let task = self
                    .add_stage_task(AddStageTaskInput {
                        ticket_id,
                        stage_number,
                        plan_id,
                        title,
                        payload,
                        depends_on,
                    })
                    .await?;
                Ok(TaskResponse::StageTaskAdded { task })
            }
            TaskRequestPayload::SetTaskProgress { task_id, progress } => {
                let task = self
                    .set_task_progress(SetTaskProgressInput { task_id, progress })
                    .await?;
                Ok(TaskResponse::TaskProgressSet { task })
            }
        }
    }
}

#[cfg(test)]
mod tests;
