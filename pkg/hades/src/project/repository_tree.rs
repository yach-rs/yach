use std::collections::VecDeque;
use std::fs::{DirEntry, Metadata, canonicalize, read_dir, symlink_metadata};
use std::io::{ErrorKind, Result as IoResult};
use std::path::{Component, MAIN_SEPARATOR, Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::instructions::confined;
use super::types::ProjectError;

const ENTRY_LIMIT: usize = 500;

/// The kind of a repository tree entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum RepositoryEntryKind {
    File,
    Directory,
}

/// A path relative to the project root.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct RepositoryEntry {
    pub path: String,
    pub kind: RepositoryEntryKind,
}

/// Walk the handed-over root breadth-first, without following symlinks or entering the vault.
pub fn tree(root: &Path, vault: Option<&Path>) -> Result<(Vec<RepositoryEntry>, bool), ProjectError> {
    let root = canonicalize(root)?;
    let mut pending = VecDeque::from([PathBuf::new()]);
    let mut entries = Vec::new();
    while let Some(folder) = pending.pop_front() {
        for entry in directory_entries(&root, &folder, vault)? {
            let entry = entry?;
            if entries.len() == ENTRY_LIMIT {
                return Ok((entries, true));
            }
            if entry.kind == RepositoryEntryKind::Directory {
                pending.push_back(PathBuf::from(entry.path.as_str()));
            }
            entries.push(entry);
        }
    }
    Ok((entries, false))
}

/// List only the immediate children of a repository directory; an empty path selects the root.
pub fn directory(root: &Path, folder: &Path, vault: Option<&Path>) -> Result<Vec<RepositoryEntry>, ProjectError> {
    let root = canonicalize(root)?;
    validate_folder(&root, folder)?;
    directory_entries(&root, folder, vault)?.collect()
}

fn validate_folder(root: &Path, folder: &Path) -> Result<(), ProjectError> {
    let mut requested = root.to_path_buf();
    for component in folder.components() {
        let Component::Normal(name) = component else {
            return Err(ProjectError::InvalidContextPath);
        };
        requested.push(name);
        if name == ".git" || name == ".jj" || !symlink_metadata(&requested)?.is_dir() {
            return Err(ProjectError::InvalidContextPath);
        }
    }
    Ok(())
}

/// Why a repository path cannot be presented.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepositoryPathUnavailable {
    NotFound,
    NotEligible,
    NotADirectory,
    Excluded,
}

fn checked_path(
    root: &Path,
    path: &Path,
    vault: Option<&Path>,
    file: bool,
    metadata: impl Fn(&Path) -> IoResult<Metadata>,
) -> Result<Result<(), RepositoryPathUnavailable>, ProjectError> {
    use RepositoryPathUnavailable::{Excluded, NotADirectory, NotEligible, NotFound};
    if !root.is_dir() {
        return Ok(Err(NotADirectory));
    }
    let mut current = root.to_path_buf();
    let mut components = path.components().peekable();
    if file && components.peek().is_none() {
        return Ok(Err(NotEligible));
    }
    while let Some(component) = components.next() {
        let Component::Normal(name) = component else {
            return Ok(Err(NotEligible));
        };
        if name == ".git" || name == ".jj" {
            return Ok(Err(Excluded));
        }
        current.push(name);
        if vault.is_some_and(|vault| current.starts_with(vault)) {
            return Ok(Err(Excluded));
        }
        let metadata = match metadata(&current) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Err(NotFound)),
            Err(error) if file => return Err(error.into()),
            Err(_) => return Ok(Err(NotEligible)),
        };
        if metadata.file_type().is_symlink() {
            return Ok(Err(NotEligible));
        }
        if components.peek().is_some() || !file {
            if !metadata.is_dir() {
                return Ok(Err(NotADirectory));
            }
        } else if !metadata.is_file() {
            return Ok(Err(NotEligible));
        }
    }
    if vault.is_some_and(|vault| current.starts_with(vault)) {
        return Ok(Err(Excluded));
    }
    Ok(Ok(()))
}

/// List at most 500 immediate entries, without collecting the entire folder.
pub fn bounded_directory(
    root: &Path,
    folder: &Path,
    vault: Option<&Path>,
) -> Result<Result<(Vec<RepositoryEntry>, bool), RepositoryPathUnavailable>, ProjectError> {
    let root = canonicalize(root)?;
    if let Err(reason) = checked_path(&root, folder, vault, false, |path| symlink_metadata(path))? {
        return Ok(Err(reason));
    }
    validate_folder(&root, folder)?;
    let mut entries = directory_entries(&root, folder, vault)?;
    let mut result = Vec::new();
    for entry in entries.by_ref().take(ENTRY_LIMIT) {
        result.push(entry?);
    }
    let truncated = entries.next().transpose()?.is_some();
    Ok(Ok((result, truncated)))
}

