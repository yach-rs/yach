//! The user's own branch actions on the project folder: check out a local branch, start a new one from a branch's
//! tip and check it out, and delete one. Only the user reaches them (privileged); they run through gix, never a
//! git subprocess, and never push.

use std::borrow::Cow;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use aves::utils::database::connect_database;
use gix::refs::transaction::{Change, LogChange, PreviousValue, RefEdit, RefLog};
use gix::refs::{FullName, Target};

use super::actor::Actor;
use super::messages::{ProjectBroadcast, ProjectResponse};
use super::types::ProjectError;
use super::workspace::{
    ProjectDirtyCount, WorkspaceError, checked_out_branch, read_dirty_count, resolve_comparison_base, supported_root,
};
use crate::utils::database::open_local_db;

const SET_COMPARISON_BASE_SQL: &str = include_str!("queries/set_comparison_base.sql");

fn git_error(error: impl std::error::Error + Send + Sync + 'static) -> ProjectError {
    ProjectError::BranchGit(Box::new(error))
}

/// `refs/heads/<branch>`, refusing names gix would not accept.
fn branch_ref(branch: &str) -> Result<FullName, ProjectError> {
    FullName::try_from(["refs/heads/", branch].concat()).map_err(|_| ProjectError::BranchNotFound)
}

