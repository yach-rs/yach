use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use tokio::sync::OnceCell;
use turso::Database;

use aves::utils::database::{
    DatabaseConcurrency, DatabaseError, Migration, MigrationRunner, connect_database,
    maintain_database as maintain_database_handle, open_database_at_path_with_concurrency,
};

const TASKS_SCHEMA_SQL: &str = include_str!("queries/0001_tasks.sql");
type DatabaseCell = Arc<OnceCell<Database>>;

static LOCAL_DATABASES: LazyLock<Mutex<HashMap<PathBuf, DatabaseCell>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

const MIGRATIONS: [Migration; 1] = [Migration {
    version: 1,
    name: "tasks",
    sql: TASKS_SCHEMA_SQL,
}];

pub(crate) async fn open_local_db(data_dir: &Path) -> Result<Database, DatabaseError> {
    let path = data_dir.join("data.db");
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
    let path = config_dir.join("data.db");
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
    async fn creates_main_database_in_missing_directory() {
        let directory = tempdir().unwrap();
        let data_dir = directory.path().join("yach");

        let database = open_local_db(&data_dir).await.unwrap();

        assert!(data_dir.join("data.db").is_file());
        assert!(connect_database(&database).await.is_ok());
    }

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
    async fn tasks_migration_creates_schema_and_reopening_preserves_rows() {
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
        let version = versions.next().await.unwrap().unwrap();
        assert_eq!(version.get::<i64>(0).unwrap(), 1);
        assert_eq!(version.get::<String>(1).unwrap(), "tasks");
        assert!(versions.next().await.unwrap().is_none());
    }
}
