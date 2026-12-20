use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;

use aves::utils::database::connect_database;
use chrono::Utc;
use serde_json::Value;
use turso::{Connection, Row, transaction::TransactionBehavior};
use uuid::Uuid;

use crate::project::{CaptureTaskInput, ResolvedWorkbooks};
use crate::ticket::TicketId;
use crate::utils::database::open_local_db;

use super::actor::TaskActor;
use super::catalog::validate_payload;
use super::messages::{AddStageTaskInput, ListStageTasksInput, SetTaskProgressInput, TaskBroadcast};
use super::seam::{AffixedSnapshot, SchemaSnapshot};
use super::types::{
    StagePlanSummary, StageTask, StageTaskDetail, StageTasks, TaskCompleter, TaskDependency, TaskError, TaskFieldKind,
    TaskId, TaskKind, TaskPlanId, TaskPlanMode, TaskProgress,
};

const PLAN: &str = include_str!("queries/runtime_plan.sql");
const TASKS: &str = include_str!("queries/runtime_tasks.sql");
const DEPENDENCIES: &str = include_str!("queries/runtime_dependencies.sql");
const DEPENDENCY_EXISTS: &str = include_str!("queries/runtime_dependency_exists.sql");
const INSERT: &str = include_str!("queries/runtime_insert.sql");
const INSERT_DEPENDENCY: &str = include_str!("queries/runtime_insert_dependency.sql");
const UPDATE: &str = include_str!("queries/runtime_update.sql");
const CHECK_SUPERSESSION: &str = include_str!("queries/runtime_check_supersession.sql");
const TASK: &str = include_str!("queries/runtime_task.sql");
const TASK_CONTEXT: &str = include_str!("queries/runtime_task_context.sql");
const EDIT_TASK: &str = include_str!("queries/runtime_edit.sql");
const CLEAR_DEPENDENCIES: &str = include_str!("queries/runtime_clear_dependencies.sql");
const EDIT_DEPENDENCY_ALLOWED: &str = include_str!("queries/runtime_edit_dependency_allowed.sql");
const COUNT_WORKBOOK: &str = include_str!("queries/runtime_count_workbook.sql");

/// A task read before its workbooks are resolved: the detail, its project, the workbook ids its phase attaches
/// and it names, and whether those ids may resolve beyond global workbooks (dynamic tasks only).
pub(super) struct PreparedTask {
    pub(super) detail: StageTaskDetail,
    pub(super) project_id: String,
    pub(super) workbook_ids: Vec<String>,
    pub(super) any_level: bool,
}

struct Plan {
    summary: StagePlanSummary,
    dynamic: Option<SchemaSnapshot>,
}

