use std::any::Any;
use std::error::Error as StdError;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cap_std::{ambient_authority, fs::Dir};
use futures_util::StreamExt as _;
use jj_lib::backend::{BackendError, ChangeId, CommitId};
use jj_lib::config::StackedConfig;
use jj_lib::conflicts::{
    ConflictMarkerStyle, ConflictMaterializeOptions, MaterializedTreeValue, materialize_tree_value,
};
use jj_lib::default_backend_factories::{default_backend_factories, default_working_copy_factories};
use jj_lib::diff_presentation::FileContent;
use jj_lib::diff_presentation::unified::{GitDiffPart, UnifiedDiffError, git_diff_part};
use jj_lib::files::{FileMergeHunkLevel, MergeOptions};
use jj_lib::git;
use jj_lib::gitignore::GitIgnoreFile;
use jj_lib::matchers::{EverythingMatcher, NothingMatcher};
use jj_lib::merge::SameChange;
use jj_lib::object_id::ObjectId as _;
use jj_lib::ref_name::WorkspaceName;
use jj_lib::repo::{ReadonlyRepo, Repo as _};
use jj_lib::repo_path::{RepoPath, RepoPathBuf};
use jj_lib::settings::UserSettings;
use jj_lib::working_copy::SnapshotOptions;
use jj_lib::workspace::Workspace;
use jj_lib::workspace::{DefaultWorkspaceLoaderFactory, WorkingCopyFactories, WorkspaceLoaderFactory};
use tokio::runtime::Handle;

use super::preserved::patches::{self, PatchFile};
use super::{WorkspaceError, WorkspaceSource};
use crate::project::transfer::store_path;

/// Completes an already-written landing archive after a later stage failed.
pub(super) async fn recover_landing(
    execution_root: &Path,
    config_dir: &Path,
    execution_id: &str,
) -> Result<Option<JjLanding>, WorkspaceError> {
    let execution_root = execution_root.to_path_buf();
    let archive = config_dir.join("work").join(execution_id);
    tokio::task::spawn_blocking(move || -> Result<Option<JjLanding>, WorkspaceError> {
        let metadata = archive.join("landing.json");
        if !metadata.exists() {
            return Ok(None);
        }
        let landing = load_landing(&metadata)?;
        finish_archive(&archive, &execution_root)?;
        Ok(Some(landing))
    })
    .await
    .map_err(WorkspaceError::JobRecordWorker)?
}

/// Stable identity produced by the final execution snapshot.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum JjLanding {
    Jj { change_id: ChangeId, commit_id: CommitId },
    Git { commit_id: CommitId },
}

impl JjLanding {
    pub(super) fn commit_id(&self) -> &CommitId {
        match self {
            Self::Jj { commit_id, .. } | Self::Git { commit_id } => commit_id,
        }
    }
}

fn snapshot_options() -> Result<SnapshotOptions<'static>, WorkspaceError> {
    let patterns = "/workflow/\n/artifacts/\n";
    Ok(SnapshotOptions {
        base_ignores: GitIgnoreFile::empty()
            .chain(RepoPath::root(), Path::new(".yach-flow-ignore"), patterns.as_bytes())
            .map_err(jj_error)?,
        progress: None,
        start_tracking_matcher: &EverythingMatcher,
        force_tracking_matcher: &NothingMatcher,
        max_new_file_size: u64::MAX,
    })
}

/// Read the working tree without finishing a mutation or advancing the workspace operation.
pub(super) async fn live_tree(execution_root: &Path) -> Result<gix::ObjectId, WorkspaceError> {
    let settings = UserSettings::from_config_and_home_dir(StackedConfig::with_defaults(), None).map_err(jj_error)?;
    let (mut workspace, _repo) = load_workspace_for_landing(&settings, execution_root).await?;
    let mut locked = workspace
        .start_working_copy_mutation()
        .await
        .map_err(jj_error)?;
    let (tree, _) = locked
        .locked_wc()
        .snapshot(&snapshot_options()?)
        .await
        .map_err(jj_error)?;
    let id = tree
        .tree_ids()
        .as_resolved()
        .ok_or(WorkspaceError::LandingIncomplete)?;
    gix::ObjectId::from_hex(id.hex().as_bytes()).map_err(jj_error)
}

/// Snapshots one application checkpoint and returns its committed identity; `message` becomes its description.
pub(super) async fn checkpoint(
    settings: &UserSettings,
    execution_root: &Path,
    message: Option<&str>,
) -> Result<JjLanding, WorkspaceError> {
    let (mut workspace, repo) = load_workspace_for_landing(settings, execution_root).await?;
    let mut locked = workspace
        .start_working_copy_mutation()
        .await
        .map_err(jj_error)?;
    let options = snapshot_options()?;
    let (tree, _) = locked
        .locked_wc()
        .snapshot(&options)
        .await
        .map_err(jj_error)?;
    let wc_id = repo
        .view()
        .get_wc_commit_id(WorkspaceName::DEFAULT)
        .ok_or(WorkspaceError::WorkingCopyCommitMissing)?;
    let wc_commit = repo
        .store()
        .get_commit_async(wc_id)
        .await
        .map_err(jj_error)?;
    let parent_id = wc_commit
        .parent_ids()
        .first()
        .ok_or(WorkspaceError::WorkingCopyCommitMissing)?;
    let parent = repo
        .store()
        .get_commit_async(parent_id)
        .await
        .map_err(jj_error)?;
    if tree.tree_ids_and_labels() == parent.tree().tree_ids_and_labels() {
        locked
            .finish(repo.op_id().clone())
            .await
            .map_err(jj_error)?;
        return Ok(JjLanding::Jj {
            change_id: parent.change_id().clone(),
            commit_id: parent.id().clone(),
        });
    }
    let mut tx = repo.start_transaction();
    let commit = tx
        .repo_mut()
        .rewrite_commit(&wc_commit)
        .await
        .set_tree(tree.clone())
        .set_description(message.unwrap_or_default())
        .write()
        .await
        .map_err(jj_error)?;
    tx.repo_mut().rebase_descendants().await.map_err(jj_error)?;
    let working_copy = tx
        .repo_mut()
        .new_commit(vec![commit.id().clone()], tree.clone())
        .write()
        .await
        .map_err(jj_error)?;
    tx.repo_mut()
        .set_wc_commit(WorkspaceName::DEFAULT.to_owned(), working_copy.id().clone())
        .map_err(jj_error)?;
    let new_repo = tx
        .commit("checkpoint execution workspace")
        .await
        .map_err(jj_error)?;
    locked
        .finish(new_repo.op_id().clone())
        .await
        .map_err(jj_error)?;
    Ok(JjLanding::Jj {
        change_id: commit.change_id().clone(),
        commit_id: commit.id().clone(),
    })
}

