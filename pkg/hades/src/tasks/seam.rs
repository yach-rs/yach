use std::collections::{BTreeMap, HashMap};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use turso::Connection;
use uuid::Uuid;

use crate::ticket::{ProjectId, TicketId};

use super::catalog::validate_payload;
use super::types::{
    StageTaskSetup, TaskEntryDependency, TaskError, TaskField, TaskId, TaskKind, TaskListEntry, TaskListId, TaskPlanId,
    TaskPlanMode, TaskProgress, TaskSchemaId, TaskSetupIssue,
};

const CURRENT_SCHEMA: &str = include_str!("queries/seam_current_schema.sql");
const SCHEMA_REVISION: &str = include_str!("queries/seam_schema_revision.sql");
const CURRENT_LIST: &str = include_str!("queries/seam_current_list.sql");
const ATTACHMENT: &str = include_str!("queries/seam_attachment.sql");
const INSERT_PLAN: &str = include_str!("queries/seam_insert_plan.sql");
const INSERT_TASK: &str = include_str!("queries/seam_insert_task.sql");
const SET_REVIEW_SCHEMA_SNAPSHOT: &str = include_str!("queries/seam_set_review_schema_snapshot.sql");
const RESTORE_CANCELLATION: &str = include_str!("queries/seam_restore_cancellation.sql");
const INSERT_DEPENDENCY: &str = include_str!("queries/seam_insert_dependency.sql");
const READ_PLAN: &str = include_str!("queries/seam_read_plan.sql");
const READ_TASKS: &str = include_str!("queries/seam_read_tasks.sql");
const READ_DEPENDENCIES: &str = include_str!("queries/seam_read_dependencies.sql");
const DELETE_DEPENDENCIES: &str = include_str!("queries/seam_delete_dependencies.sql");
const DELETE_TASKS: &str = include_str!("queries/seam_delete_tasks.sql");
const DELETE_PLAN: &str = include_str!("queries/seam_delete_plan.sql");
const PURGE_TICKET_TASKS: &str = include_str!("queries/purge_ticket_tasks.sql");
const ARCHIVE_STAGE_PLANS: &str = include_str!("queries/archive_stage_plans.sql");
const PURGE_TICKET_TASKS_CROSS_REFERENCE: &str = include_str!("queries/purge_ticket_tasks_cross_reference.sql");

/// Read the exact ticket-owned plan snapshots without consulting the reusable catalog.
pub(crate) async fn read_ticket_stage_plans(
    connection: &Connection,
    ticket: &TicketId,
) -> Result<Vec<(u32, Value)>, TaskError> {
    let mut rows = connection
        .query(ARCHIVE_STAGE_PLANS, (ticket.0.as_str(),))
        .await?;
    let mut plans = Vec::new();
    while let Some(row) = rows.next().await? {
        let stage = u32::try_from(row.get::<i64>(0)?).map_err(|_| TaskError::InvalidInput)?;
        let dynamic = row
            .get::<Option<String>>(3)?
            .map(|v| serde_json::from_str::<Value>(&v))
            .transpose()?;
        let affixed = row
            .get::<Option<String>>(4)?
            .map(|v| serde_json::from_str::<Value>(&v))
            .transpose()?;
        plans.push((
            stage,
            serde_json::json!({
                "plan_id": row.get::<String>(1)?, "mode": row.get::<String>(2)?,
                "dynamic_schema": dynamic, "affixed": affixed, "created_at": row.get::<i64>(5)?
            }),
        ));
    }
    Ok(plans)
}

/// Remove a ticket's dependencies, tasks and plans inside the caller's archive transaction.
pub(crate) async fn purge_ticket_tasks(tx: &Connection, ticket_id: &TicketId) -> Result<[u64; 3], TaskError> {
    let mut rows = tx
        .query(PURGE_TICKET_TASKS_CROSS_REFERENCE, (ticket_id.0.as_str(),))
        .await?;
    if rows.next().await?.is_some() {
        return Err(TaskError::DependencyNotAllowed);
    }
    drop(rows);
    let mut counts = [0; 3];
    for (count, statement) in counts.iter_mut().zip(
        PURGE_TICKET_TASKS
            .split(';')
            .filter(|s| !s.trim().is_empty()),
    ) {
        *count = tx.execute(statement, (ticket_id.0.as_str(),)).await?;
    }
    Ok(counts)
}

