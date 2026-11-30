//! Project-side support for returning an accepted stage to its destination branch.

use std::path::{Path, PathBuf};

use aves::flow::FlowExecutionId;
use gix::{
    ObjectId, Repository,
    refs::transaction::{PreviousValue, RefEdit},
};
use jj_lib::settings::UserSettings;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::project::messages::{
    CleanupMergeBackInput, PrepareMergeBackWorktreeInput, ProjectResponse, VerifyMergeBackResultInput,
    WriteMergeBackResultInput,
};
use crate::project::types::ProjectError;

use super::WorkspaceError;

const CONTEXT_FILE: &str = "yach-merge-back.json";
const RESULT_FILE: &str = "yach-merge-back-result.json";

#[derive(Debug, Serialize, Deserialize)]
struct MergeBackContext {
    attempt_id: String,
    phase_ref: String,
    destination_branch: String,
    destination_tip: String,
    worktree_path: PathBuf,
}

#[derive(Debug, Serialize, Deserialize)]
struct MergeBackResult {
    attempt_id: String,
    commit: String,
}

/// Writes a result only for the attempt currently recorded in the linked Git directory.
fn write_result_file(git_dir: &Path, attempt_id: &str, commit: &str) -> Result<(), WorkspaceError> {
    let context_path = git_dir.join(CONTEXT_FILE);
    let bytes = std::fs::read(&context_path).map_err(|source| WorkspaceError::WorkspaceIo {
        path: context_path,
        source,
    })?;
    let context: MergeBackContext =
        serde_json::from_slice(&bytes).map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
    if context.attempt_id != attempt_id {
        return Err(WorkspaceError::MergeBackStaleAttempt);
    }
    let result = MergeBackResult {
        attempt_id: attempt_id.to_owned(),
        commit: commit.to_owned(),
    };
    let bytes = serde_json::to_vec(&result).map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
    let path = git_dir.join(RESULT_FILE);
    std::fs::write(&path, bytes).map_err(|source| WorkspaceError::WorkspaceIo { path, source })
}

/// Construct the exact phase ref used by accepted landing, refusing unsafe identities.
fn phase_ref(ticket_id: &str, stage_number: u32) -> Option<String> {
    if ticket_id.is_empty()
        || stage_number == 0
        || ticket_id.starts_with('.')
        || ticket_id.ends_with('.')
        || ticket_id.ends_with(".lock")
        || ticket_id.contains("..")
        || !ticket_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    {
        return None;
    }
    Some(["yach/", ticket_id, "/", &stage_number.to_string()].concat())
}

/// Writes interactive result evidence for the live attempt in the owned worktree.
pub(in crate::project) fn write_result(
    project_root: &Path,
    input: WriteMergeBackResultInput,
) -> Result<ProjectResponse, ProjectError> {
    let worktree = owned_worktree(project_root, &input.managed_parent, input.worktree_id)?;
    let repo = gix::open::Options::isolated()
        .open(&worktree)
        .map_err(|error| WorkspaceError::Jj(Box::new(error)))?
        .to_thread_local();
    write_result_file(repo.git_dir(), &input.attempt_id.to_string(), &input.commit)?;
    Ok(ProjectResponse::MergeBackResultWritten)
}

/// Verifies attempt evidence and the current destination tip without changing any state.
pub(in crate::project) fn verify_result(
    project_root: &Path,
    input: VerifyMergeBackResultInput,
) -> Result<ProjectResponse, ProjectError> {
    let worktree = owned_worktree(project_root, &input.managed_parent, input.worktree_id)?;
    let linked = gix::open::Options::isolated()
        .open(&worktree)
        .map_err(|error| WorkspaceError::Jj(Box::new(error)))?
        .to_thread_local();
    let commit = verify_result_file(project_root, linked.git_dir(), &input.attempt_id.to_string())?;
    Ok(ProjectResponse::MergeBackResultVerified { commit })
}

