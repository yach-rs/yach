use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use aves::utils::database::connect_database;
use chrono::Utc;
use jsonschema::error::ValidationErrorKind;
use serde_json::{Map, Value, json};
use turso::{Connection, Row, transaction::TransactionBehavior};
use uuid::Uuid;

use crate::ticket::ProjectId;
use crate::utils::database::open_local_db;

use super::actor::TaskActor;
use super::messages::{
    CheckTaskSetupEligibilityInput, SaveTaskListInput, SaveTaskSchemaInput, SetTaskSchemaAttachmentsInput,
};
use super::types::{
    StageTaskSetup, TaskEntryDependency, TaskEntryId, TaskError, TaskField, TaskFieldKind, TaskList, TaskListEntry,
    TaskListId, TaskSchema, TaskSchemaCaptureField, TaskSchemaId, TaskSetupIssue, TaskValidationCode,
    TaskValidationIssue,
};

const CURRENT_SCHEMA: &str = include_str!("queries/seam_current_schema.sql");
const SCHEMA_REVISION: &str = include_str!("queries/seam_schema_revision.sql");
const CURRENT_LIST: &str = include_str!("queries/seam_current_list.sql");
const ATTACHMENT: &str = include_str!("queries/seam_attachment.sql");
const SCHEMA_NAMES: &str = include_str!("queries/catalog_schema_names.sql");
const LIST_NAMES: &str = include_str!("queries/catalog_list_names.sql");
const INSERT_SCHEMA: &str = include_str!("queries/catalog_insert_schema.sql");
const UPDATE_SCHEMA: &str = include_str!("queries/catalog_update_schema.sql");
const INSERT_SCHEMA_REVISION: &str = include_str!("queries/catalog_insert_schema_revision.sql");
const INSERT_LIST: &str = include_str!("queries/catalog_insert_list.sql");
const UPDATE_LIST: &str = include_str!("queries/catalog_update_list.sql");
const INSERT_LIST_REVISION: &str = include_str!("queries/catalog_insert_list_revision.sql");
const DELETE_ATTACHMENTS: &str = include_str!("queries/catalog_delete_attachments.sql");
const INSERT_ATTACHMENT: &str = include_str!("queries/catalog_insert_attachment.sql");
const ATTACHMENTS: &str = include_str!("queries/catalog_attachments.sql");
const SCHEMAS: &str = include_str!("queries/catalog_schemas.sql");
const LISTS: &str = include_str!("queries/catalog_lists.sql");
const SCHEMA: &str = include_str!("queries/catalog_schema.sql");
const LIST: &str = include_str!("queries/catalog_list.sql");
const SCHEMA_LIST_COUNT: &str = include_str!("queries/catalog_schema_list_count.sql");
const DELETE_SCHEMA_REVISIONS: &str = include_str!("queries/catalog_delete_schema_revisions.sql");
const DELETE_SCHEMA: &str = include_str!("queries/catalog_delete_schema.sql");
const DELETE_LIST_REVISIONS: &str = include_str!("queries/catalog_delete_list_revisions.sql");
const DELETE_LIST: &str = include_str!("queries/catalog_delete_list.sql");
const CAPTURE_SET: &str = include_str!("queries/catalog_capture_field_set.sql");
const CAPTURE_CLEAR: &str = include_str!("queries/catalog_capture_field_clear.sql");
const CAPTURE_FIELDS: &str = include_str!("queries/catalog_capture_fields.sql");

/// Validate a payload without exposing submitted values or validator diagnostics.
pub(super) fn validate_payload(document: &Value, payload: &BTreeMap<String, Value>) -> Result<(), TaskError> {
    let validator = jsonschema::options()
        .offline()
        .build(document)
        .map_err(|_| TaskError::InvalidInput)?;
    let instance = serde_json::to_value(payload)?;
    let mut issues = Vec::new();
    for error in validator.iter_errors(&instance) {
        match error.kind() {
            ValidationErrorKind::Required { property } => {
                issues.push(TaskValidationIssue {
                    field: property.as_str().unwrap_or_default().to_owned(),
                    code: TaskValidationCode::Missing,
                });
            }
            ValidationErrorKind::AdditionalProperties { unexpected } => {
                for field in unexpected {
                    issues.push(TaskValidationIssue {
                        field: field.clone(),
                        code: TaskValidationCode::NotAllowed,
                    });
                }
            }
            kind => {
                let path = error.instance_path().to_string();
                let field = path
                    .split('/')
                    .nth(1)
                    .unwrap_or_default()
                    .replace("~1", "/")
                    .replace("~0", "~");
                let code = if matches!(kind, ValidationErrorKind::Type { .. }) {
                    TaskValidationCode::WrongType
                } else {
                    TaskValidationCode::Invalid
                };
                issues.push(TaskValidationIssue { field, code });
            }
        }
    }
    if issues.is_empty() {
        Ok(())
    } else {
        Err(TaskError::SchemaValidation { issues })
    }
}

