use std::error::Error as StdError;
use std::fs::OpenOptions;
use std::io::ErrorKind;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use gix::ObjectId;
use gix::index::entry::Flags;
use gix::open::Options as GitOpenOptions;
use gix::progress::Discard;
use gix::refs::transaction::{PreviousValue, RefEdit};
use gix::worktree::add::Head;
use gix::worktree::remove::Error as RemoveWorktreeError;
use gix::worktree::remove::Force;
use jj_lib::repo_path::RepoPathBuf;
use jj_lib::settings::UserSettings;

use super::WorkspaceError;
use super::commit_back::validate_commit_back_ref;

/// Validate the generated ticket/stage branch before it can be overwritten.
fn phase_ref_name(branch: &str) -> Result<String, WorkspaceError> {
    validate_commit_back_ref(branch)?;
    Ok(["refs/heads/", branch].concat())
}

/// Opens the source repository with the user's committer for ref reflogs.
fn open_for_phase_ref(root: &Path, settings: &UserSettings) -> Result<gix::Repository, WorkspaceError> {
    let options = GitOpenOptions::default().config_overrides([
        ["committer.name=", settings.user_name()].concat(),
        ["committer.email=", settings.user_email()].concat(),
    ]);
    gix::open_opts(root, options).map_err(git_link_error)
}

/// Create or replace only the generated phase ref at the pinned parent, returning its previous target.
pub(super) fn create_phase_ref(
    root: &Path,
    branch: &str,
    parent: &str,
    settings: &UserSettings,
) -> Result<Option<ObjectId>, WorkspaceError> {
    let name = phase_ref_name(branch)?;
    let repo = open_for_phase_ref(root, settings)?;
    let id = ObjectId::from_hex(parent.as_bytes()).map_err(git_link_error)?;
    repo.find_commit(id).map_err(git_link_error)?;
    let main = repo.main_repo().map_err(git_link_error)?;
    if main
        .head_name()
        .map_err(git_link_error)?
        .is_some_and(|head| head.as_bstr() == name.as_str())
    {
        return Err(WorkspaceError::CommitBackIdentityMismatch);
    }
    for worktree in repo.worktrees().map_err(git_link_error)? {
        let head_path = worktree.git_dir().join("HEAD");
        let head = std::fs::read(&head_path).map_err(|source| WorkspaceError::WorkspaceIo {
            path: head_path,
            source,
        })?;
        if head
            .strip_prefix(b"ref: ")
            .is_some_and(|value| value.strip_suffix(b"\n").unwrap_or(value) == name.as_bytes())
        {
            return Err(WorkspaceError::CommitBackIdentityMismatch);
        }
    }
    let previous = repo
        .try_find_reference(name.as_str())
        .map_err(git_link_error)?
        .and_then(|reference| reference.try_id().map(|id| id.detach()));
    repo.reference(name.as_str(), id, PreviousValue::Any, "initialize phase branch")
        .map_err(git_link_error)?;
    Ok(previous)
}

/// Undo `create_phase_ref` after a failed takeoff, only while the ref still holds the takeoff's parent.
pub(super) fn restore_phase_ref(
    root: &Path,
    branch: &str,
    parent: &str,
    previous: Option<ObjectId>,
    settings: &UserSettings,
) -> Result<(), WorkspaceError> {
    let name = phase_ref_name(branch)?;
    let repo = open_for_phase_ref(root, settings)?;
    let created = ObjectId::from_hex(parent.as_bytes()).map_err(git_link_error)?;
    let expected = PreviousValue::MustExistAndMatch(created.into());
    match previous {
        Some(previous) if previous == created => {}
        Some(previous) => {
            repo.reference(
                name.as_str(),
                previous,
                expected,
                "restore phase branch after failed takeoff",
            )
            .map_err(git_link_error)?;
        }
        None => {
            let full_name = name.as_str().try_into().map_err(git_link_error)?;
            repo.edit_reference(RefEdit::delete(full_name, expected))
                .map_err(git_link_error)?;
        }
    }
    Ok(())
}

/// The commit a generated phase branch currently names, read without touching its worktree.
pub(super) fn phase_branch_tip(repo: &gix::Repository, branch: &str) -> Option<ObjectId> {
    let name = phase_ref_name(branch).ok()?;
    let id = repo
        .try_find_reference(name.as_str())
        .ok()??
        .try_id()?
        .detach();
    repo.find_commit(id).is_ok().then_some(id)
}

/// Verify the retained workspace still points at its recorded, resolvable branch.
pub(super) fn verify_phase_worktree(root: &Path, destination: &Path, branch: &str) -> Result<(), WorkspaceError> {
    let name = phase_ref_name(branch)?;
    let repo = gix::open(root).map_err(git_link_error)?;
    let reference = repo
        .try_find_reference(name.as_str())
        .map_err(git_link_error)?
        .ok_or(WorkspaceError::CommitBackIdentityMismatch)?;
    let id = reference
        .try_id()
        .ok_or(WorkspaceError::CommitBackIdentityMismatch)?
        .detach();
    repo.find_commit(id).map_err(git_link_error)?;
    if !worktree_is_registered(root, destination)? {
        return Err(WorkspaceError::CommitBackIdentityMismatch);
    }
    let worktree = gix::open(destination).map_err(git_link_error)?;
    let head = std::fs::read(worktree.git_dir().join("HEAD")).map_err(git_link_error)?;
    if head != ["ref: ", name.as_str(), "\n"].concat().as_bytes()
        || worktree.head_id().map_err(git_link_error)?.detach() != id
    {
        return Err(WorkspaceError::CommitBackIdentityMismatch);
    }
    Ok(())
}