fn verify_result_file(project_root: &Path, git_dir: &Path, attempt_id: &str) -> Result<String, WorkspaceError> {
    let result_bytes = std::fs::read(git_dir.join(RESULT_FILE)).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            WorkspaceError::MergeBackResultMissing
        } else {
            WorkspaceError::WorkspaceIo {
                path: git_dir.join(RESULT_FILE),
                source: error,
            }
        }
    })?;
    let result: MergeBackResult =
        serde_json::from_slice(&result_bytes).map_err(|_| WorkspaceError::MergeBackResultInvalid)?;
    let context_bytes = std::fs::read(git_dir.join(CONTEXT_FILE)).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            WorkspaceError::MergeBackResultMissing
        } else {
            WorkspaceError::WorkspaceIo {
                path: git_dir.join(CONTEXT_FILE),
                source: error,
            }
        }
    })?;
    let context: MergeBackContext =
        serde_json::from_slice(&context_bytes).map_err(|_| WorkspaceError::MergeBackResultInvalid)?;
    if result.attempt_id != context.attempt_id || context.attempt_id != attempt_id {
        return Err(WorkspaceError::MergeBackStaleAttempt);
    }
    let commit =
        gix::ObjectId::from_hex(result.commit.as_bytes()).map_err(|_| WorkspaceError::MergeBackResultInvalid)?;
    let repo = gix::open::Options::isolated()
        .open(project_root)
        .map_err(|error| WorkspaceError::Jj(Box::new(error)))?
        .to_thread_local();
    repo.find_commit(commit)
        .map_err(|_| WorkspaceError::MergeBackObjectMissing)?;
    let name = ["refs/heads/", context.destination_branch.as_str()].concat();
    let tip = repo
        .try_find_reference(name.as_str())
        .map_err(|error| WorkspaceError::Jj(Box::new(error)))?
        .and_then(|reference| reference.try_id().map(|id| id.detach()));
    if tip != Some(commit) {
        return Err(WorkspaceError::MergeBackDestinationMoved);
    }
    Ok(commit.to_string())
}

/// Confines a worktree to the recorded canonical managed parent and UUID child.
fn owned_worktree(project_root: &Path, managed_parent: &Path, worktree_id: Uuid) -> Result<PathBuf, ProjectError> {
    let path = managed_parent.join(worktree_id.to_string());
    Ok(super::hook::YachWorkspaceHook::managed_root(
        managed_parent,
        FlowExecutionId(worktree_id),
        &path,
        Some(project_root),
        false,
    )?)
}

/// Reuse valid unpinned evidence; discard only an incomplete owned worktree.
fn recover_unpinned(project_root: &Path, path: &Path, phase: &str) -> Result<bool, WorkspaceError> {
    let registered = super::git_link::worktree_is_registered(project_root, path)?;
    let valid = if registered {
        let linked = gix::open::Options::isolated()
            .open(path)
            .map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
        let context_path = linked.git_dir().join(CONTEXT_FILE);
        match std::fs::read(&context_path) {
            Ok(bytes) => serde_json::from_slice::<MergeBackContext>(&bytes)
                .ok()
                .is_some_and(|context| context.worktree_path == path && context.phase_ref == phase),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(source) => {
                return Err(WorkspaceError::WorkspaceIo {
                    path: context_path,
                    source,
                });
            }
        }
    } else {
        false
    };
    if !valid {
        rollback_unpinned_worktree(project_root, path)?;
    }
    Ok(valid)
}

fn check_pinned_destination(context: &MergeBackContext, override_branch: Option<&str>) -> Result<(), WorkspaceError> {
    if override_branch.is_some_and(|branch| branch != context.destination_branch) {
        return Err(WorkspaceError::MergeBackDestinationPinned);
    }
    Ok(())
}

/// Removes only the recorded phase ref, then releases the validated merge-back worktree.
pub(in crate::project) fn cleanup(
    project_root: &Path,
    input: CleanupMergeBackInput,
) -> Result<ProjectResponse, ProjectError> {
    let worktree = owned_worktree(project_root, &input.managed_parent, input.worktree_id)?;
    let branch = phase_ref(&input.ticket_id, input.stage_number).ok_or(WorkspaceError::CommitBackRefInvalid)?;
    let name = ["refs/heads/", &branch].concat();
    let expected = gix::ObjectId::from_hex(input.recorded_phase_ref_oid.as_bytes())
        .map_err(|error| ProjectError::BranchGit(Box::new(error)))?;
    let mut repo = gix::open(project_root).map_err(|error| ProjectError::BranchGit(Box::new(error)))?;
    let (phase_ref_deleted, phase_ref_moved) = delete_phase_ref(&mut repo, &name, expected)?;

    super::git_link::remove_worktree(project_root, &worktree)?;
    tokio::runtime::Handle::current().block_on(super::hook_release::remove_execution_root(&worktree))?;
    Ok(ProjectResponse::MergeBackCleanedUp {
        phase_ref_deleted,
        phase_ref_moved,
        worktree_released: true,
    })
}

