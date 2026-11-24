use std::collections::HashMap;

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use turso::Connection;
use uuid::Uuid;

use crate::ticket::{ProjectId, TicketId};

use super::types::{
    StageTodoSetup, TodoEntryDependency, TodoError, TodoField, TodoId, TodoKind, TodoListEntry, TodoListId, TodoPlanId,
    TodoPlanMode, TodoProgress, TodoSchemaId, TodoSetupIssue,
};

const CURRENT_SCHEMA: &str = include_str!("queries/seam_current_schema.sql");
const SCHEMA_REVISION: &str = include_str!("queries/seam_schema_revision.sql");
const CURRENT_LIST: &str = include_str!("queries/seam_current_list.sql");
const ATTACHMENT: &str = include_str!("queries/seam_attachment.sql");
const INSERT_PLAN: &str = include_str!("queries/seam_insert_plan.sql");
const INSERT_TODO: &str = include_str!("queries/seam_insert_todo.sql");
const INSERT_DEPENDENCY: &str = include_str!("queries/seam_insert_dependency.sql");
const READ_PLAN: &str = include_str!("queries/seam_read_plan.sql");
const READ_TODOS: &str = include_str!("queries/seam_read_todos.sql");
const READ_DEPENDENCIES: &str = include_str!("queries/seam_read_dependencies.sql");
const DELETE_DEPENDENCIES: &str = include_str!("queries/seam_delete_dependencies.sql");
const DELETE_TODOS: &str = include_str!("queries/seam_delete_todos.sql");
const DELETE_PLAN: &str = include_str!("queries/seam_delete_plan.sql");

/// The immutable schema revision used by a stage plan.
#[derive(Serialize, Deserialize)]
pub(super) struct SchemaSnapshot {
    pub(super) schema_id: TodoSchemaId,
    pub(super) revision: i64,
    pub(super) fields: Vec<TodoField>,
    pub(super) document: Value,
}

/// The immutable authored list and its pinned schema.
#[derive(Serialize, Deserialize)]
pub(super) struct AffixedSnapshot {
    pub(super) list_id: TodoListId,
    pub(super) revision: i64,
    pub(super) schema: SchemaSnapshot,
    pub(super) entries: Vec<TodoListEntry>,
    pub(super) dependencies: Vec<TodoEntryDependency>,
}

struct PlanRow {
    id: String,
    mode: String,
    dynamic_schema: Option<String>,
    affixed: Option<String>,
    created_at: i64,
}

struct TodoRow {
    id: String,
    kind: String,
    title: String,
    payload: String,
    progress: String,
    created_at: i64,
    updated_at: i64,
}

/// Stage rows held across Ticket's structural rewrite.
pub struct HeldStageTodos {
    plan: PlanRow,
    todos: Vec<TodoRow>,
    dependencies: Vec<(String, String)>,
}

async fn schema_revision(
    tx: &Connection,
    id: TodoSchemaId,
    revision: i64,
) -> Result<Option<SchemaSnapshot>, TodoError> {
    let mut rows = tx
        .query(SCHEMA_REVISION, (id.0.to_string(), revision))
        .await?;
    let Some(row) = rows.next().await? else { return Ok(None) };
    Ok(Some(SchemaSnapshot {
        schema_id: id,
        revision,
        fields: serde_json::from_str(&row.get::<String>(0)?)?,
        document: serde_json::from_str(&row.get::<String>(1)?)?,
    }))
}

async fn current_schema(tx: &Connection, id: TodoSchemaId) -> Result<Option<SchemaSnapshot>, TodoError> {
    let mut rows = tx.query(CURRENT_SCHEMA, (id.0.to_string(),)).await?;
    let Some(row) = rows.next().await? else { return Ok(None) };
    let revision = row.get(0)?;
    drop(rows);
    schema_revision(tx, id, revision).await
}

