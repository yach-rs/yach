use std::collections::HashSet;

use turso::{Connection, Row};
use uuid::Uuid;

use super::actor::ReviewsActor;
use super::types::{
    FindingFields, Review, ReviewError, ReviewField, ReviewFieldKind, ReviewFieldValue, ReviewFinalizationMessage,
    ReviewLocation, ReviewSchema, ReviewSchemaId, ReviewTask,
};
use crate::tasks::{TaskSchemaId, pin_review_task_schema, validate_review_task};

const LIST: &str = include_str!("queries/schema_list.sql");
const READ: &str = include_str!("queries/schema_read.sql");
const SAVE: &str = include_str!("queries/schema_save.sql");
const NAME_TAKEN: &str = include_str!("queries/schema_name_taken.sql");
const DELETE: &str = include_str!("queries/schema_delete.sql");

impl ReviewsActor {
    pub(super) async fn validate_finding_schema(
        tx: &Connection,
        review: &Review,
        fields: &FindingFields,
        tasks: &[ReviewTask],
    ) -> Result<(), ReviewError> {
        let Some(schema) = &review.schema else {
            return if !tasks.is_empty() {
                Err(ReviewError::TaskSchemaRequired)
            } else if !fields.is_empty() {
                Err(ReviewError::FindingSchemaMismatch)
            } else {
                Ok(())
            };
        };
        if fields
            .keys()
            .any(|name| !schema.fields.iter().any(|field| &field.name == name))
            || schema
                .fields
                .iter()
                .any(|field| !valid_field(field, fields.get(&field.name)))
        {
            return Err(ReviewError::FindingSchemaMismatch);
        }
        for value in fields.values() {
            if let ReviewFieldValue::GalleryImages(ids) = value
                && !crate::documents::contains_gallery_images(tx, &review.ticket_id, ids)
                    .await
                    .map_err(|_| ReviewError::FindingSchemaMismatch)?
            {
                return Err(ReviewError::FindingSchemaMismatch);
            }
        }
        if !tasks.is_empty() {
            let (id, revision) = schema
                .task_schema_id
                .zip(review.task_schema_revision)
                .ok_or(ReviewError::TaskSchemaRequired)?;
            for task in tasks {
                validate_review_task(tx, id, revision, &task.title, &task.payload).await?;
            }
        }
        Ok(())
    }

    pub(super) async fn list_schemas(&self) -> Result<Vec<ReviewSchema>, ReviewError> {
        let connection = self.connection().await?;
        let mut rows = connection.query(LIST, ()).await?;
        let mut schemas = Vec::new();
        while let Some(row) = rows.next().await? {
            schemas.push(decode(&row)?);
        }
        Ok(schemas)
    }

    pub(super) async fn save_schema(
        &self,
        id: Option<ReviewSchemaId>,
        name: String,
        mut fields: Vec<ReviewField>,
        task_schema_id: Option<TaskSchemaId>,
        allow_parent: bool,
        finalization_message: Option<ReviewFinalizationMessage>,
    ) -> Result<ReviewSchema, ReviewError> {
        let name = name.trim();
        let mut names = HashSet::new();
        for field in &mut fields {
            field.name = field.name.trim().to_owned();
            if field.kind == ReviewFieldKind::Reviewer {
                field.required = true;
            }
            if field.name.is_empty() || !names.insert(field.name.to_lowercase()) {
                return Err(ReviewError::SchemaInvalid);
            }
        }
        if name.is_empty() {
            return Err(ReviewError::SchemaInvalid);
        }
        let mut connection = self.connection().await?;
        let tx = Self::begin_write(&mut connection).await?;
        if let Some(task_schema_id) = task_schema_id {
            pin_review_task_schema(&tx, task_schema_id).await?;
        }
        let (id, revision) = match id {
            Some(id) => {
                let previous = Self::read_schema(&tx, id).await?;
                (
                    id,
                    previous
                        .revision
                        .checked_add(1)
                        .ok_or(ReviewError::SchemaInvalid)?,
                )
            }
            None => (ReviewSchemaId(Uuid::new_v4()), 1),
        };
        let mut duplicates = tx.query(NAME_TAKEN, (name, id.0.to_string())).await?;
        if duplicates.next().await?.is_some() {
            return Err(ReviewError::SchemaNameTaken);
        }
        drop(duplicates);
        let updated_at = chrono::Utc::now().timestamp_millis();
        tx.execute(
            SAVE,
            (
                id.0.to_string(),
                name,
                revision,
                serde_json::to_string(&fields)?,
                task_schema_id.map(|id| id.0.to_string()),
                i64::from(allow_parent),
                updated_at,
                finalization_message.as_ref().map(serde_json::to_string).transpose()?,
            ),
        )
        .await?;
        tx.commit().await?;
        self.broadcast_schemas_changed().await;
        Ok(ReviewSchema {
            id,
            name: name.to_owned(),
            revision,
            fields,
            task_schema_id,
            allow_parent,
            finalization_message,
            updated_at: Some(updated_at),
            last_used_at: None,
        })
    }