pub(super) async fn archive_landing(
    execution_root: &Path,
    config_dir: &Path,
    execution_id: &str,
    identity: &JjLanding,
) -> Result<(), WorkspaceError> {
    if let Some(existing) = recover_landing(execution_root, config_dir, execution_id).await? {
        if existing != *identity {
            return Err(WorkspaceError::CommitBackIdentityMismatch);
        }
        return Ok(());
    }
    let archive = config_dir.join("work").join(execution_id);
    let metadata = archive.join("landing.json");
    let root = execution_root.to_path_buf();
    let identity = LandingIdentity::from_identity(identity);
    tokio::task::spawn_blocking(move || archive_metadata(&archive, &metadata, &root.join(".jj"), &identity))
        .await
        .map_err(WorkspaceError::JobRecordWorker)??;
    Ok(())
}

pub(super) async fn discard_workspace(execution_root: &Path) -> Result<(), WorkspaceError> {
    let path = execution_root.join(".jj");
    match tokio::fs::remove_dir_all(&path).await {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(WorkspaceError::JjIo { path, source }),
    }
}

pub(super) async fn load_workspace_for_landing(
    settings: &UserSettings,
    execution_root: &Path,
) -> Result<(Workspace, Arc<ReadonlyRepo>), WorkspaceError> {
    let loader = DefaultWorkspaceLoaderFactory
        .create(execution_root)
        .map_err(jj_error)?;
    let store_factories = default_backend_factories();
    let working_copy_factories: WorkingCopyFactories = default_working_copy_factories();
    let workspace = loader
        .load(settings, &store_factories, &working_copy_factories)
        .map_err(jj_error)?;
    let repo = workspace.load_at_head().await.map_err(jj_error)?;
    Ok((workspace, repo))
}

/// Renders exactly the supplied single-parent capture chain against its recorded base.
pub(super) async fn capture_patches(
    settings: &UserSettings,
    execution_root: &Path,
    base: &str,
    commits: &[String],
) -> Result<Vec<Vec<u8>>, WorkspaceError> {
    let (_, repo) = load_workspace_for_landing(settings, execution_root).await?;
    let mut parent = CommitId::try_from_hex(base).ok_or(WorkspaceError::RootGitCommitKeyInvalid)?;
    let options = ConflictMaterializeOptions {
        marker_style: ConflictMarkerStyle::Diff,
        marker_len: None,
        merge: MergeOptions {
            hunk_level: FileMergeHunkLevel::Line,
            same_change: SameChange::Accept,
        },
    };
    let mut patches = Vec::with_capacity(commits.len());
    for id in commits {
        let id = CommitId::try_from_hex(id).ok_or(WorkspaceError::RootGitCommitKeyInvalid)?;
        let commit = repo.store().get_commit_async(&id).await.map_err(jj_error)?;
        if commit.parent_ids() != [parent.clone()] {
            return Err(WorkspaceError::LandingIncomplete);
        }
        let previous = repo
            .store()
            .get_commit_async(&parent)
            .await
            .map_err(jj_error)?;
        let old_tree = previous.tree();
        let new_tree = commit.tree();
        let mut stream = old_tree.diff(&new_tree, &EverythingMatcher);
        let mut files = Vec::new();
        while let Some(entry) = stream.next().await {
            let values = entry.values.map_err(jj_error)?;
            let before = materialize_tree_value(repo.store(), &entry.path, values.before, old_tree.labels())
                .await
                .map_err(jj_error)?;
            let after = materialize_tree_value(repo.store(), &entry.path, values.after, new_tree.labels())
                .await
                .map_err(jj_error)?;
            let before_id = patch_blob_id(&before)?;
            let after_id = patch_blob_id(&after)?;
            files.push(PatchFile {
                path: entry.path.as_internal_file_string().to_owned(),
                before: patch_part(&entry.path, before, &options).await?,
                after: patch_part(&entry.path, after, &options).await?,
                before_id,
                after_id,
            });
        }
        let signature = commit.author();
        let offset = chrono::FixedOffset::east_opt(
            signature
                .timestamp
                .tz_offset
                .checked_mul(60)
                .ok_or(WorkspaceError::LandingIncomplete)?,
        )
        .ok_or(WorkspaceError::LandingIncomplete)?;
        let date = chrono::DateTime::from_timestamp_millis(signature.timestamp.timestamp.0)
            .ok_or(WorkspaceError::LandingIncomplete)?
            .with_timezone(&offset)
            .to_rfc2822();
        let author = [signature.name.as_str(), " <", signature.email.as_str(), ">"].concat();
        patches.push(patches::render(
            &id.hex(),
            &author,
            &date,
            commit.description(),
            &files,
        )?);
        parent = id;
    }
    Ok(patches)
}