async fn current_list(tx: &Connection, id: TodoListId) -> Result<Option<AffixedSnapshot>, TodoError> {
    let mut rows = tx.query(CURRENT_LIST, (id.0.to_string(),)).await?;
    let Some(row) = rows.next().await? else { return Ok(None) };
    let schema_id = TodoSchemaId(Uuid::parse_str(&row.get::<String>(0)?).map_err(|_| TodoError::InvalidInput)?);
    let revision = row.get(1)?;
    let schema_revision_number = row.get(2)?;
    let entries = serde_json::from_str(&row.get::<String>(3)?)?;
    let dependencies = serde_json::from_str(&row.get::<String>(4)?)?;
    drop(rows);
    let Some(schema) = schema_revision(tx, schema_id, schema_revision_number).await? else {
        return Err(TodoError::SetupRejected {
            issues: vec![TodoSetupIssue::UnknownSchema { schema_id }],
        });
    };
    Ok(Some(AffixedSnapshot {
        list_id: id,
        revision,
        schema,
        entries,
        dependencies,
    }))
}

async fn check_attachment(
    tx: &Connection,
    project: &ProjectId,
    id: TodoSchemaId,
    issues: &mut Vec<TodoSetupIssue>,
) -> Result<(), TodoError> {
    let mut rows = tx
        .query(ATTACHMENT, (id.0.to_string(), project.0.as_str()))
        .await?;
    if rows.next().await?.is_none() {
        let issue = TodoSetupIssue::UnattachedSchema { schema_id: id };
        if !issues.contains(&issue) {
            issues.push(issue);
        }
    }
    Ok(())
}

/// Pin a configured stage using the caller's transaction.
pub async fn attach_stage_todos(
    tx: &Connection,
    project_id: &ProjectId,
    ticket_id: &TicketId,
    stage_number: u32,
    setup: &StageTodoSetup,
) -> Result<(), TodoError> {
    let (mode, schema_id, list_id) = match setup {
        StageTodoSetup::Unconfigured => return Ok(()),
        StageTodoSetup::Dynamic { schema_id } => (TodoPlanMode::Dynamic, Some(*schema_id), None),
        StageTodoSetup::Affixed { list_id } => (TodoPlanMode::Affixed, None, Some(*list_id)),
        StageTodoSetup::Hybrid { schema_id, list_id } => (TodoPlanMode::Hybrid, Some(*schema_id), Some(*list_id)),
    };
    let mut issues = Vec::new();
    let dynamic = if let Some(id) = schema_id {
        let found = current_schema(tx, id).await?;
        if found.is_none() {
            issues.push(TodoSetupIssue::UnknownSchema { schema_id: id });
        }
        check_attachment(tx, project_id, id, &mut issues).await?;
        found
    } else {
        None
    };
    let affixed = if let Some(id) = list_id {
        let found = match current_list(tx, id).await {
            Err(TodoError::SetupRejected { issues: more }) => {
                for issue in more {
                    if let TodoSetupIssue::UnknownSchema { schema_id } = issue {
                        check_attachment(tx, project_id, schema_id, &mut issues).await?;
                        let unknown = TodoSetupIssue::UnknownSchema { schema_id };
                        if !issues.contains(&unknown) {
                            issues.push(unknown);
                        }
                    }
                }
                None
            }
            Ok(None) => {
                issues.push(TodoSetupIssue::UnknownList { list_id: id });
                None
            }
            Ok(found) => found,
            Err(error) => return Err(error),
        };
        if let Some(snapshot) = &found {
            check_attachment(tx, project_id, snapshot.schema.schema_id, &mut issues).await?;
        }
        found
    } else {
        None
    };
    if !issues.is_empty() {
        return Err(TodoError::SetupRejected { issues });
    }
    let now = Utc::now().timestamp_millis();
    let dynamic_json = dynamic.as_ref().map(serde_json::to_string).transpose()?;
    let affixed_json = affixed.as_ref().map(serde_json::to_string).transpose()?;
    let plan_id = TodoPlanId(Uuid::new_v4()).0.to_string();
    tx.execute(
        INSERT_PLAN,
        (
            ticket_id.0.as_str(),
            i64::from(stage_number),
            plan_id,
            mode.as_str(),
            dynamic_json,
            affixed_json,
            now,
        ),
    )
    .await?;
    if let Some(snapshot) = affixed {
        copy_entries(tx, ticket_id, stage_number, snapshot, now).await?;
    }
    Ok(())
}