impl Actor {
    /// Checks out `branch` in the project folder, only when the folder has no uncommitted or untracked changes.
    pub(super) async fn check_out_branch(
        &self,
        project_id: String,
        branch: String,
    ) -> Result<ProjectResponse, ProjectError> {
        let project = self
            .load_project(&project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        let root = project.local_root()?.to_path_buf();
        if !matches!(
            read_dirty_count(root.clone()).await?,
            ProjectDirtyCount::Available { files: 0 }
        ) {
            return Err(ProjectError::BranchDirty);
        }
        let name = branch_ref(&branch)?;
        tokio::task::spawn_blocking(move || check_out(&root, name, &branch))
            .await
            .map_err(WorkspaceError::JobRecordWorker)??;
        self.branch_changed(project_id).await
    }

    /// Creates `branch` at `from`'s tip and checks it out, as `git checkout -b`. From the checked-out branch
    /// nothing in the folder changes, so uncommitted work comes along; from another branch the folder must be clean.
    pub(super) async fn create_branch(
        &self,
        project_id: String,
        branch: String,
        from: String,
    ) -> Result<ProjectResponse, ProjectError> {
        let project = self
            .load_project(&project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        let root = project.local_root()?.to_path_buf();
        let name =
            FullName::try_from(["refs/heads/", branch.trim()].concat()).map_err(|_| ProjectError::BranchNameInvalid)?;
        let source = branch_ref(&from)?;
        let current = checked_out_branch(root.clone()).await?;
        let in_place = current.as_deref() == Some(source.as_bstr().to_string().as_str());
        if !in_place
            && !matches!(
                read_dirty_count(root.clone()).await?,
                ProjectDirtyCount::Available { files: 0 }
            )
        {
            return Err(ProjectError::BranchDirty);
        }
        let branch = branch.trim().to_owned();
        tokio::task::spawn_blocking(move || create(&root, source, name, &branch, in_place))
            .await
            .map_err(WorkspaceError::JobRecordWorker)??;
        self.branch_changed(project_id).await
    }

    /// Deletes the local `branch`; never the checked-out branch or the project's base.
    pub(super) async fn delete_branch(
        &self,
        project_id: String,
        branch: String,
    ) -> Result<ProjectResponse, ProjectError> {
        let project = self
            .load_project(&project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        let root = project.local_root()?.to_path_buf();
        let name = branch_ref(&branch)?;
        let (base, _) = self.comparison_base(&project).await?;
        let current = checked_out_branch(root.clone()).await?;
        let full = name.as_bstr().to_string();
        if base.as_deref() == Some(full.as_str()) || current.as_deref() == Some(full.as_str()) {
            return Err(ProjectError::BranchProtected);
        }
        tokio::task::spawn_blocking(move || delete(&root, name))
            .await
            .map_err(WorkspaceError::JobRecordWorker)??;
        self.branch_changed(project_id).await
    }

    /// Saves a local comparison preference without changing Git.
    pub(super) async fn set_comparison_base(
        &self,
        project_id: String,
        branch: Option<String>,
    ) -> Result<ProjectResponse, ProjectError> {
        let project = self
            .load_project(&project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        let root = project.local_root()?;
        let branch = branch
            .as_deref()
            .map(branch_ref)
            .transpose()?
            .map(|name| name.as_bstr().to_string());
        if let Some(branch) = &branch
            && resolve_comparison_base(root.to_path_buf(), Some(branch.clone()))
                .await?
                .0
                .as_ref()
                != Some(branch)
        {
            return Err(ProjectError::BranchNotFound);
        }
        let database = open_local_db(&self.config_dir).await?;
        connect_database(&database)
            .await?
            .execute(SET_COMPARISON_BASE_SQL, (project_id.as_str(), branch.as_deref()))
            .await?;
        self.branch_changed(project_id).await
    }

    async fn branch_changed(&self, project_id: String) -> Result<ProjectResponse, ProjectError> {
        let _ = self
            .broadcasts
            .send(ProjectBroadcast::ProjectChanged { project_id })
            .await;
        Ok(ProjectResponse::BranchChanged)
    }
}

fn open(root: &Path) -> Result<gix::Repository, ProjectError> {
    if !supported_root(root) {
        return Err(ProjectError::InvalidRoot);
    }
    let mut repo = gix::open::Options::isolated()
        .open(root)
        .map_err(git_error)?;
    // The reflog needs a committer; this snapshot is in memory only and never written to .git/config.
    let mut config = repo.config_snapshot_mut();
    config
        .set_value(&gix::config::tree::Committer::NAME, "Yach")
        .map_err(git_error)?;
    config
        .set_value(&gix::config::tree::Committer::EMAIL, "yach@localhost")
        .map_err(git_error)?;
    config.commit().map_err(git_error)?;
    Ok(repo)
}

/// Writes the branch's tree over the clean working tree, removes files the branch doesn't track, writes the
/// index, then points HEAD at the branch.
pub(super) fn check_out(root: &Path, name: FullName, branch: &str) -> Result<(), ProjectError> {
    let repo = open(root)?;
    let tip = repo
        .try_find_reference(name.as_ref())
        .map_err(git_error)?
        .and_then(|reference| reference.try_id().map(|id| id.detach()))
        .ok_or(ProjectError::BranchNotFound)?;
    let tree = repo
        .find_commit(tip)
        .map_err(git_error)?
        .tree_id()
        .map_err(git_error)?
        .detach();
    let old = repo.index_or_empty().map_err(git_error)?;
    let old_paths: Vec<PathBuf> = old
        .entries()
        .iter()
        .map(|entry| gix::path::from_bstr(entry.path(&old)).map(Cow::into_owned))
        .collect::<Result<_, _>>()
        .map_err(git_error)?;
    let mut index = repo.index_from_tree(&tree).map_err(git_error)?;
    let new_paths: HashSet<PathBuf> = index
        .entries()
        .iter()
        .map(|entry| gix::path::from_bstr(entry.path(&index)).map(Cow::into_owned))
        .collect::<Result<_, _>>()
        .map_err(git_error)?;
    let mut options = repo
        .checkout_options(gix::worktree::stack::state::attributes::Source::IdMapping)
        .map_err(git_error)?;
    options.overwrite_existing = true;
    let interrupted = AtomicBool::new(false);
    gix::worktree::state::checkout(
        &mut index,
        root,
        repo.objects.clone().into_arc().map_err(git_error)?,
        &gix::progress::Discard,
        &gix::progress::Discard,
        &interrupted,
        options,
    )
    .map_err(git_error)?;
    for path in old_paths.iter().filter(|path| !new_paths.contains(*path)) {
        remove_tracked(root, path)?;
    }
    index
        .write(Default::default(), Default::default())
        .map_err(git_error)?;
    repo.edit_reference(RefEdit {
        change: Change::Update {
            log: LogChange {
                mode: RefLog::AndReference,
                force_create_reflog: false,
                message: ["checkout: moving to ", branch].concat().into(),
            },
            expected: PreviousValue::Any,
            new: Target::Symbolic(name),
        },
        name: FullName::try_from("HEAD").map_err(git_error)?,
        deref: false,
    })
    .map_err(git_error)?;
    Ok(())
}

/// Creates `name` at `source`'s tip, refusing a name already taken; then points HEAD at it, writing the new
/// branch's files only when it starts from a branch other than the checked-out one.
fn create(root: &Path, source: FullName, name: FullName, branch: &str, in_place: bool) -> Result<(), ProjectError> {
    let repo = open(root)?;
    let tip = repo
        .try_find_reference(source.as_ref())
        .map_err(git_error)?
        .and_then(|reference| reference.try_id().map(|id| id.detach()))
        .ok_or(ProjectError::BranchNotFound)?;
    if repo
        .try_find_reference(name.as_ref())
        .map_err(git_error)?
        .is_some()
    {
        return Err(ProjectError::BranchExists);
    }
    repo.edit_reference(RefEdit {
        change: Change::Update {
            log: LogChange {
                mode: RefLog::AndReference,
                force_create_reflog: false,
                message: ["branch: Created from ", &source.as_bstr().to_string()]
                    .concat()
                    .into(),
            },
            expected: PreviousValue::MustNotExist,
            new: Target::Object(tip),
        },
        name: name.clone(),
        deref: false,
    })
    .map_err(git_error)?;
    if !in_place {
        return check_out(root, name, branch);
    }
    repo.edit_reference(RefEdit {
        change: Change::Update {
            log: LogChange {
                mode: RefLog::AndReference,
                force_create_reflog: false,
                message: ["checkout: moving to ", branch].concat().into(),
            },
            expected: PreviousValue::Any,
            new: Target::Symbolic(name),
        },
        name: FullName::try_from("HEAD").map_err(git_error)?,
        deref: false,
    })
    .map_err(git_error)?;
    Ok(())
}

/// Removes a file the new branch no longer tracks, then any directories it leaves empty. Paths running through
/// a symlinked directory are left alone so a removal never reaches outside the project folder.
fn remove_tracked(root: &Path, path: &Path) -> Result<(), ProjectError> {
    let mut parent = root.to_path_buf();
    for component in path.parent().into_iter().flat_map(Path::components) {
        parent.push(component);
        if std::fs::symlink_metadata(&parent).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
            return Ok(());
        }
    }
    match std::fs::remove_file(root.join(path)) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    }
    let mut dir = path.parent();
    while let Some(relative) = dir.filter(|relative| !relative.as_os_str().is_empty()) {
        if std::fs::remove_dir(root.join(relative)).is_err() {
            break;
        }
        dir = relative.parent();
    }
    Ok(())
}

fn delete(root: &Path, name: FullName) -> Result<(), ProjectError> {
    let repo = open(root)?;
    repo.try_find_reference(name.as_ref())
        .map_err(git_error)?
        .ok_or(ProjectError::BranchNotFound)?
        .delete()
        .map_err(git_error)
}