impl TaskActor {
    /// Designate a field on the current revision without changing the schema itself.
    pub(super) async fn set_capture_field(
        &self,
        schema_id: TaskSchemaId,
        field_name: Option<String>,
    ) -> Result<(), TaskError> {
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let revision = Self::schema_revision_number(&tx, schema_id)
            .await?
            .ok_or(TaskError::NotFound)?;
        let id = schema_id.0.to_string();
        if let Some(field_name) = field_name {
            let mut rows = tx.query(SCHEMA_REVISION, (id.as_str(), revision)).await?;
            let row = rows.next().await?.ok_or(TaskError::NotFound)?;
            let fields: Vec<TaskField> = serde_json::from_str(&row.get::<String>(0)?)?;
            drop(rows);
            if !fields
                .iter()
                .any(|field| field.name == field_name && field.kind == TaskFieldKind::FileList)
            {
                return Err(TaskError::CaptureFieldInvalid);
            }
            tx.execute(CAPTURE_SET, (id.as_str(), revision, field_name))
                .await?;
        } else {
            tx.execute(CAPTURE_CLEAR, (id.as_str(), revision)).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Read current revision designations for the user-facing schema editor.
    pub(super) async fn capture_fields(&self) -> Result<Vec<TaskSchemaCaptureField>, TaskError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(CAPTURE_FIELDS, ()).await?;
        let mut fields = Vec::new();
        while let Some(row) = rows.next().await? {
            fields.push(TaskSchemaCaptureField {
                schema_id: TaskSchemaId(Uuid::parse_str(&row.get::<String>(0)?).map_err(|_| TaskError::InvalidInput)?),
                revision: row.get(1)?,
                field_name: row.get(2)?,
            });
        }
        Ok(fields)
    }
    fn compose_schema(fields: &[TaskField]) -> Result<Value, TaskError> {
        let mut properties = Map::new();
        let mut required = Vec::new();
        for field in fields {
            if field.name.trim().is_empty() || properties.contains_key(&field.name) {
                return Err(TaskError::InvalidInput);
            }
            let definition = match field.kind {
                TaskFieldKind::Text | TaskFieldKind::Agent => json!({"type": "string"}),
                TaskFieldKind::FileList | TaskFieldKind::Workbooks => {
                    json!({"type": "array", "items": {"type": "string"}})
                }
            };
            properties.insert(field.name.clone(), definition);
            if field.required {
                required.push(field.name.clone());
            }
        }
        let document =
            json!({"type": "object", "properties": properties, "required": required, "additionalProperties": false});
        jsonschema::options()
            .offline()
            .build(&document)
            .map_err(|_| TaskError::InvalidInput)?;
        Ok(document)
    }

    fn validate_dependencies(entries: &[TaskListEntry], dependencies: &[TaskEntryDependency]) -> Result<(), TaskError> {
        let ids: HashSet<TaskEntryId> = entries.iter().map(|entry| entry.id).collect();
        if ids.len() != entries.len() {
            return Err(TaskError::InvalidInput);
        }
        let mut degrees: HashMap<TaskEntryId, usize> = ids.iter().map(|id| (*id, 0)).collect();
        let mut edges: HashMap<TaskEntryId, Vec<TaskEntryId>> = HashMap::new();
        let mut pairs = HashSet::new();
        for edge in dependencies {
            if edge.entry_id == edge.depends_on
                || !ids.contains(&edge.entry_id)
                || !ids.contains(&edge.depends_on)
                || !pairs.insert((edge.entry_id, edge.depends_on))
            {
                return Err(TaskError::DependencyNotAllowed);
            }
            *degrees
                .get_mut(&edge.entry_id)
                .ok_or(TaskError::DependencyNotAllowed)? += 1;
            edges
                .entry(edge.depends_on)
                .or_default()
                .push(edge.entry_id);
        }
        let mut queue: VecDeque<_> = degrees
            .iter()
            .filter_map(|(id, degree)| (*degree == 0).then_some(*id))
            .collect();
        let mut visited = 0;
        while let Some(id) = queue.pop_front() {
            visited += 1;
            if let Some(next) = edges.get(&id) {
                for target in next {
                    let degree = degrees
                        .get_mut(target)
                        .ok_or(TaskError::DependencyNotAllowed)?;
                    *degree -= 1;
                    if *degree == 0 {
                        queue.push_back(*target);
                    }
                }
            }
        }
        if visited == ids.len() {
            Ok(())
        } else {
            Err(TaskError::DependencyNotAllowed)
        }
    }
    pub(super) async fn save_task_schema(&self, input: SaveTaskSchemaInput) -> Result<TaskSchema, TaskError> {
        let name = input.name.trim();
        if name.is_empty() {
            return Err(TaskError::InvalidInput);
        }
        let document = Self::compose_schema(&input.fields)?;
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection.transaction().await?;
        let id = input.id.unwrap_or_else(|| TaskSchemaId(Uuid::new_v4()));
        Self::check_name(&transaction, SCHEMA_NAMES, name, &id.0.to_string()).await?;
        let revision = if input.id.is_some() {
            Self::schema_revision_number(&transaction, id)
                .await?
                .ok_or(TaskError::NotFound)?
                + 1
        } else {
            1
        };
        let now = Utc::now().timestamp_millis();
        let head = if input.id.is_some() {
            UPDATE_SCHEMA
        } else {
            INSERT_SCHEMA
        };
        transaction
            .execute(head, (id.0.to_string(), name, revision, now))
            .await?;
        transaction
            .execute(
                INSERT_SCHEMA_REVISION,
                (
                    id.0.to_string(),
                    revision,
                    serde_json::to_string(&input.fields)?,
                    serde_json::to_string(&document)?,
                    now,
                ),
            )
            .await?;
        let schema = Self::read_schema(&transaction, id)
            .await?
            .ok_or(TaskError::NotFound)?;
        transaction.commit().await?;
        Ok(schema)
    }

    pub(super) async fn save_task_list(&self, mut input: SaveTaskListInput) -> Result<TaskList, TaskError> {
        let name = input.name.trim();
        if name.is_empty() {
            return Err(TaskError::InvalidInput);
        }
        Self::validate_dependencies(&input.entries, &input.dependencies)?;
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection.transaction().await?;
        let schema_revision = Self::schema_revision_number(&transaction, input.schema_id)
            .await?
            .ok_or(TaskError::NotFound)?;
        let mut rows = transaction
            .query(SCHEMA_REVISION, (input.schema_id.0.to_string(), schema_revision))
            .await?;
        let row = rows.next().await?.ok_or(TaskError::NotFound)?;
        let document: Value = serde_json::from_str(&row.get::<String>(1)?)?;
        drop(rows);
        for entry in &mut input.entries {
            entry.title = entry.title.trim().to_owned();
            if entry.title.is_empty() {
                return Err(TaskError::TitleRequired);
            }
            validate_payload(&document, &entry.payload)?;
        }
        let id = input.id.unwrap_or_else(|| TaskListId(Uuid::new_v4()));
        Self::check_name(&transaction, LIST_NAMES, name, &id.0.to_string()).await?;
        let revision = if input.id.is_some() {
            let mut rows = transaction.query(CURRENT_LIST, (id.0.to_string(),)).await?;
            let row = rows.next().await?.ok_or(TaskError::NotFound)?;
            row.get::<i64>(1)? + 1
        } else {
            1
        };
        let now = Utc::now().timestamp_millis();
        let head = if input.id.is_some() { UPDATE_LIST } else { INSERT_LIST };
        transaction
            .execute(
                head,
                (id.0.to_string(), name, input.schema_id.0.to_string(), revision, now),
            )
            .await?;
        transaction
            .execute(
                INSERT_LIST_REVISION,
                (
                    id.0.to_string(),
                    revision,
                    schema_revision,
                    serde_json::to_string(&input.entries)?,
                    serde_json::to_string(&input.dependencies)?,
                    now,
                ),
            )
            .await?;
        let list = Self::read_list(&transaction, id)
            .await?
            .ok_or(TaskError::NotFound)?;
        transaction.commit().await?;
        Ok(list)
    }

    /// Removes a schema, its revisions and attachments, unless a task list still uses it.
    pub(super) async fn delete_task_schema(&self, schema_id: TaskSchemaId) -> Result<(), TaskError> {
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection.transaction().await?;
        let id = schema_id.0.to_string();
        let mut rows = transaction.query(SCHEMA_LIST_COUNT, (id.as_str(),)).await?;
        let lists = rows
            .next()
            .await?
            .map(|row| row.get::<i64>(0))
            .transpose()?
            .unwrap_or(0);
        drop(rows);
        if lists > 0 {
            return Err(TaskError::SchemaInUse);
        }
        transaction
            .execute(DELETE_ATTACHMENTS, (id.as_str(),))
            .await?;
        transaction
            .execute(DELETE_SCHEMA_REVISIONS, (id.as_str(),))
            .await?;
        if transaction.execute(DELETE_SCHEMA, (id.as_str(),)).await? == 0 {
            return Err(TaskError::NotFound);
        }
        transaction.commit().await?;
        Ok(())
    }

    /// Removes a task list and its revisions.
    pub(super) async fn delete_task_list(&self, list_id: TaskListId) -> Result<(), TaskError> {
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection.transaction().await?;
        let id = list_id.0.to_string();
        transaction
            .execute(DELETE_LIST_REVISIONS, (id.as_str(),))
            .await?;
        if transaction.execute(DELETE_LIST, (id.as_str(),)).await? == 0 {
            return Err(TaskError::NotFound);
        }
        transaction.commit().await?;
        Ok(())
    }

    pub(super) async fn set_task_schema_attachments(
        &self,
        input: SetTaskSchemaAttachmentsInput,
    ) -> Result<TaskSchema, TaskError> {
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection.transaction().await?;
        if Self::schema_revision_number(&transaction, input.schema_id)
            .await?
            .is_none()
        {
            return Err(TaskError::NotFound);
        }
        let id = input.schema_id.0.to_string();
        transaction
            .execute(DELETE_ATTACHMENTS, (id.as_str(),))
            .await?;
        let mut seen = HashSet::new();
        for project in input.project_ids {
            if seen.insert(project.0.clone()) {
                transaction
                    .execute(INSERT_ATTACHMENT, (id.as_str(), project.0.as_str()))
                    .await?;
            }
        }
        let schema = Self::read_schema(&transaction, input.schema_id)
            .await?
            .ok_or(TaskError::NotFound)?;
        transaction.commit().await?;
        Ok(schema)
    }

    pub(super) async fn list_task_schemas(&self) -> Result<Vec<TaskSchema>, TaskError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(SCHEMAS, ()).await?;
        let mut schemas = Vec::new();
        while let Some(row) = rows.next().await? {
            schemas.push(Self::schema_from_row(&connection, &row).await?);
        }
        Ok(schemas)
    }

