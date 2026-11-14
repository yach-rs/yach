use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use aves::flow::FlowExecutionId;
use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt, OpenOptionsSyncExt};
use cap_std::{ambient_authority, fs::Dir};

use super::WorkspaceError;
use super::roots::{CacheLandingStatus, ExecutionCache};
use crate::project::caches::{CacheMapping, CacheMode, authorized_source, validate_destination};
use crate::project::types::ProjectError;

/// Restore only a still-selected mapping from its recorded execution's completed archive.
pub(super) fn restore_recorded_cache(
    root: &Path,
    config: &Path,
    execution_id: FlowExecutionId,
    mut cache: ExecutionCache,
) -> Result<ExecutionCache, WorkspaceError> {
    cache.landing_status = None;
    if !cache.applied {
        cache.landing_status = Some(CacheLandingStatus::SourceGone);
        return Ok(cache);
    }
    if cache.mapping.mode == CacheMode::Link {
        return Ok(materialize_caches(root, vec![cache.mapping])?.remove(0));
    }
    let source = authorized_source(&cache.mapping).map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
    let Some(source) = source else {
        cache.applied = false;
        cache.landing_status = Some(CacheLandingStatus::SourceGone);
        return Ok(cache);
    };
    open_authorized_cache(&source).map_err(|source_error| WorkspaceError::WorkspaceIo {
        path: source,
        source: source_error,
    })?;
    let archive = config.join("work").join(execution_id.to_string());
    if matches!(std::fs::symlink_metadata(&archive), Err(error) if error.kind() == ErrorKind::NotFound) {
        return Ok(materialize_caches(root, vec![cache.mapping])?.remove(0));
    }
    let manifest = std::fs::read(archive.join("caches.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Vec<ExecutionCache>>(&bytes).ok());
    let id = &cache.mapping.id;
    let safe_id = !id.is_empty()
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
    let complete = safe_id
        && std::fs::read(archive.join("caches").join([".", id, ".complete"].concat()))
            .is_ok_and(|bytes| bytes == b"complete");
    let recorded = manifest
        .as_ref()
        .and_then(|entries| entries.iter().find(|entry| entry.mapping == cache.mapping));
    if !complete || !recorded.is_some_and(|entry| entry.applied) {
        cache.applied = false;
        cache.landing_status = Some(CacheLandingStatus::Failed);
        return Ok(cache);
    }
    let archive_path = archive.join("caches").join(id);
    let copy = (|| -> std::io::Result<()> {
        let source = open_authorized_cache(&archive_path)?;
        let root_dir = open_authorized_cache(root)?;
        let destination = Path::new(&cache.mapping.destination);
        validate_destination(&root_dir, destination).map_err(std::io::Error::other)?;
        let parent = cache_parent(&root_dir, destination.parent().unwrap_or(Path::new("")), true)?;
        let name = destination.file_name().ok_or(ErrorKind::InvalidInput)?;
        parent.create_dir(name)?;
        let target = parent.open_dir_nofollow(name)?;
        copy_cache(&source, &target)
    })();
    copy.map_err(|source| WorkspaceError::WorkspaceIo {
        path: root.join(&cache.mapping.destination),
        source,
    })?;
    Ok(cache)
}

pub(super) fn materialize_caches(
    root: &Path,
    mappings: Vec<CacheMapping>,
) -> Result<Vec<ExecutionCache>, WorkspaceError> {
    let dir = Dir::open_ambient_dir(root, ambient_authority()).map_err(|source| WorkspaceError::WorkspaceIo {
        path: root.to_path_buf(),
        source,
    })?;
    let mut outcomes = Vec::new();
    for mapping in mappings {
        let source = authorized_source(&mapping).map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
        let Some(source) = source else {
            outcomes.push(ExecutionCache {
                mapping,
                applied: false,
                landing_status: None,
            });
            continue;
        };
        let destination = Path::new(&mapping.destination);
        validate_destination(&dir, destination).map_err(|error| WorkspaceError::RootRecord(Box::new(error)))?;
        let parent = destination.parent().unwrap_or(Path::new(""));
        if !parent.as_os_str().is_empty() {
            dir.create_dir_all(parent)
                .map_err(|source| WorkspaceError::WorkspaceIo {
                    path: root.join(parent),
                    source,
                })?;
        }
        let parent_dir = if parent.as_os_str().is_empty() {
            dir.try_clone()
        } else {
            dir.open_dir(parent)
        }
        .map_err(|source| WorkspaceError::WorkspaceIo {
            path: root.join(parent),
            source,
        })?;
        let name = destination
            .file_name()
            .ok_or_else(|| WorkspaceError::RootRecord(Box::new(ProjectError::InvalidCacheDestination)))?;
        if mapping.mode == CacheMode::Copy {
            let source_dir = open_authorized_cache(&source).map_err(|source_error| WorkspaceError::WorkspaceIo {
                path: source.clone(),
                source: source_error,
            })?;
            parent_dir
                .create_dir(name)
                .map_err(|source| WorkspaceError::WorkspaceIo {
                    path: root.join(destination),
                    source,
                })?;
            let target = parent_dir
                .open_dir_nofollow(name)
                .map_err(|source| WorkspaceError::WorkspaceIo {
                    path: root.join(destination),
                    source,
                })?;
            copy_cache(&source_dir, &target).map_err(|source| WorkspaceError::WorkspaceIo {
                path: root.join(destination),
                source,
            })?;
            outcomes.push(ExecutionCache {
                mapping,
                applied: true,
                landing_status: None,
            });
            continue;
        }
        #[cfg(not(windows))]
        parent_dir
            .symlink_contents(&source, name)
            .map_err(|source| WorkspaceError::WorkspaceIo {
                path: root.join(destination),
                source,
            })?;
        #[cfg(windows)]
        return Err(WorkspaceError::WorkspaceIo {
            path: root.join(destination),
            source: std::io::Error::from(ErrorKind::Unsupported),
        });
        #[cfg(not(windows))]
        outcomes.push(ExecutionCache {
            mapping,
            applied: true,
            landing_status: None,
        });
    }
    Ok(outcomes)
}

/// Acquires each canonical path component without following replacement symlinks.
pub(super) fn open_authorized_cache(path: &Path) -> std::io::Result<Dir> {
    let root = path
        .ancestors()
        .last()
        .filter(|root| root.is_absolute())
        .ok_or(ErrorKind::InvalidInput)?;
    let mut dir = Dir::open_ambient_dir(root, ambient_authority())?;
    let relative = path
        .strip_prefix(root)
        .map_err(|_| ErrorKind::InvalidInput)?;
    for component in relative.components() {
        let std::path::Component::Normal(name) = component else {
            return Err(ErrorKind::InvalidInput.into());
        };
        dir = dir.open_dir_nofollow(name)?;
    }
    Ok(dir)
}

/// Archive applied copies without publishing them back to their source.
pub(super) fn archive_caches(root: &Path, archive: &Path, mut caches: Vec<ExecutionCache>) -> Vec<ExecutionCache> {
    for cache in &mut caches {
        if cache.applied && cache.mapping.mode == CacheMode::Copy {
            cache.landing_status = Some(match archive_cache(root, archive, cache) {
                Ok(()) => CacheLandingStatus::Archived,
                Err(error) => {
                    tracing::warn!(cache_id = %cache.mapping.id, %error, "cache archive failed");
                    CacheLandingStatus::Failed
                }
            });
        }
    }
    // The job record also carries these outcomes; this manifest keeps them beside the archive.
    if let Err(error) = save_outcomes(archive, &caches) {
        tracing::warn!(%error, "cache archive manifest failed");
        for cache in &mut caches {
            if cache.landing_status == Some(CacheLandingStatus::Archived) {
                cache.landing_status = Some(CacheLandingStatus::Failed);
            }
        }
    }
    caches
}

pub(super) fn archive_cache(root: &Path, archive: &Path, cache: &ExecutionCache) -> std::io::Result<()> {
    let id = &cache.mapping.id;
    if id.is_empty()
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return Err(ErrorKind::InvalidInput.into());
    }
    let caches = archive.join("caches");
    std::fs::create_dir_all(&caches)?;
    let target = caches.join(id);
    let marker = caches.join([".", id, ".complete"].concat());
    if std::fs::read(&marker).is_ok_and(|contents| contents == b"complete") && target.is_dir() {
        return Ok(());
    }
    // Never overwrite an unmarked archive: it may be a completed copy interrupted before the marker.
    if target.exists() {
        return Err(ErrorKind::AlreadyExists.into());
    }
    let destination = Path::new(&cache.mapping.destination);
    let root_dir = open_authorized_cache(root)?;
    validate_destination(&root_dir, destination).map_err(std::io::Error::other)?;
    let mut source = root_dir;
    for component in destination.components() {
        let std::path::Component::Normal(name) = component else {
            return Err(ErrorKind::InvalidInput.into());
        };
        source = source.open_dir_nofollow(name)?;
    }
    let temporary = caches.join([".", id, ".", &uuid::Uuid::new_v4().to_string(), ".tmp"].concat());
    std::fs::create_dir(&temporary)?;
    let result = (|| -> std::io::Result<()> {
        let target_dir = open_authorized_cache(&temporary)?;
        copy_cache(&source, &target_dir)?;
        std::fs::create_dir(&target)?;
        let final_dir = open_authorized_cache(&target)?;
        copy_cache(&target_dir, &final_dir)?;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&marker)?;
        file.write_all(b"complete")?;
        file.sync_all()
    })();
    let _ = std::fs::remove_dir_all(&temporary);
    result
}