impl TaskActor {
    pub(super) async fn list_stage_tasks(&self, input: ListStageTasksInput) -> Result<StageTasks, TaskError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let key = (input.ticket_id.0.as_str(), i64::from(input.stage_number));
        let plan = Self::read_plan(&connection, &input.ticket_id, input.stage_number)
            .await?
            .map(|p| p.summary);
        let mut rows = connection.query(TASKS, key).await?;
        let mut tasks = Vec::new();
        while let Some(row) = rows.next().await? {
            tasks.push(Self::read_task(&row, 7)?);
        }
        drop(rows);
        let mut rows = connection.query(DEPENDENCIES, key).await?;
        let mut dependencies = Vec::new();
        while let Some(row) = rows.next().await? {
            dependencies.push(TaskDependency {
                task_id: Self::task_id(&row.get::<String>(0)?)?,
                depends_on: Self::task_id(&row.get::<String>(1)?)?,
            });
        }
        Ok(StageTasks {
            ticket_id: input.ticket_id,
            stage_number: input.stage_number,
            plan,
            tasks,
            dependencies,
        })
    }

    pub(super) async fn add_stage_task(&self, input: AddStageTaskInput) -> Result<StageTask, TaskError> {
        let title = input.title.trim().to_owned();
        if title.is_empty() {
            return Err(TaskError::TitleRequired);
        }
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let plan = Self::read_plan(&tx, &input.ticket_id, input.stage_number)
            .await?
            .ok_or(TaskError::StageNotEnabled)?;
        if plan.summary.plan_id != input.plan_id {
            return Err(TaskError::PlanStale);
        }
        if !matches!(plan.summary.mode, TaskPlanMode::Dynamic | TaskPlanMode::Hybrid) {
            return Err(TaskError::DynamicWritesRefused);
        }
        validate_payload(&plan.dynamic.ok_or(TaskError::InvalidInput)?.document, &input.payload)?;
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
                    return Err(TaskError::DependencyNotAllowed);
                }
            }
        }
        let id = TaskId(Uuid::new_v4());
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
                TaskError::PlanStale
            } else {
                TaskError::StageNotEnabled
            });
        }
        for target in dependencies {
            tx.execute(INSERT_DEPENDENCY, (id.0.to_string(), target.0.to_string()))
                .await?;
        }
        tx.commit().await?;
        let _ = self
            .broadcasts
            .send(TaskBroadcast::TasksChanged {
                ticket_id: input.ticket_id,
            })
            .await;
        Ok(StageTask {
            id,
            kind: TaskKind::Dynamic,
            title,
            payload: input.payload,
            progress: TaskProgress::Pending,
            superseded_by: None,
            created_at: now,
            updated_at: now,
        })
    }

    pub(super) async fn set_task_progress(&self, input: SetTaskProgressInput) -> Result<StageTask, TaskError> {
        self.set_task_progress_attributed(input, None).await
    }

    pub(super) async fn set_task_progress_attributed(
        &self,
        input: SetTaskProgressInput,
        completer: Option<TaskCompleter>,
    ) -> Result<StageTask, TaskError> {
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let key = input.task_id.0.to_string();
        let previous = if input.progress == TaskProgress::Completed {
            let mut rows = tx.query(TASK, (key.as_str(),)).await?;
            rows.next()
                .await?
                .map(|row| row.get::<String>(4))
                .transpose()?
        } else {
            None
        };
        let replacement = input.superseded_by.map(|id| id.0.to_string());
        if let Some(replacement) = replacement.as_deref() {
            if input.progress != TaskProgress::Cancelled {
                return Err(TaskError::InvalidInput);
            }
            let mut rows = tx
                .query(CHECK_SUPERSESSION, (key.as_str(), replacement))
                .await?;
            let valid: i64 = rows.next().await?.ok_or(TaskError::InvalidInput)?.get(0)?;
            if valid == 0 {
                return Err(TaskError::InvalidInput);
            }
        }
        let count = tx
            .execute(
                UPDATE,
                (
                    input.progress.as_str(),
                    Utc::now().timestamp_millis(),
                    key.as_str(),
                    replacement,
                ),
            )
            .await?;
        let mut rows = tx.query(TASK, (input.task_id.0.to_string(),)).await?;
        let row = rows.next().await?.ok_or(TaskError::NotFound)?;
        if count == 0 {
            return Err(TaskError::StageNotEnabled);
        }
        let task = Self::read_task(&row, 8)?;
        let ticket_id = TicketId(row.get(7)?);
        drop(rows);
        tx.commit().await?;
        let _ = self
            .broadcasts
            .send(TaskBroadcast::TasksChanged {
                ticket_id: ticket_id.clone(),
            })
            .await;
        if input.progress == TaskProgress::Completed
            && previous.as_deref() != Some(TaskProgress::Completed.as_str())
            && let Err(error) = self
                .capture_completed_task(&connection, &task, completer)
                .await
        {
            tracing::warn!(%error, "task capture could not be admitted");
        }
        Ok(task)
    }

    async fn capture_completed_task(
        &self,
        connection: &Connection,
        task: &StageTask,
        completer: Option<TaskCompleter>,
    ) -> Result<(), TaskError> {
        let Some(project) = self.project.as_ref().and_then(|reader| reader.get()) else {
            return Ok(());
        };
        let mut rows = connection
            .query(TASK_CONTEXT, (task.id.0.to_string(),))
            .await?;
        let Some(row) = rows.next().await? else { return Ok(()) };
        let ticket_id = TicketId(row.get(7)?);
        let stage_number = u32::try_from(row.get::<i64>(8)?).map_err(|_| TaskError::InvalidInput)?;
        let review = row
            .get::<Option<String>>(11)?
            .map(|s| serde_json::from_str::<SchemaSnapshot>(&s))
            .transpose()?;
        drop(rows);
        let schema = if let Some(review) = review {
            Some(review)
        } else {
            let mut rows = connection
                .query(PLAN, (ticket_id.0.as_str(), i64::from(stage_number)))
                .await?;
            let Some(row) = rows.next().await? else { return Ok(()) };
            match task.kind {
                TaskKind::Dynamic => row
                    .get::<Option<String>>(2)?
                    .map(|s| serde_json::from_str::<SchemaSnapshot>(&s))
                    .transpose()?,
                TaskKind::Affixed => row
                    .get::<Option<String>>(3)?
                    .map(|s| serde_json::from_str::<AffixedSnapshot>(&s))
                    .transpose()?
                    .map(|s| s.schema),
            }
        };
        let Some(schema) = schema else { return Ok(()) };
        let Some((paths, owners)) = capture_values(&schema, task) else {
            return Ok(());
        };
        if let Err(error) = project
            .capture_task(CaptureTaskInput {
                ticket_id,
                stage_number,
                task_id: task.id,
                paths,
                subject: task.title.clone(),
                owners,
                completer,
            })
            .await
        {
            tracing::warn!(%error, "task capture could not be admitted");
        }
        Ok(())
    }

    /// Reads one task, its project and the workbook ids its Workbooks fields name.
    pub(super) async fn prepare_stage_task(&self, task_id: TaskId) -> Result<PreparedTask, TaskError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(TASK_CONTEXT, (task_id.0.to_string(),))
            .await?;
        let row = rows.next().await?.ok_or(TaskError::NotFound)?;
        let task = Self::read_task(&row, 12)?;
        let ticket_id = TicketId(row.get(7)?);
        let stage_number = u32::try_from(row.get::<i64>(8)?).map_err(|_| TaskError::InvalidInput)?;
        let project_id: String = row.get(9)?;
        let phase_globals: Vec<String> = row
            .get::<Option<String>>(10)?
            .map(|json| serde_json::from_str(&json))
            .transpose()?
            .unwrap_or_default();
        let review_schema = row
            .get::<Option<String>>(11)?
            .as_deref()
            .map(serde_json::from_str::<SchemaSnapshot>)
            .transpose()?;
        drop(rows);
        let fields = if let Some(schema) = review_schema {
            schema.fields
        } else {
            Self::read_plan(&connection, &ticket_id, stage_number)
                .await?
                .and_then(|plan| match task.kind {
                    TaskKind::Dynamic => plan.summary.dynamic_fields,
                    TaskKind::Affixed => plan.summary.affixed_fields,
                })
                .unwrap_or_default()
        };
        let any_level = task.kind == TaskKind::Dynamic;
        let mut workbook_ids = phase_globals;
        for field in fields
            .iter()
            .filter(|field| field.kind == TaskFieldKind::Workbooks)
        {
            if let Some(Value::Array(values)) = task.payload.get(&field.name) {
                for value in values.iter().filter_map(Value::as_str) {
                    if !workbook_ids.iter().any(|id| id == value) {
                        workbook_ids.push(value.to_owned());
                    }
                }
            }
        }
        Ok(PreparedTask {
            detail: StageTaskDetail {
                ticket_id,
                stage_number,
                task,
                workbooks: ResolvedWorkbooks::default(),
                filed: Vec::new(),
                gallery: Vec::new(),
            },
            project_id,
            workbook_ids,
            any_level,
        })
    }

    /// Apply a definition edit, allowing affixed tasks only through the existing payload operation.
    pub(super) async fn write_task(
        &self,
        task_id: TaskId,
        title: Option<String>,
        payload: Option<BTreeMap<String, Value>>,
        depends_on: Option<Vec<TaskId>>,
        allow_affixed_payload: bool,
    ) -> Result<StageTask, TaskError> {
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let mut rows = tx.query(TASK_CONTEXT, (task_id.0.to_string(),)).await?;
        let row = rows.next().await?.ok_or(TaskError::NotFound)?;
        let kind = TaskKind::from_db(&row.get::<String>(1)?)?;
        let ticket_id = TicketId(row.get(7)?);
        let stage_number = u32::try_from(row.get::<i64>(8)?).map_err(|_| TaskError::InvalidInput)?;
        let review_schema = row
            .get::<Option<String>>(11)?
            .as_deref()
            .map(serde_json::from_str::<SchemaSnapshot>)
            .transpose()?;
        drop(rows);
        if kind == TaskKind::Affixed && !allow_affixed_payload {
            return Err(TaskError::DynamicWritesRefused);
        }
        let title = title.as_deref().map(str::trim);
        if title == Some("") {
            return Err(TaskError::TitleRequired);
        }
        if title.is_none() && payload.is_none() && depends_on.is_none() {
            return Err(TaskError::InvalidInput);
        }
        if let Some(payload) = &payload {
            let document = match review_schema {
                Some(schema) => schema.document,
                None => Self::plan_document(&tx, &ticket_id, stage_number, kind)
                    .await?
                    .ok_or(TaskError::StageNotEnabled)?,
            };
            validate_payload(&document, payload)?;
        }
        let count = tx
            .execute(
                EDIT_TASK,
                (
                    payload.as_ref().map(serde_json::to_string).transpose()?,
                    Utc::now().timestamp_millis(),
                    task_id.0.to_string(),
                    title,
                ),
            )
            .await?;
        if count == 0 {
            return Err(TaskError::StageNotEnabled);
        }
        if let Some(dependencies) = depends_on {
            tx.execute(CLEAR_DEPENDENCIES, (task_id.0.to_string(),))
                .await?;
            for target in dependencies.into_iter().collect::<HashSet<_>>() {
                let mut rows = tx
                    .query(
                        EDIT_DEPENDENCY_ALLOWED,
                        (
                            target.0.to_string(),
                            ticket_id.0.as_str(),
                            i64::from(stage_number),
                            task_id.0.to_string(),
                        ),
                    )
                    .await?;
                if rows.next().await?.is_none() {
                    return Err(TaskError::DependencyNotAllowed);
                }
                drop(rows);
                tx.execute(INSERT_DEPENDENCY, (task_id.0.to_string(), target.0.to_string()))
                    .await?;
            }
        }
        let mut rows = tx.query(TASK, (task_id.0.to_string(),)).await?;
        let task = Self::read_task(&rows.next().await?.ok_or(TaskError::NotFound)?, 8)?;
        drop(rows);
        tx.commit().await?;
        let _ = self
            .broadcasts
            .send(TaskBroadcast::TasksChanged { ticket_id })
            .await;
        Ok(task)
    }

    /// Counts tasks on active tickets whose fields name a workbook id.
    pub(super) async fn count_workbook_references(&self, workbook_id: &str) -> Result<u64, TaskError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(COUNT_WORKBOOK, (workbook_id,)).await?;
        let count: i64 = rows.next().await?.map_or(Ok(0), |row| row.get(0))?;
        Ok(u64::try_from(count).unwrap_or_default())
    }

    async fn plan_document(
        connection: &Connection,
        ticket_id: &TicketId,
        stage: u32,
        kind: TaskKind,
    ) -> Result<Option<Value>, TaskError> {
        let mut rows = connection
            .query(PLAN, (ticket_id.0.as_str(), i64::from(stage)))
            .await?;
        let Some(row) = rows.next().await? else { return Ok(None) };
        Ok(match kind {
            TaskKind::Dynamic => row
                .get::<Option<String>>(2)?
                .map(|s| serde_json::from_str::<SchemaSnapshot>(&s))
                .transpose()?
                .map(|snapshot| snapshot.document),
            TaskKind::Affixed => row
                .get::<Option<String>>(3)?
                .map(|s| serde_json::from_str::<AffixedSnapshot>(&s))
                .transpose()?
                .map(|snapshot| snapshot.schema.document),
        })
    }

    async fn read_plan(connection: &Connection, ticket_id: &TicketId, stage: u32) -> Result<Option<Plan>, TaskError> {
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
            plan_id: TaskPlanId(Uuid::parse_str(&row.get::<String>(0)?).map_err(|_| TaskError::InvalidInput)?),
            mode: TaskPlanMode::from_db(&row.get::<String>(1)?)?,
            dynamic_fields: dynamic.as_ref().map(|s| s.fields.clone()),
            affixed_fields: affixed.map(|s| s.schema.fields),
        };
        Ok(Some(Plan { summary, dynamic }))
    }

    fn task_id(value: &str) -> Result<TaskId, TaskError> {
        Uuid::parse_str(value)
            .map(TaskId)
            .map_err(|_| TaskError::InvalidInput)
    }

    fn read_task(row: &Row, supersession_column: usize) -> Result<StageTask, TaskError> {
        Ok(StageTask {
            id: Self::task_id(&row.get::<String>(0)?)?,
            kind: TaskKind::from_db(&row.get::<String>(1)?)?,
            title: row.get(2)?,
            payload: serde_json::from_str(&row.get::<String>(3)?)?,
            progress: TaskProgress::from_db(&row.get::<String>(4)?)?,
            superseded_by: row
                .get::<Option<String>>(supersession_column)?
                .as_deref()
                .map(Self::task_id)
                .transpose()?,
            created_at: row.get(5)?,
            updated_at: row.get(6)?,
        })
    }
}

