use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use aves::utils::database::connect_database;
use chrono::Utc;
use jsonschema::error::ValidationErrorKind;
use serde_json::{Map, Value, json};
use turso::{Connection, Row};
use uuid::Uuid;

use crate::ticket::ProjectId;
use crate::utils::database::open_local_db;

use super::actor::TodoActor;
use super::messages::{
    CheckTodoSetupEligibilityInput, SaveTodoListInput, SaveTodoSchemaInput, SetTodoSchemaAttachmentsInput,
};
use super::types::{
    StageTodoSetup, TodoEntryDependency, TodoEntryId, TodoError, TodoField, TodoFieldKind, TodoList, TodoListEntry,
    TodoListId, TodoSchema, TodoSchemaId, TodoSetupIssue, TodoValidationCode, TodoValidationIssue,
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

/// Validate a payload without exposing submitted values or validator diagnostics.
pub(super) fn validate_payload(document: &Value, payload: &BTreeMap<String, Value>) -> Result<(), TodoError> {
    let validator = jsonschema::options()
        .offline()
        .build(document)
        .map_err(|_| TodoError::InvalidInput)?;
    let instance = serde_json::to_value(payload)?;
    let mut issues = Vec::new();
    for error in validator.iter_errors(&instance) {
        match error.kind() {
            ValidationErrorKind::Required { property } => {
                issues.push(TodoValidationIssue {
                    field: property.as_str().unwrap_or_default().to_owned(),
                    code: TodoValidationCode::Missing,
                });
            }
            ValidationErrorKind::AdditionalProperties { unexpected } => {
                for field in unexpected {
                    issues.push(TodoValidationIssue {
                        field: field.clone(),
                        code: TodoValidationCode::NotAllowed,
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
                    TodoValidationCode::WrongType
                } else {
                    TodoValidationCode::Invalid
                };
                issues.push(TodoValidationIssue { field, code });
            }
        }
    }
    if issues.is_empty() {
        Ok(())
    } else {
        Err(TodoError::SchemaValidation { issues })
    }
}

impl TodoActor {
    fn compose_schema(fields: &[TodoField]) -> Result<Value, TodoError> {
        let mut properties = Map::new();
        let mut required = Vec::new();
        for field in fields {
            if field.name.trim().is_empty() || properties.contains_key(&field.name) {
                return Err(TodoError::InvalidInput);
            }
            let definition = match field.kind {
                TodoFieldKind::Text | TodoFieldKind::Agent => json!({"type": "string"}),
                TodoFieldKind::FileList => json!({"type": "array", "items": {"type": "string"}}),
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
            .map_err(|_| TodoError::InvalidInput)?;
        Ok(document)
    }

    fn validate_dependencies(entries: &[TodoListEntry], dependencies: &[TodoEntryDependency]) -> Result<(), TodoError> {
        let ids: HashSet<TodoEntryId> = entries.iter().map(|entry| entry.id).collect();
        if ids.len() != entries.len() {
            return Err(TodoError::InvalidInput);
        }
        let mut degrees: HashMap<TodoEntryId, usize> = ids.iter().map(|id| (*id, 0)).collect();
        let mut edges: HashMap<TodoEntryId, Vec<TodoEntryId>> = HashMap::new();
        let mut pairs = HashSet::new();
        for edge in dependencies {
            if edge.entry_id == edge.depends_on
                || !ids.contains(&edge.entry_id)
                || !ids.contains(&edge.depends_on)
                || !pairs.insert((edge.entry_id, edge.depends_on))
            {
                return Err(TodoError::DependencyNotAllowed);
            }
            *degrees
                .get_mut(&edge.entry_id)
                .ok_or(TodoError::DependencyNotAllowed)? += 1;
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
                        .ok_or(TodoError::DependencyNotAllowed)?;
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
            Err(TodoError::DependencyNotAllowed)
        }
    }
    pub(super) async fn save_todo_schema(&self, input: SaveTodoSchemaInput) -> Result<TodoSchema, TodoError> {
        let name = input.name.trim();
        if name.is_empty() {
            return Err(TodoError::InvalidInput);
        }
        let document = Self::compose_schema(&input.fields)?;
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection.transaction().await?;
        let id = input.id.unwrap_or_else(|| TodoSchemaId(Uuid::new_v4()));
        Self::check_name(&transaction, SCHEMA_NAMES, name, &id.0.to_string()).await?;
        let revision = if input.id.is_some() {
            Self::schema_revision_number(&transaction, id)
                .await?
                .ok_or(TodoError::NotFound)?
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
            .ok_or(TodoError::NotFound)?;
        transaction.commit().await?;
        Ok(schema)
    }

    pub(super) async fn save_todo_list(&self, mut input: SaveTodoListInput) -> Result<TodoList, TodoError> {
        let name = input.name.trim();
        if name.is_empty() {
            return Err(TodoError::InvalidInput);
        }
        Self::validate_dependencies(&input.entries, &input.dependencies)?;
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection.transaction().await?;
        let schema_revision = Self::schema_revision_number(&transaction, input.schema_id)
            .await?
            .ok_or(TodoError::NotFound)?;
        let mut rows = transaction
            .query(SCHEMA_REVISION, (input.schema_id.0.to_string(), schema_revision))
            .await?;
        let row = rows.next().await?.ok_or(TodoError::NotFound)?;
        let document: Value = serde_json::from_str(&row.get::<String>(1)?)?;
        drop(rows);
        for entry in &mut input.entries {
            entry.title = entry.title.trim().to_owned();
            if entry.title.is_empty() {
                return Err(TodoError::TitleRequired);
            }
            validate_payload(&document, &entry.payload)?;
        }
        let id = input.id.unwrap_or_else(|| TodoListId(Uuid::new_v4()));
        Self::check_name(&transaction, LIST_NAMES, name, &id.0.to_string()).await?;
        let revision = if input.id.is_some() {
            let mut rows = transaction.query(CURRENT_LIST, (id.0.to_string(),)).await?;
            let row = rows.next().await?.ok_or(TodoError::NotFound)?;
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
            .ok_or(TodoError::NotFound)?;
        transaction.commit().await?;
        Ok(list)
    }

    pub(super) async fn set_todo_schema_attachments(
        &self,
        input: SetTodoSchemaAttachmentsInput,
    ) -> Result<TodoSchema, TodoError> {
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection.transaction().await?;
        if Self::schema_revision_number(&transaction, input.schema_id)
            .await?
            .is_none()
        {
            return Err(TodoError::NotFound);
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
            .ok_or(TodoError::NotFound)?;
        transaction.commit().await?;
        Ok(schema)
    }

    pub(super) async fn list_todo_schemas(&self) -> Result<Vec<TodoSchema>, TodoError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(SCHEMAS, ()).await?;
        let mut schemas = Vec::new();
        while let Some(row) = rows.next().await? {
            schemas.push(Self::schema_from_row(&connection, &row).await?);
        }
        Ok(schemas)
    }

    pub(super) async fn list_todo_lists(&self) -> Result<Vec<TodoList>, TodoError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(LISTS, ()).await?;
        let mut lists = Vec::new();
        while let Some(row) = rows.next().await? {
            lists.push(Self::list_from_row(&row)?);
        }
        Ok(lists)
    }

    pub(super) async fn check_todo_setup_eligibility(
        &self,
        input: CheckTodoSetupEligibilityInput,
    ) -> Result<Vec<TodoSetupIssue>, TodoError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut issues = Vec::new();
        for setup in input.setups {
            let (schema, list) = match setup {
                StageTodoSetup::Unconfigured => (None, None),
                StageTodoSetup::Dynamic { schema_id } => (Some(schema_id), None),
                StageTodoSetup::Affixed { list_id } => (None, Some(list_id)),
                StageTodoSetup::Hybrid { schema_id, list_id } => (Some(schema_id), Some(list_id)),
            };
            if let Some(id) = schema {
                Self::check_schema_eligibility(&connection, &input.project_id, id, &mut issues).await?;
            }
            if let Some(id) = list {
                let mut rows = connection.query(CURRENT_LIST, (id.0.to_string(),)).await?;
                if let Some(row) = rows.next().await? {
                    let schema_id =
                        TodoSchemaId(Uuid::parse_str(&row.get::<String>(0)?).map_err(|_| TodoError::InvalidInput)?);
                    drop(rows);
                    Self::check_schema_eligibility(&connection, &input.project_id, schema_id, &mut issues).await?;
                } else {
                    let issue = TodoSetupIssue::UnknownList { list_id: id };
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
        id: TodoSchemaId,
        issues: &mut Vec<TodoSetupIssue>,
    ) -> Result<(), TodoError> {
        if Self::schema_revision_number(connection, id)
            .await?
            .is_none()
        {
            let issue = TodoSetupIssue::UnknownSchema { schema_id: id };
            if !issues.contains(&issue) {
                issues.push(issue);
            }
        }
        let mut rows = connection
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

    async fn check_name(connection: &Connection, query: &str, name: &str, id: &str) -> Result<(), TodoError> {
        let mut rows = connection.query(query, (name, id)).await?;
        if rows.next().await?.is_some() {
            Err(TodoError::InvalidInput)
        } else {
            Ok(())
        }
    }

    async fn schema_revision_number(connection: &Connection, id: TodoSchemaId) -> Result<Option<i64>, TodoError> {
        let mut rows = connection
            .query(CURRENT_SCHEMA, (id.0.to_string(),))
            .await?;
        match rows.next().await? {
            Some(row) => Ok(Some(row.get(0)?)),
            None => Ok(None),
        }
    }

    async fn read_schema(connection: &Connection, id: TodoSchemaId) -> Result<Option<TodoSchema>, TodoError> {
        let mut rows = connection.query(SCHEMA, (id.0.to_string(),)).await?;
        match rows.next().await? {
            Some(row) => Ok(Some(Self::schema_from_row(connection, &row).await?)),
            None => Ok(None),
        }
    }

    async fn schema_from_row(connection: &Connection, row: &Row) -> Result<TodoSchema, TodoError> {
        let id = TodoSchemaId(Uuid::parse_str(&row.get::<String>(0)?).map_err(|_| TodoError::InvalidInput)?);
        let mut rows = connection.query(ATTACHMENTS, (id.0.to_string(),)).await?;
        let mut project_ids = Vec::new();
        while let Some(row) = rows.next().await? {
            project_ids.push(ProjectId(row.get(0)?));
        }
        Ok(TodoSchema {
            id,
            name: row.get(1)?,
            revision: row.get(2)?,
            fields: serde_json::from_str(&row.get::<String>(3)?)?,
            project_ids,
            created_at: row.get(4)?,
            updated_at: row.get(5)?,
        })
    }

    async fn read_list(connection: &Connection, id: TodoListId) -> Result<Option<TodoList>, TodoError> {
        let mut rows = connection.query(LIST, (id.0.to_string(),)).await?;
        match rows.next().await? {
            Some(row) => Ok(Some(Self::list_from_row(&row)?)),
            None => Ok(None),
        }
    }

    fn list_from_row(row: &Row) -> Result<TodoList, TodoError> {
        Ok(TodoList {
            id: TodoListId(Uuid::parse_str(&row.get::<String>(0)?).map_err(|_| TodoError::InvalidInput)?),
            name: row.get(1)?,
            schema_id: TodoSchemaId(Uuid::parse_str(&row.get::<String>(2)?).map_err(|_| TodoError::InvalidInput)?),
            schema_revision: row.get(3)?,
            revision: row.get(4)?,
            entries: serde_json::from_str(&row.get::<String>(5)?)?,
            dependencies: serde_json::from_str(&row.get::<String>(6)?)?,
            created_at: row.get(7)?,
            updated_at: row.get(8)?,
        })
    }
}