async fn copy_entries(
    tx: &Connection,
    ticket_id: &TicketId,
    stage_number: u32,
    snapshot: AffixedSnapshot,
    now: i64,
) -> Result<(), TodoError> {
    let mut ids = HashMap::new();
    for entry in snapshot.entries {
        let id = TodoId(Uuid::new_v4()).0.to_string();
        tx.execute(
            INSERT_TODO,
            (
                id.as_str(),
                ticket_id.0.as_str(),
                i64::from(stage_number),
                TodoKind::Affixed.as_str(),
                entry.title,
                serde_json::to_string(&entry.payload)?,
                TodoProgress::Pending.as_str(),
                now,
                now,
            ),
        )
        .await?;
        ids.insert(entry.id, id);
    }
    for dependency in snapshot.dependencies {
        let id = ids
            .get(&dependency.entry_id)
            .ok_or(TodoError::InvalidInput)?;
        let target = ids
            .get(&dependency.depends_on)
            .ok_or(TodoError::InvalidInput)?;
        tx.execute(INSERT_DEPENDENCY, (id.as_str(), target.as_str()))
            .await?;
    }
    Ok(())
}

/// Hold and remove a stage's complete todo state before its stage row is replaced.
pub async fn take_stage_todos(
    tx: &Connection,
    ticket_id: &TicketId,
    stage_number: u32,
) -> Result<Option<HeldStageTodos>, TodoError> {
    let key = (ticket_id.0.as_str(), i64::from(stage_number));
    let mut rows = tx.query(READ_PLAN, key).await?;
    let Some(row) = rows.next().await? else { return Ok(None) };
    let plan = PlanRow {
        id: row.get(0)?,
        mode: row.get(1)?,
        dynamic_schema: row.get(2)?,
        affixed: row.get(3)?,
        created_at: row.get(4)?,
    };
    drop(rows);
    let mut rows = tx.query(READ_TODOS, key).await?;
    let mut todos = Vec::new();
    while let Some(row) = rows.next().await? {
        todos.push(TodoRow {
            id: row.get(0)?,
            kind: row.get(1)?,
            title: row.get(2)?,
            payload: row.get(3)?,
            progress: row.get(4)?,
            created_at: row.get(5)?,
            updated_at: row.get(6)?,
        });
    }
    drop(rows);
    let mut rows = tx.query(READ_DEPENDENCIES, key).await?;
    let mut dependencies = Vec::new();
    while let Some(row) = rows.next().await? {
        dependencies.push((row.get(0)?, row.get(1)?));
    }
    drop(rows);
    detach_stage_todos(tx, ticket_id, stage_number).await?;
    Ok(Some(HeldStageTodos {
        plan,
        todos,
        dependencies,
    }))
}

/// Restore held identities after the destination stage row exists.
pub async fn restore_stage_todos(
    tx: &Connection,
    ticket_id: &TicketId,
    stage_number: u32,
    held: HeldStageTodos,
) -> Result<(), TodoError> {
    let plan = held.plan;
    tx.execute(
        INSERT_PLAN,
        (
            ticket_id.0.as_str(),
            i64::from(stage_number),
            plan.id,
            plan.mode,
            plan.dynamic_schema,
            plan.affixed,
            plan.created_at,
        ),
    )
    .await?;
    for todo in held.todos {
        tx.execute(
            INSERT_TODO,
            (
                todo.id,
                ticket_id.0.as_str(),
                i64::from(stage_number),
                todo.kind,
                todo.title,
                todo.payload,
                todo.progress,
                todo.created_at,
                todo.updated_at,
            ),
        )
        .await?;
    }
    for (id, target) in held.dependencies {
        tx.execute(INSERT_DEPENDENCY, (id, target)).await?;
    }
    Ok(())
}

/// Remove all stage rows explicitly, independently of foreign key enforcement.
pub async fn detach_stage_todos(tx: &Connection, ticket_id: &TicketId, stage_number: u32) -> Result<(), TodoError> {
    let key = (ticket_id.0.as_str(), i64::from(stage_number));
    tx.execute(DELETE_DEPENDENCIES, key).await?;
    tx.execute(DELETE_TODOS, key).await?;
    tx.execute(DELETE_PLAN, key).await?;
    Ok(())
}

/// Replace a stage's todo plan and generate fresh identities.
pub async fn reset_stage_todos(
    tx: &Connection,
    project_id: &ProjectId,
    ticket_id: &TicketId,
    stage_number: u32,
    setup: &StageTodoSetup,
) -> Result<(), TodoError> {
    detach_stage_todos(tx, ticket_id, stage_number).await?;
    attach_stage_todos(tx, project_id, ticket_id, stage_number, setup).await
}
