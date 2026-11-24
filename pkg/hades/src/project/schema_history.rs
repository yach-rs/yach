use std::path::Path;

use aves::utils::database::connect_database;
use serde_json::Value;

use super::types::ProjectError;
use crate::utils::database::open_local_db;

const READ_ACTIVE_SCHEMA_SNAPSHOT: &str = include_str!("queries/read_active_schema_snapshot.sql");

/// One immutable project schema revision selected for a landing.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ProjectSchemaSnapshot {
    pub(crate) version_id: u64,
    pub(crate) schemas: Value,
}

/// Reads the revision and its decoding schemas from the same database row.
pub(crate) async fn read_active_schema_snapshot(
    config_dir: &Path,
    project_id: &str,
) -> Result<ProjectSchemaSnapshot, ProjectError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(READ_ACTIVE_SCHEMA_SNAPSHOT, (project_id,))
        .await?;
    let row = rows.next().await?.ok_or(ProjectError::NotFound)?;
    let version: i64 = row.get(0)?;
    let version_id = u64::try_from(version).map_err(|_| ProjectError::TaskDataInvalid)?;
    Ok(ProjectSchemaSnapshot {
        version_id,
        schemas: serde_json::from_str(&row.get::<String>(1)?)?,
    })
}

#[cfg(test)]
mod tests {
    use aves::utils::database::connect_database;
    use serde_json::json;
    use tempfile::TempDir;

    use super::read_active_schema_snapshot;
    use crate::utils::{database::open_local_db, migrations::apply_all_migrations};

    #[tokio::test]
    async fn migration_backfills_only_the_current_catalogue() {
        let dir = TempDir::new().unwrap();
        let db = open_local_db(dir.path()).await.unwrap();
        let connection = connect_database(&db).await.unwrap();
        connection
            .execute_batch(
                "CREATE TABLE projects (id TEXT PRIMARY KEY); \
             CREATE TABLE project_slot_definitions (project_id TEXT, name TEXT, schema_json TEXT); \
             INSERT INTO projects VALUES ('p'), ('empty'); \
             INSERT INTO project_slot_definitions VALUES ('p', 'issue', '{\"type\":\"string\"}');",
            )
            .await
            .unwrap();
        connection
            .execute_batch(include_str!("../../../migrations/0050_project_schema_history.sql"))
            .await
            .unwrap();
        let snapshot = read_active_schema_snapshot(dir.path(), "p").await.unwrap();
        assert_eq!(snapshot.version_id, 1);
        assert_eq!(snapshot.schemas, json!({"issue": {"type": "string"}}));
        let empty = read_active_schema_snapshot(dir.path(), "empty")
            .await
            .unwrap();
        assert_eq!(empty.version_id, 1);
        assert_eq!(empty.schemas, json!({}));
    }

    #[tokio::test]
    async fn revisions_are_reused_until_a_schema_changes_and_history_is_immutable() {
        let dir = TempDir::new().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let db = open_local_db(dir.path()).await.unwrap();
        let connection = connect_database(&db).await.unwrap();
        connection
            .execute("INSERT INTO projects (id, name, created_at) VALUES ('p', 'P', 1)", ())
            .await
            .unwrap();
        connection
            .execute(
                "INSERT INTO project_local_bindings (project_id, root_path) VALUES ('p', '.')",
                (),
            )
            .await
            .unwrap();
        let baseline = read_active_schema_snapshot(dir.path(), "p").await.unwrap();
        assert_eq!(baseline.version_id, 1);
        assert_eq!(baseline.schemas, json!({}));
        connection
            .execute(
                "INSERT INTO project_slot_definitions VALUES ('p', 'issue', '{\"type\":\"string\"}')",
                (),
            )
            .await
            .unwrap();
        let first = read_active_schema_snapshot(dir.path(), "p").await.unwrap();
        assert_eq!(first.version_id, 2);
        assert_eq!(first.schemas, json!({"issue": {"type": "string"}}));
        assert_eq!(read_active_schema_snapshot(dir.path(), "p").await.unwrap(), first);
        connection
            .execute(
                "UPDATE project_slot_definitions SET schema_json = '{\"type\":\"number\"}' WHERE project_id = 'p'",
                (),
            )
            .await
            .unwrap();
        let second = read_active_schema_snapshot(dir.path(), "p").await.unwrap();
        assert_eq!(second.version_id, 3);
        assert_eq!(second.schemas, json!({"issue": {"type": "number"}}));
        let mut old = connection
            .query(
                "SELECT schemas_json FROM project_schema_history WHERE project_id = 'p' AND version_id = 2",
                (),
            )
            .await
            .unwrap();
        let old_json: String = old.next().await.unwrap().unwrap().get(0).unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&old_json).unwrap(),
            first.schemas
        );
        assert!(
            connection
                .execute(
                    "UPDATE project_schema_history SET schemas_json = '{}' WHERE project_id = 'p'",
                    ()
                )
                .await
                .is_err()
        );
        assert!(
            connection
                .execute("DELETE FROM project_schema_history WHERE project_id = 'p'", ())
                .await
                .is_err()
        );
        assert!(
            read_active_schema_snapshot(dir.path(), "missing")
                .await
                .is_err()
        );
    }
}