/// Compare under the ref lock; never follow symbolic refs or delete a changed target.
fn delete_phase_ref(repo: &mut Repository, name: &str, expected: ObjectId) -> Result<(bool, bool), ProjectError> {
    let mut config = repo.config_snapshot_mut();
    config
        .set_value(&gix::config::tree::Committer::NAME, "Yach")
        .map_err(|error| ProjectError::BranchGit(Box::new(error)))?;
    config
        .set_value(&gix::config::tree::Committer::EMAIL, "yach@localhost")
        .map_err(|error| ProjectError::BranchGit(Box::new(error)))?;
    config
        .commit()
        .map_err(|error| ProjectError::BranchGit(Box::new(error)))?;
    let live = repo
        .try_find_reference(name)
        .map_err(|error| ProjectError::BranchGit(Box::new(error)))?;
    match live {
        None => return Ok((false, false)),
        Some(reference) if reference.try_id().is_none_or(|id| id.detach() != expected) => {
            return Ok((false, true));
        }
        Some(_) => {}
    }
    let full_name = name
        .try_into()
        .map_err(|error| ProjectError::BranchGit(Box::new(error)))?;
    let edit = RefEdit::delete(full_name, PreviousValue::MustExistAndMatch(expected.into()));
    match repo.edit_reference(edit) {
        Ok(_) => Ok((true, false)),
        Err(error) => match repo
            .try_find_reference(name)
            .map_err(|error| ProjectError::BranchGit(Box::new(error)))?
        {
            None => Ok((false, false)),
            Some(reference) if reference.try_id().is_none_or(|id| id.detach() != expected) => Ok((false, true)),
            Some(_) => Err(ProjectError::BranchGit(Box::new(error))),
        },
    }
}