/// Copies each archived Copy-mode cache back into its authorized source, overwriting files in place.
pub(super) fn copy_back_caches(archive: &Path, mut caches: Vec<ExecutionCache>) -> Vec<ExecutionCache> {
    for cache in &mut caches {
        if cache.landing_status != Some(CacheLandingStatus::Archived) {
            continue;
        }
        cache.landing_status = Some(match copy_back_cache(archive, cache) {
            Ok(status) => status,
            Err(error) => {
                tracing::warn!(cache_id = %cache.mapping.id, %error, "cache copy-back failed");
                CacheLandingStatus::Failed
            }
        });
    }
    if let Err(error) = save_outcomes(archive, &caches) {
        tracing::warn!(%error, "cache outcome manifest failed");
        for cache in &mut caches {
            if cache.applied && cache.mapping.mode == CacheMode::Copy {
                cache.landing_status = Some(CacheLandingStatus::Failed);
            }
        }
    }
    caches
}

pub(super) fn ensure_cache_success(caches: &[ExecutionCache]) -> Result<(), WorkspaceError> {
    for cache in caches {
        if cache.applied
            && cache.mapping.mode == CacheMode::Copy
            && !matches!(
                cache.landing_status,
                Some(CacheLandingStatus::Archived | CacheLandingStatus::Mapped)
            )
        {
            return Err(WorkspaceError::WorkspaceIo {
                path: PathBuf::from(&cache.mapping.source),
                source: ErrorKind::Other.into(),
            });
        }
    }
    Ok(())
}

