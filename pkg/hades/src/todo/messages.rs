use std::collections::BTreeMap;

use aves::bus::BusRpcContext;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::oneshot;

use crate::ticket::{ProjectId, TicketId};

use super::domain::TodoDomain;
use super::types::{
    StageTodo, StageTodoSetup, StageTodos, TodoEntryDependency, TodoError, TodoField, TodoId, TodoList, TodoListEntry,
    TodoListId, TodoPlanId, TodoProgress, TodoSchema, TodoSchemaId, TodoSetupIssue,
};

type TodoPayload = BTreeMap<String, Value>;

/// Todo actor request routed over the application bus.
pub struct TodoRequest {
    pub payload: TodoRequestPayload,
    pub reply_to: oneshot::Sender<Result<TodoResponse, TodoError>>,
}

/// Todo catalog and stage operations.
#[aves::bus_requests(marker = TodoDomain, context = BusRpcContext, root_error = TodoError, domain_error = TodoError)]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum TodoRequestPayload {
    /// Create or revise a todo schema; omit id to create one.
    #[operation(name = "saveTodoSchema", kind = "mutation", response = TodoSchemaSavedOutput, response_variant = "TodoSchemaSaved")]
    SaveTodoSchema {
        id: Option<TodoSchemaId>,
        name: String,
        fields: Vec<TodoField>,
    },
    /// Create or revise a predefined todo list; omit id to create one.
    #[operation(name = "saveTodoList", kind = "mutation", response = TodoListSavedOutput, response_variant = "TodoListSaved")]
    SaveTodoList {
        id: Option<TodoListId>,
        name: String,
        schema_id: TodoSchemaId,
        entries: Vec<TodoListEntry>,
        dependencies: Vec<TodoEntryDependency>,
    },
    /// Replace the projects attached to a todo schema.
    #[operation(name = "setTodoSchemaAttachments", kind = "mutation", response = TodoSchemaAttachmentsSetOutput, response_variant = "TodoSchemaAttachmentsSet")]
    SetTodoSchemaAttachments {
        schema_id: TodoSchemaId,
        project_ids: Vec<ProjectId>,
    },
    /// List the current todo schemas and their attachments.
    #[operation(name = "listTodoSchemas", kind = "query", response = TodoSchemasListedOutput, response_variant = "TodoSchemasListed")]
    ListTodoSchemas {},
    /// List the current predefined todo lists.
    #[operation(name = "listTodoLists", kind = "query", response = TodoListsListedOutput, response_variant = "TodoListsListed")]
    ListTodoLists {},
    /// Check setup eligibility for a project; an empty issues list means eligible.
    #[operation(name = "checkTodoSetupEligibility", kind = "query", response = TodoSetupEligibilityCheckedOutput, response_variant = "TodoSetupEligibilityChecked")]
    CheckTodoSetupEligibility {
        project_id: ProjectId,
        setups: Vec<StageTodoSetup>,
    },
    /// List a ticket stage's pinned plan, todos, and dependencies.
    #[operation(name = "listStageTodos", kind = "query", response = StageTodosListedOutput, response_variant = "StageTodosListed")]
    ListStageTodos { ticket_id: TicketId, stage_number: u32 },
    /// Add a dynamic todo. Obtain planId from listStageTodos; payload fields must match the stage's schema.
    #[operation(name = "addStageTodo", kind = "mutation", response = StageTodoAddedOutput, response_variant = "StageTodoAdded")]
    AddStageTodo {
        ticket_id: TicketId,
        stage_number: u32,
        plan_id: TodoPlanId,
        title: String,
        #[serde(default)]
        payload: TodoPayload,
        #[serde(default)]
        depends_on: Vec<TodoId>,
    },
    /// Set a todo's communicated progress.
    #[operation(name = "setTodoProgress", kind = "mutation", response = TodoProgressSetOutput, response_variant = "TodoProgressSet")]
    SetTodoProgress { todo_id: TodoId, progress: TodoProgress },
}

#[expect(
    clippy::disallowed_macros,
    reason = "Aves-generated protocol diagnostics use format!"
)]
mod responses {
    use super::{StageTodo, StageTodos, TodoList, TodoSchema, TodoSetupIssue};
    use serde::{Deserialize, Serialize};

    /// Responses to Todo actor requests.
    #[aves::bus_responses]
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub enum TodoResponse {
        TodoSchemaSaved { schema: TodoSchema },
        TodoListSaved { list: TodoList },
        TodoSchemaAttachmentsSet { schema: TodoSchema },
        TodoSchemasListed { schemas: Vec<TodoSchema> },
        TodoListsListed { lists: Vec<TodoList> },
        TodoSetupEligibilityChecked { issues: Vec<TodoSetupIssue> },
        StageTodosListed { todos: StageTodos },
        StageTodoAdded { todo: StageTodo },
        TodoProgressSet { todo: StageTodo },
    }
}

pub use responses::{
    StageTodoAddedOutput, StageTodosListedOutput, TodoListSavedOutput, TodoListsListedOutput, TodoProgressSetOutput,
    TodoResponse, TodoSchemaAttachmentsSetOutput, TodoSchemaSavedOutput, TodoSchemasListedOutput,
    TodoSetupEligibilityCheckedOutput,
};

/// Outbound todo changes.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum TodoBroadcast {
    TodosChanged { ticket_id: TicketId },
}
