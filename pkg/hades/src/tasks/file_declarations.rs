use std::path::Component;

use aves::utils::database::connect_database;
use serde_json::Value;

use crate::ticket::TicketId;
use crate::utils::database::open_local_db;

use super::actor::TaskActor;
use super::runtime::capture_paths;
use super::seam::{AffixedSnapshot, SchemaSnapshot};
use super::types::{TaskError, TaskFieldKind, TaskFileDeclaration, TaskKind, TaskProgress};

const FILE_DECLARATIONS: &str = include_str!("queries/runtime_file_declarations.sql");

/// Extract safe, normalized file references from a designated payload field.
pub(crate) fn declared_file_paths(payload: &Value, designated_field: &str) -> (Vec<String>, u32) {
    let Some(values) = payload.get(designated_field).and_then(Value::as_array) else {
        return (Vec::new(), 0);
    };
    let mut paths = Vec::new();
    let mut omitted = 0_u32;
    for path in capture_paths(values) {
        let text = path.to_string_lossy();
        if text.is_empty()
            || text.contains(['\\', ':'])
            || !path
                .components()
                .all(|part| matches!(part, Component::Normal(_)))
        {
            omitted = omitted.saturating_add(1);
        } else {
            let normalized = path
                .components()
                .filter_map(|part| match part {
                    Component::Normal(name) => Some(name.to_string_lossy()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("/");
            if !paths.contains(&normalized) {
                paths.push(normalized);
            }
        }
    }
    (paths, omitted)
}

impl TaskActor {
    pub(super) async fn read_ticket_file_declarations(
        &self,
        ticket_id: &TicketId,
    ) -> Result<(Vec<TaskFileDeclaration>, u32), TaskError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(FILE_DECLARATIONS, (ticket_id.0.as_str(),))
            .await?;
        let mut declarations = Vec::new();
        let mut omitted_paths = 0_u32;
        while let Some(row) = rows.next().await? {
            let review = row
                .get::<Option<String>>(6)?
                .map(|s| serde_json::from_str::<SchemaSnapshot>(&s))
                .transpose()?;
            let schema = if review.is_some() {
                review
            } else {
                match TaskKind::from_db(&row.get::<String>(5)?)? {
                    TaskKind::Dynamic => row
                        .get::<Option<String>>(7)?
                        .map(|s| serde_json::from_str::<SchemaSnapshot>(&s))
                        .transpose()?,
                    TaskKind::Affixed => row
                        .get::<Option<String>>(8)?
                        .map(|s| serde_json::from_str::<AffixedSnapshot>(&s))
                        .transpose()?
                        .map(|snapshot| snapshot.schema),
                }
            };
            let payload: Value = serde_json::from_str(&row.get::<String>(4)?)?;
            // Planning is read-only: a revision without completion capture can still declare paths.
            let previous_field = row.get::<Option<String>>(9)?;
            let (paths, omitted) = schema
                .and_then(|s| {
                    s.capture_field.or_else(|| {
                        previous_field.filter(|name| {
                            s.fields
                                .iter()
                                .any(|field| field.name == *name && field.kind == TaskFieldKind::FileList)
                        })
                    })
                })
                .map_or_else(|| (Vec::new(), 0), |field| declared_file_paths(&payload, &field));
            omitted_paths = omitted_paths.saturating_add(omitted);
            declarations.push(TaskFileDeclaration {
                task_id: row.get(0)?,
                stage_number: u32::try_from(row.get::<i64>(1)?).map_err(|_| TaskError::InvalidInput)?,
                created_at_ms: row.get(2)?,
                updated_at_ms: row.get(3)?,
                paths,
                progress: TaskProgress::from_db(&row.get::<String>(10)?)?,
            });
        }
        Ok((declarations, omitted_paths))
    }
}