pub(super) fn copy_back_cache(archive: &Path, cache: &ExecutionCache) -> std::io::Result<CacheLandingStatus> {
    let Some(source_path) = authorized_source(&cache.mapping).map_err(std::io::Error::other)? else {
        return Ok(CacheLandingStatus::SourceGone);
    };
    let source = match open_authorized_cache(&source_path) {
        Ok(dir) => dir,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(CacheLandingStatus::SourceGone),
        Err(error) => return Err(error),
    };
    let landed = open_authorized_cache(&archive.join("caches").join(&cache.mapping.id))?;
    copy_cache(&landed, &source)?;
    Ok(CacheLandingStatus::Mapped)
}

/// Writes the cache outcome manifest beside the archive through a temporary file.
fn save_outcomes(archive: &Path, caches: &[ExecutionCache]) -> std::io::Result<()> {
    let manifest = archive.join("caches.json");
    let temporary = archive.join("caches.json.tmp");
    let bytes = serde_json::to_vec(caches).map_err(std::io::Error::other)?;
    let mut file = std::fs::File::create(&temporary)?;
    file.write_all(&bytes)?;
    file.sync_all()?;
    std::fs::rename(&temporary, &manifest)
}

pub(super) fn cache_parent(root: &Dir, path: &Path, create: bool) -> std::io::Result<Dir> {
    let mut dir = root.try_clone()?;
    for component in path.components() {
        let std::path::Component::Normal(name) = component else {
            return Err(ErrorKind::InvalidInput.into());
        };
        if create {
            match dir.create_dir(name) {
                Ok(()) => {}
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        dir = dir.open_dir_nofollow(name)?;
    }
    Ok(dir)
}

/// Copies a cache tree, reusing existing directories and overwriting files; symlinks and special files are rejected.
fn copy_cache(source: &Dir, target: &Dir) -> std::io::Result<()> {
    for entry in source.entries()? {
        let entry = entry?;
        let name = entry.file_name();
        let kind = entry.file_type()?;
        if kind.is_dir() {
            match target.create_dir(&name) {
                Ok(()) => {}
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
            let child = source.open_dir_nofollow(&name)?;
            let dest = target.open_dir_nofollow(&name)?;
            copy_cache(&child, &dest)?;
        } else if kind.is_file() {
            let mut options = cap_std::fs::OpenOptions::new();
            options.read(true).follow(FollowSymlinks::No).nonblock(true);
            let mut input = source.open_with(&name, &options)?;
            if !input.metadata()?.is_file() {
                return Err(ErrorKind::InvalidData.into());
            }
            let mut output_options = cap_std::fs::OpenOptions::new();
            output_options
                .write(true)
                .create(true)
                .truncate(true)
                .follow(FollowSymlinks::No);
            let mut output = target.open_with(&name, &output_options)?;
            std::io::copy(&mut input, &mut output)?;
        } else {
            return Err(ErrorKind::InvalidData.into());
        }
    }
    Ok(())
}