/// Prepares or reuses the detached merge-back worktree, pinning its destination on first use.
pub(in crate::project) fn prepare(
    project_root: &Path,
    managed_execution_parent: &Path,
    checked_out: Option<String>,
    settings: &UserSettings,
    input: PrepareMergeBackWorktreeInput,
) -> Result<ProjectResponse, ProjectError> {
    if !super::git_reads::supported_root(project_root) {
        return Err(WorkspaceError::CommitBackProjectInvalid.into());
    }
    let parent = input
        .managed_parent
        .as_deref()
        .unwrap_or(managed_execution_parent);
    let path = owned_worktree(project_root, parent, input.worktree_id)?;
    let mut exists = match std::fs::symlink_metadata(&path) {
        Ok(_) => true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(source) => return Err(WorkspaceError::WorkspaceIo { path, source }.into()),
    };
    let repo = gix::open::Options::isolated()
        .open(project_root)
        .map_err(|error| WorkspaceError::Jj(Box::new(error)))?
        .to_thread_local();
    let phase = phase_ref(&input.ticket_id, input.stage_number).ok_or(WorkspaceError::CommitBackRefInvalid)?;
    let phase_name = ["refs/heads/", phase.as_str()].concat();
    let phase_oid = repo
        .try_find_reference(phase_name.as_str())
        .map_err(|error| WorkspaceError::Jj(Box::new(error)))?
        .and_then(|reference| reference.try_id().map(|id| id.to_string()))
        .ok_or(WorkspaceError::CommitBackRefInvalid)?;

    // Before Ticket pins ownership, an interrupted registration or checkout can be discarded.
    if exists && input.managed_parent.is_none() {
        exists = recover_unpinned(project_root, &path, &phase)?;
    }

    let (destination, tip) = if exists {
        if !super::git_link::worktree_is_registered(project_root, &path)? {
            return Err(WorkspaceError::JobRecordPathInvalid.into());
        }
        let linked = gix::open::Options::isolated()
            .open(&path)
            .map_err(|error| WorkspaceError::Jj(Box::new(error)))?
            .to_thread_local();
        let context_path = linked.git_dir().join(CONTEXT_FILE);
        let bytes = std::fs::read(&context_path).map_err(|source| WorkspaceError::WorkspaceIo {
            path: context_path,
            source,
        })?;
        let context: MergeBackContext =
            serde_json::from_slice(&bytes).map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
        if context.worktree_path != path || context.phase_ref != phase {
            return Err(WorkspaceError::JobRecordPathInvalid.into());
        }
        check_pinned_destination(&context, input.destination_override.as_deref())?;
        let tip = merge_back_branch_tip(&repo, &context.destination_branch)?
            .ok_or(WorkspaceError::MergeBackDestinationMissing)?;
        (context.destination_branch, tip)
    } else {
        if input.managed_parent.is_some() {
            return Err(WorkspaceError::JobRecordPathInvalid.into());
        }
        let selected = if let Some(branch) = input.destination_override.as_deref() {
            let tip = merge_back_branch_tip(&repo, branch)?.ok_or(WorkspaceError::MergeBackOverrideMissing)?;
            Some((branch.to_owned(), tip))
        } else if let Some(branch) = input.recorded_takeoff_branch.as_deref() {
            let branch = branch.strip_prefix("refs/heads/").unwrap_or(branch);
            merge_back_branch_tip(&repo, branch)?.map(|tip| (branch.to_owned(), tip))
        } else {
            None
        };
        let (destination, tip) = match selected {
            Some(selection) => selection,
            None => {
                let branch = checked_out
                    .as_deref()
                    .and_then(|name| name.strip_prefix("refs/heads/"))
                    .ok_or(WorkspaceError::MergeBackDestinationMissing)?;
                let tip = merge_back_branch_tip(&repo, branch)?.ok_or(WorkspaceError::MergeBackDestinationMissing)?;
                (branch.to_owned(), tip)
            }
        };
        repo.find_commit(tip)
            .map_err(|error| WorkspaceError::Jj(Box::new(error)))?;
        super::hook::YachWorkspaceHook::managed_root(
            parent,
            FlowExecutionId(input.worktree_id),
            &path,
            Some(project_root),
            true,
        )?;
        super::git_link::register_worktree(project_root, &path, &tip.to_string(), settings)?;
        (destination, tip)
    };
    let prepared = (|| -> Result<(), WorkspaceError> {
        if !exists {
            materialize_merge_back(&path, tip)?;
        }
        let linked = gix::open::Options::isolated()
            .open(&path)
            .map_err(|error| WorkspaceError::Jj(Box::new(error)))?
            .to_thread_local();
        let context = MergeBackContext {
            attempt_id: input.attempt_id.to_string(),
            phase_ref: phase,
            destination_branch: destination.clone(),
            destination_tip: tip.to_string(),
            worktree_path: path.clone(),
        };
        let bytes = serde_json::to_vec(&context).map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
        let context_path = linked.git_dir().join(CONTEXT_FILE);
        std::fs::write(&context_path, bytes).map_err(|source| WorkspaceError::WorkspaceIo {
            path: context_path,
            source,
        })?;
        Ok(())
    })();
    if let Err(error) = prepared {
        if !exists {
            rollback_unpinned_worktree(project_root, &path)?;
        }
        return Err(error.into());
    }
    Ok(ProjectResponse::MergeBackWorktreePrepared {
        worktree_path: path,
        managed_parent: parent.to_path_buf(),
        destination,
        destination_tip: tip.to_string(),
        phase_ref_oid: phase_oid,
    })
}

/// Removes an unsuccessfully prepared worktree before Ticket pins its identity.
fn rollback_unpinned_worktree(project_root: &Path, path: &Path) -> Result<(), WorkspaceError> {
    super::git_link::remove_worktree(project_root, path)?;
    match std::fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(WorkspaceError::WorkspaceIo {
            path: path.to_path_buf(),
            source,
        }),
    }
}

/// Resolves only a local branch, never a tag or a remote reference.
fn merge_back_branch_tip(repo: &Repository, branch: &str) -> Result<Option<ObjectId>, WorkspaceError> {
    let name = ["refs/heads/", branch].concat();
    if gix::refs::FullName::try_from(name.clone()).is_err() {
        return Ok(None);
    }
    Ok(repo
        .try_find_reference(name.as_str())
        .map_err(|error| WorkspaceError::Jj(Box::new(error)))?
        .and_then(|reference| reference.try_id().map(|id| id.detach())))
}

