use std::path::PathBuf;

use aves::bus::BusRpcContext;
use aves::runtime::ServiceReader;
use tokio::sync::{mpsc, oneshot};

use uuid::Uuid;

use crate::documents::{ResolveTicketWorkbookInput, dispatch_resolve_ticket_workbook};
use crate::project::{ProjectSudoService, ResolveWorkbooksInput, dispatch_resolve_workbooks};

use super::messages::{
    AddStageTaskInput, CheckTaskSetupEligibilityInput, ListStageTasksInput, SaveTaskListInput, SaveTaskSchemaInput,
    SetTaskProgressInput, SetTaskSchemaAttachmentsInput, TaskBroadcast, TaskRequest, TaskRequestPayload, TaskResponse,
};
use super::types::{TaskError, TaskId};

/// Sequential owner of task catalog and stage requests.
pub(super) struct TaskActor {
    pub(super) config_dir: PathBuf,
    pub(super) broadcasts: mpsc::Sender<TaskBroadcast>,
    context: Option<BusRpcContext>,
    pub(super) project: Option<ServiceReader<dyn ProjectSudoService>>,
}

impl TaskActor {
    pub(super) fn new(config_dir: PathBuf, broadcasts: mpsc::Sender<TaskBroadcast>) -> Self {
        Self {
            config_dir,
            broadcasts,
            context: None,
            project: None,
        }
    }

    /// Gives the actor the bus context it resolves task workbooks through.
    pub(super) fn with_context(mut self, context: BusRpcContext) -> Self {
        self.context = Some(context);
        self
    }

    pub(super) fn with_project(mut self, project: ServiceReader<dyn ProjectSudoService>) -> Self {
        self.project = Some(project);
        self
    }

    pub(super) async fn run(self, mut requests: mpsc::Receiver<TaskRequest>) {
        while let Some(request) = requests.recv().await {
            if let TaskRequestPayload::GetStageTask { task_id } = request.payload {
                self.read_stage_task(task_id, request.reply_to).await;
                continue;
            }
            let result = self.handle_message(request.payload).await;
            let _ = request.reply_to.send(result);
        }
    }

    /// Reads the task on the mailbox, then resolves its workbooks off it so file reads never hold other requests.
    async fn read_stage_task(&self, task_id: TaskId, reply_to: oneshot::Sender<Result<TaskResponse, TaskError>>) {
        let prepared = match self.prepare_stage_task(task_id).await {
            Ok(prepared) => prepared,
            Err(error) => {
                let _ = reply_to.send(Err(error));
                return;
            }
        };
        let context = self.context.clone();
        tokio::spawn(async move {
            let mut detail = prepared.detail;
            let Some(context) = context.filter(|_| !prepared.workbook_ids.is_empty()) else {
                let _ = reply_to.send(Ok(TaskResponse::StageTaskRead { detail }));
                return;
            };
            if prepared.any_level {
                let ids = prepared
                    .workbook_ids
                    .iter()
                    .filter_map(|id| Uuid::parse_str(id.trim()).ok())
                    .collect();
                match dispatch_resolve_ticket_workbook(
                    &context,
                    ResolveTicketWorkbookInput {
                        ticket_id: detail.ticket_id.clone(),
                        workbook_ids: ids,
                    },
                )
                .await
                {
                    Ok(output) => {
                        detail.filed = output.documents;
                        detail.gallery = output.gallery;
                    }
                    Err(error) => tracing::warn!(%error, "ticket workbook could not be resolved"),
                }
            }
            match dispatch_resolve_workbooks(
                &context,
                ResolveWorkbooksInput {
                    project_id: prepared.any_level.then_some(prepared.project_id),
                    workbook_ids: prepared.workbook_ids,
                },
            )
            .await
            {
                Ok(output) => detail.workbooks = output.resolved,
                Err(error) => tracing::warn!(%error, "task workbooks could not be resolved"),
            }
            let _ = reply_to.send(Ok(TaskResponse::StageTaskRead { detail }));
        });
    }

