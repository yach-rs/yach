use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use aves::utils::database::connect_database;
use kea::{GetKnowledgeInput, dispatch_get_knowledge};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::actor::Actor;
use super::doc_inspector::references;
use super::gap_reads::{read_last_changes, read_tracked_files};
use super::instructions::confined;
use super::messages::ProjectResponse;
use super::types::ProjectError;
use super::workspace::supported_root;
use crate::utils::database::open_local_db;

const INSERT_DISMISSAL: &str = include_str!("queries/gap_dismissals.sql");
const LIST_DISMISSALS: &str = include_str!("queries/list_gap_dismissals.sql");
const DOC_LIMIT: usize = 2_000;
const FILE_LIMIT: usize = 2_000;
const HISTORY_LIMIT: usize = 5_000;

/// The last committed change to a path.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct GapChange {
    pub commit_id: String,
    pub timestamp: i64,
}

/// The evidence behind a computed gap.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum GapEvidence {
    StaleReference {
        document: PathBuf,
        reference: PathBuf,
        document_change: GapChange,
        reference_change: GapChange,
    },
    UnreferencedCode {
        path: PathBuf,
        entry_id: String,
    },
}

/// A gap and its evidence-specific dismissal identity.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ProjectGap {
    pub kind: String,
    pub target: String,
    pub fingerprint: String,
    pub evidence: GapEvidence,
}

/// Bounded evidence results. A truncated history cannot establish every last change.
#[derive(Clone, Debug, Default, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ProjectGaps {
    pub stale_references: Vec<ProjectGap>,
    pub unreferenced_code: Vec<ProjectGap>,
    pub dismissed_count: usize,
    pub files_truncated: bool,
    pub history_truncated: bool,
    pub missing_references: usize,
    pub docs_truncated: bool,
}

pub(super) struct GapDocument {
    pub path: PathBuf,
    pub references: Vec<PathBuf>,
}

pub(super) struct GapInputs {
    pub documents: Vec<GapDocument>,
    pub changes: BTreeMap<PathBuf, GapChange>,
    pub files: BTreeMap<PathBuf, String>,
    pub dismissed: BTreeSet<(String, String, String)>,
    pub excluded_roots: Vec<PathBuf>,
    pub history_truncated: bool,
    pub missing_references: usize,
    pub docs_truncated: bool,
}

fn fingerprint(parts: &[&[u8]]) -> String {
    let mut hasher = blake3::Hasher::new();
    for part in parts {
        hasher.update(&(part.len() as u64).to_le_bytes());
        hasher.update(part);
    }
    hasher.finalize().to_hex().to_string()
}

fn add_gap(result: &mut ProjectGaps, dismissed: &BTreeSet<(String, String, String)>, gap: ProjectGap, stale: bool) {
    if dismissed.contains(&(gap.kind.clone(), gap.target.clone(), gap.fingerprint.clone())) {
        result.dismissed_count += 1;
    } else if stale {
        result.stale_references.push(gap);
    } else {
        result.unreferenced_code.push(gap);
    }
}

/// Computes gaps only from the supplied committed changes and tracked entries.
pub(super) fn compute(inputs: GapInputs, file_limit: usize) -> ProjectGaps {
    let mut result = ProjectGaps {
        history_truncated: inputs.history_truncated,
        missing_references: inputs.missing_references,
        docs_truncated: inputs.docs_truncated,
        files_truncated: inputs.files.len() > file_limit,
        ..ProjectGaps::default()
    };
    let mut referenced = BTreeSet::new();
    for doc in &inputs.documents {
        for path in &doc.references {
            referenced.insert(path.clone());
            let (Some(doc_change), Some(reference_change)) = (inputs.changes.get(&doc.path), inputs.changes.get(path))
            else {
                continue;
            };
            if reference_change.timestamp <= doc_change.timestamp {
                continue;
            }
            let doc_text = doc.path.to_string_lossy();
            let reference_text = path.to_string_lossy();
            let target = fingerprint(&[doc_text.as_bytes(), reference_text.as_bytes()]);
            let gap = ProjectGap {
                kind: "stale_reference".to_owned(),
                target,
                fingerprint: fingerprint(&[
                    doc_text.as_bytes(),
                    reference_text.as_bytes(),
                    reference_change.commit_id.as_bytes(),
                    doc_change.commit_id.as_bytes(),
                ]),
                evidence: GapEvidence::StaleReference {
                    document: doc.path.clone(),
                    reference: path.clone(),
                    document_change: doc_change.clone(),
                    reference_change: reference_change.clone(),
                },
            };
            add_gap(&mut result, &inputs.dismissed, gap, true);
        }
    }
    for (path, entry_id) in inputs.files.iter().take(file_limit) {
        if inputs.docs_truncated {
            break;
        }
        if referenced.contains(path)
            || inputs
                .excluded_roots
                .iter()
                .any(|root| path.starts_with(root))
        {
            continue;
        }
        let target = path.to_string_lossy().into_owned();
        let gap = ProjectGap {
            kind: "unreferenced_code".to_owned(),
            fingerprint: fingerprint(&[target.as_bytes(), entry_id.as_bytes()]),
            target,
            evidence: GapEvidence::UnreferencedCode {
                path: path.clone(),
                entry_id: entry_id.clone(),
            },
        };
        add_gap(&mut result, &inputs.dismissed, gap, false);
    }
    result
}