    /// Removes a schema. Reviews already opened keep the snapshot they were opened with.
    pub(super) async fn delete_schema(&self, id: ReviewSchemaId) -> Result<(), ReviewError> {
        let mut connection = self.connection().await?;
        let tx = Self::begin_write(&mut connection).await?;
        if tx.execute(DELETE, (id.0.to_string(),)).await? == 0 {
            return Err(ReviewError::SchemaNotFound);
        }
        tx.commit().await?;
        self.broadcast_schemas_changed().await;
        Ok(())
    }

    pub(super) async fn read_schema(tx: &Connection, id: ReviewSchemaId) -> Result<ReviewSchema, ReviewError> {
        let mut rows = tx.query(READ, (id.0.to_string(),)).await?;
        decode(&rows.next().await?.ok_or(ReviewError::SchemaNotFound)?)
    }
}

fn valid_field(field: &ReviewField, value: Option<&ReviewFieldValue>) -> bool {
    match (field.kind, value) {
        (ReviewFieldKind::Reviewer, value) => value.is_none(),
        (_, None) => !field.required,
        (ReviewFieldKind::Text, Some(ReviewFieldValue::Text(text))) => !field.required || !text.trim().is_empty(),
        (ReviewFieldKind::GalleryImages, Some(ReviewFieldValue::GalleryImages(ids))) => {
            !ids.is_empty() && ids.len() <= 15 && ids.iter().collect::<HashSet<_>>().len() == ids.len()
        }
        (ReviewFieldKind::Severity, Some(ReviewFieldValue::Text(level))) => {
            matches!(level.as_str(), "low" | "medium" | "high" | "critical")
        }
        (ReviewFieldKind::Locations, Some(ReviewFieldValue::Locations(locations))) => {
            (!field.required || !locations.is_empty()) && locations.iter().all(valid_location)
        }
        _ => false,
    }
}

fn valid_location(location: &ReviewLocation) -> bool {
    let path = &location.path;
    !path.contains(['\\', ':'])
        && !path.chars().any(char::is_control)
        && path
            .split('/')
            .all(|part| !part.trim().is_empty() && !matches!(part, "." | ".."))
        && match (location.start_line, location.end_line) {
            (None, None) => true,
            (Some(start), end) => start > 0 && end.is_none_or(|end| end >= start),
            (None, Some(_)) => false,
        }
}

fn decode(row: &Row) -> Result<ReviewSchema, ReviewError> {
    let parse = |value: &str| Uuid::parse_str(value).map_err(|_| ReviewError::SchemaInvalid);
    Ok(ReviewSchema {
        id: ReviewSchemaId(parse(&row.get::<String>(0)?)?),
        name: row.get(1)?,
        revision: row.get(2)?,
        fields: serde_json::from_str(&row.get::<String>(3)?)?,
        task_schema_id: row
            .get::<Option<String>>(4)?
            .as_deref()
            .map(parse)
            .transpose()?
            .map(TaskSchemaId),
        allow_parent: row.get::<i64>(5)? != 0,
        updated_at: row.get(6)?,
        last_used_at: row.get(7)?,
        finalization_message: row.get::<Option<String>>(8)?.as_deref().map(serde_json::from_str).transpose()?,
    })
}
