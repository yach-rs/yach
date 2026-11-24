use std::collections::HashSet;

use aves::utils::database::connect_database;
use chrono::Utc;
use turso::{Connection, Row, transaction::TransactionBehavior};
use uuid::Uuid;

use crate::ticket::TicketId;
use crate::utils::database::open_local_db;

use super::actor::TodoActor;
use super::catalog::validate_payload;
use super::messages::{AddStageTodoInput, ListStageTodosInput, SetTodoProgressInput, TodoBroadcast};
use super::seam::{AffixedSnapshot, SchemaSnapshot};
use super::types::{
    StagePlanSummary, StageTodo, StageTodos, TodoDependency, TodoError, TodoId, TodoKind, TodoPlanId, TodoPlanMode,
    TodoProgress,
};

const PLAN: &str = include_str!("queries/runtime_plan.sql");
const TODOS: &str = include_str!("queries/runtime_todos.sql");
const DEPENDENCIES: &str = include_str!("queries/runtime_dependencies.sql");
const DEPENDENCY_EXISTS: &str = include_str!("queries/runtime_dependency_exists.sql");
const INSERT: &str = include_str!("queries/runtime_insert.sql");
const INSERT_DEPENDENCY: &str = include_str!("queries/runtime_insert_dependency.sql");
const UPDATE: &str = include_str!("queries/runtime_update.sql");
const TODO: &str = include_str!("queries/runtime_todo.sql");

struct Plan {
    summary: StagePlanSummary,
    dynamic: Option<SchemaSnapshot>,
}

