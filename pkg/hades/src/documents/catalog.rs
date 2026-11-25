use std::collections::HashSet;

use aves::utils::database::connect_database;
use chrono::Utc;
use turso::{Connection, Row};
use uuid::Uuid;

use super::actor::DocumentsActor;
use super::types::{
    BundleSchema, BundleSchemaAttachment, BundleSchemaId, BundleSchemaIssue, BundleSchemaRevision, BundleSlot,
    DocumentsError,
};
use crate::ticket::ProjectId;
use crate::utils::database::open_local_db;

const SCHEMAS: &str = include_str!("queries/catalog_schemas.sql");
const SCHEMA: &str = include_str!("queries/catalog_schema.sql");
const REVISIONS: &str = include_str!("queries/catalog_revisions.sql");
const NAME: &str = include_str!("queries/catalog_name.sql");
const INSERT_SCHEMA: &str = include_str!("queries/catalog_insert_schema.sql");
const UPDATE_SCHEMA: &str = include_str!("queries/catalog_update_schema.sql");
const INSERT_REVISION: &str = include_str!("queries/catalog_insert_revision.sql");
const ATTACHMENTS: &str = include_str!("queries/catalog_attachments.sql");
const ATTACHMENT: &str = include_str!("queries/catalog_attachment.sql");
const APPLY: &str = include_str!("queries/catalog_apply.sql");
const DETACH: &str = include_str!("queries/catalog_detach.sql");
const ARCHIVE: &str = include_str!("queries/catalog_archive.sql");

/// Validate schema input before opening a write transaction.
pub(super) fn validate_schema(name: &str, slots: &[BundleSlot]) -> Result<(), DocumentsError> {
    if name.trim().is_empty() {
        return Err(DocumentsError::SchemaNameEmpty);
    }
    let mut kinds = HashSet::new();
    for slot in slots {
        if slot.kind.is_empty()
            || !slot
                .kind
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        {
            return Err(DocumentsError::InvalidSlotKind);
        }
        if !kinds.insert(&slot.kind) {
            return Err(DocumentsError::DuplicateSlotKind);
        }
    }
    Ok(())
}

fn schema_id(value: String) -> Result<BundleSchemaId, DocumentsError> {
    Uuid::parse_str(&value)
        .map(BundleSchemaId)
        .map_err(|_| DocumentsError::SchemaUnavailable)
}

fn schema_from_row(row: &Row) -> Result<BundleSchema, DocumentsError> {
    Ok(BundleSchema {
        id: schema_id(row.get(0)?)?,
        name: row.get(1)?,
        current_revision: row.get(2)?,
        created_at: row.get(3)?,
        updated_at: row.get(4)?,
        archived: row.get::<i64>(5)? != 0,
    })
}

fn attachment_from_row(row: &Row) -> Result<BundleSchemaAttachment, DocumentsError> {
    Ok(BundleSchemaAttachment {
        project_id: ProjectId(row.get(0)?),
        schema_id: schema_id(row.get(1)?)?,
        attached_at: row.get(2)?,
    })
}

impl DocumentsActor {
    async fn read_schema(connection: &Connection, id: BundleSchemaId) -> Result<Option<BundleSchema>, DocumentsError> {
        let mut rows = connection.query(SCHEMA, (id.0.to_string(),)).await?;
        rows.next()
            .await?
            .map(|row| schema_from_row(&row))
            .transpose()
    }