/// The immutable schema revision used by a stage plan.
#[derive(Serialize, Deserialize)]
pub(super) struct SchemaSnapshot {
    pub(super) schema_id: TaskSchemaId,
    pub(super) revision: i64,
    pub(super) fields: Vec<TaskField>,
    pub(super) document: Value,
    #[serde(default)]
    pub(super) capture_field: Option<String>,
}

/// The immutable authored list and its pinned schema.
#[derive(Serialize, Deserialize)]
pub(super) struct AffixedSnapshot {
    pub(super) list_id: TaskListId,
    pub(super) revision: i64,
    pub(super) schema: SchemaSnapshot,
    pub(super) entries: Vec<TaskListEntry>,
    pub(super) dependencies: Vec<TaskEntryDependency>,
}

struct PlanRow {
    id: String,
    mode: String,
    dynamic_schema: Option<String>,
    affixed: Option<String>,
    created_at: i64,
}

struct TaskRow {
    id: String,
    kind: String,
    title: String,
    payload: String,
    progress: String,
    created_at: i64,
    updated_at: i64,
    review_schema_snapshot: Option<String>,
    cancelled: i64,
    superseded_by: Option<String>,
}

/// Stage rows held across Ticket's structural rewrite.
pub struct HeldStageTasks {
    plan: Option<PlanRow>,
    tasks: Vec<TaskRow>,
    dependencies: Vec<(String, String)>,
}

async fn schema_revision(
    tx: &Connection,
    id: TaskSchemaId,
    revision: i64,
) -> Result<Option<SchemaSnapshot>, TaskError> {
    let mut rows = tx
        .query(SCHEMA_REVISION, (id.0.to_string(), revision))
        .await?;
    let Some(row) = rows.next().await? else { return Ok(None) };
    Ok(Some(SchemaSnapshot {
        schema_id: id,
        revision,
        fields: serde_json::from_str(&row.get::<String>(0)?)?,
        document: serde_json::from_str(&row.get::<String>(1)?)?,
        capture_field: row.get(2)?,
    }))
}

async fn current_schema(tx: &Connection, id: TaskSchemaId) -> Result<Option<SchemaSnapshot>, TaskError> {
    let mut rows = tx.query(CURRENT_SCHEMA, (id.0.to_string(),)).await?;
    let Some(row) = rows.next().await? else { return Ok(None) };
    let revision = row.get(0)?;
    drop(rows);
    schema_revision(tx, id, revision).await
}

/// Ensure a review schema references an existing Task schema.
pub(crate) async fn pin_review_task_schema(tx: &Connection, id: TaskSchemaId) -> Result<i64, TaskError> {
    let schema = current_schema(tx, id)
        .await?
        .ok_or(TaskError::SetupRejected {
            issues: vec![TaskSetupIssue::UnknownSchema { schema_id: id }],
        })?;
    Ok(schema.revision)
}

/// Validate a review proposal against the exact Task schema revision selected for the review.
pub(crate) async fn validate_review_task(
    tx: &Connection,
    schema: TaskSchemaId,
    revision: i64,
    title: &str,
    payload: &BTreeMap<String, Value>,
) -> Result<(), TaskError> {
    if title.trim().is_empty() {
        return Err(TaskError::TitleRequired);
    }
    let pin = schema_revision(tx, schema, revision)
        .await?
        .ok_or(TaskError::InvalidInput)?;
    validate_payload(&pin.document, payload)
}

/// Materialize an already validated review task in the finalization transaction.
pub(crate) async fn insert_review_task(
    tx: &Connection,
    ticket: &TicketId,
    stage: u32,
    title: &str,
    payload: &BTreeMap<String, Value>,
    schema: (TaskSchemaId, i64),
    now: i64,
) -> Result<TaskId, TaskError> {
    let snapshot = schema_revision(tx, schema.0, schema.1)
        .await?
        .ok_or(TaskError::InvalidInput)?;
    let snapshot = serde_json::to_string(&snapshot)?;
    let id = TaskId(Uuid::new_v4());
    tx.execute(
        INSERT_TASK,
        turso::params![
            id.0.to_string(),
            ticket.0.as_str(),
            i64::from(stage),
            TaskKind::Dynamic.as_str(),
            title.trim(),
            serde_json::to_string(payload)?,
            TaskProgress::Pending.as_str(),
            now,
            now,
        ],
    )
    .await?;
    tx.execute(SET_REVIEW_SCHEMA_SNAPSHOT, (id.0.to_string(), snapshot))
        .await?;
    Ok(id)
}

