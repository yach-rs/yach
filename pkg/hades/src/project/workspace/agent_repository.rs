use std::path::{Path, PathBuf};

use super::WorkspaceError;

pub(in crate::project) async fn ensure_agent_repository(
    agents_dir: &Path,
    directory_name: &str,
) -> Result<PathBuf, WorkspaceError> {
    let agents_dir = agents_dir.to_owned();
    let directory_name = directory_name.to_owned();
    tokio::task::spawn_blocking(move || ensure(&agents_dir, &directory_name))
        .await
        .map_err(WorkspaceError::JobRecordWorker)?
}

fn ensure(agents: &Path, directory_name: &str) -> Result<PathBuf, WorkspaceError> {
    if directory_name.is_empty()
        || directory_name
            .chars()
            .any(|ch| matches!(ch, '/' | '\\' | '.'))
    {
        return Err(WorkspaceError::ProjectInvalidDirectory {
            path: agents.to_owned(),
        });
    }
    let path = agents;
    match std::fs::create_dir_all(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            let metadata = std::fs::symlink_metadata(path).map_err(|source| WorkspaceError::WorkspaceIo {
                path: path.to_owned(),
                source,
            })?;
            if !metadata.is_dir() || metadata.file_type().is_symlink() {
                return Err(WorkspaceError::ProjectInvalidDirectory { path: path.to_owned() });
            }
        }
        Err(source) => {
            return Err(WorkspaceError::WorkspaceIo {
                path: path.to_owned(),
                source,
            });
        }
    }
    let metadata = std::fs::symlink_metadata(path).map_err(|source| WorkspaceError::WorkspaceIo {
        path: path.to_owned(),
        source,
    })?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(WorkspaceError::ProjectInvalidDirectory { path: path.to_owned() });
    }
    let lock_path = agents.join([".", directory_name, ".lock"].concat());
    if let Ok(metadata) = std::fs::symlink_metadata(&lock_path)
        && (!metadata.is_file() || metadata.file_type().is_symlink())
    {
        return Err(WorkspaceError::ProjectInvalidDirectory { path: lock_path });
    }
    let lock = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|source| WorkspaceError::WorkspaceIo {
            path: lock_path.clone(),
            source,
        })?;
    lock.lock().map_err(|source| WorkspaceError::WorkspaceIo {
        path: lock_path,
        source,
    })?;
    let root = agents.join(directory_name);
    match std::fs::create_dir(&root) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            let metadata = std::fs::symlink_metadata(&root).map_err(|source| WorkspaceError::WorkspaceIo {
                path: root.clone(),
                source,
            })?;
            if !metadata.is_dir() || metadata.file_type().is_symlink() {
                return Err(WorkspaceError::ProjectInvalidDirectory { path: root });
            }
        }
        Err(source) => return Err(WorkspaceError::WorkspaceIo { path: root, source }),
    }
    let git_dir = root.join(".git");
    let repo = if let Some(metadata) = match std::fs::symlink_metadata(&git_dir) {
        Ok(metadata) => Some(metadata),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(source) => {
            return Err(WorkspaceError::WorkspaceIo {
                path: git_dir.clone(),
                source,
            });
        }
    } {
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            return Err(WorkspaceError::ProjectInvalidDirectory { path: git_dir });
        }
        gix::open(&root).map_err(|error| WorkspaceError::Jj(Box::new(error)))?
    } else {
        let mut entries = std::fs::read_dir(&root).map_err(|source| WorkspaceError::WorkspaceIo {
            path: root.clone(),
            source,
        })?;
        if entries
            .next()
            .transpose()
            .map_err(|source| WorkspaceError::WorkspaceIo {
                path: root.clone(),
                source,
            })?
            .is_some()
        {
            return Err(WorkspaceError::ProjectInvalidDirectory { path: root });
        }
        gix::init(&root).map_err(|error| WorkspaceError::Jj(Box::new(error)))?
    };
    let head = repo
        .head()
        .map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
    if head.is_unborn() {
        let signature = gix::actor::SignatureRef {
            name: "Yach".into(),
            email: "yach@localhost".into(),
            time: "0 +0000",
        };
        repo.commit_as(
            signature,
            signature,
            "HEAD",
            "Initial commit",
            gix::ObjectId::empty_tree(repo.object_hash()),
            std::iter::empty::<gix::ObjectId>(),
        )
        .map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
    } else {
        let id = repo
            .head_id()
            .map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
        repo.find_commit(id)
            .map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
    }
    std::fs::canonicalize(&root).map_err(|source| WorkspaceError::WorkspaceIo { path: root, source })
}

#[cfg(test)]
mod tests {
    use super::ensure;

    #[test]
    fn bootstrap_is_idempotent_and_rejects_corrupt_head() {
        let config = tempfile::tempdir().unwrap();
        let root = ensure(config.path(), "sonya").unwrap();
        let repo = gix::open(&root).unwrap();
        let first = repo.head_id().unwrap().detach();
        let commit = repo.find_commit(first).unwrap();
        assert_eq!(commit.parent_ids().count(), 0);
        drop(commit);
        drop(repo);
        assert_eq!(ensure(config.path(), "sonya").unwrap(), root);
        assert_eq!(gix::open(&root).unwrap().head_id().unwrap().detach(), first);
        std::fs::write(root.join(".git/HEAD"), b"not a valid reference\n").unwrap();
        assert!(ensure(config.path(), "sonya").is_err());
    }

    #[test]
    fn concurrent_bootstrap_uses_one_commit() {
        let config = tempfile::tempdir().unwrap();
        let path = config.path().to_owned();
        let first_path = path.clone();
        let first = std::thread::spawn(move || ensure(&first_path, "sonya").unwrap());
        let second = std::thread::spawn(move || ensure(&path, "sonya").unwrap());
        assert_eq!(first.join().unwrap(), second.join().unwrap());
    }
}
