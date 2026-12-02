use std::collections::VecDeque;
use std::fs::{DirEntry, canonicalize, read_dir, symlink_metadata};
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
    let mut requested = root.clone();
    for component in folder.components() {
        let Component::Normal(name) = component else {
            return Err(ProjectError::InvalidContextPath);
        };
        requested.push(name);
        if name == ".git" || name == ".jj" || !symlink_metadata(&requested)?.is_dir() {
            return Err(ProjectError::InvalidContextPath);
        }
    }
    let entries = directory_entries(&root, folder, vault)?;
    entries.collect()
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
