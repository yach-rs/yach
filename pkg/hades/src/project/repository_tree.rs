use std::fs::{canonicalize, read_dir};
use std::path::{Path, PathBuf};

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

/// Walk the handed-over root without following symlinks or entering the vault.
pub fn tree(root: &Path, vault: Option<&Path>) -> Result<(Vec<RepositoryEntry>, bool), ProjectError> {
    let root = canonicalize(root)?;
    let mut pending = vec![PathBuf::new()];
    let mut entries = Vec::new();
    while let Some(folder) = pending.pop() {
        let resolved = confined(&root, &folder)?;
        if vault.is_some_and(|vault| resolved.starts_with(vault)) {
            continue;
        }
        for item in read_dir(resolved)? {
            let item = item?;
            let name = item.file_name();
            if name == ".git" || name == ".jj" {
                continue;
            }
            let kind = item.file_type()?;
            if kind.is_symlink() || !(kind.is_file() || kind.is_dir()) {
                continue;
            }
            let path = folder.join(name);
            let resolved = confined(&root, &path)?;
            if vault.is_some_and(|vault| resolved.starts_with(vault)) {
                continue;
            }
            if entries.len() == ENTRY_LIMIT {
                return Ok((entries, true));
            }
            let path_text = path
                .to_str()
                .ok_or(ProjectError::InvalidRootEncoding)?
                .to_owned();
            let entry_kind = if kind.is_dir() {
                pending.push(path);
                RepositoryEntryKind::Directory
            } else {
                RepositoryEntryKind::File
            };
            entries.push(RepositoryEntry {
                path: path_text,
                kind: entry_kind,
            });
        }
    }
    Ok((entries, false))
}
