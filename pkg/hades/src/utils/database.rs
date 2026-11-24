use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use aves::utils::database::{
    DatabaseConcurrency, DatabaseError, connect_database, maintain_database as maintain_database_handle,
    open_database_at_path_with_concurrency,
};
use tokio::sync::OnceCell;
use turso::Database;

const DATABASE_FILE_NAME: &str = "yach.db";

static LOCAL_DATABASES: LazyLock<Mutex<HashMap<PathBuf, DatabaseCell>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

type DatabaseCell = Arc<OnceCell<Database>>;

pub async fn open_local_db(data_dir: &Path) -> Result<Database, DatabaseError> {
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
            let _connection = connect_database(&database).await?;
            Ok::<_, DatabaseError>(database)
        })
        .await?;
    Ok(database.clone())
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

    use super::open_local_db;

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
}
