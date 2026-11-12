use std::path::{Component, Path, PathBuf};

use aves::utils::database::connect_database;
use cap_std::fs::Dir;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::actor::Actor;
use super::messages::ProjectResponse;
use super::types::ProjectError;
use crate::utils::database::open_local_db;

const INSERT_CACHE_SQL: &str = include_str!("queries/insert_project_cache.sql");
const LIST_CACHES_SQL: &str = include_str!("queries/list_project_caches.sql");
const REMOVE_CACHE_SQL: &str = include_str!("queries/remove_project_cache.sql");

/// How a user-selected cache is attached to an execution workspace.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum CacheMode {
    Link,
    Copy,
}

/// A mapping and the canonical source authorized when the user created it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CacheMapping {
    pub id: String,
    pub label: String,
    pub source: String,
    pub authorized_source: String,
    pub destination: String,
    pub mode: CacheMode,
}

/// Validates syntax without claiming anything about a future workspace.
fn validate_relative_destination(path: &Path) -> Result<(), ProjectError> {
    let mut has_component = false;
    for component in path.components() {
        let Component::Normal(name) = component else {
            return Err(ProjectError::InvalidCacheDestination);
        };
        let name = name.to_str().ok_or(ProjectError::InvalidCacheDestination)?;
        if name.chars().any(char::is_control) || name.eq_ignore_ascii_case(".git") || name.eq_ignore_ascii_case(".jj") {
            return Err(ProjectError::InvalidCacheDestination);
        }
        has_component = true;
    }
    if !has_component {
        return Err(ProjectError::InvalidCacheDestination);
    }
    Ok(())
}

/// Rechecks source authority before access; consumers must use confined handles.
pub(crate) fn authorized_source(mapping: &CacheMapping) -> Result<Option<PathBuf>, ProjectError> {
    let canonical = match std::fs::canonicalize(&mapping.source) {
        Ok(path) => path,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(ProjectError::CacheSourceChanged),
    };
    if canonical != Path::new(&mapping.authorized_source) || !canonical.is_dir() {
        return Err(ProjectError::CacheSourceChanged);
    }
    Ok(Some(canonical))
}

/// Checks existing components against the actual execution-root capability.
/// Consumers must also perform later I/O through that capability.
pub(crate) fn validate_destination(root: &Dir, destination: &Path) -> Result<(), ProjectError> {
    validate_relative_destination(destination)?;
    let mut prefix = PathBuf::new();
    for component in destination.components() {
        prefix.push(component.as_os_str());
        match root.symlink_metadata(&prefix) {
            Ok(_) => {
                let resolved = root
                    .canonicalize(&prefix)
                    .map_err(|_| ProjectError::InvalidCacheDestination)?;
                validate_relative_destination(&resolved)?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(_) => return Err(ProjectError::InvalidCacheDestination),
        }
    }
    Ok(())
}

impl Actor {
    pub(super) async fn add_project_cache(
        &self,
        project_id: String,
        label: String,
        source: String,
        destination: String,
        mode: CacheMode,
    ) -> Result<ProjectResponse, ProjectError> {
        if self.load_project(&project_id).await?.is_none() {
            return Err(ProjectError::NotFound);
        }
        if label.trim().is_empty() || !Path::new(&source).is_absolute() {
            return Err(ProjectError::InvalidCache);
        }
        validate_relative_destination(Path::new(&destination))?;
        let canonical = std::fs::canonicalize(&source).map_err(|_| ProjectError::CacheSourceChanged)?;
        if !canonical.is_dir() {
            return Err(ProjectError::InvalidCache);
        }
        let authorized_source = canonical
            .to_str()
            .ok_or(ProjectError::InvalidCache)?
            .to_owned();
        let mapping = CacheMapping {
            id: Uuid::new_v4().to_string(),
            label,
            source,
            authorized_source,
            destination,
            mode,
        };
        let mode = match mapping.mode {
            CacheMode::Link => "link",
            CacheMode::Copy => "copy",
        };
        let database = open_local_db(&self.config_dir).await?;
        connect_database(&database)
            .await?
            .execute(
                INSERT_CACHE_SQL,
                (
                    mapping.id.as_str(),
                    project_id.as_str(),
                    mapping.label.as_str(),
                    mapping.source.as_str(),
                    mapping.authorized_source.as_str(),
                    mapping.destination.as_str(),
                    mode,
                ),
            )
            .await?;
        Ok(ProjectResponse::ProjectCacheAdded { mapping })
    }

    pub(super) async fn list_project_caches(&self, project_id: String) -> Result<ProjectResponse, ProjectError> {
        if self.load_project(&project_id).await?.is_none() {
            return Err(ProjectError::NotFound);
        }
        let mappings = load_mappings(&self.config_dir, &project_id).await?;
        Ok(ProjectResponse::ProjectCachesListed { mappings })
    }

    pub(super) async fn remove_project_cache(
        &self,
        project_id: String,
        id: String,
    ) -> Result<ProjectResponse, ProjectError> {
        if self.load_project(&project_id).await?.is_none() {
            return Err(ProjectError::NotFound);
        }
        let database = open_local_db(&self.config_dir).await?;
        connect_database(&database)
            .await?
            .execute(REMOVE_CACHE_SQL, (project_id.as_str(), id.as_str()))
            .await?;
        Ok(ProjectResponse::ProjectCacheRemoved)
    }
}

/// Loads recorded mappings without reading any source contents.
pub(crate) async fn load_mappings(config_dir: &Path, project_id: &str) -> Result<Vec<CacheMapping>, ProjectError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection.query(LIST_CACHES_SQL, (project_id,)).await?;
    let mut mappings = Vec::new();
    while let Some(row) = rows.next().await? {
        let mode = match row.get::<String>(5)?.as_str() {
            "link" => CacheMode::Link,
            "copy" => CacheMode::Copy,
            _ => return Err(ProjectError::InvalidCache),
        };
        mappings.push(CacheMapping {
            id: row.get(0)?,
            label: row.get(1)?,
            source: row.get(2)?,
            authorized_source: row.get(3)?,
            destination: row.get(4)?,
            mode,
        });
    }
    Ok(mappings)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use cap_std::{ambient_authority, fs::Dir};
    use tempfile::tempdir;

    use super::{validate_destination, validate_relative_destination};

    #[test]
    fn destination_rejects_escape_and_reserved_components() {
        for path in [
            "",
            "/outside",
            "../outside",
            "cache/../outside",
            ".git/config",
            "cache/.jj/data",
            "cache/\n",
        ] {
            assert!(validate_relative_destination(Path::new(path)).is_err(), "{path:?}");
        }
        assert!(validate_relative_destination(Path::new("build/cache")).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn existing_symlink_cannot_escape_workspace() {
        let root = tempdir().unwrap();
        let outside = tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), root.path().join("escape")).unwrap();
        let dir = Dir::open_ambient_dir(root.path(), ambient_authority()).unwrap();
        assert!(validate_destination(&dir, Path::new("escape/cache")).is_err());
        assert!(validate_destination(&dir, Path::new("new/cache")).is_ok());
    }
}