    pub(super) async fn list_task_lists(&self) -> Result<Vec<TaskList>, TaskError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(LISTS, ()).await?;
        let mut lists = Vec::new();
        while let Some(row) = rows.next().await? {
            lists.push(Self::list_from_row(&row)?);
        }
        Ok(lists)
    }

    pub(super) async fn check_task_setup_eligibility(
        &self,
        input: CheckTaskSetupEligibilityInput,
    ) -> Result<Vec<TaskSetupIssue>, TaskError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut issues = Vec::new();
        for setup in input.setups {
            let (schema, list) = match setup {
                StageTaskSetup::Unconfigured => (None, None),
                StageTaskSetup::Dynamic { schema_id } => (Some(schema_id), None),
                StageTaskSetup::Affixed { list_id } => (None, Some(list_id)),
                StageTaskSetup::Hybrid { schema_id, list_id } => (Some(schema_id), Some(list_id)),
            };
            if let Some(id) = schema {
                Self::check_schema_eligibility(&connection, &input.project_id, id, &mut issues).await?;
            }
            if let Some(id) = list {
                let mut rows = connection.query(CURRENT_LIST, (id.0.to_string(),)).await?;
                if let Some(row) = rows.next().await? {
                    let schema_id =
                        TaskSchemaId(Uuid::parse_str(&row.get::<String>(0)?).map_err(|_| TaskError::InvalidInput)?);
                    drop(rows);
                    Self::check_schema_eligibility(&connection, &input.project_id, schema_id, &mut issues).await?;
                } else {
                    let issue = TaskSetupIssue::UnknownList { list_id: id };
                    if !issues.contains(&issue) {
                        issues.push(issue);
                    }
                }
            }
        }
        Ok(issues)
    }

    async fn check_schema_eligibility(
        connection: &Connection,
        project: &ProjectId,
        id: TaskSchemaId,
        issues: &mut Vec<TaskSetupIssue>,
    ) -> Result<(), TaskError> {
        if Self::schema_revision_number(connection, id)
            .await?
            .is_none()
        {
            let issue = TaskSetupIssue::UnknownSchema { schema_id: id };
            if !issues.contains(&issue) {
                issues.push(issue);
            }
        }
        let mut rows = connection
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

    async fn check_name(connection: &Connection, query: &str, name: &str, id: &str) -> Result<(), TaskError> {
        let mut rows = connection.query(query, (name, id)).await?;
        if rows.next().await?.is_some() {
            Err(TaskError::InvalidInput)
        } else {
            Ok(())
        }
    }

    async fn schema_revision_number(connection: &Connection, id: TaskSchemaId) -> Result<Option<i64>, TaskError> {
        let mut rows = connection
            .query(CURRENT_SCHEMA, (id.0.to_string(),))
            .await?;
        match rows.next().await? {
            Some(row) => Ok(Some(row.get(0)?)),
            None => Ok(None),
        }
    }

    async fn read_schema(connection: &Connection, id: TaskSchemaId) -> Result<Option<TaskSchema>, TaskError> {
        let mut rows = connection.query(SCHEMA, (id.0.to_string(),)).await?;
        match rows.next().await? {
            Some(row) => Ok(Some(Self::schema_from_row(connection, &row).await?)),
            None => Ok(None),
        }
    }

    async fn schema_from_row(connection: &Connection, row: &Row) -> Result<TaskSchema, TaskError> {
        let id = TaskSchemaId(Uuid::parse_str(&row.get::<String>(0)?).map_err(|_| TaskError::InvalidInput)?);
        let mut rows = connection.query(ATTACHMENTS, (id.0.to_string(),)).await?;
        let mut project_ids = Vec::new();
        while let Some(row) = rows.next().await? {
            project_ids.push(ProjectId(row.get(0)?));
        }
        Ok(TaskSchema {
            id,
            name: row.get(1)?,
            revision: row.get(2)?,
            fields: serde_json::from_str(&row.get::<String>(3)?)?,
            project_ids,
            created_at: row.get(4)?,
            updated_at: row.get(5)?,
        })
    }

    async fn read_list(connection: &Connection, id: TaskListId) -> Result<Option<TaskList>, TaskError> {
        let mut rows = connection.query(LIST, (id.0.to_string(),)).await?;
        match rows.next().await? {
            Some(row) => Ok(Some(Self::list_from_row(&row)?)),
            None => Ok(None),
        }
    }

    fn list_from_row(row: &Row) -> Result<TaskList, TaskError> {
        Ok(TaskList {
            id: TaskListId(Uuid::parse_str(&row.get::<String>(0)?).map_err(|_| TaskError::InvalidInput)?),
            name: row.get(1)?,
            schema_id: TaskSchemaId(Uuid::parse_str(&row.get::<String>(2)?).map_err(|_| TaskError::InvalidInput)?),
            schema_revision: row.get(3)?,
            revision: row.get(4)?,
            entries: serde_json::from_str(&row.get::<String>(5)?)?,
            dependencies: serde_json::from_str(&row.get::<String>(6)?)?,
            created_at: row.get(7)?,
            updated_at: row.get(8)?,
        })
    }
}