/// List Markdown vault documents without following directory symlinks.
fn vault_documents(root: &std::path::Path, vault: &std::path::Path) -> Result<(Vec<PathBuf>, bool), ProjectError> {
    let relative = vault
        .strip_prefix(root)
        .map_err(|_| ProjectError::InvalidContextPath)?;
    let mut pending = vec![relative.to_path_buf()];
    let mut docs = Vec::new();
    let mut visited = 0;
    while let Some(dir) = pending.pop() {
        let dir_path = confined(root, &dir)?;
        let entries = match std::fs::read_dir(dir_path) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Err(ProjectError::ContextUnavailable),
            Err(error) => return Err(error.into()),
        };
        for entry in entries {
            visited += 1;
            if visited > DOC_LIMIT * 4 {
                return Ok((docs, true));
            }
            let entry = entry?;
            let kind = entry.file_type()?;
            let path = dir.join(entry.file_name());
            if kind.is_dir() {
                pending.push(path);
            } else if kind.is_file()
                && path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
            {
                if docs.len() == DOC_LIMIT {
                    return Ok((docs, true));
                }
                docs.push(path);
            }
        }
    }
    docs.sort();
    Ok((docs, false))
}

impl Actor {
    pub(super) async fn list_project_gaps(
        id: &str,
        root: PathBuf,
        vault: PathBuf,
        context: aves::bus::BusRpcContext,
        config_dir: PathBuf,
    ) -> Result<ProjectResponse, ProjectError> {
        let checked_root = root.clone();
        let checked_vault = vault.clone();
        tokio::task::spawn_blocking(move || -> Result<(), ProjectError> {
            if !checked_root.join(".git").exists() {
                return Err(ProjectError::GapNoRepository);
            }
            if !supported_root(&checked_root) {
                return Err(ProjectError::GapUnsupportedRepository);
            }
            let repo = gix::open::Options::isolated()
                .open(&checked_root)
                .map_err(|_| ProjectError::GapUnsupportedRepository)?
                .to_thread_local();
            if repo
                .config_snapshot()
                .plumbing()
                .sections_by_name("filter")
                .is_some()
            {
                return Err(ProjectError::GapUnsupportedRepository);
            }
            if !checked_vault.is_dir() {
                return Err(ProjectError::GapVaultMissing);
            }
            Ok(())
        })
        .await
        .map_err(|_| ProjectError::ContextUnavailable)??;
        let scan_root = root.clone();
        let scan_vault = vault.clone();
        let (paths, mut docs_truncated) = tokio::task::spawn_blocking(move || vault_documents(&scan_root, &scan_vault))
            .await
            .map_err(|_| ProjectError::ContextUnavailable)??;
        let mut documents = Vec::new();
        let mut missing_references = 0;
        for path in paths {
            let request = root
                .join(&path)
                .strip_prefix(&vault)
                .map_err(|_| ProjectError::InvalidContextPath)?
                .to_str()
                .ok_or(ProjectError::InvalidRootEncoding)?
                .to_owned();
            let record = dispatch_get_knowledge(
                &context,
                GetKnowledgeInput {
                    vault: Some(id.to_owned()),
                    request,
                },
            )
            .await
            .map_err(|_| ProjectError::ContextUnavailable)?
            .knowledge;
            let frontmatter = Value::Object(record.frontmatter);
            let reference_root = root.clone();
            let (refs, truncated, missing) =
                tokio::task::spawn_blocking(move || gap_references(&reference_root, &frontmatter))
                    .await
                    .map_err(|_| ProjectError::ContextUnavailable)??;
            docs_truncated |= truncated;
            missing_references += missing;
            documents.push(GapDocument { path, references: refs });
        }
        let paths = documents
            .iter()
            .flat_map(|doc| std::iter::once(doc.path.clone()).chain(doc.references.iter().cloned()))
            .collect();
        let history = read_last_changes(root.clone(), paths, HISTORY_LIMIT).await?;
        let tracked = read_tracked_files(root.clone(), FILE_LIMIT).await?;
        let database = open_local_db(&config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(LIST_DISMISSALS, (id,)).await?;
        let mut dismissed = BTreeSet::new();
        while let Some(row) = rows.next().await? {
            dismissed.insert((row.get(0)?, row.get(1)?, row.get(2)?));
        }
        let vault_relative = vault
            .strip_prefix(&root)
            .map_err(|_| ProjectError::InvalidContextPath)?
            .to_path_buf();
        let inputs = GapInputs {
            documents,
            changes: history.changes,
            files: tracked.files,
            dismissed,
            excluded_roots: vec![PathBuf::from("docs"), vault_relative],
            history_truncated: history.truncated,
            missing_references,
            docs_truncated,
        };
        let mut gaps = compute(inputs, FILE_LIMIT);
        gaps.files_truncated |= tracked.truncated;
        Ok(ProjectResponse::ProjectGapsListed { gaps })
    }

    pub(super) async fn dismiss_gap(
        &self,
        id: &str,
        kind: &str,
        target: &str,
        fingerprint: &str,
    ) -> Result<ProjectResponse, ProjectError> {
        self.load_project(id).await?.ok_or(ProjectError::NotFound)?;
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| ProjectError::ContextUnavailable)?
            .as_secs() as i64;
        connection
            .execute(INSERT_DISMISSAL, (id, kind, target, fingerprint, now))
            .await?;
        Ok(ProjectResponse::GapDismissed)
    }
}

