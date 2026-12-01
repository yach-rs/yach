use std::path::{Component, Path, PathBuf};
use std::str::from_utf8;

use gix::objs::tree::EntryKind;
use gix::open::Options;
use jj_lib::backend::CommitId;
use jj_lib::config::StackedConfig;
use jj_lib::object_id::ObjectId as _;
use jj_lib::repo_path::RepoPathBuf;
use jj_lib::revset::ResolvedRevsetExpression;
use jj_lib::settings::UserSettings;
use serde::{Deserialize, Serialize};
use tokio::runtime::Handle;

use super::instructions::{RepositoryTextError, confined, read_repository_text};
use super::types::ProjectError;
use super::workspace::supported_root;
use super::workspace::task_attribution::{annotate_file, annotation_repo, matching_lines};

/// The handed-over root used for a blame request.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum BlameSource {
    Personal,
    Project { root: PathBuf },
}

/// Consecutive displayed lines originating in one commit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct BlameRun {
    pub first_line: u32,
    pub len: u32,
    pub commit_id: String,
}

/// Reasons attribution is not available for this file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum BlameUnavailableReason {
    NotGitRepository,
    Untracked,
    Binary,
    Oversized,
}

/// Attribution or a reason it cannot be provided.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum BlameResult {
    Runs { runs: Vec<BlameRun> },
    Unavailable { reason: BlameUnavailableReason },
}

fn unavailable(reason: BlameUnavailableReason) -> BlameResult {
    BlameResult::Unavailable { reason }
}

/// Reads confined worktree attribution. Call on a Tokio blocking worker.
pub fn blame(root: &Path, path: &Path, cache: &Path) -> Result<BlameResult, ProjectError> {
    confined(root, path)?;
    if path.as_os_str().is_empty()
        || !path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
    {
        return Err(ProjectError::InvalidContextPath);
    }
    if !supported_root(root) {
        return Ok(unavailable(BlameUnavailableReason::NotGitRepository));
    }
    let repo = Options::isolated()
        .open(root)
        .map_err(|_| ProjectError::ContextUnavailable)?
        .to_thread_local();
    let head = match repo.head_commit() {
        Ok(head) => head,
        Err(_) => return Ok(unavailable(BlameUnavailableReason::Untracked)),
    };
    let tree = head.tree().map_err(|_| ProjectError::ContextUnavailable)?;
    let entry = tree
        .lookup_entry_by_path(path)
        .map_err(|_| ProjectError::ContextUnavailable)?;
    if !entry.is_some_and(|entry| matches!(entry.mode().kind(), EntryKind::Blob | EntryKind::BlobExecutable)) {
        return Ok(unavailable(BlameUnavailableReason::Untracked));
    }
    let contents = match read_repository_text(root, path) {
        Ok(contents) => contents,
        Err(RepositoryTextError::Oversized) => return Ok(unavailable(BlameUnavailableReason::Oversized)),
        Err(RepositoryTextError::Project(error)) => return Err(error),
    };
    if contents.contains(&0) || from_utf8(&contents).is_err() {
        return Ok(unavailable(BlameUnavailableReason::Binary));
    }
    let head_id = CommitId::try_from_hex(head.id.to_string()).ok_or(ProjectError::ContextUnavailable)?;
    let null_id = "0".repeat(head.id.to_string().len());
    let settings = UserSettings::from_config_and_home_dir(StackedConfig::with_defaults(), None)
        .map_err(|_| ProjectError::ContextUnavailable)?;
    let runtime = Handle::try_current().map_err(|_| ProjectError::ContextUnavailable)?;
    let origins = runtime
        .block_on(async {
            let (_directory, jj_repo, commit) = annotation_repo(&settings, cache, repo.path(), &head_id).await?;
            let domain = ResolvedRevsetExpression::commit(head_id).ancestors();
            let path = RepoPathBuf::from_relative_path(path).ok()?;
            let annotation = annotate_file(jj_repo.as_ref(), &commit, &path, &domain).await?;
            let origins: Vec<_> = annotation
                .line_origins()
                .map(|(origin, _)| origin.ok().map(|origin| origin.commit.id().hex()))
                .collect();
            let lines = matching_lines(annotation.text(), &contents);
            Some(
                lines
                    .into_iter()
                    .map(|line| line.and_then(|index| origins.get(index).cloned().flatten()))
                    .collect::<Vec<_>>(),
            )
        })
        .ok_or(ProjectError::ContextUnavailable)?;
    let mut runs: Vec<BlameRun> = Vec::new();
    for (line, origin) in origins.into_iter().enumerate() {
        let commit_id = origin.unwrap_or_else(|| null_id.clone());
        let line = line as u32;
        if let Some(last) = runs.last_mut()
            && last.commit_id == commit_id
            && last.first_line + last.len == line
        {
            last.len += 1;
        } else {
            runs.push(BlameRun {
                first_line: line,
                len: 1,
                commit_id,
            });
        }
    }
    Ok(BlameResult::Runs { runs })
}
