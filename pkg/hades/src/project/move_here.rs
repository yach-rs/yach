//! Initial checkout into a single explicitly selected empty directory.

use std::path::Path;
use std::sync::atomic::AtomicBool;

use cap_fs_ext::DirExt as _;
use cap_std::{ambient_authority, fs::Dir};
use gix::objs::Write as _;
use gix::prelude::FindExt as _;
use gix::refs::transaction::PreviousValue;
use gix_pack::data::output::count::objects::ObjectExpansion;

use super::types::ProjectError;
use super::workspace::WorkspaceError;

fn git_error(error: impl std::error::Error + Send + Sync + 'static) -> ProjectError {
    WorkspaceError::Jj(Box::new(error)).into()
}

/// Materialize only the landed commit's object closure, without invoking Git or following a remote.
pub(super) fn checkout_empty(
    store: &Path,
    destination: &Path,
    stage_ref: &str,
    base: Option<&str>,
) -> Result<(), ProjectError> {
    let metadata = std::fs::symlink_metadata(destination)?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(ProjectError::InvalidRoot);
    }
    let parent = destination
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let name = destination.file_name().ok_or(ProjectError::InvalidRoot)?;
    let parent = Dir::open_ambient_dir(parent, ambient_authority())?;
    let dir = parent.open_dir_nofollow(name)?;
    with_empty_destination(&dir, || checkout_into(store, destination, stage_ref, base))
}

/// Keep the selected directory itself and remove its contents if checkout fails.
fn with_empty_destination<T>(dir: &Dir, checkout: impl FnOnce() -> Result<T, ProjectError>) -> Result<T, ProjectError> {
    if dir.entries()?.next().transpose()?.is_some() {
        return Err(ProjectError::InvalidRoot);
    }
    match checkout() {
        Ok(value) => Ok(value),
        Err(error) => {
            if let Err(cleanup) = clear_entries(dir) {
                tracing::warn!(%cleanup, "initial checkout cleanup incomplete");
            }
            Err(error)
        }
    }
}

/// Delete only entries relative to the retained directory handle, without following links.
fn clear_entries(dir: &Dir) -> std::io::Result<()> {
    let mut first_error = None;
    for entry in dir.entries()? {
        let result = entry.and_then(|entry| {
            if entry.file_type()?.is_dir() {
                dir.remove_dir_all(entry.file_name())
            } else {
                entry.remove_file()
            }
        });
        if let Err(error) = result {
            first_error.get_or_insert(error);
        }
    }
    first_error.map_or(Ok(()), Err)
}

fn checkout_into(store: &Path, destination: &Path, stage_ref: &str, base: Option<&str>) -> Result<(), ProjectError> {
    if !store.is_dir() {
        return Err(ProjectError::NothingToCheckOut);
    }
    let source = gix::open::Options::isolated()
        .open(store)
        .map_err(git_error)?;
    let full_ref = ["refs/heads/", stage_ref].concat();
    let reference = source
        .try_find_reference(full_ref.as_str())
        .map_err(git_error)?
        .ok_or(ProjectError::NothingToCheckOut)?;
    let id = reference
        .try_id()
        .map(|value| value.detach())
        .ok_or(ProjectError::NothingToCheckOut)?;
    let commits = source
        .rev_walk([id])
        .all()
        .map_err(git_error)?
        .map(|entry| entry.map(|entry| entry.id))
        .collect::<Result<Vec<_>, _>>()
        .map_err(git_error)?;
    if let Some(base) = base {
        let base = gix::ObjectId::from_hex(base.as_bytes()).map_err(git_error)?;
        if !commits.contains(&base) {
            return Err(ProjectError::RootDivergent);
        }
    }
    let mut commits = commits.into_iter().map(Ok);
    let interrupted = AtomicBool::new(false);
    let mut odb = source.objects.clone().into_inner();
    odb.prevent_pack_unload();
    let (counts, _) = gix_pack::data::output::count::objects_unthreaded(
        &odb,
        &mut commits,
        &gix::progress::Discard,
        &interrupted,
        ObjectExpansion::TreeContents,
    )
    .map_err(git_error)?;
    let mut repo = gix::init(destination).map_err(git_error)?;
    repo.make_paths_absolute().map_err(git_error)?;
    let source_odb = gix::odb::at(source.git_dir().join("objects"), source.object_hash()).map_err(git_error)?;
    let destination_odb = gix::odb::at(repo.git_dir().join("objects"), repo.object_hash()).map_err(git_error)?;
    let mut buffer = Vec::new();
    for entry in counts {
        let data = source_odb.find(&entry.id, &mut buffer).map_err(git_error)?;
        let copied = destination_odb
            .write_buf(data.kind, data.data)
            .map_err(git_error)?;
        if copied != entry.id {
            return Err(ProjectError::TaskDataInvalid);
        }
    }
    let tree = repo
        .find_commit(id)
        .map_err(git_error)?
        .tree_id()
        .map_err(git_error)?
        .detach();
    let mut index = repo.index_from_tree(&tree).map_err(git_error)?;
    let mut options = repo
        .checkout_options(gix::worktree::stack::state::attributes::Source::IdMapping)
        .map_err(git_error)?;
    options.destination_is_initially_empty = true;
    gix::worktree::state::checkout(
        &mut index,
        destination,
        repo.objects.clone().into_arc().map_err(git_error)?,
        &gix::progress::Discard,
        &gix::progress::Discard,
        &interrupted,
        options,
    )
    .map_err(git_error)?;
    index
        .write(Default::default(), Default::default())
        .map_err(git_error)?;
    {
        let mut config = repo.config_snapshot_mut();
        config
            .set_value(&gix::config::tree::Committer::NAME, "Yach")
            .map_err(git_error)?;
        config
            .set_value(&gix::config::tree::Committer::EMAIL, "yach@localhost")
            .map_err(git_error)?;
        config.commit().map_err(git_error)?;
    }
    let head = repo
        .head_name()
        .map_err(git_error)?
        .ok_or(ProjectError::InvalidRoot)?;
    repo.reference(head, id, PreviousValue::MustNotExist, "initial checkout")
        .map_err(git_error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use cap_std::{ambient_authority, fs::Dir};
    use tempfile::tempdir;

    use super::{ProjectError, with_empty_destination};

    #[test]
    fn failed_checkout_cleans_entries_without_removing_destination() {
        let temp = tempdir().unwrap();
        let destination = temp.path().join("destination");
        std::fs::create_dir(&destination).unwrap();
        let external = temp.path().join("external");
        std::fs::create_dir(&external).unwrap();
        std::fs::write(external.join("keep"), b"safe").unwrap();
        let dir = Dir::open_ambient_dir(&destination, ambient_authority()).unwrap();
        let result = with_empty_destination(&dir, || -> Result<(), ProjectError> {
            std::fs::create_dir(destination.join("nested"))?;
            std::fs::write(destination.join("nested/file"), b"partial")?;
            std::fs::write(destination.join("partial"), b"partial")?;
            #[cfg(unix)]
            std::os::unix::fs::symlink(&external, destination.join("link"))?;
            Err(ProjectError::NothingToCheckOut)
        });
        assert!(matches!(result, Err(ProjectError::NothingToCheckOut)));
        assert!(destination.is_dir());
        assert!(std::fs::read_dir(&destination).unwrap().next().is_none());
        assert_eq!(std::fs::read(external.join("keep")).unwrap(), b"safe");
    }
}
