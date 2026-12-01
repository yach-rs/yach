use std::fs::File;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::fs;

use super::actor::Actor;
use super::types::ProjectError;
use super::vaults::resolve_root;
use crate::documents::estimate_tokens;
use crate::labels::project as labels;

/// Maximum size of a repository text file read for display or attribution.
pub const TEXT_LIMIT: u64 = 1024 * 1024;

/// A confined repository read failed or exceeded the text limit.
#[derive(Debug, Error)]
pub enum RepositoryTextError {
    /// The file exceeded the maximum size.
    #[error("{}", labels::REPOSITORY_TEXT_OVERSIZED)]
    Oversized,
    /// The path or file could not be read.
    #[error("{0}")]
    Project(#[from] ProjectError),
}

/// Read bounded bytes from a project-relative path on a blocking worker.
pub fn read_repository_text(root: &Path, path: &Path) -> Result<Vec<u8>, RepositoryTextError> {
    let target = confined(root, path).map_err(RepositoryTextError::Project)?;
    let file = File::open(target).map_err(|error| RepositoryTextError::Project(error.into()))?;
    let mut bytes = Vec::new();
    file.take(TEXT_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| RepositoryTextError::Project(error.into()))?;
    if bytes.len() as u64 > TEXT_LIMIT {
        return Err(RepositoryTextError::Oversized);
    }
    Ok(bytes)
}

/// Read a linked or phase file confined to its handed-over root.
pub async fn read_confined_file(root: &Path, path: &str) -> Result<String, ProjectError> {
    let root = fs::canonicalize(root).await?;
    let target = fs::canonicalize(root.join(path)).await?;
    if !target.starts_with(&root) {
        return Err(ProjectError::InvalidContextPath);
    }
    Ok(fs::read_to_string(target).await?)
}

/// An instruction file's role in a folder preview.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum InstructionKind {
    Agents,
    Design,
    Product,
}

/// A rule file and its estimated size, not evidence of delivery.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct InstructionEntry {
    pub path: PathBuf,
    pub kind: InstructionKind,
    pub byte_size: u64,
    pub estimated_tokens: usize,
    /// File modification time in Unix milliseconds, when available.
    #[serde(default)]
    pub modified_at: Option<i64>,
}

/// Applicable files for one selected folder.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct InstructionInventory {
    pub applicable_files: Vec<InstructionEntry>,
    pub estimated_tokens_total: usize,
    pub truncated: bool,
}

/// A bounded in-place text read.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ProjectText {
    pub text: String,
    pub truncated: bool,
}

/// Reject absolute and parent components before resolving existing symlinks.
pub(super) fn confined(root: &Path, path: &Path) -> Result<PathBuf, ProjectError> {
    if path.is_absolute()
        || path
            .components()
            .any(|part| !matches!(part, Component::Normal(_) | Component::CurDir))
    {
        return Err(ProjectError::InvalidContextPath);
    }
    std::fs::metadata(root)?;
    resolve_root(root, Some(path)).map_err(|_| ProjectError::InvalidContextPath)
}

pub(super) fn read_text(root: &Path, path: &Path) -> Result<ProjectText, ProjectError> {
    let file = std::fs::File::open(confined(root, path)?)?;
    let mut bytes = Vec::new();
    file.take(TEXT_LIMIT + 1).read_to_end(&mut bytes)?;
    let truncated = bytes.len() as u64 > TEXT_LIMIT;
    bytes.truncate(TEXT_LIMIT as usize);
    Ok(ProjectText {
        text: String::from_utf8_lossy(&bytes).into_owned(),
        truncated,
    })
}

pub(super) fn inventory(root: &Path, folder: &Path) -> Result<InstructionInventory, ProjectError> {
    let resolved = confined(root, folder)?;
    if !resolved.is_dir() {
        return Err(ProjectError::ContextUnavailable);
    }
    let mut paths = vec![(PathBuf::from("AGENTS.md"), InstructionKind::Agents)];
    let mut current = PathBuf::new();
    let mut chain_truncated = false;
    for component in folder.components() {
        if let Component::Normal(name) = component {
            if paths.len() >= 500 {
                chain_truncated = true;
                break;
            }
            current.push(name);
            paths.push((current.join("AGENTS.md"), InstructionKind::Agents));
        }
    }
    paths.push((PathBuf::from("DESIGN.md"), InstructionKind::Design));
    paths.push((PathBuf::from("PRODUCT.md"), InstructionKind::Product));
    let mut files = Vec::new();
    let mut truncated = chain_truncated;
    for (path, kind) in paths {
        let target = confined(root, &path)?;
        let metadata = match std::fs::metadata(target) {
            Ok(metadata) if metadata.is_file() => metadata,
            Ok(_) => continue,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        };
        let content = read_text(root, &path)?;
        truncated |= content.truncated;
        files.push(InstructionEntry {
            path,
            kind,
            byte_size: metadata.len(),
            estimated_tokens: estimate_tokens(&content.text),
            modified_at: metadata
                .modified()
                .ok()
                .map(|time| chrono::DateTime::<chrono::Utc>::from(time).timestamp_millis()),
        });
    }
    let estimated_tokens_total = files.iter().map(|entry| entry.estimated_tokens).sum();
    Ok(InstructionInventory {
        applicable_files: files,
        estimated_tokens_total,
        truncated,
    })
}

pub(super) fn is_instruction(path: &Path) -> bool {
    let name = path.file_name().and_then(|name| name.to_str());
    name == Some("AGENTS.md") || (path.components().count() == 1 && matches!(name, Some("DESIGN.md" | "PRODUCT.md")))
}

impl Actor {
    pub(super) async fn context_root(&self, id: &str) -> Result<PathBuf, ProjectError> {
        let project = self.load_project(id).await?.ok_or(ProjectError::NotFound)?;
        Ok(project.local_root()?.to_path_buf())
    }

    pub(super) async fn instruction_inventory(
        &self,
        id: &str,
        folder: Option<PathBuf>,
    ) -> Result<InstructionInventory, ProjectError> {
        let root = self.context_root(id).await?;
        tokio::task::spawn_blocking(move || inventory(&root, folder.as_deref().unwrap_or(Path::new(""))))
            .await
            .map_err(|_| ProjectError::ContextUnavailable)?
    }

    pub(super) async fn instruction_text(&self, id: &str, path: PathBuf) -> Result<ProjectText, ProjectError> {
        let root = self.context_root(id).await?;
        tokio::task::spawn_blocking(move || {
            if !is_instruction(&path) {
                return Err(ProjectError::InvalidContextPath);
            }
            read_text(&root, &path)
        })
        .await
        .map_err(|_| ProjectError::ContextUnavailable)?
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use super::{ProjectError, RepositoryTextError, labels};

    #[test]
    fn repository_text_errors_preserve_display_and_project_source() {
        let error = RepositoryTextError::from(ProjectError::InvalidContextPath);
        assert_eq!(error.to_string(), ProjectError::InvalidContextPath.to_string());
        assert!(
            error
                .source()
                .is_some_and(|source| source.is::<ProjectError>())
        );
        assert_eq!(
            RepositoryTextError::Oversized.to_string(),
            labels::REPOSITORY_TEXT_OVERSIZED
        );
        assert!(RepositoryTextError::Oversized.source().is_none());
    }
}