/// Materializes the detached commit in the linked worktree and writes its own index.
fn materialize_merge_back(path: &Path, tip: ObjectId) -> Result<(), WorkspaceError> {
    let repo = gix::open::Options::isolated()
        .open(path)
        .map_err(|error| WorkspaceError::GitLink(Box::new(error)))?
        .to_thread_local();
    let tree = repo
        .find_commit(tip)
        .map_err(|error| WorkspaceError::GitLink(Box::new(error)))?
        .tree_id()
        .map_err(|error| WorkspaceError::GitLink(Box::new(error)))?
        .detach();
    let mut index = repo
        .index_from_tree(&tree)
        .map_err(|error| WorkspaceError::GitLink(Box::new(error)))?;
    let options = repo
        .checkout_options(gix::worktree::stack::state::attributes::Source::IdMapping)
        .map_err(|error| WorkspaceError::GitLink(Box::new(error)))?;
    let interrupted = std::sync::atomic::AtomicBool::new(false);
    let outcome = gix::worktree::state::checkout(
        &mut index,
        path,
        repo.objects
            .clone()
            .into_arc()
            .map_err(|error| WorkspaceError::GitLink(Box::new(error)))?,
        &gix::progress::Discard,
        &gix::progress::Discard,
        &interrupted,
        options,
    )
    .map_err(|error| WorkspaceError::GitLink(Box::new(error)))?;
    if !outcome.errors.is_empty()
        || !outcome.collisions.is_empty()
        || !outcome.delayed_paths_unknown.is_empty()
        || !outcome.delayed_paths_unprocessed.is_empty()
    {
        return Err(WorkspaceError::MergeBackCheckoutIncomplete);
    }
    index
        .write(Default::default())
        .map_err(|error| WorkspaceError::GitLink(Box::new(error)))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{CONTEXT_FILE, MergeBackContext, RESULT_FILE, phase_ref, write_result_file};

    const FIXTURE_COMMIT: &str = "54d7ec4cbb4cc5e187dcb30c99ad19893d13c5b1";

    fn registered_fixture(root: &std::path::Path) -> (std::path::PathBuf, std::path::PathBuf) {
        let (project, _) = verification_fixture(root);
        let parent = root.join("managed");
        std::fs::create_dir(&parent).unwrap();
        let parent = parent.canonicalize().unwrap();
        let worktree = parent.join(uuid::Uuid::new_v4().to_string());
        register_fixture(&project, &worktree);
        (project, worktree)
    }

    fn register_fixture(project: &std::path::Path, worktree: &std::path::Path) {
        std::fs::create_dir(worktree).unwrap();
        let options = gix::open::Options::default().config_overrides([
            "committer.name=Yach",
            "committer.email=yach@localhost",
            "worktree.useRelativePaths=false",
        ]);
        let repo = gix::open_opts(project, options).unwrap();
        let commit = gix::ObjectId::from_hex(FIXTURE_COMMIT.as_bytes()).unwrap();
        repo.prepare_add_worktree(
            worktree,
            gix::worktree::add::Head::Detached(commit),
            &std::sync::atomic::AtomicBool::new(false),
        )
        .unwrap()
        .persist()
        .unwrap();
    }

    #[test]
    fn matching_override_reuses_recorded_destination_and_different_override_fails() {
        let context = MergeBackContext {
            attempt_id: "attempt".into(),
            phase_ref: "yach/ticket/1".into(),
            destination_branch: "main".into(),
            destination_tip: FIXTURE_COMMIT.into(),
            worktree_path: "worktree".into(),
        };
        assert!(super::check_pinned_destination(&context, Some("main")).is_ok());
        assert!(matches!(
            super::check_pinned_destination(&context, Some("other")),
            Err(super::WorkspaceError::MergeBackDestinationPinned)
        ));
    }

    #[test]
    fn unpinned_registered_worktree_with_valid_context_is_reused() {
        let directory = tempfile::tempdir().unwrap();
        let (project, worktree) = registered_fixture(directory.path());
        let linked = gix::open(&worktree).unwrap();
        let context = MergeBackContext {
            attempt_id: "attempt".into(),
            phase_ref: "yach/ticket/1".into(),
            destination_branch: "main".into(),
            destination_tip: FIXTURE_COMMIT.into(),
            worktree_path: worktree.clone(),
        };
        std::fs::write(
            linked.git_dir().join(CONTEXT_FILE),
            serde_json::to_vec(&context).unwrap(),
        )
        .unwrap();
        assert!(super::recover_unpinned(&project, &worktree, "yach/ticket/1").unwrap());
        assert!(worktree.exists());
        assert!(super::super::git_link::worktree_is_registered(&project, &worktree).unwrap());
    }

    #[test]
    fn unpinned_partial_registration_is_removed_and_can_be_recreated() {
        let directory = tempfile::tempdir().unwrap();
        let (project, worktree) = registered_fixture(directory.path());
        assert!(!super::recover_unpinned(&project, &worktree, "yach/ticket/1").unwrap());
        assert!(!worktree.exists());
        assert!(!super::super::git_link::worktree_is_registered(&project, &worktree).unwrap());
        register_fixture(&project, &worktree);
        assert!(super::super::git_link::worktree_is_registered(&project, &worktree).unwrap());
    }

    #[test]
    fn rollback_removes_registered_worktree_and_allows_retry() {
        let directory = tempfile::tempdir().unwrap();
        let (project, _) = verification_fixture(directory.path());
        let worktree = directory.path().join("worktree");
        std::fs::create_dir(&worktree).unwrap();
        let options = gix::open::Options::default().config_overrides([
            "committer.name=Yach",
            "committer.email=yach@localhost",
            "worktree.useRelativePaths=false",
        ]);
        let repo = gix::open_opts(&project, options).unwrap();
        let commit = gix::ObjectId::from_hex(FIXTURE_COMMIT.as_bytes()).unwrap();
        repo.prepare_add_worktree(
            &worktree,
            gix::worktree::add::Head::Detached(commit),
            &std::sync::atomic::AtomicBool::new(false),
        )
        .unwrap()
        .persist()
        .unwrap();
        assert!(super::super::git_link::worktree_is_registered(&project, &worktree).unwrap());
        super::rollback_unpinned_worktree(&project, &worktree).unwrap();
        assert!(!worktree.exists());
        assert!(!super::super::git_link::worktree_is_registered(&project, &worktree).unwrap());
        std::fs::create_dir(&worktree).unwrap();
    }

    fn verification_fixture(root: &std::path::Path) -> (std::path::PathBuf, std::path::PathBuf) {
        let project = root.join("project");
        let repo = gix::init(&project).unwrap();
        // A zlib-compressed Git commit object with an empty tree and a fixed author and timestamp.
        let object = [
            120, 156, 133, 140, 65, 10, 194, 48, 16, 69, 93, 231, 20, 179, 23, 100, 140, 211, 33, 1, 17, 15, 225, 5,
            146, 244, 7, 11, 134, 72, 156, 66, 143, 111, 241, 2, 190, 197, 91, 61, 94, 233, 173, 45, 70, 231, 139, 30,
            108, 0, 36, 57, 248, 105, 46, 42, 190, 100, 69, 142, 137, 149, 49, 73, 174, 97, 214, 232, 67, 168, 25, 144,
            200, 226, 210, 106, 207, 62, 232, 129, 143, 209, 213, 118, 223, 177, 165, 246, 126, 225, 84, 122, 187, 17,
            211, 145, 119, 92, 249, 253, 13, 255, 75, 87, 151, 205, 214, 1, 247, 5, 44, 197, 46, 0,
        ];
        let object_dir = repo.git_dir().join("objects/54");
        std::fs::create_dir_all(&object_dir).unwrap();
        std::fs::write(object_dir.join(&FIXTURE_COMMIT[2..]), object).unwrap();
        let evidence = root.join("evidence");
        std::fs::create_dir(&evidence).unwrap();
        let context = MergeBackContext {
            attempt_id: "current".into(),
            phase_ref: "yach/ticket/1".into(),
            destination_branch: "main".into(),
            destination_tip: FIXTURE_COMMIT.into(),
            worktree_path: evidence.clone(),
        };
        std::fs::write(evidence.join(CONTEXT_FILE), serde_json::to_vec(&context).unwrap()).unwrap();
        write_result_file(&evidence, "current", FIXTURE_COMMIT).unwrap();
        (project, evidence)
    }

    #[test]
    fn verification_accepts_existing_commit_at_destination_tip() {
        let directory = tempfile::tempdir().unwrap();
        let (project, evidence) = verification_fixture(directory.path());
        let branch = project.join(".git/refs/heads/main");
        std::fs::write(&branch, [FIXTURE_COMMIT, "\n"].concat()).unwrap();
        assert_eq!(
            super::verify_result_file(&project, &evidence, "current").unwrap(),
            FIXTURE_COMMIT
        );
        assert!(evidence.join(CONTEXT_FILE).exists());
        assert!(evidence.join(RESULT_FILE).exists());
        assert!(branch.exists());
    }

    #[test]
    fn verification_refuses_moved_destination_without_removing_evidence() {
        let directory = tempfile::tempdir().unwrap();
        let (project, evidence) = verification_fixture(directory.path());
        let branch = project.join(".git/refs/heads/main");
        let moved = b"1111111111111111111111111111111111111111\n";
        std::fs::write(&branch, moved).unwrap();
        let result = std::fs::read(evidence.join(RESULT_FILE)).unwrap();
        let context = std::fs::read(evidence.join(CONTEXT_FILE)).unwrap();
        assert!(matches!(
            super::verify_result_file(&project, &evidence, "current"),
            Err(super::WorkspaceError::MergeBackDestinationMoved)
        ));
        assert_eq!(std::fs::read(&branch).unwrap(), moved);
        assert_eq!(std::fs::read(evidence.join(RESULT_FILE)).unwrap(), result);
        assert_eq!(std::fs::read(evidence.join(CONTEXT_FILE)).unwrap(), context);
    }

    #[test]
    fn owned_worktree_refuses_project_overlap_and_noncanonical_parent() {
        let directory = tempfile::tempdir().unwrap();
        let project = directory.path().join("project");
        let parent = directory.path().join("managed");
        std::fs::create_dir(&project).unwrap();
        std::fs::create_dir(&parent).unwrap();
        let project = project.canonicalize().unwrap();
        let parent = parent.canonicalize().unwrap();
        let id = uuid::Uuid::new_v4();
        assert_eq!(
            super::owned_worktree(&project, &parent, id).unwrap(),
            parent.join(id.to_string())
        );
        assert!(super::owned_worktree(&project, &project, id).is_err());
        assert!(super::owned_worktree(&project, &parent.join(".."), id).is_err());
    }

    #[test]
    fn verification_rejects_missing_invalid_stale_and_missing_object_without_removing_evidence() {
        let directory = tempfile::tempdir().unwrap();
        let project = directory.path().join("project");
        gix::init(&project).unwrap();
        let evidence = directory.path().join("evidence");
        std::fs::create_dir(&evidence).unwrap();
        let verify = || super::verify_result_file(&project, &evidence, "current");
        assert!(matches!(verify(), Err(super::WorkspaceError::MergeBackResultMissing)));
        let result_path = evidence.join(RESULT_FILE);
        std::fs::write(&result_path, b"not json").unwrap();
        assert!(matches!(verify(), Err(super::WorkspaceError::MergeBackResultInvalid)));
        let result = super::MergeBackResult {
            attempt_id: "old".into(),
            commit: "1111111111111111111111111111111111111111".into(),
        };
        std::fs::write(&result_path, serde_json::to_vec(&result).unwrap()).unwrap();
        assert!(matches!(verify(), Err(super::WorkspaceError::MergeBackResultMissing)));
        let context = MergeBackContext {
            attempt_id: "current".into(),
            phase_ref: "yach/ticket/1".into(),
            destination_branch: "main".into(),
            destination_tip: result.commit.clone(),
            worktree_path: evidence.clone(),
        };
        let context_path = evidence.join(CONTEXT_FILE);
        std::fs::write(&context_path, serde_json::to_vec(&context).unwrap()).unwrap();
        assert!(matches!(verify(), Err(super::WorkspaceError::MergeBackStaleAttempt)));
        let current = super::MergeBackResult {
            attempt_id: "current".into(),
            ..result
        };
        let result_bytes = serde_json::to_vec(&current).unwrap();
        std::fs::write(&result_path, &result_bytes).unwrap();
        let context_bytes = std::fs::read(&context_path).unwrap();
        assert!(matches!(verify(), Err(super::WorkspaceError::MergeBackObjectMissing)));
        assert_eq!(std::fs::read(&result_path).unwrap(), result_bytes);
        assert_eq!(std::fs::read(&context_path).unwrap(), context_bytes);
    }

    #[test]
    fn phase_ref_cleanup_preserves_moved_refs_and_is_repeatable() {
        let directory = tempfile::tempdir().unwrap();
        let mut repo = gix::init(directory.path()).unwrap();
        let expected = gix::ObjectId::from_hex(b"1111111111111111111111111111111111111111").unwrap();
        let moved = gix::ObjectId::from_hex(b"2222222222222222222222222222222222222222").unwrap();
        let phase = repo.git_dir().join("refs/heads/yach/ticket/1");
        std::fs::create_dir_all(phase.parent().unwrap()).unwrap();
        std::fs::write(&phase, [moved.to_string(), "\n".into()].concat()).unwrap();
        let other = repo.git_dir().join("refs/heads/main");
        std::fs::write(&other, [expected.to_string(), "\n".into()].concat()).unwrap();

        assert_eq!(
            super::delete_phase_ref(&mut repo, "refs/heads/yach/ticket/1", expected).unwrap(),
            (false, true)
        );
        assert!(phase.exists());
        std::fs::write(&phase, [expected.to_string(), "\n".into()].concat()).unwrap();
        assert_eq!(
            super::delete_phase_ref(&mut repo, "refs/heads/yach/ticket/1", expected).unwrap(),
            (true, false)
        );
        assert_eq!(
            super::delete_phase_ref(&mut repo, "refs/heads/yach/ticket/1", expected).unwrap(),
            (false, false)
        );
        assert!(other.exists());
    }

    #[test]
    fn cleanup_releases_missing_registration_and_can_be_retried() {
        use crate::project::messages::{CleanupMergeBackInput, ProjectResponse};

        let directory = tempfile::tempdir().unwrap();
        let project = directory.path().join("project");
        let parent = directory.path().join("managed");
        std::fs::create_dir_all(&parent).unwrap();
        gix::init(&project).unwrap();
        let project = project.canonicalize().unwrap();
        let parent = parent.canonicalize().unwrap();
        let worktree_id = uuid::Uuid::new_v4();
        let worktree = parent.join(worktree_id.to_string());
        std::fs::create_dir(&worktree).unwrap();
        std::fs::write(worktree.join("leftover"), b"data").unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _guard = runtime.enter();
        let input = || CleanupMergeBackInput {
            project_id: "project".into(),
            ticket_id: "ticket".into(),
            stage_number: 1,
            worktree_id,
            managed_parent: parent.clone(),
            recorded_phase_ref_oid: "1111111111111111111111111111111111111111".into(),
            returned_commit: "1111111111111111111111111111111111111111".into(),
        };
        for _ in 0..2 {
            assert!(matches!(
                super::cleanup(&project, input()).unwrap(),
                ProjectResponse::MergeBackCleanedUp {
                    phase_ref_deleted: false,
                    phase_ref_moved: false,
                    worktree_released: true,
                }
            ));
            assert!(!worktree.exists());
        }
    }

    #[test]
    fn phase_ref_matches_landing_namespace() {
        assert_eq!(phase_ref("ticket-1", 3).as_deref(), Some("yach/ticket-1/3"));
        assert_eq!(phase_ref("ticket_1.v2", 1).as_deref(), Some("yach/ticket_1.v2/1"));
        assert_eq!(
            phase_ref("4c2a463e-5f26-4f08-9249-83f9eb2b5f31", 12).as_deref(),
            Some("yach/4c2a463e-5f26-4f08-9249-83f9eb2b5f31/12")
        );
    }

    #[test]
    fn phase_ref_rejects_unowned_or_invalid_names() {
        for ticket in [
            "",
            "other/branch",
            ".hidden",
            "name.lock",
            "a..b",
            "name.",
            "name\\other",
            "../other",
        ] {
            assert_eq!(phase_ref(ticket, 1), None);
        }
        assert_eq!(phase_ref("ticket-1", 0), None);
    }

    #[test]
    fn stale_attempt_does_not_replace_result() {
        let directory = tempfile::tempdir().unwrap();
        let context = MergeBackContext {
            attempt_id: "current".into(),
            phase_ref: "yach/ticket/1".into(),
            destination_branch: "main".into(),
            destination_tip: "abc".into(),
            worktree_path: directory.path().to_path_buf(),
        };
        std::fs::write(
            directory.path().join(CONTEXT_FILE),
            serde_json::to_vec(&context).unwrap(),
        )
        .unwrap();
        write_result_file(directory.path(), "current", "abc").unwrap();
        let before = std::fs::read(directory.path().join(RESULT_FILE)).unwrap();
        assert!(matches!(
            write_result_file(directory.path(), "stale", "def"),
            Err(super::WorkspaceError::MergeBackStaleAttempt)
        ));
        assert_eq!(std::fs::read(directory.path().join(RESULT_FILE)).unwrap(), before);
    }
}
