use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use super::gaps::GapChange;
use super::workspace::{WorkspaceError, supported_root};

pub(super) struct GapHistory {
    pub changes: BTreeMap<PathBuf, GapChange>,
    pub truncated: bool,
}

/// Reads the latest first-parent change to each requested path within a bounded walk.
pub(super) async fn read_last_changes(
    root: PathBuf,
    paths: Vec<PathBuf>,
    commit_cap: usize,
) -> Result<GapHistory, WorkspaceError> {
    tokio::task::spawn_blocking(move || {
        let mut result = GapHistory {
            changes: BTreeMap::new(),
            truncated: false,
        };
        let repo = open(root)?;
        let head = repo
            .head()
            .map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
        let Some(mut id) = head.id().map(|id| id.detach()) else {
            return Ok(result);
        };
        let mut remaining: BTreeSet<_> = paths.into_iter().collect();
        let mut count = 0;
        while !remaining.is_empty() {
            if count == commit_cap {
                result.truncated = true;
                break;
            }
            count += 1;
            let commit = repo
                .find_commit(id)
                .map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
            let tree = commit
                .tree()
                .map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
            let parent = commit.parent_ids().next().map(|parent| parent.detach());
            let parent_tree = parent
                .map(|parent| {
                    repo.find_commit(parent)
                        .and_then(|commit| commit.tree())
                        .map_err(|error| WorkspaceError::Jj(Box::new(error)))
                })
                .transpose()?;
            let timestamp = commit
                .time()
                .map_err(|error| WorkspaceError::Jj(Box::new(error)))?
                .seconds;
            for path in remaining.clone() {
                let current = tree
                    .lookup_entry_by_path(&path)
                    .map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
                let previous = parent_tree
                    .as_ref()
                    .map(|tree| tree.lookup_entry_by_path(&path))
                    .transpose()
                    .map_err(|error| WorkspaceError::Jj(Box::new(error)))?
                    .flatten();
                if current
                    .as_ref()
                    .map(|entry| (entry.object_id(), entry.mode()))
                    != previous
                        .as_ref()
                        .map(|entry| (entry.object_id(), entry.mode()))
                {
                    remaining.remove(&path);
                    result.changes.insert(
                        path,
                        GapChange {
                            commit_id: id.to_string(),
                            timestamp,
                        },
                    );
                }
            }
            let Some(next) = parent else { break };
            id = next;
        }
        Ok(result)
    })
    .await
    .map_err(WorkspaceError::JobRecordWorker)?
}

pub(super) struct GapFiles {
    pub files: BTreeMap<PathBuf, String>,
    pub truncated: bool,
}

/// Reads up to `cap` tracked blob entries from HEAD in path order.
pub(super) async fn read_tracked_files(root: PathBuf, cap: usize) -> Result<GapFiles, WorkspaceError> {
    tokio::task::spawn_blocking(move || {
        let mut result = GapFiles {
            files: BTreeMap::new(),
            truncated: false,
        };
        let repo = open(root)?;
        let head = repo
            .head()
            .map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
        let Some(id) = head.id().map(|id| id.detach()) else {
            return Ok(result);
        };
        let commit = repo
            .find_commit(id)
            .map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
        let tree = commit
            .tree()
            .map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
        let mut pending = BTreeMap::from([(PathBuf::new(), (tree.id().detach(), true))]);
        while let Some((path, (id, directory))) = pending.pop_first() {
            if directory {
                let tree = repo
                    .find_tree(id)
                    .map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
                for entry in tree.iter() {
                    let entry = entry.map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
                    let name =
                        gix::path::from_bstr(entry.filename()).map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
                    let mode = entry.mode().value() & 0o170000;
                    if mode == 0o040000 || mode == 0o100000 || mode == 0o120000 {
                        pending.insert(path.join(name.as_ref()), (entry.object_id(), mode == 0o040000));
                    }
                }
            } else if result.files.len() == cap {
                result.truncated = true;
                break;
            } else {
                result.files.insert(path, id.to_string());
            }
        }
        Ok(result)
    })
    .await
    .map_err(WorkspaceError::JobRecordWorker)?
}

fn open(root: PathBuf) -> Result<gix::Repository, WorkspaceError> {
    if !supported_root(&root) {
        return Err(WorkspaceError::CommitBackProjectInvalid);
    }
    let repo = gix::open::Options::isolated()
        .open(root)
        .map_err(|error| WorkspaceError::Jj(Box::new(error)))?
        .to_thread_local();
    if repo
        .config_snapshot()
        .plumbing()
        .sections_by_name("filter")
        .is_some()
    {
        return Err(WorkspaceError::CommitBackProjectInvalid);
    }
    Ok(repo)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use gix::object::tree::EntryKind;

    use super::{read_last_changes, read_tracked_files};

    fn project(root: &Path) -> (String, String) {
        let repo = gix::init(root).unwrap();
        let blob = repo.write_blob(b"fixture").unwrap().detach();
        let mut tree = repo
            .edit_tree(gix::ObjectId::empty_tree(repo.object_hash()))
            .unwrap();
        tree.upsert("src/main.rs", EntryKind::Blob, blob).unwrap();
        let tree = tree.write().unwrap().detach();
        let signature = gix::actor::SignatureRef {
            name: "Fixture".into(),
            email: "fixture@example.invalid".into(),
            time: "1700000000 +0000",
        };
        let id = repo
            .commit_as(
                signature,
                signature,
                "HEAD",
                "fixture",
                tree,
                std::iter::empty::<gix::ObjectId>(),
            )
            .unwrap()
            .detach()
            .to_string();
        (id, blob.to_string())
    }

    #[tokio::test]
    async fn history_finds_root_commit_and_respects_cap() {
        let root = tempfile::tempdir().unwrap();
        let (id, _) = project(root.path());
        let result = read_last_changes(root.path().to_path_buf(), vec!["src/main.rs".into()], 1)
            .await
            .unwrap();
        assert_eq!(result.changes[Path::new("src/main.rs")].commit_id, id);
        assert_eq!(result.changes[Path::new("src/main.rs")].timestamp, 1700000000);
        assert!(!result.truncated);
        let limited = read_last_changes(root.path().to_path_buf(), vec!["src/main.rs".into()], 0)
            .await
            .unwrap();
        assert!(limited.truncated);
    }

    #[tokio::test]
    async fn tracked_files_use_tree_blob_ids_and_cap() {
        let root = tempfile::tempdir().unwrap();
        let (_, blob) = project(root.path());
        let result = read_tracked_files(root.path().to_path_buf(), 1)
            .await
            .unwrap();
        assert_eq!(result.files[Path::new("src/main.rs")], blob);
        assert!(!result.truncated);
        let limited = read_tracked_files(root.path().to_path_buf(), 0)
            .await
            .unwrap();
        assert!(limited.truncated);
    }
}
