use std::collections::HashSet;

use aves::utils::database::connect_database;
use chrono::Utc;
use turso::{Connection, Row};
use uuid::Uuid;

use super::actor::DocumentsActor;
use super::types::{DocumentsError, WorkbookEntry, WorkbookSchema, WorkbookSchemaId, WorkbookSchemaRevision};
use crate::utils::database::open_local_db;

const SCHEMAS: &str = include_str!("queries/catalog_schemas.sql");
const SCHEMA: &str = include_str!("queries/catalog_schema.sql");
const REVISIONS: &str = include_str!("queries/catalog_revisions.sql");
const NAME: &str = include_str!("queries/catalog_name.sql");
const INSERT_SCHEMA: &str = include_str!("queries/catalog_insert_schema.sql");
const UPDATE_SCHEMA: &str = include_str!("queries/catalog_update_schema.sql");
const INSERT_REVISION: &str = include_str!("queries/catalog_insert_revision.sql");
const DELETE_ATTACHMENTS: &str = include_str!("queries/catalog_delete_attachments.sql");
const DELETE_REVISIONS: &str = include_str!("queries/catalog_delete_revisions.sql");
const DELETE_SCHEMA: &str = include_str!("queries/catalog_delete_schema.sql");

/// Validate workbook schema input before opening a write transaction.
pub(super) fn validate_schema(name: &str, entries: &[WorkbookEntry]) -> Result<(), DocumentsError> {
    if name.trim().is_empty() {
        return Err(DocumentsError::WorkbookNameEmpty);
    }
    if entries.iter().filter(|entry| entry.marked).count() > 1 {
        return Err(DocumentsError::MultipleMarkedEntries);
    }
    let mut kinds = HashSet::new();
    for entry in entries {
        if entry.kind.is_empty()
            || !entry
                .kind
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        {
            return Err(DocumentsError::InvalidEntryKind);
        }
        if !kinds.insert(&entry.kind) {
            return Err(DocumentsError::DuplicateEntryKind);
        }
    }
    Ok(())
}

fn schema_id(value: String) -> Result<WorkbookSchemaId, DocumentsError> {
    Uuid::parse_str(&value)
        .map(WorkbookSchemaId)
        .map_err(|_| DocumentsError::WorkbookUnavailable)
}

fn schema_from_row(row: &Row) -> Result<WorkbookSchema, DocumentsError> {
    Ok(WorkbookSchema {
        id: schema_id(row.get(0)?)?,
        name: row.get(1)?,
        current_revision: row.get(2)?,
        created_at: row.get(3)?,
        updated_at: row.get(4)?,
        has_gallery: row.get::<i64>(5)? != 0,
    })
}

impl DocumentsActor {
    async fn read_schema(
        connection: &Connection,
        id: WorkbookSchemaId,
    ) -> Result<Option<WorkbookSchema>, DocumentsError> {
        let mut rows = connection.query(SCHEMA, (id.0.to_string(),)).await?;
        rows.next()
            .await?
            .map(|row| schema_from_row(&row))
            .transpose()
    }

    pub(super) async fn list_workbook_schemas(&self) -> Result<Vec<WorkbookSchema>, DocumentsError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(SCHEMAS, ()).await?;
        let mut schemas = Vec::new();
        while let Some(row) = rows.next().await? {
            schemas.push(schema_from_row(&row)?);
        }
        Ok(schemas)
    }

    pub(super) async fn get_workbook_schema(
        &self,
        id: WorkbookSchemaId,
    ) -> Result<(WorkbookSchema, Vec<WorkbookSchemaRevision>), DocumentsError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let schema = Self::read_schema(&connection, id)
            .await?
            .ok_or(DocumentsError::WorkbookUnavailable)?;
        let mut rows = connection.query(REVISIONS, (id.0.to_string(),)).await?;
        let mut revisions = Vec::new();
        while let Some(row) = rows.next().await? {
            revisions.push(WorkbookSchemaRevision {
                schema_id: id,
                revision: row.get(0)?,
                entries: serde_json::from_str(&row.get::<String>(1)?)?,
                created_at: row.get(2)?,
                has_gallery: row.get::<i64>(3)? != 0,
            });
        }
        Ok((schema, revisions))
    }

    /// Removes a workbook schema with its revisions and project attachments.
    pub(super) async fn delete_workbook_schema(&self, id: WorkbookSchemaId) -> Result<(), DocumentsError> {
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection.transaction().await?;
        let key = id.0.to_string();
        transaction
            .execute(DELETE_ATTACHMENTS, (key.as_str(),))
            .await?;
        transaction
            .execute(DELETE_REVISIONS, (key.as_str(),))
            .await?;
        if transaction.execute(DELETE_SCHEMA, (key.as_str(),)).await? == 0 {
            return Err(DocumentsError::WorkbookUnavailable);
        }
        transaction.commit().await?;
        Ok(())
    }

    pub(super) async fn save_workbook_schema(
        &self,
        id: Option<WorkbookSchemaId>,
        name: String,
        entries: Vec<WorkbookEntry>,
        has_gallery: Option<bool>,
    ) -> Result<WorkbookSchema, DocumentsError> {
        validate_schema(&name, &entries)?;
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection.transaction().await?;
        let key = id.unwrap_or_else(|| WorkbookSchemaId(Uuid::new_v4()));
        let mut names = transaction
            .query(NAME, (name.trim(), key.0.to_string()))
            .await?;
        if names.next().await?.is_some() {
            return Err(DocumentsError::WorkbookNameExists);
        }
        drop(names);
        let (revision, previous_gallery) = if id.is_some() {
            let previous = Self::read_schema(&transaction, key)
                .await?
                .ok_or(DocumentsError::WorkbookUnavailable)?;
            (previous.current_revision + 1, previous.has_gallery)
        } else {
            (1, false)
        };
        let now = Utc::now().timestamp_millis();
        let query = if id.is_some() { UPDATE_SCHEMA } else { INSERT_SCHEMA };
        transaction
            .execute(query, (key.0.to_string(), name.trim(), revision, now))
            .await?;
        transaction
            .execute(
                INSERT_REVISION,
                (
                    key.0.to_string(),
                    revision,
                    serde_json::to_string(&entries)?,
                    now,
                    i64::from(has_gallery.unwrap_or(previous_gallery)),
                ),
            )
            .await?;
        let schema = Self::read_schema(&transaction, key)
            .await?
            .ok_or(DocumentsError::WorkbookUnavailable)?;
        transaction.commit().await?;
        Ok(schema)
    }
}