    pub(super) async fn list_schemas(&self) -> Result<Vec<BundleSchema>, DocumentsError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(SCHEMAS, ()).await?;
        let mut schemas = Vec::new();
        while let Some(row) = rows.next().await? {
            schemas.push(schema_from_row(&row)?);
        }
        Ok(schemas)
    }

    pub(super) async fn get_schema(
        &self,
        id: BundleSchemaId,
    ) -> Result<(BundleSchema, Vec<BundleSchemaRevision>), DocumentsError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let schema = Self::read_schema(&connection, id)
            .await?
            .ok_or(DocumentsError::SchemaUnavailable)?;
        let mut rows = connection.query(REVISIONS, (id.0.to_string(),)).await?;
        let mut revisions = Vec::new();
        while let Some(row) = rows.next().await? {
            revisions.push(BundleSchemaRevision {
                schema_id: id,
                revision: row.get(0)?,
                slots: serde_json::from_str(&row.get::<String>(1)?)?,
                created_at: row.get(2)?,
            });
        }
        Ok((schema, revisions))
    }

    pub(super) async fn save_schema(
        &self,
        id: Option<BundleSchemaId>,
        name: String,
        slots: Vec<BundleSlot>,
    ) -> Result<BundleSchema, DocumentsError> {
        validate_schema(&name, &slots)?;
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection.transaction().await?;
        let key = id.unwrap_or_else(|| BundleSchemaId(Uuid::new_v4()));
        let mut names = transaction
            .query(NAME, (name.trim(), key.0.to_string()))
            .await?;
        if names.next().await?.is_some() {
            return Err(DocumentsError::SchemaNameExists);
        }
        drop(names);
        let revision = if id.is_some() {
            Self::read_schema(&transaction, key)
                .await?
                .ok_or(DocumentsError::SchemaUnavailable)?
                .current_revision
                + 1
        } else {
            1
        };
        let now = Utc::now().timestamp_millis();
        let query = if id.is_some() { UPDATE_SCHEMA } else { INSERT_SCHEMA };
        transaction
            .execute(query, (key.0.to_string(), name.trim(), revision, now))
            .await?;
        transaction
            .execute(
                INSERT_REVISION,
                (key.0.to_string(), revision, serde_json::to_string(&slots)?, now),
            )
            .await?;
        let schema = Self::read_schema(&transaction, key)
            .await?
            .ok_or(DocumentsError::SchemaUnavailable)?;
        transaction.commit().await?;
        Ok(schema)
    }

    pub(super) async fn list_attachments(&self) -> Result<Vec<BundleSchemaAttachment>, DocumentsError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(ATTACHMENTS, ()).await?;
        let mut attachments = Vec::new();
        while let Some(row) = rows.next().await? {
            attachments.push(attachment_from_row(&row)?);
        }
        Ok(attachments)
    }

    pub(super) async fn check_eligibility(&self, project: ProjectId) -> Result<Vec<BundleSchemaIssue>, DocumentsError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(ATTACHMENT, (project.0.as_str(),)).await?;
        let Some(row) = rows.next().await? else {
            return Ok(vec![BundleSchemaIssue::NoAttachment]);
        };
        let attachment = attachment_from_row(&row)?;
        drop(rows);
        if Self::read_schema(&connection, attachment.schema_id)
            .await?
            .is_none()
        {
            return Ok(vec![BundleSchemaIssue::UnknownSchema {
                schema_id: attachment.schema_id,
            }]);
        }
        Ok(Vec::new())
    }

    pub(super) async fn apply_schema(
        &self,
        project: ProjectId,
        id: BundleSchemaId,
    ) -> Result<BundleSchemaAttachment, DocumentsError> {
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection.transaction().await?;
        match Self::read_schema(&transaction, id).await? {
            None => return Err(DocumentsError::SchemaUnavailable),
            Some(schema) if schema.archived => return Err(DocumentsError::SchemaArchived),
            Some(_) => (),
        }
        let attached_at = Utc::now().timestamp_millis();
        transaction
            .execute(APPLY, (project.0.as_str(), id.0.to_string(), attached_at))
            .await?;
        transaction.commit().await?;
        Ok(BundleSchemaAttachment {
            project_id: project,
            schema_id: id,
            attached_at,
        })
    }

    /// Archive or restore a schema; projects already using it keep it.
    pub(super) async fn set_schema_archived(
        &self,
        id: BundleSchemaId,
        archived: bool,
    ) -> Result<BundleSchema, DocumentsError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let changed = connection
            .execute(
                ARCHIVE,
                (id.0.to_string(), i64::from(archived), Utc::now().timestamp_millis()),
            )
            .await?;
        if changed != 1 {
            return Err(DocumentsError::SchemaUnavailable);
        }
        Self::read_schema(&connection, id)
            .await?
            .ok_or(DocumentsError::SchemaUnavailable)
    }

    pub(super) async fn detach_schema(&self, project: ProjectId) -> Result<(), DocumentsError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        connection.execute(DETACH, (project.0.as_str(),)).await?;
        Ok(())
    }
}