/// Registers an empty execution directory without checking out files or creating an index.
pub(super) fn register_worktree(
    source_repo_root: &Path,
    execution_root: &Path,
    parent_commit_hex: &str,
    settings: &UserSettings,
) -> Result<(), WorkspaceError> {
    let overrides = [
        ["committer.name=", settings.user_name()].concat(),
        ["committer.email=", settings.user_email()].concat(),
        "worktree.useRelativePaths=false".to_owned(),
    ];
    let options = GitOpenOptions::default().config_overrides(overrides);
    let repo = gix::open_opts(source_repo_root, options).map_err(git_link_error)?;
    let parent = ObjectId::from_hex(parent_commit_hex.as_bytes()).map_err(git_link_error)?;
    repo.prepare_add_worktree(execution_root, Head::Detached(parent), &AtomicBool::new(false))
        .map_err(git_link_error)?
        .persist()
        .map_err(git_link_error)?;
    Ok(())
}

/// Registers a merge location attached to an existing destination branch.
pub(super) fn register_branch_worktree(
    source_repo_root: &Path,
    execution_root: &Path,
    branch: &str,
) -> Result<(), WorkspaceError> {
    let options = GitOpenOptions::isolated().config_overrides([
        "committer.name=Yach",
        "committer.email=yach@localhost",
        "worktree.useRelativePaths=false",
    ]);
    let repo = gix::open_opts(source_repo_root, options).map_err(git_link_error)?;
    let name = gix::refs::FullName::try_from(["refs/heads/", branch].concat()).map_err(git_link_error)?;
    repo.prepare_add_worktree(execution_root, Head::Attached(name), &AtomicBool::new(false))
        .map_err(git_link_error)?
        .persist()
        .map_err(git_link_error)?;
    Ok(())
}

/// Creates the stat-less starting index once, preserving any existing index.
pub(super) fn initialize_worktree_index(
    execution_root: &Path,
    parent_commit_hex: &str,
    keep_paths: &[RepoPathBuf],
) -> Result<(), WorkspaceError> {
    let repo = gix::open(execution_root).map_err(git_link_error)?;
    let index_path = repo.git_dir().join("index");
    if index_path.try_exists().map_err(git_link_error)? {
        return Ok(());
    }
    let parent = ObjectId::from_hex(parent_commit_hex.as_bytes()).map_err(git_link_error)?;
    let empty_tree = ObjectId::empty_tree(repo.object_hash());
    let tree = if parent == empty_tree {
        empty_tree
    } else {
        repo.find_commit(parent)
            .map_err(git_link_error)?
            .tree_id()
            .map_err(git_link_error)?
            .detach()
    };
    let mut index = repo.index_from_tree(&tree).map_err(git_link_error)?;
    if !keep_paths.is_empty() {
        for (entry, path) in index.entries_mut_with_paths() {
            let path: &[u8] = path.as_ref();
            let kept = keep_paths.iter().any(|keep| {
                let root = keep.as_internal_file_string().as_bytes();
                root.is_empty()
                    || path == root
                    || path
                        .strip_prefix(root)
                        .is_some_and(|suffix| suffix.first() == Some(&b'/'))
            });
            if !kept {
                entry.flags.insert(Flags::EXTENDED | Flags::SKIP_WORKTREE);
            }
        }
    }
    let _ = index.remove_tree();
    let mut file = match OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&index_path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::AlreadyExists => return Ok(()),
        Err(error) => return Err(git_link_error(error)),
    };
    index
        .write_to(&mut file, Default::default())
        .map_err(git_link_error)?;
    Ok(())
}

/// Checks whether the source repository still records this execution directory.
pub(super) fn worktree_is_registered(source_repo_root: &Path, execution_root: &Path) -> Result<bool, WorkspaceError> {
    let repo = gix::open(source_repo_root).map_err(git_link_error)?;
    for worktree in repo.worktrees().map_err(git_link_error)? {
        if worktree.base().map_err(git_link_error)? == execution_root {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Removes a linked worktree; this is not atomic and may fail after partial deletion.
pub(super) fn remove_worktree(source_repo_root: &Path, execution_root: &Path) -> Result<(), WorkspaceError> {
    let repo = match gix::open(source_repo_root) {
        Ok(repo) => repo,
        Err(error) if error.is_not_found() => {
            for path in [source_repo_root.join(".git"), source_repo_root.join("HEAD")] {
                match std::fs::symlink_metadata(path) {
                    Err(error) if error.kind() == ErrorKind::NotFound => {}
                    _ => return Err(git_link_error(error)),
                }
            }
            return Ok(());
        }
        Err(error) => return Err(git_link_error(error)),
    };
    match repo.remove_worktree(execution_root, Force::DiscardChanges, Discard) {
        Ok(()) => Ok(()),
        Err(error)
            if error
                .downcast_any_ref::<RemoveWorktreeError>()
                .is_some_and(|error| matches!(error, RemoveWorktreeError::NotFound { .. })) =>
        {
            Ok(())
        }
        Err(error) => Err(git_link_error(error)),
    }
}

/// Preserves a Git operation's underlying error.
fn git_link_error(error: impl StdError + Send + Sync + 'static) -> WorkspaceError {
    WorkspaceError::GitLink(Box::new(error))
}