/// Recovers a delegated task chain by walking from the transferred head to its base.
pub(super) async fn delegated_capture_chain(
    settings: &UserSettings,
    execution_root: &Path,
    base: &str,
    head: &str,
    ticket: &str,
    stage: u32,
) -> Result<Option<Vec<String>>, WorkspaceError> {
    let (_, repo) = load_workspace_for_landing(settings, execution_root).await?;
    let (Some(base), Some(mut current)) = (CommitId::try_from_hex(base), CommitId::try_from_hex(head)) else {
        return Ok(None);
    };
    match repo.store().get_commit_async(&base).await {
        Ok(_) => {}
        Err(BackendError::ObjectNotFound { .. }) => return Ok(None),
        Err(source) => return Err(jj_error(source)),
    }
    let mut seen = std::collections::HashSet::new();
    let mut chain = Vec::new();
    while current != base {
        if !seen.insert(current.clone()) {
            return Ok(None);
        }
        let commit = match repo.store().get_commit_async(&current).await {
            Ok(commit) => commit,
            Err(BackendError::ObjectNotFound { .. }) => return Ok(None),
            Err(source) => return Err(jj_error(source)),
        };
        let Some(json) = commit.description().strip_prefix("yach-task-capture-v1\n") else {
            return Ok(None);
        };
        let Ok(identity) = serde_json::from_str::<serde_json::Value>(json) else {
            return Ok(None);
        };
        if identity.get("ticket_id").and_then(|value| value.as_str()) != Some(ticket)
            || identity
                .get("stage_number")
                .and_then(|value| value.as_u64())
                != Some(u64::from(stage))
            || identity
                .get("task_id")
                .and_then(|value| value.as_str())
                .is_none_or(str::is_empty)
            || commit.parent_ids().len() != 1
        {
            return Ok(None);
        }
        chain.push(current.hex());
        current = commit.parent_ids()[0].clone();
    }
    chain.reverse();
    Ok(Some(chain))
}

fn patch_blob_id(value: &MaterializedTreeValue) -> Result<String, WorkspaceError> {
    match value {
        MaterializedTreeValue::Absent => Ok("0000000000000000000000000000000000000000".into()),
        MaterializedTreeValue::File(file) => Ok(file.id.hex()),
        MaterializedTreeValue::Symlink { id, .. } => Ok(id.hex()),
        MaterializedTreeValue::GitSubmodule(id) => Ok(id.hex()),
        MaterializedTreeValue::AccessDenied(_) => Err(WorkspaceError::Jj(Box::new(io::Error::from(
            io::ErrorKind::PermissionDenied,
        )))),
        // Unresolved conflicts cannot be rendered as ordinary Git blob patches.
        _ => Err(WorkspaceError::LandingIncomplete),
    }
}

async fn patch_part(
    path: &RepoPath,
    value: MaterializedTreeValue,
    options: &ConflictMaterializeOptions,
) -> Result<GitDiffPart, WorkspaceError> {
    if let MaterializedTreeValue::GitSubmodule(id) = value {
        let hex = id.hex();
        return Ok(GitDiffPart {
            mode: Some("160000"),
            hash: hex.clone(),
            content: FileContent {
                is_binary: false,
                contents: ["Subproject commit ", &hex, "\n"]
                    .concat()
                    .into_bytes()
                    .into(),
            },
        });
    }
    git_diff_part(path, value, options)
        .await
        .map_err(|error| match error {
            UnifiedDiffError::Backend(source) => jj_error(source),
            other => jj_error(other),
        })
}

#[derive(Clone, serde::Deserialize, serde::Serialize)]
#[serde(untagged)]
pub(super) enum LandingIdentity {
    Jj { change_id: String, commit_id: String },
    Git { commit_id: String },
}

impl LandingIdentity {
    fn from_identity(identity: &JjLanding) -> Self {
        match identity {
            JjLanding::Jj { change_id, commit_id } => Self::Jj {
                change_id: change_id.hex(),
                commit_id: commit_id.hex(),
            },
            JjLanding::Git { commit_id } => Self::Git {
                commit_id: commit_id.hex(),
            },
        }
    }
}

fn archive_metadata(
    archive: &Path,
    marker: &Path,
    jj_dir: &Path,
    identity: &LandingIdentity,
) -> Result<(), WorkspaceError> {
    std::fs::create_dir_all(archive).map_err(|source| WorkspaceError::JjIo {
        path: archive.to_path_buf(),
        source,
    })?;
    write_identity(marker, identity)?;
    finish_archive_paths(archive, jj_dir)
}

fn finish_archive(archive: &Path, execution_root: &Path) -> Result<(), WorkspaceError> {
    finish_archive_paths(archive, &execution_root.join(".jj"))
}

fn finish_archive_paths(archive: &Path, jj_dir: &Path) -> Result<(), WorkspaceError> {
    let destination = archive.join(".jj");
    if jj_dir.exists() && !destination.exists() {
        let result = match std::fs::rename(jj_dir, &destination) {
            Err(error) if error.kind() == io::ErrorKind::CrossesDevices => copy_archive_metadata(archive, jj_dir),
            result => result,
        };
        result.map_err(|source| WorkspaceError::JjIo {
            path: jj_dir.to_path_buf(),
            source,
        })?;
    }
    Ok(())
}

/// Stages the cross-device copy on the archive filesystem, leaving the source for normal release.
fn copy_archive_metadata(archive: &Path, jj_dir: &Path) -> io::Result<()> {
    let parent = jj_dir.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let parent = Dir::open_ambient_dir(parent, ambient_authority())?;
    if !parent.symlink_metadata(".jj")?.is_dir() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let source = parent.open_dir(".jj")?;
    let staging = tempfile::tempdir_in(archive)?;
    let staged = staging.path().join(".jj");
    copy_metadata_dir(&source, &staged)?;
    std::fs::rename(staged, archive.join(".jj"))
}