impl TodoActor {
    pub(super) async fn list_stage_todos(&self, input: ListStageTodosInput) -> Result<StageTodos, TodoError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let key = (input.ticket_id.0.as_str(), i64::from(input.stage_number));
        let plan = Self::read_plan(&connection, &input.ticket_id, input.stage_number)
            .await?
            .map(|p| p.summary);
        let mut rows = connection.query(TODOS, key).await?;
        let mut todos = Vec::new();
        while let Some(row) = rows.next().await? {
            todos.push(Self::read_todo(&row)?);
        }
        drop(rows);
        let mut rows = connection.query(DEPENDENCIES, key).await?;
        let mut dependencies = Vec::new();
        while let Some(row) = rows.next().await? {
            dependencies.push(TodoDependency {
                todo_id: Self::todo_id(&row.get::<String>(0)?)?,
                depends_on: Self::todo_id(&row.get::<String>(1)?)?,
            });
        }
        Ok(StageTodos {
            ticket_id: input.ticket_id,
            stage_number: input.stage_number,
            plan,
            todos,
            dependencies,
        })
    }

    pub(super) async fn add_stage_todo(&self, input: AddStageTodoInput) -> Result<StageTodo, TodoError> {
        let title = input.title.trim().to_owned();
        if title.is_empty() {
            return Err(TodoError::TitleRequired);
        }
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let plan = Self::read_plan(&tx, &input.ticket_id, input.stage_number)
            .await?
            .ok_or(TodoError::StageNotEnabled)?;
        if plan.summary.plan_id != input.plan_id {
            return Err(TodoError::PlanStale);
        }
        if !matches!(plan.summary.mode, TodoPlanMode::Dynamic | TodoPlanMode::Hybrid) {
            return Err(TodoError::DynamicWritesRefused);
        }
        validate_payload(&plan.dynamic.ok_or(TodoError::InvalidInput)?.document, &input.payload)?;
        let mut dependencies = HashSet::new();
        for id in input.depends_on {
            if dependencies.insert(id) {
                let mut rows = tx
                    .query(
                        DEPENDENCY_EXISTS,
                        (
                            id.0.to_string(),
                            input.ticket_id.0.as_str(),
                            i64::from(input.stage_number),
                        ),
                    )
                    .await?;
                if rows.next().await?.is_none() {
                    return Err(TodoError::DependencyNotAllowed);
                }
            }
        }
        let id = TodoId(Uuid::new_v4());
        let now = Utc::now().timestamp_millis();
        let count = tx
            .execute(
                INSERT,
                (
                    id.0.to_string(),
                    input.ticket_id.0.as_str(),
                    i64::from(input.stage_number),
                    title.as_str(),
                    serde_json::to_string(&input.payload)?,
                    now,
                    input.plan_id.0.to_string(),
                ),
            )
            .await?;
        if count == 0 {
            let current = Self::read_plan(&tx, &input.ticket_id, input.stage_number).await?;
            return Err(if current.is_some_and(|p| p.summary.plan_id != input.plan_id) {
                TodoError::PlanStale
            } else {
                TodoError::StageNotEnabled
            });
        }
        for target in dependencies {
            tx.execute(INSERT_DEPENDENCY, (id.0.to_string(), target.0.to_string()))
                .await?;
        }
        tx.commit().await?;
        let _ = self
            .broadcasts
            .send(TodoBroadcast::TodosChanged {
                ticket_id: input.ticket_id,
            })
            .await;
        Ok(StageTodo {
            id,
            kind: TodoKind::Dynamic,
            title,
            payload: input.payload,
            progress: TodoProgress::Pending,
            created_at: now,
            updated_at: now,
        })
    }

    pub(super) async fn set_todo_progress(&self, input: SetTodoProgressInput) -> Result<StageTodo, TodoError> {
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let count = tx
            .execute(
                UPDATE,
                (
                    input.progress.as_str(),
                    Utc::now().timestamp_millis(),
                    input.todo_id.0.to_string(),
                ),
            )
            .await?;
        let mut rows = tx.query(TODO, (input.todo_id.0.to_string(),)).await?;
        let row = rows.next().await?.ok_or(TodoError::NotFound)?;
        if count == 0 {
            return Err(TodoError::StageNotEnabled);
        }
        let todo = Self::read_todo(&row)?;
        let ticket_id = TicketId(row.get(7)?);
        drop(rows);
        tx.commit().await?;
        let _ = self
            .broadcasts
            .send(TodoBroadcast::TodosChanged { ticket_id })
            .await;
        Ok(todo)
    }

    async fn read_plan(connection: &Connection, ticket_id: &TicketId, stage: u32) -> Result<Option<Plan>, TodoError> {
        let mut rows = connection
            .query(PLAN, (ticket_id.0.as_str(), i64::from(stage)))
            .await?;
        let Some(row) = rows.next().await? else { return Ok(None) };
        let dynamic: Option<SchemaSnapshot> = row
            .get::<Option<String>>(2)?
            .map(|s| serde_json::from_str(&s))
            .transpose()?;
        let affixed: Option<AffixedSnapshot> = row
            .get::<Option<String>>(3)?
            .map(|s| serde_json::from_str(&s))
            .transpose()?;
        let summary = StagePlanSummary {
            plan_id: TodoPlanId(Uuid::parse_str(&row.get::<String>(0)?).map_err(|_| TodoError::InvalidInput)?),
            mode: TodoPlanMode::from_db(&row.get::<String>(1)?)?,
            dynamic_fields: dynamic.as_ref().map(|s| s.fields.clone()),
            affixed_fields: affixed.map(|s| s.schema.fields),
        };
        Ok(Some(Plan { summary, dynamic }))
    }

    fn todo_id(value: &str) -> Result<TodoId, TodoError> {
        Uuid::parse_str(value)
            .map(TodoId)
            .map_err(|_| TodoError::InvalidInput)
    }

    fn read_todo(row: &Row) -> Result<StageTodo, TodoError> {
        Ok(StageTodo {
            id: Self::todo_id(&row.get::<String>(0)?)?,
            kind: TodoKind::from_db(&row.get::<String>(1)?)?,
            title: row.get(2)?,
            payload: serde_json::from_str(&row.get::<String>(3)?)?,
            progress: TodoProgress::from_db(&row.get::<String>(4)?)?,
            created_at: row.get(5)?,
            updated_at: row.get(6)?,
        })
    }
}