async fn current_list(tx: &Connection, id: TaskListId) -> Result<Option<AffixedSnapshot>, TaskError> {
    let mut rows = tx.query(CURRENT_LIST, (id.0.to_string(),)).await?;
    let Some(row) = rows.next().await? else { return Ok(None) };
    let schema_id = TaskSchemaId(Uuid::parse_str(&row.get::<String>(0)?).map_err(|_| TaskError::InvalidInput)?);
    let revision = row.get(1)?;
    let schema_revision_number = row.get(2)?;
    let entries = serde_json::from_str(&row.get::<String>(3)?)?;
    let dependencies = serde_json::from_str(&row.get::<String>(4)?)?;
    drop(rows);
    let Some(schema) = schema_revision(tx, schema_id, schema_revision_number).await? else {
        return Err(TaskError::SetupRejected {
            issues: vec![TaskSetupIssue::UnknownSchema { schema_id }],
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
    id: TaskSchemaId,
    issues: &mut Vec<TaskSetupIssue>,
) -> Result<(), TaskError> {
    let mut rows = tx
        .query(ATTACHMENT, (id.0.to_string(), project.0.as_str()))
        .await?;
    if rows.next().await?.is_none() {
        let issue = TaskSetupIssue::UnattachedSchema { schema_id: id };
        if !issues.contains(&issue) {
            issues.push(issue);
        }
    }
    Ok(())
}

/// Pin a configured stage using the caller's transaction.
pub async fn attach_stage_tasks(
    tx: &Connection,
    project_id: &ProjectId,
    ticket_id: &TicketId,
    stage_number: u32,
    setup: &StageTaskSetup,
) -> Result<(), TaskError> {
    let (mode, schema_id, list_id) = match setup {
        StageTaskSetup::Unconfigured => return Ok(()),
        StageTaskSetup::Dynamic { schema_id } => (TaskPlanMode::Dynamic, Some(*schema_id), None),
        StageTaskSetup::Affixed { list_id } => (TaskPlanMode::Affixed, None, Some(*list_id)),
        StageTaskSetup::Hybrid { schema_id, list_id } => (TaskPlanMode::Hybrid, Some(*schema_id), Some(*list_id)),
    };
    let mut issues = Vec::new();
    let dynamic = if let Some(id) = schema_id {
        let found = current_schema(tx, id).await?;
        if found.is_none() {
            issues.push(TaskSetupIssue::UnknownSchema { schema_id: id });
        }
        check_attachment(tx, project_id, id, &mut issues).await?;
        found
    } else {
        None
    };
    let affixed = if let Some(id) = list_id {
        let found = match current_list(tx, id).await {
            Err(TaskError::SetupRejected { issues: more }) => {
                for issue in more {
                    if let TaskSetupIssue::UnknownSchema { schema_id } = issue {
                        check_attachment(tx, project_id, schema_id, &mut issues).await?;
                        let unknown = TaskSetupIssue::UnknownSchema { schema_id };
                        if !issues.contains(&unknown) {
                            issues.push(unknown);
                        }
                    }
                }
                None
            }
            Ok(None) => {
                issues.push(TaskSetupIssue::UnknownList { list_id: id });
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
        return Err(TaskError::SetupRejected { issues });
    }
    let now = Utc::now().timestamp_millis();
    let dynamic_json = dynamic.as_ref().map(serde_json::to_string).transpose()?;
    let affixed_json = affixed.as_ref().map(serde_json::to_string).transpose()?;
    let plan_id = TaskPlanId(Uuid::new_v4()).0.to_string();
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
) -> Result<(), TaskError> {
    let mut ids = HashMap::new();
    for entry in snapshot.entries {
        let id = TaskId(Uuid::new_v4()).0.to_string();
        tx.execute(
            INSERT_TASK,
            (
                id.as_str(),
                ticket_id.0.as_str(),
                i64::from(stage_number),
                TaskKind::Affixed.as_str(),
                entry.title,
                serde_json::to_string(&entry.payload)?,
                TaskProgress::Pending.as_str(),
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
            .ok_or(TaskError::InvalidInput)?;
        let target = ids
            .get(&dependency.depends_on)
            .ok_or(TaskError::InvalidInput)?;
        tx.execute(INSERT_DEPENDENCY, (id.as_str(), target.as_str()))
            .await?;
    }
    Ok(())
}

/// Hold and remove a stage's complete task state before its stage row is replaced.
pub async fn take_stage_tasks(
    tx: &Connection,
    ticket_id: &TicketId,
    stage_number: u32,
) -> Result<Option<HeldStageTasks>, TaskError> {
    let key = (ticket_id.0.as_str(), i64::from(stage_number));
    let mut rows = tx.query(READ_PLAN, key).await?;
    let plan = match rows.next().await? {
        Some(row) => Some(PlanRow {
            id: row.get(0)?,
            mode: row.get(1)?,
            dynamic_schema: row.get(2)?,
            affixed: row.get(3)?,
            created_at: row.get(4)?,
        }),
        None => None,
    };
    drop(rows);
    let mut rows = tx.query(READ_TASKS, key).await?;
    let mut tasks = Vec::new();
    while let Some(row) = rows.next().await? {
        tasks.push(TaskRow {
            id: row.get(0)?,
            kind: row.get(1)?,
            title: row.get(2)?,
            payload: row.get(3)?,
            progress: row.get(4)?,
            created_at: row.get(5)?,
            updated_at: row.get(6)?,
            review_schema_snapshot: row.get(7)?,
            cancelled: row.get(8)?,
            superseded_by: row.get(9)?,
        });
    }
    drop(rows);
    if plan.is_none() && tasks.is_empty() {
        return Ok(None);
    }
    let mut rows = tx.query(READ_DEPENDENCIES, key).await?;
    let mut dependencies = Vec::new();
    while let Some(row) = rows.next().await? {
        dependencies.push((row.get(0)?, row.get(1)?));
    }
    drop(rows);
    detach_stage_tasks(tx, ticket_id, stage_number).await?;
    Ok(Some(HeldStageTasks {
        plan,
        tasks,
        dependencies,
    }))
}

/// Restore held identities after the destination stage row exists.
pub async fn restore_stage_tasks(
    tx: &Connection,
    ticket_id: &TicketId,
    stage_number: u32,
    held: HeldStageTasks,
) -> Result<(), TaskError> {
    if let Some(plan) = held.plan {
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
    }
    for task in held.tasks {
        tx.execute(
            INSERT_TASK,
            (
                task.id.as_str(),
                ticket_id.0.as_str(),
                i64::from(stage_number),
                task.kind,
                task.title,
                task.payload,
                task.progress,
                task.created_at,
                task.updated_at,
            ),
        )
        .await?;
        if task.cancelled != 0 {
            tx.execute(RESTORE_CANCELLATION, (task.id.as_str(), task.superseded_by))
                .await?;
        }
        if let Some(snapshot) = task.review_schema_snapshot {
            tx.execute(SET_REVIEW_SCHEMA_SNAPSHOT, (task.id, snapshot))
                .await?;
        }
    }
    for (id, target) in held.dependencies {
        tx.execute(INSERT_DEPENDENCY, (id, target)).await?;
    }
    Ok(())
}

/// Remove all stage rows explicitly, independently of foreign key enforcement.
pub async fn detach_stage_tasks(tx: &Connection, ticket_id: &TicketId, stage_number: u32) -> Result<(), TaskError> {
    let key = (ticket_id.0.as_str(), i64::from(stage_number));
    tx.execute(DELETE_DEPENDENCIES, key).await?;
    tx.execute(DELETE_TASKS, key).await?;
    tx.execute(DELETE_PLAN, key).await?;
    Ok(())
}

/// Replace a stage's task plan and generate fresh identities.
pub async fn reset_stage_tasks(
    tx: &Connection,
    project_id: &ProjectId,
    ticket_id: &TicketId,
    stage_number: u32,
    setup: &StageTaskSetup,
) -> Result<(), TaskError> {
    detach_stage_tasks(tx, ticket_id, stage_number).await?;
    attach_stage_tasks(tx, project_id, ticket_id, stage_number, setup).await
}