/// Extract only designated paths and agent fields from the pinned schema.
pub(super) fn capture_values(schema: &SchemaSnapshot, task: &StageTask) -> Option<(Vec<PathBuf>, Vec<String>)> {
    let values = task
        .payload
        .get(schema.capture_field.as_ref()?)?
        .as_array()?;
    let paths = capture_paths(values);
    if paths.is_empty() {
        return None;
    }
    let mut owners = Vec::new();
    for field in schema
        .fields
        .iter()
        .filter(|field| field.kind == TaskFieldKind::Agent)
    {
        if let Some(value) = task.payload.get(&field.name).and_then(Value::as_str)
            && !owners.iter().any(|owner| owner == value)
        {
            owners.push(value.to_owned());
        }
    }
    Some((paths, owners))
}

/// Resolve the viewer's line-qualified file references to whole-file paths.
fn capture_path(reference: &str) -> String {
    let reference = reference.trim().trim_matches('`');
    for (path, suffix) in reference
        .rsplit_once("#L")
        .into_iter()
        .chain(reference.rsplit_once(':'))
    {
        let mut bounds = suffix.split(['-', '–']);
        let positive = |value: &str| {
            value
                .trim_start_matches('L')
                .parse::<u32>()
                .ok()
                .filter(|line| *line > 0)
        };
        if let Some(first) = bounds.next().and_then(positive)
            && let Some(last) = bounds.next().map_or(Some(first), positive)
            && last >= first
            && bounds.next().is_none()
            && !path.is_empty()
        {
            return path.to_owned();
        }
    }
    reference.to_owned()
}

/// Normalize and deduplicate file references without changing capture admission.
pub(super) fn capture_paths(values: &[Value]) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for reference in values.iter().filter_map(Value::as_str) {
        let path = PathBuf::from(capture_path(reference));
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    paths
}