fn copy_metadata_dir(source: &Dir, destination: &Path) -> io::Result<()> {
    std::fs::create_dir(destination)?;
    for entry in source.entries()? {
        let entry = entry?;
        let name = entry.file_name();
        let target = destination.join(&name);
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_metadata_dir(&source.open_dir(&name)?, &target)?;
        } else if kind.is_file() {
            let mut file = source.open(&name)?;
            if !file.metadata()?.is_file() {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let mut output = std::fs::File::create(target)?;
            io::copy(&mut file, &mut output)?;
            output.sync_all()?;
        } else {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
    Ok(())
}

fn write_identity(path: &Path, identity: &LandingIdentity) -> Result<(), WorkspaceError> {
    let temporary = path.with_extension("tmp");
    let bytes = serde_json::to_vec(identity).map_err(jj_error)?;
    std::fs::write(&temporary, bytes).map_err(|source| WorkspaceError::JjIo {
        path: temporary.clone(),
        source,
    })?;
    std::fs::rename(&temporary, path).map_err(|source| WorkspaceError::JjIo {
        path: path.to_path_buf(),
        source,
    })
}

pub(super) fn load_landing(marker: &Path) -> Result<JjLanding, WorkspaceError> {
    let identity = read_landing(marker)?;
    match identity {
        LandingIdentity::Jj { change_id, commit_id } => Ok(JjLanding::Jj {
            change_id: ChangeId::try_from_hex(&change_id).ok_or_else(invalid_landing_id)?,
            commit_id: CommitId::try_from_hex(&commit_id).ok_or_else(invalid_landing_id)?,
        }),
        LandingIdentity::Git { commit_id } => Ok(JjLanding::Git {
            commit_id: CommitId::try_from_hex(&commit_id).ok_or_else(invalid_landing_id)?,
        }),
    }
}

fn read_landing(path: &Path) -> Result<LandingIdentity, WorkspaceError> {
    let bytes = std::fs::read(path).map_err(|source| WorkspaceError::JjIo {
        path: path.to_path_buf(),
        source,
    })?;
    serde_json::from_slice(&bytes).map_err(jj_error)
}

/// Attaches an execution workspace to the project's existing Git object store.
///
/// The project worktree, index and branch are untouched; call from
/// `spawn_blocking` because jj-lib's backend initialization is
/// synchronous. Async jj-lib calls are driven by the caller's Tokio runtime.
pub(crate) fn takeoff(
    settings: &UserSettings,
    project_root: &Path,
    execution_root: &Path,
    parent_id: CommitId,
    scope: &[PathBuf],
) -> Result<(), WorkspaceError> {
    let runtime = Handle::try_current().map_err(jj_error)?;
    runtime.block_on(takeoff_async(settings, project_root, execution_root, parent_id, scope))
}

/// Attaches to either the authorized working repository or the owned transfer store.
pub(super) fn takeoff_from_source(
    settings: &UserSettings,
    source: &WorkspaceSource,
    config_dir: &Path,
    execution_root: &Path,
    parent_id: CommitId,
    scope: &[PathBuf],
) -> Result<(), WorkspaceError> {
    let root = match source {
        WorkspaceSource::HandedOver(root) => root.clone(),
        WorkspaceSource::TransferStore => store_path(config_dir),
    };
    takeoff(settings, &root, execution_root, parent_id, scope)
}

async fn takeoff_async(
    settings: &UserSettings,
    project_root: &Path,
    execution_root: &Path,
    parent_id: CommitId,
    scope: &[PathBuf],
) -> Result<(), WorkspaceError> {
    let execution_root = std::fs::canonicalize(execution_root).map_err(|source| WorkspaceError::JjIo {
        path: execution_root.to_path_buf(),
        source,
    })?;
    let source_repo = gix::open(project_root).map_err(jj_error)?;
    let base_tree = source_repo
        .find_commit(gix::ObjectId::from_hex(parent_id.hex().as_bytes()).map_err(jj_error)?)
        .map_err(jj_error)?
        .tree()
        .map_err(jj_error)?;
    if base_tree.find_entry(".jj").is_some() {
        return Err(WorkspaceError::BaseTracksJjMetadata);
    }

    let (mut workspace, repo) =
        Workspace::init_external_git(settings, &execution_root, WorkspaceName::DEFAULT, source_repo.path())
            .await
            .map_err(jj_error)?;

    let mut tx = repo.start_transaction();
    {
        let backend = git::get_git_backend(tx.repo().store()).map_err(jj_error)?;
        backend
            .import_head_commits([&parent_id])
            .map_err(jj_error)?;
        let commit = tx
            .repo()
            .store()
            .get_commit_async(&parent_id)
            .await
            .map_err(jj_error)?;
        tx.repo_mut().add_head(&commit).await.map_err(jj_error)?;
    }
    let base = tx
        .repo()
        .store()
        .get_commit_async(&parent_id)
        .await
        .map_err(jj_error)?;
    let wc_commit = tx
        .repo_mut()
        .new_commit(vec![parent_id.clone()], base.tree())
        .write()
        .await
        .map_err(jj_error)?;
    tx.repo_mut()
        .set_wc_commit(WorkspaceName::DEFAULT.to_owned(), wc_commit.id().clone())
        .map_err(jj_error)?;
    let repo = tx
        .commit("initialize execution workspace")
        .await
        .map_err(jj_error)?;
    if !scope.is_empty() {
        let mut locked = workspace
            .start_working_copy_mutation()
            .await
            .map_err(jj_error)?;
        let paths = sparse_keep_paths(scope)?;
        locked
            .locked_wc()
            .set_sparse_patterns(paths)
            .await
            .map_err(jj_error)?;
        locked
            .finish(repo.op_id().clone())
            .await
            .map_err(jj_error)?;
    }
    workspace
        .check_out(repo.op_id().clone(), None, &wc_commit)
        .await
        .map_err(jj_error)?;

    Ok(())
}

/// Returns the exact sparse roots and ignore files needed by the checkout.
pub(super) fn sparse_keep_paths(scope: &[PathBuf]) -> Result<Vec<RepoPathBuf>, WorkspaceError> {
    if scope.is_empty() {
        return Ok(Vec::new());
    }
    let mut paths = scope
        .iter()
        .map(|path| RepoPathBuf::from_relative_path(path).map_err(jj_error))
        .collect::<Result<Vec<_>, _>>()?;
    let root_ignore = RepoPathBuf::from_relative_path(Path::new(".gitignore")).map_err(jj_error)?;
    if !paths.contains(&root_ignore) {
        paths.push(root_ignore);
    }
    for path in scope {
        let mut ancestor = PathBuf::new();
        let components = path.components().collect::<Vec<_>>();
        for component in components.iter().take(components.len().saturating_sub(1)) {
            ancestor.push(component);
            let ignore_path = RepoPathBuf::from_relative_path(ancestor.join(".gitignore")).map_err(jj_error)?;
            if !paths.contains(&ignore_path) {
                paths.push(ignore_path);
            }
        }
    }
    Ok(paths)
}

/// A missing object in the backing repository is permanent; every other jj failure may be retried.
fn jj_error(error: impl StdError + Send + Sync + 'static) -> WorkspaceError {
    if matches!(
        (&error as &dyn Any).downcast_ref::<BackendError>(),
        Some(BackendError::ObjectNotFound { .. })
    ) {
        return WorkspaceError::BackingObjectsMissing(Box::new(error));
    }
    WorkspaceError::Jj(Box::new(error))
}

fn invalid_landing_id() -> WorkspaceError {
    jj_error(io::Error::new(
        io::ErrorKind::InvalidData,
        "The archived jj identity is invalid",
    ))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use gix::object::tree::EntryKind;
    use jj_lib::backend::CommitId;
    use jj_lib::config::{ConfigLayer, ConfigSource, StackedConfig};
    use jj_lib::object_id::ObjectId as _;
    use jj_lib::settings::UserSettings;
    use tempfile::TempDir;

    use super::{
        JjLanding, archive_landing, checkpoint, copy_archive_metadata, finish_archive_paths, recover_landing, takeoff,
        takeoff_from_source,
    };
    use crate::project::workspace::WorkspaceSource;

    #[tokio::test]
    async fn git_archive_recovery_compares_commit_identity() {
        let temp = TempDir::new().unwrap();
        let execution = temp.path().join("execution");
        fs::create_dir(&execution).unwrap();
        let identity = JjLanding::Git {
            commit_id: CommitId::try_from_hex("2222222222222222222222222222222222222222").unwrap(),
        };
        archive_landing(&execution, temp.path(), "one", &identity)
            .await
            .unwrap();
        assert_eq!(
            recover_landing(&execution, temp.path(), "one")
                .await
                .unwrap(),
            Some(identity.clone())
        );
        archive_landing(&execution, temp.path(), "one", &identity)
            .await
            .unwrap();
        let other = JjLanding::Git {
            commit_id: CommitId::try_from_hex("3333333333333333333333333333333333333333").unwrap(),
        };
        assert!(matches!(
            archive_landing(&execution, temp.path(), "one", &other).await,
            Err(crate::project::workspace::WorkspaceError::CommitBackIdentityMismatch)
        ));
    }

    #[test]
    fn archive_copy_keeps_source_and_recovery_reuses_published_metadata() {
        let temp = TempDir::new().unwrap();
        let source = temp.path().join("execution/.jj");
        let archive = temp.path().join("archive");
        fs::create_dir_all(source.join("repo")).unwrap();
        fs::create_dir(&archive).unwrap();
        fs::write(source.join("repo/store"), b"metadata").unwrap();

        copy_archive_metadata(&archive, &source).unwrap();
        assert_eq!(fs::read(archive.join(".jj/repo/store")).unwrap(), b"metadata");
        assert_eq!(fs::read(source.join("repo/store")).unwrap(), b"metadata");

        fs::write(source.join("repo/store"), b"changed source").unwrap();
        finish_archive_paths(&archive, &source).unwrap();
        assert_eq!(fs::read(archive.join(".jj/repo/store")).unwrap(), b"metadata");
    }

    #[cfg(unix)]
    #[test]
    fn archive_copy_does_not_publish_incomplete_metadata() {
        let temp = TempDir::new().unwrap();
        let source = temp.path().join("execution/.jj");
        let archive = temp.path().join("archive");
        fs::create_dir_all(&source).unwrap();
        fs::create_dir(&archive).unwrap();
        fs::write(source.join("store"), b"metadata").unwrap();
        std::os::unix::fs::symlink("store", source.join("link")).unwrap();

        assert!(copy_archive_metadata(&archive, &source).is_err());
        assert!(!archive.join(".jj").exists());
        assert_eq!(fs::read(source.join("store")).unwrap(), b"metadata");
    }

    fn assert_landed_tree(project_root: &Path, commit_hex: &str, expected_parent: &str) {
        let repo = gix::open(project_root).unwrap();
        let id = gix::ObjectId::from_hex(commit_hex.as_bytes()).unwrap();
        let commit = repo.find_commit(id).unwrap();
        let parents = commit
            .parent_ids()
            .map(|parent| parent.to_string())
            .collect::<Vec<_>>();
        assert_eq!(parents, [expected_parent]);
        let tree = commit.tree().unwrap();
        let source = tree
            .lookup_entry_by_path("src/main.rs")
            .unwrap()
            .unwrap()
            .object()
            .unwrap();
        assert_eq!(source.data, b"agent source\n");
        assert!(
            tree.lookup_entry_by_path("target/debug/output")
                .unwrap()
                .is_none()
        );
        assert!(
            tree.lookup_entry_by_path("workflow/trigger.json")
                .unwrap()
                .is_none()
        );
        assert!(
            tree.lookup_entry_by_path("artifacts/node/result")
                .unwrap()
                .is_none()
        );
    }

    fn settings() -> UserSettings {
        let mut user = ConfigLayer::empty(ConfigSource::User);
        user.set_value("user.name", "Fixture Author").unwrap();
        user.set_value("user.email", "fixture@example.invalid")
            .unwrap();
        let mut config = StackedConfig::with_defaults();
        config.add_layer(user);
        UserSettings::from_config_and_home_dir(config, None).unwrap()
    }

    fn project(root: &Path) -> String {
        let repo = gix::init(root).unwrap();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/main.rs"), "committed source\n").unwrap();
        fs::write(root.join("README.md"), "committed readme\n").unwrap();
        fs::write(root.join(".gitignore"), "target/\n*.log\n").unwrap();
        let source = repo.write_blob(b"committed source\n").unwrap().detach();
        let readme = repo.write_blob(b"committed readme\n").unwrap().detach();
        let ignore = repo.write_blob(b"target/\n*.log\n").unwrap().detach();
        let mut tree = repo
            .edit_tree(gix::ObjectId::empty_tree(repo.object_hash()))
            .unwrap();
        tree.upsert("src/main.rs", EntryKind::Blob, source).unwrap();
        tree.upsert("README.md", EntryKind::Blob, readme).unwrap();
        tree.upsert(".gitignore", EntryKind::Blob, ignore).unwrap();
        let tree_id = tree.write().unwrap().detach();
        let signature = gix::actor::SignatureRef {
            name: "Fixture Author".into(),
            email: "fixture@example.invalid".into(),
            time: "1700000000 +0000",
        };
        let commit = repo
            .commit_as(
                signature,
                signature,
                "HEAD",
                "fixture",
                tree_id,
                std::iter::empty::<gix::ObjectId>(),
            )
            .unwrap();
        repo.index_from_tree(&tree_id)
            .unwrap()
            .write(Default::default(), Default::default())
            .unwrap();
        commit.detach().to_string()
    }

    fn collect_files(path: &Path, current: &Path, files: &mut Vec<(PathBuf, Vec<u8>)>) {
        for entry in fs::read_dir(current).unwrap() {
            let entry = entry.unwrap();
            if entry.file_name() == ".git" {
                continue;
            }
            let entry_path = entry.path();
            if entry.file_type().unwrap().is_dir() {
                collect_files(path, &entry_path, files);
            } else if entry.file_type().unwrap().is_file() {
                files.push((
                    entry_path.strip_prefix(path).unwrap().to_path_buf(),
                    fs::read(entry_path).unwrap(),
                ));
            }
        }
    }

    fn bytes(path: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut files = Vec::new();
        collect_files(path, path, &mut files);
        files.sort_by(|left, right| left.0.cmp(&right.0));
        files
    }

    #[tokio::test]
    async fn transfer_store_takeoff_uses_the_owned_bare_repository() {
        let temp = TempDir::new().unwrap();
        let store = temp.path().join("transfer/git");
        let execution = temp.path().join("execution");
        fs::create_dir_all(&store).unwrap();
        fs::create_dir_all(&execution).unwrap();
        let repo = gix::init_bare(&store).unwrap();
        let blob = repo.write_blob(b"transferred\n").unwrap().detach();
        let mut tree = repo
            .edit_tree(gix::ObjectId::empty_tree(repo.object_hash()))
            .unwrap();
        tree.upsert("source.txt", EntryKind::Blob, blob).unwrap();
        let tree = tree.write().unwrap().detach();
        let signature = gix::actor::SignatureRef {
            name: "Fixture".into(),
            email: "fixture@example.invalid".into(),
            time: "0 +0000",
        };
        let commit = repo
            .commit_as(
                signature,
                signature,
                "refs/heads/input",
                "input",
                tree,
                std::iter::empty::<gix::ObjectId>(),
            )
            .unwrap()
            .detach();
        let parent = CommitId::try_from_hex(commit.to_string()).unwrap();
        let config = temp.path().to_path_buf();
        let destination = execution.clone();
        tokio::task::spawn_blocking(move || {
            takeoff_from_source(
                &settings(),
                &WorkspaceSource::TransferStore,
                &config,
                &destination,
                parent,
                &[],
            )
        })
        .await
        .unwrap()
        .unwrap();
        assert_eq!(fs::read(execution.join("source.txt")).unwrap(), b"transferred\n");
        assert!(!execution.join(".git").exists());
    }

    #[tokio::test]
    async fn takeoff_and_checkpoint_keep_only_agent_changes() {
        let temp = TempDir::new().unwrap();
        let project_root = temp.path().join("project");
        let execution_root = temp.path().join("execution");
        let config_dir = temp.path().join("config");
        fs::create_dir_all(&project_root).unwrap();
        fs::create_dir_all(&execution_root).unwrap();
        fs::create_dir_all(&config_dir).unwrap();
        fs::create_dir_all(execution_root.join("workflow")).unwrap();
        fs::write(execution_root.join("workflow/trigger.json"), "{}").unwrap();
        fs::create_dir_all(execution_root.join("artifacts/node")).unwrap();
        fs::write(execution_root.join("artifacts/node/result"), "scratch").unwrap();
        let parent = project(&project_root);
        let project_index = fs::read(project_root.join(".git/index")).unwrap();
        let project_config = fs::read(project_root.join(".git/config")).unwrap();
        let project_before = bytes(&project_root);
        fs::write(project_root.join("README.md"), "uncommitted user edit\n").unwrap();
        fs::write(project_root.join("untracked.txt"), "untracked user file\n").unwrap();
        let project_after_edits = bytes(&project_root);
        let parent_id = CommitId::try_from_hex(&parent).unwrap();

        let checkout_root = execution_root.clone();
        let takeoff_project_root = project_root.clone();
        let user_settings = settings();
        tokio::task::spawn_blocking(move || {
            takeoff(&user_settings, &takeoff_project_root, &checkout_root, parent_id, &[])
        })
        .await
        .unwrap()
        .unwrap();

        assert_eq!(
            fs::read(execution_root.join("src/main.rs")).unwrap(),
            b"committed source\n"
        );
        assert_eq!(
            fs::read(execution_root.join("README.md")).unwrap(),
            b"committed readme\n"
        );
        assert!(!execution_root.join("untracked.txt").exists());
        assert!(execution_root.join(".jj").is_dir());
        assert!(!execution_root.join(".git").exists());
        assert!(!project_root.join(".jj").exists());
        assert_ne!(project_before, project_after_edits);
        assert_eq!(bytes(&project_root), project_after_edits);
        fs::write(execution_root.join("src/main.rs"), "agent source\n").unwrap();
        fs::create_dir_all(execution_root.join("target/debug")).unwrap();
        fs::write(execution_root.join("target/debug/output"), "scratch").unwrap();
        let preview = super::live_tree(&execution_root).await.unwrap();
        let user_settings = settings();
        let landed = checkpoint(&user_settings, &execution_root, None)
            .await
            .unwrap();
        assert_landed_tree(&project_root, &landed.commit_id().hex(), &parent);
        let repo = gix::open(&project_root).unwrap();
        let commit = repo
            .find_commit(gix::ObjectId::from_hex(landed.commit_id().hex().as_bytes()).unwrap())
            .unwrap();
        assert_eq!(preview, commit.tree_id().unwrap().detach());
        fs::write(execution_root.join("new.txt"), "live").unwrap();
        fs::remove_file(execution_root.join("README.md")).unwrap();
        let current = repo
            .find_tree(super::live_tree(&execution_root).await.unwrap())
            .unwrap();
        assert!(current.find_entry("new.txt").is_some());
        assert!(current.find_entry("README.md").is_none());
        assert_eq!(
            current.find_entry("src").unwrap().object_id(),
            commit
                .tree()
                .unwrap()
                .find_entry("src")
                .unwrap()
                .object_id()
        );
        fs::remove_file(execution_root.join("new.txt")).unwrap();
        fs::write(execution_root.join("README.md"), "committed readme\n").unwrap();
        let again = checkpoint(&user_settings, &execution_root, None)
            .await
            .unwrap();
        assert_eq!(landed, again);
        assert_eq!(bytes(&project_root), project_after_edits);
        assert_eq!(fs::read(project_root.join(".git/index")).unwrap(), project_index);
        assert_eq!(fs::read(project_root.join(".git/config")).unwrap(), project_config);
        assert_eq!(
            gix::open(&project_root)
                .unwrap()
                .head_id()
                .unwrap()
                .to_string(),
            parent
        );
    }

    #[tokio::test]
    async fn scoped_takeoff_materializes_only_requested_paths() {
        let temp = TempDir::new().unwrap();
        let project_root = temp.path().join("project");
        let execution_root = temp.path().join("execution");
        fs::create_dir_all(&project_root).unwrap();
        fs::create_dir_all(&execution_root).unwrap();
        let parent = project(&project_root);
        let user_settings = settings();
        let parent_id = CommitId::try_from_hex(&parent).unwrap();
        let config_dir = temp.path().join("config");
        fs::create_dir_all(&config_dir).unwrap();
        let takeoff_project_root = project_root.clone();
        let takeoff_execution_root = execution_root.clone();
        tokio::task::spawn_blocking(move || {
            takeoff(
                &user_settings,
                &takeoff_project_root,
                &takeoff_execution_root,
                parent_id,
                &[PathBuf::from("src")],
            )
        })
        .await
        .unwrap()
        .unwrap();
        assert_eq!(
            fs::read(execution_root.join("src/main.rs")).unwrap(),
            b"committed source\n"
        );
        assert!(!execution_root.join("README.md").exists());
        assert_eq!(
            fs::read(execution_root.join(".gitignore")).unwrap(),
            b"target/\n*.log\n"
        );
        fs::write(execution_root.join("src/main.rs"), "agent source\n").unwrap();
        fs::write(execution_root.join("src/build.log"), "scratch\n").unwrap();
        let user_settings = settings();
        let landed = checkpoint(&user_settings, &execution_root, None)
            .await
            .unwrap();
        let repo = gix::open(&project_root).unwrap();
        let id = gix::ObjectId::from_hex(landed.commit_id().hex().as_bytes()).unwrap();
        let tree = repo.find_commit(id).unwrap().tree().unwrap();
        let source = tree
            .lookup_entry_by_path("src/main.rs")
            .unwrap()
            .unwrap()
            .object()
            .unwrap();
        assert_eq!(source.data, b"agent source\n");
        assert!(
            tree.lookup_entry_by_path("src/build.log")
                .unwrap()
                .is_none()
        );
        let readme = tree
            .lookup_entry_by_path("README.md")
            .unwrap()
            .unwrap()
            .object()
            .unwrap();
        assert_eq!(readme.data, b"committed readme\n");
    }

    #[tokio::test]
    async fn unchanged_checkpoint_reuses_parent_commit() {
        let temp = TempDir::new().unwrap();
        let project_root = temp.path().join("project");
        let execution_root = temp.path().join("execution");
        fs::create_dir_all(&project_root).unwrap();
        fs::create_dir_all(&execution_root).unwrap();
        let parent = project(&project_root);
        let parent_id = CommitId::try_from_hex(&parent).unwrap();
        let user_settings = settings();
        let project_path = project_root.clone();
        let execution_path = execution_root.clone();
        tokio::task::spawn_blocking(move || takeoff(&user_settings, &project_path, &execution_path, parent_id, &[]))
            .await
            .unwrap()
            .unwrap();
        let first = checkpoint(&settings(), &execution_root, None)
            .await
            .unwrap();
        let second = checkpoint(&settings(), &execution_root, None)
            .await
            .unwrap();
        assert_eq!(first.commit_id().hex(), parent);
        assert_eq!(second, first);
    }

    #[tokio::test]
    async fn preserved_tree_reads_the_commit_not_the_dirty_checkout() {
        let temp = TempDir::new().unwrap();
        let project_root = temp.path().join("project");
        let execution_root = temp.path().join("execution");
        fs::create_dir_all(&project_root).unwrap();
        fs::create_dir_all(&execution_root).unwrap();
        let base = project(&project_root);
        let project_path = project_root.clone();
        let execution_path = execution_root.clone();
        let id = CommitId::try_from_hex(&base).unwrap();
        tokio::task::spawn_blocking(move || takeoff(&settings(), &project_path, &execution_path, id, &[]))
            .await
            .unwrap()
            .unwrap();
        fs::write(execution_root.join("src/main.rs"), "dirty\n").unwrap();
        fs::write(execution_root.join("untracked"), "untracked\n").unwrap();
        let path = execution_root.clone();
        let runtime = tokio::runtime::Handle::current();
        let files = tokio::task::spawn_blocking(move || {
            runtime.block_on(super::super::preserved::tree::committed_files(
                &settings(),
                &path,
                &base,
            ))
        })
        .await
        .unwrap()
        .unwrap();
        assert_eq!(
            files
                .iter()
                .find(|file| file.path == "src/main.rs")
                .unwrap()
                .bytes,
            b"committed source\n"
        );
        assert!(files.iter().all(|file| file.path != "untracked"));
    }

    #[tokio::test]
    async fn conflicted_commit_stages_absence_without_failing_landing() {
        use crate::project::workspace::preserved::store::{ItemKind, ItemState, PreservedStore};
        use crate::utils::migrations::apply_all_migrations;
        use futures_util::io::Cursor;
        use jj_lib::backend::{CopyId, TreeValue};
        use jj_lib::merge::Merge;
        use jj_lib::merged_tree::MergedTree;
        use jj_lib::merged_tree_builder::MergedTreeBuilder;
        use jj_lib::repo::Repo as _;
        use jj_lib::repo_path::RepoPathBuf;

        let temp = TempDir::new().unwrap();
        apply_all_migrations(temp.path()).await.unwrap();
        let project_root = temp.path().join("project");
        let execution_root = temp.path().join("execution");
        fs::create_dir_all(&project_root).unwrap();
        fs::create_dir_all(&execution_root).unwrap();
        let base = project(&project_root);
        let project_path = project_root.clone();
        let execution_path = execution_root.clone();
        let parent_id = CommitId::try_from_hex(&base).unwrap();
        let setup_id = parent_id.clone();
        tokio::task::spawn_blocking(move || takeoff(&settings(), &project_path, &execution_path, setup_id, &[]))
            .await
            .unwrap()
            .unwrap();
        let mount = execution_root.clone();
        let runtime = tokio::runtime::Handle::current();
        let commit_id = tokio::task::spawn_blocking(move || {
            runtime.block_on(async move {
                let (_, repo) = super::load_workspace_for_landing(&settings(), &mount)
                    .await
                    .unwrap();
                let parent = repo.store().get_commit_async(&parent_id).await.unwrap();
                let path = RepoPathBuf::from_relative_path(Path::new("src/main.rs")).unwrap();
                let mut trees = Vec::new();
                for content in [b"left\n".as_slice(), b"right\n".as_slice()] {
                    let id = repo
                        .store()
                        .write_file(&path, &mut Cursor::new(content))
                        .await
                        .unwrap();
                    let mut builder = MergedTreeBuilder::new(parent.tree());
                    builder.set_or_remove(
                        path.clone(),
                        Some(TreeValue::File {
                            id,
                            executable: false,
                            copy_id: CopyId::placeholder(),
                        }),
                    );
                    trees.push(builder.write_tree().await.unwrap());
                }
                let conflict = MergedTree::merge_no_resolve(Merge::from_vec(vec![
                    (trees[0].clone(), "left".into()),
                    (parent.tree(), "base".into()),
                    (trees[1].clone(), "right".into()),
                ]));
                assert!(conflict.has_conflict());
                let mut tx = repo.start_transaction();
                let commit = tx
                    .repo_mut()
                    .new_commit(vec![parent_id], conflict)
                    .write()
                    .await
                    .unwrap();
                tx.repo_mut().rebase_descendants().await.unwrap();
                tx.commit("conflict fixture").await.unwrap();
                commit.id().hex()
            })
        })
        .await
        .unwrap();
        let execution = aves::flow::FlowExecutionId(uuid::Uuid::new_v4());
        super::super::landing::stage_accepted_tree(
            temp.path(),
            &settings(),
            &execution_root,
            "ticket",
            1,
            execution,
            &commit_id,
        )
        .await
        .unwrap();
        let items = PreservedStore::new(temp.path())
            .list("ticket", None)
            .await
            .unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].kind, ItemKind::Tree);
        assert_eq!(items[0].state, ItemState::Absent("capture_unavailable".into()));
    }
}