/// Check one regular file independently of the directory listing limit.
pub fn eligible_file(
    root: &Path,
    path: &Path,
    vault: Option<&Path>,
) -> Result<Result<(), RepositoryPathUnavailable>, ProjectError> {
    let root = canonicalize(root)?;
    checked_path(&root, path, vault, true, |path| symlink_metadata(path))
}

fn directory_entries<'a>(
    root: &'a Path,
    folder: &'a Path,
    vault: Option<&'a Path>,
) -> Result<impl Iterator<Item = Result<RepositoryEntry, ProjectError>> + 'a, ProjectError> {
    let resolved = confined(root, folder)?;
    let items = if vault.is_some_and(|vault| resolved.starts_with(vault)) {
        None
    } else {
        Some(read_dir(&resolved)?)
    };
    Ok(items.into_iter().flatten().filter_map(move |item| {
        item.map_err(ProjectError::from)
            .and_then(|item| repository_entry(folder, &resolved, vault, item))
            .transpose()
    }))
}

fn repository_entry(
    folder: &Path,
    resolved_folder: &Path,
    vault: Option<&Path>,
    item: DirEntry,
) -> Result<Option<RepositoryEntry>, ProjectError> {
    let name = item.file_name();
    if name == ".git" || name == ".jj" {
        return Ok(None);
    }
    let kind = item.file_type()?;
    if !(kind.is_file() || kind.is_dir()) {
        return Ok(None);
    }
    if vault.is_some_and(|vault| resolved_folder.join(&name).starts_with(vault)) {
        return Ok(None);
    }
    let path = folder.join(name);
    let path = path.to_str().ok_or(ProjectError::InvalidRootEncoding)?;
    let kind = if kind.is_dir() {
        RepositoryEntryKind::Directory
    } else {
        RepositoryEntryKind::File
    };
    Ok(Some(RepositoryEntry {
        path: path.replace(MAIN_SEPARATOR, "/"),
        kind,
    }))
}

#[cfg(test)]
mod tests {
    use std::io::{Error, ErrorKind};
    use std::{fs, path::Path};

    use super::{
        ProjectError, RepositoryPathUnavailable as Unavailable, bounded_directory, checked_path, directory,
        eligible_file,
    };

    #[test]
    fn file_metadata_failures_preserve_io_cause_and_missing_refusal() {
        let root = tempfile::tempdir().unwrap();
        let path = Path::new("file");
        let denied = checked_path(root.path(), path, None, true, |_| {
            Err(Error::new(ErrorKind::PermissionDenied, "private diagnostic"))
        });
        assert!(matches!(denied, Err(ProjectError::RootUnavailable(error))
            if error.kind() == ErrorKind::PermissionDenied && error.to_string() == "private diagnostic"));
        let missing = checked_path(root.path(), path, None, true, |_| Err(Error::from(ErrorKind::NotFound)));
        assert!(matches!(missing, Ok(Err(Unavailable::NotFound))));
        let listing = checked_path(root.path(), path, None, false, |_| {
            Err(Error::from(ErrorKind::PermissionDenied))
        });
        assert!(matches!(listing, Ok(Err(Unavailable::NotEligible))));
    }

    #[test]
    fn bounded_listing_and_file_eligibility_share_exclusions() {
        let root = tempfile::tempdir().unwrap();
        let vault = root.path().join("vault");
        fs::create_dir(&vault).unwrap();
        fs::write(vault.join("private"), "content").unwrap();
        for index in 0..501 {
            fs::write(root.path().join(index.to_string()), "x").unwrap();
        }
        let (entries, truncated) = bounded_directory(root.path(), Path::new(""), Some(&vault))
            .unwrap()
            .unwrap();
        assert_eq!(entries.len(), 500);
        assert!(truncated);
        assert_eq!(
            directory(root.path(), Path::new(""), Some(&vault))
                .unwrap()
                .len(),
            501
        );
        assert_eq!(
            eligible_file(root.path(), Path::new("500"), Some(&vault)).unwrap(),
            Ok(())
        );
        assert_eq!(
            eligible_file(root.path(), Path::new("vault/private"), Some(&vault)).unwrap(),
            Err(Unavailable::Excluded)
        );
        assert_eq!(
            bounded_directory(root.path(), Path::new("vault"), Some(&vault)).unwrap(),
            Err(Unavailable::Excluded)
        );
        assert_eq!(
            bounded_directory(root.path(), Path::new("missing"), None).unwrap(),
            Err(Unavailable::NotFound)
        );
        assert_eq!(
            bounded_directory(root.path(), Path::new("500"), None).unwrap(),
            Err(Unavailable::NotADirectory)
        );
        assert_eq!(
            eligible_file(root.path(), Path::new("missing"), None).unwrap(),
            Err(Unavailable::NotFound)
        );
        assert_eq!(
            eligible_file(root.path(), Path::new(".git/config"), None).unwrap(),
            Err(Unavailable::Excluded)
        );
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.path().join("500"), root.path().join("link")).unwrap();
            assert_eq!(
                eligible_file(root.path(), Path::new("link"), None).unwrap(),
                Err(Unavailable::NotEligible)
            );
        }
    }
}