    /// Announces that a task schema, a task list or a schema's project attachments changed.
    async fn schemas_changed(&self) {
        let _ = self.broadcasts.send(TaskBroadcast::SchemasChanged).await;
    }

    async fn handle_message(&self, payload: TaskRequestPayload) -> Result<TaskResponse, TaskError> {
        match payload {
            TaskRequestPayload::SetTaskSchemaCaptureField { schema_id, field_name } => {
                self.set_capture_field(schema_id, field_name).await?;
                self.schemas_changed().await;
                Ok(TaskResponse::TaskSchemaCaptureFieldSet {})
            }
            TaskRequestPayload::ListTaskSchemaCaptureFields {} => {
                let fields = self.capture_fields().await?;
                Ok(TaskResponse::TaskSchemaCaptureFieldsListed { fields })
            }
            TaskRequestPayload::ReadTicketFileDeclarations { ticket_id } => {
                let (declarations, omitted_paths) = self.read_ticket_file_declarations(&ticket_id).await?;
                Ok(TaskResponse::TicketFileDeclarationsRead {
                    declarations,
                    omitted_paths,
                })
            }
            TaskRequestPayload::SaveTaskSchema { id, name, fields } => {
                let schema = self
                    .save_task_schema(SaveTaskSchemaInput { id, name, fields })
                    .await?;
                self.schemas_changed().await;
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
                self.schemas_changed().await;
                Ok(TaskResponse::TaskListSaved { list })
            }
            TaskRequestPayload::DeleteTaskSchema { schema_id } => {
                self.delete_task_schema(schema_id).await?;
                self.schemas_changed().await;
                Ok(TaskResponse::TaskSchemaDeleted { schema_id })
            }
            TaskRequestPayload::DeleteTaskList { list_id } => {
                self.delete_task_list(list_id).await?;
                self.schemas_changed().await;
                Ok(TaskResponse::TaskListDeleted { list_id })
            }
            TaskRequestPayload::SetTaskSchemaAttachments { schema_id, project_ids } => {
                let schema = self
                    .set_task_schema_attachments(SetTaskSchemaAttachmentsInput { schema_id, project_ids })
                    .await?;
                self.schemas_changed().await;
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
            TaskRequestPayload::SetTaskProgress {
                task_id,
                progress,
                superseded_by,
            } => {
                let task = self
                    .set_task_progress(SetTaskProgressInput {
                        task_id,
                        progress,
                        superseded_by,
                    })
                    .await?;
                Ok(TaskResponse::TaskProgressSet { task })
            }
            TaskRequestPayload::AttributedCompletion {
                task_id,
                superseded_by,
                completer,
            } => {
                let task = self
                    .set_task_progress_attributed(
                        SetTaskProgressInput {
                            task_id,
                            progress: super::types::TaskProgress::Completed,
                            superseded_by,
                        },
                        completer,
                    )
                    .await?;
                Ok(TaskResponse::TaskProgressSet { task })
            }
            TaskRequestPayload::GetStageTask { task_id } => {
                let detail = self.prepare_stage_task(task_id).await?.detail;
                Ok(TaskResponse::StageTaskRead { detail })
            }
            TaskRequestPayload::SetTaskPayload { task_id, payload } => {
                let task = self
                    .write_task(task_id, None, Some(payload), None, true)
                    .await?;
                Ok(TaskResponse::TaskPayloadSet { task })
            }
            TaskRequestPayload::EditTask {
                task_id,
                title,
                payload,
                depends_on,
            } => {
                let task = self
                    .write_task(task_id, title, payload, depends_on, false)
                    .await?;
                Ok(TaskResponse::TaskEdited { task })
            }
            TaskRequestPayload::CountWorkbookReferences { workbook_id } => {
                let count = self.count_workbook_references(&workbook_id).await?;
                Ok(TaskResponse::WorkbookReferencesCounted { count })
            }
        }
    }
}

#[cfg(test)]
mod tests;
