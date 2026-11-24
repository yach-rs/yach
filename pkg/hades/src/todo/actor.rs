use std::path::PathBuf;

use tokio::sync::mpsc;

use super::messages::{
    AddStageTodoInput, CheckTodoSetupEligibilityInput, ListStageTodosInput, SaveTodoListInput, SaveTodoSchemaInput,
    SetTodoProgressInput, SetTodoSchemaAttachmentsInput, TodoBroadcast, TodoRequest, TodoRequestPayload, TodoResponse,
};
use super::types::TodoError;

/// Sequential owner of todo catalog and stage requests.
pub(super) struct TodoActor {
    pub(super) config_dir: PathBuf,
    pub(super) broadcasts: mpsc::Sender<TodoBroadcast>,
}

impl TodoActor {
    pub(super) fn new(config_dir: PathBuf, broadcasts: mpsc::Sender<TodoBroadcast>) -> Self {
        Self { config_dir, broadcasts }
    }

    pub(super) async fn run(self, mut requests: mpsc::Receiver<TodoRequest>) {
        while let Some(request) = requests.recv().await {
            let result = self.handle_message(request.payload).await;
            let _ = request.reply_to.send(result);
        }
    }

    async fn handle_message(&self, payload: TodoRequestPayload) -> Result<TodoResponse, TodoError> {
        match payload {
            TodoRequestPayload::SaveTodoSchema { id, name, fields } => {
                let schema = self
                    .save_todo_schema(SaveTodoSchemaInput { id, name, fields })
                    .await?;
                Ok(TodoResponse::TodoSchemaSaved { schema })
            }
            TodoRequestPayload::SaveTodoList {
                id,
                name,
                schema_id,
                entries,
                dependencies,
            } => {
                let list = self
                    .save_todo_list(SaveTodoListInput {
                        id,
                        name,
                        schema_id,
                        entries,
                        dependencies,
                    })
                    .await?;
                Ok(TodoResponse::TodoListSaved { list })
            }
            TodoRequestPayload::SetTodoSchemaAttachments { schema_id, project_ids } => {
                let schema = self
                    .set_todo_schema_attachments(SetTodoSchemaAttachmentsInput { schema_id, project_ids })
                    .await?;
                Ok(TodoResponse::TodoSchemaAttachmentsSet { schema })
            }
            TodoRequestPayload::ListTodoSchemas {} => {
                let schemas = self.list_todo_schemas().await?;
                Ok(TodoResponse::TodoSchemasListed { schemas })
            }
            TodoRequestPayload::ListTodoLists {} => {
                let lists = self.list_todo_lists().await?;
                Ok(TodoResponse::TodoListsListed { lists })
            }
            TodoRequestPayload::CheckTodoSetupEligibility { project_id, setups } => {
                let issues = self
                    .check_todo_setup_eligibility(CheckTodoSetupEligibilityInput { project_id, setups })
                    .await?;
                Ok(TodoResponse::TodoSetupEligibilityChecked { issues })
            }
            TodoRequestPayload::ListStageTodos {
                ticket_id,
                stage_number,
            } => {
                let todos = self
                    .list_stage_todos(ListStageTodosInput {
                        ticket_id,
                        stage_number,
                    })
                    .await?;
                Ok(TodoResponse::StageTodosListed { todos })
            }
            TodoRequestPayload::AddStageTodo {
                ticket_id,
                stage_number,
                plan_id,
                title,
                payload,
                depends_on,
            } => {
                let todo = self
                    .add_stage_todo(AddStageTodoInput {
                        ticket_id,
                        stage_number,
                        plan_id,
                        title,
                        payload,
                        depends_on,
                    })
                    .await?;
                Ok(TodoResponse::StageTodoAdded { todo })
            }
            TodoRequestPayload::SetTodoProgress { todo_id, progress } => {
                let todo = self
                    .set_todo_progress(SetTodoProgressInput { todo_id, progress })
                    .await?;
                Ok(TodoResponse::TodoProgressSet { todo })
            }
        }
    }
}

#[cfg(test)]
mod tests;
