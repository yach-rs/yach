use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use aves::utils::database::{
    DatabaseConcurrency, DatabaseError, Migration, MigrationRunner, connect_database,
    maintain_database as maintain_database_handle, open_database_at_path_with_concurrency,
};
use tokio::sync::OnceCell;
use turso::Database;

use crate::gate::GATE_DECISIONS_SQL;
use crate::project::workspace::{
    CHECKPOINTS_SQL, JOB_RECORD_ROOT_SCOPE_SQL, JOB_RECORDS_SQL, WORKSPACE_INTENT_CANCEL_MODE_SQL,
    WORKSPACE_INTENT_IDENTITY_SQL, WORKSPACE_ROOTS_SQL,
};
use crate::project::{PROJECT_CANVAS_SCRIPTS_SQL, PROJECT_SLOTS_PERMISSIONS_SQL, PROJECTS_SQL};
use crate::ticket::FLOW_COMPLETION_SQL;
use crate::ticket::{
    HANDOFF_ATTEMPTS_SQL, INTERACTIVE_SESSIONS_SQL, OPENING_EFFECT_SQL, PERMISSION_SETS_SQL, SEQUENCE_STATE_SQL,
    SESSION_TRACKER_SQL, SETTLE_SQL, STAGE_LAUNCHES_SQL, TICKET_SHAPE_HISTORY_SQL, TICKET_VALUES_SQL, TICKETS_SQL,
};

const TASKS_SCHEMA_SQL: &str = include_str!("queries/0001_tasks.sql");
const DATABASE_FILE_NAME: &str = "yach.db";
type DatabaseCell = Arc<OnceCell<Database>>;

static LOCAL_DATABASES: LazyLock<Mutex<HashMap<PathBuf, DatabaseCell>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

const MIGRATIONS: [Migration; 23] = [
    Migration {
        version: 1,
        name: "tasks",
        sql: TASKS_SCHEMA_SQL,
    },
    Migration {
        version: 2,
        name: "permission_sets",
        sql: PERMISSION_SETS_SQL,
    },
    Migration {
        version: 3,
        name: "session_tracker",
        sql: SESSION_TRACKER_SQL,
    },
    Migration {
        version: 4,
        name: "flow_completion",
        sql: FLOW_COMPLETION_SQL,
    },
    Migration {
        version: 5,
        name: "job_records",
        sql: JOB_RECORDS_SQL,
    },
    Migration {
        version: 6,
        name: "workspace_roots",
        sql: WORKSPACE_ROOTS_SQL,
    },
    Migration {
        version: 7,
        name: "job_record_root_scope",
        sql: JOB_RECORD_ROOT_SCOPE_SQL,
    },
    Migration {
        version: 8,
        name: "workspace_intent_identity",
        sql: WORKSPACE_INTENT_IDENTITY_SQL,
    },
    Migration {
        version: 9,
        name: "workspace_checkpoints",
        sql: CHECKPOINTS_SQL,
    },
    Migration {
        version: 10,
        name: "projects",
        sql: PROJECTS_SQL,
    },
    Migration {
        version: 11,
        name: "gate_decisions",
        sql: GATE_DECISIONS_SQL,
    },
    Migration {
        version: 12,
        name: "workspace_intent_cancel_mode",
        sql: WORKSPACE_INTENT_CANCEL_MODE_SQL,
    },
    Migration {
        version: 13,
        name: "project_slots_permissions",
        sql: PROJECT_SLOTS_PERMISSIONS_SQL,
    },
    Migration {
        version: 14,
        name: "project_canvas_scripts",
        sql: PROJECT_CANVAS_SCRIPTS_SQL,
    },
    Migration {
        version: 15,
        name: "tickets",
        sql: TICKETS_SQL,
    },
    Migration {
        version: 16,
        name: "interactive_sessions",
        sql: INTERACTIVE_SESSIONS_SQL,
    },
    Migration {
        version: 17,
        name: "stage_launches",
        sql: STAGE_LAUNCHES_SQL,
    },
    Migration {
        version: 18,
        name: "sequence_state",
        sql: SEQUENCE_STATE_SQL,
    },
    Migration {
        version: 19,
        name: "settle",
        sql: SETTLE_SQL,
    },
    Migration {
        version: 20,
        name: "opening_effect",
        sql: OPENING_EFFECT_SQL,
    },
    Migration {
        version: 21,
        name: "ticket_shape_history",
        sql: TICKET_SHAPE_HISTORY_SQL,
    },
    Migration {
        version: 22,
        name: "ticket_values",
        sql: TICKET_VALUES_SQL,
    },
    Migration {
        version: 23,
        name: "handoff_attempts",
        sql: HANDOFF_ATTEMPTS_SQL,
    },
];

