use kea::{GetKnowledgeInput, dispatch_get_knowledge};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};

use super::actor::Actor;
use super::instructions::{confined, is_instruction};
use super::types::ProjectError;

/// The selected vault, independent of search mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum ProjectVaultSelection {
    Personal,
    Project,
}

impl ProjectVaultSelection {
    pub(super) fn id(self, project: &str) -> Option<String> {
        match self {
            Self::Personal => None,
            Self::Project => Some(project.to_owned()),
        }
    }
}
/// Whether a document is a rule file or pullable knowledge.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum DocClassification {
    Inserted,
    Pullable,
}
/// A referenced project-relative path and whether it currently exists.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct DocReference {
    pub path: PathBuf,
    pub exists: bool,
}
/// Inspector facts; no usage information is inferred.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct DocInspection {
    pub classification: DocClassification,
    pub references: Vec<DocReference>,
    pub references_truncated: bool,
    pub staleness_target: PathBuf,
}

/// Resolve a document's declared references inside the project root.
pub(super) fn references(root: &Path, frontmatter: &Value) -> Result<(Vec<DocReference>, bool), ProjectError> {
    let mut references = Vec::new();
    let mut truncated = false;
    if let Some(value) = frontmatter.get("references") {
        let paths = value.as_array().ok_or(ProjectError::InvalidFrontmatter)?;
        truncated = paths.len() > 500;
        for value in paths.iter().take(500) {
            let relative = PathBuf::from(value.as_str().ok_or(ProjectError::InvalidFrontmatter)?);
            let resolved = confined(root, &relative)?;
            references.push(DocReference {
                path: relative,
                exists: resolved.exists(),
            });
        }
    }
    Ok((references, truncated))
}

pub(super) fn inspect(
    root: &Path,
    path: PathBuf,
    vault: ProjectVaultSelection,
    frontmatter: &Value,
) -> Result<DocInspection, ProjectError> {
    confined(root, &path)?;
    let classification = if matches!(vault, ProjectVaultSelection::Project) && is_instruction(&path) {
        DocClassification::Inserted
    } else {
        DocClassification::Pullable
    };
    let (references, references_truncated) = references(root, frontmatter)?;
    Ok(DocInspection {
        classification,
        references,
        references_truncated,
        staleness_target: path,
    })
}

impl Actor {
    pub(super) async fn inspect_doc(
        &self,
        id: &str,
        vault: ProjectVaultSelection,
        path: PathBuf,
    ) -> Result<DocInspection, ProjectError> {
        let root = self.context_root(id).await?;
        let vault_root = match vault {
            ProjectVaultSelection::Project => Some(self.vault_root(id).await?),
            ProjectVaultSelection::Personal => None,
        };
        let root_for_path = root.clone();
        let path_for_request = path.clone();
        let request_path = tokio::task::spawn_blocking(move || -> Result<PathBuf, ProjectError> {
            let resolved = confined(&root_for_path, &path_for_request)?;
            match vault_root {
                Some(vault_root) => Ok(resolved
                    .strip_prefix(vault_root)
                    .map_err(|_| ProjectError::InvalidContextPath)?
                    .to_path_buf()),
                None => Ok(path_for_request),
            }
        })
        .await
        .map_err(|_| ProjectError::ContextUnavailable)??;
        let request = request_path
            .to_str()
            .ok_or(ProjectError::InvalidRootEncoding)?;
        let record = dispatch_get_knowledge(
            &self.context,
            GetKnowledgeInput {
                vault: vault.id(id),
                request: request.to_owned(),
            },
        )
        .await
        .map_err(|_| ProjectError::ContextUnavailable)?
        .knowledge;
        let frontmatter = Value::Object(record.frontmatter);
        tokio::task::spawn_blocking(move || inspect(&root, path, vault, &frontmatter))
            .await
            .map_err(|_| ProjectError::ContextUnavailable)?
    }
}