pub(super) fn gap_references(
    root: &std::path::Path,
    frontmatter: &Value,
) -> Result<(Vec<PathBuf>, bool, usize), ProjectError> {
    let Some(value) = frontmatter.get("references") else {
        return Ok((Vec::new(), false, 0));
    };
    let values = value.as_array().ok_or(ProjectError::InvalidFrontmatter)?;
    let mut paths = Vec::new();
    let mut missing = 0;
    for value in values.iter().take(500) {
        if !value.is_string() {
            return Err(ProjectError::InvalidFrontmatter);
        }
        let single = serde_json::json!({"references": [value]});
        match references(root, &single) {
            Ok((found, _)) => {
                if !found[0].exists {
                    missing += 1;
                }
                paths.push(found[0].path.clone());
            }
            Err(ProjectError::InvalidContextPath) => missing += 1,
            Err(error) => return Err(error),
        }
    }
    Ok((paths, values.len() > 500, missing))
}

#[cfg(test)]
mod tests {
    use super::{GapChange, GapDocument, GapInputs, compute};
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::PathBuf;

    fn inputs() -> GapInputs {
        GapInputs {
            documents: vec![
                GapDocument {
                    path: PathBuf::from("docs/a.md"),
                    references: vec![PathBuf::from("src/a.rs")],
                },
                GapDocument {
                    path: PathBuf::from("docs/b.md"),
                    references: vec![],
                },
            ],
            changes: BTreeMap::from([
                (
                    PathBuf::from("docs/a.md"),
                    GapChange {
                        commit_id: "doc".into(),
                        timestamp: 1,
                    },
                ),
                (
                    PathBuf::from("src/a.rs"),
                    GapChange {
                        commit_id: "code".into(),
                        timestamp: 2,
                    },
                ),
            ]),
            files: BTreeMap::from([
                (PathBuf::from("src/a.rs"), "a".into()),
                (PathBuf::from("src/b.rs"), "b".into()),
                (PathBuf::from("src/c.rs"), "c".into()),
            ]),
            dismissed: BTreeSet::new(),
            excluded_roots: vec![PathBuf::from("docs")],
            history_truncated: false,
            missing_references: 0,
            docs_truncated: false,
        }
    }

    #[test]
    fn reports_evidence_and_caps_tracked_files() {
        let gaps = compute(inputs(), 2);
        assert_eq!(gaps.stale_references.len(), 1);
        assert_eq!(gaps.unreferenced_code.len(), 1);
        assert!(gaps.files_truncated);
    }

    #[test]
    fn dismissal_only_hides_matching_evidence() {
        let first = compute(inputs(), 10);
        let gap = &first.stale_references[0];
        let dismissal = (gap.kind.clone(), gap.target.clone(), gap.fingerprint.clone());
        let mut next = inputs();
        next.dismissed.insert(dismissal);
        let hidden = compute(next, 10);
        assert!(hidden.stale_references.is_empty());
        assert_eq!(hidden.dismissed_count, 1);

        let mut changed = inputs();
        changed
            .dismissed
            .insert((gap.kind.clone(), gap.target.clone(), gap.fingerprint.clone()));
        changed
            .changes
            .get_mut(&PathBuf::from("src/a.rs"))
            .unwrap()
            .commit_id = "changed".into();
        assert_eq!(compute(changed, 10).stale_references.len(), 1);
    }

    #[test]
    fn newer_document_is_not_stale() {
        let mut input = inputs();
        input
            .changes
            .get_mut(&PathBuf::from("docs/a.md"))
            .unwrap()
            .timestamp = 3;
        assert!(compute(input, 10).stale_references.is_empty());
    }
}