pub(crate) async fn open_local_db(data_dir: &Path) -> Result<Database, DatabaseError> {
    let path = data_dir.join(DATABASE_FILE_NAME);
    let cell = {
        let mut databases = LOCAL_DATABASES
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        #[cfg(test)]
        databases.retain(|path, _| path.parent().is_some_and(Path::exists));
        databases.entry(path.clone()).or_default().clone()
    };
    let database = cell
        .get_or_try_init(|| async {
            let concurrency = if cfg!(test) {
                DatabaseConcurrency::SingleProcess
            } else {
                DatabaseConcurrency::MultiProcessWal
            };
            let database = open_database_at_path_with_concurrency(&path, concurrency).await?;
            Ok::<_, DatabaseError>(database)
        })
        .await?;
    let _connection = connect_database(database).await?;
    Ok(database.clone())
}

pub(crate) async fn apply_all_migrations(config_dir: &Path) -> Result<(), DatabaseError> {
    let database = open_local_db(config_dir).await?;
    MigrationRunner::new("__yach_migrations", &MIGRATIONS)
        .apply(&database)
        .await?;
    Ok(())
}

/// Reclaims WAL and free space at runtime boundaries without blocking lifecycle on failure.
pub(crate) async fn maintain_database(config_dir: &Path) {
    let path = config_dir.join(DATABASE_FILE_NAME);
    match open_local_db(config_dir).await {
        Ok(database) => maintain_database_handle(&database, &path).await,
        Err(error) => tracing::warn!(database = %path.display(), %error, "database maintenance deferred"),
    }
}

#[cfg(test)]
mod tests {
    use aves::utils::database::{DatabaseError, connect_database};
    use tempfile::tempdir;

    use super::{apply_all_migrations, open_local_db};

    #[tokio::test]
    async fn reopening_preserves_main_data() {
        let directory = tempdir().unwrap();
        {
            let database = open_local_db(directory.path()).await.unwrap();
            let connection = connect_database(&database).await.unwrap();
            connection
                .execute("CREATE TABLE notes (body TEXT NOT NULL)", ())
                .await
                .unwrap();
            connection
                .execute("INSERT INTO notes VALUES (?1)", ("retained",))
                .await
                .unwrap();
        }

        let database = open_local_db(directory.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let mut rows = connection
            .query("SELECT body FROM notes", ())
            .await
            .unwrap();

        assert_eq!(
            rows.next()
                .await
                .unwrap()
                .unwrap()
                .get::<String>(0)
                .unwrap(),
            "retained"
        );
    }

    #[tokio::test]
    async fn directory_obstruction_returns_typed_error() {
        let directory = tempdir().unwrap();
        let data_dir = directory.path().join("blocked");
        std::fs::write(&data_dir, "not a directory").unwrap();

        let result = open_local_db(&data_dir).await;

        assert!(matches!(result, Err(DatabaseError::CreateDirectory { path, .. }) if path == data_dir));
    }

    #[tokio::test]
    async fn migrations_create_schema_in_order_and_reopening_is_a_noop() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        {
            let database = open_local_db(directory.path()).await.unwrap();
            let connection = connect_database(&database).await.unwrap();
            connection
                .execute(
                    "INSERT INTO tasks (id, name, state) VALUES (?1, ?2, ?3)",
                    ("task-1", "First task", "pending"),
                )
                .await
                .unwrap();
        }

        let database = open_local_db(directory.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let mut tasks = connection
            .query("SELECT id, name, state FROM tasks", ())
            .await
            .unwrap();
        let task = tasks.next().await.unwrap().unwrap();
        assert_eq!(task.get::<String>(0).unwrap(), "task-1");
        assert_eq!(task.get::<String>(1).unwrap(), "First task");
        assert_eq!(task.get::<String>(2).unwrap(), "pending");
        assert!(tasks.next().await.unwrap().is_none());

        let mut versions = connection
            .query("SELECT version, name FROM __yach_migrations", ())
            .await
            .unwrap();
        let expected = [
            (1, "tasks"),
            (2, "permission_sets"),
            (3, "session_tracker"),
            (4, "flow_completion"),
            (5, "job_records"),
            (6, "workspace_roots"),
            (7, "job_record_root_scope"),
            (8, "workspace_intent_identity"),
            (9, "workspace_checkpoints"),
            (10, "projects"),
            (11, "gate_decisions"),
            (12, "workspace_intent_cancel_mode"),
            (13, "project_slots_permissions"),
            (14, "project_canvas_scripts"),
            (15, "tickets"),
            (16, "interactive_sessions"),
            (17, "stage_launches"),
            (18, "sequence_state"),
            (19, "settle"),
            (20, "opening_effect"),
            (21, "ticket_shape_history"),
            (22, "ticket_values"),
            (23, "handoff_attempts"),
        ];
        for (expected_version, expected_name) in expected {
            let version = versions.next().await.unwrap().unwrap();
            assert_eq!(version.get::<i64>(0).unwrap(), expected_version);
            assert_eq!(version.get::<String>(1).unwrap(), expected_name);
        }
        assert!(versions.next().await.unwrap().is_none());
    }
}
