use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};

use cap_fs_ext::{DirExt as _, FollowSymlinks, OpenOptionsFollowExt as _};
use cap_std::{
    ambient_authority,
    fs::{Dir, DirBuilder, OpenOptions},
};
use uuid::Uuid;

use crate::labels::builds as labels;
use crate::project::types::ProjectError;
use crate::project::workspace::{confined_dir, remove_execution_root};
use crate::ticket::BuildOmission;

use super::capture::{
    KIND_DIRECTORY, KIND_FILE, KIND_LINK, LinkIndex, MAX_DATA_LEN, MAX_TEXT_LEN, RECORD_DATA, RECORD_END,
    RECORD_HEADER, STATUS_CHANGED, STATUS_COMPLETE, STATUS_UNREADABLE, kept_links,
};

struct Entry {
    path: String,
    kind: u8,
    executable: bool,
    target: String,
    status: u8,
    data_start: u64,
}

fn invalid() -> ProjectError {
    ProjectError::InvalidContextPath
}

fn byte(reader: &mut File) -> Result<u8, ProjectError> {
    let mut value = [0];
    reader.read_exact(&mut value)?;
    Ok(value[0])
}

fn length(reader: &mut File, max: usize) -> Result<usize, ProjectError> {
    let mut value = [0; 4];
    reader.read_exact(&mut value)?;
    let len = u32::from_le_bytes(value) as usize;
    if len > max {
        return Err(invalid());
    }
    Ok(len)
}

fn text(reader: &mut File) -> Result<String, ProjectError> {
    let len = length(reader, MAX_TEXT_LEN)?;
    let mut bytes = vec![0; len];
    reader.read_exact(&mut bytes)?;
    String::from_utf8(bytes).map_err(|_| invalid())
}

fn valid_path(path: &str) -> bool {
    !path.is_empty()
        && !path.contains('\0')
        && !path
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
        && Path::new(path)
            .components()
            .all(|part| matches!(part, Component::Normal(name) if name != ".git" && name != ".jj"))
}

/// Parse and validate the entire stream before creating anything in the workspace.
fn parse(reader: &mut File) -> Result<Vec<Entry>, ProjectError> {
    let mut entries = Vec::new();
    let mut paths = BTreeMap::new();
    loop {
        let mut tag = [0];
        if reader.read(&mut tag)? == 0 {
            break;
        }
        if tag[0] != RECORD_HEADER {
            return Err(invalid());
        }
        let kind = byte(reader)?;
        let executable = byte(reader)?;
        let path = text(reader)?;
        let target = text(reader)?;
        if !matches!(kind, KIND_FILE | KIND_DIRECTORY | KIND_LINK)
            || executable > 1
            || !valid_path(&path)
            || (kind == KIND_LINK) != !target.is_empty()
            || target.contains('\0')
            || paths.insert(path.clone(), kind).is_some()
        {
            return Err(invalid());
        }
        let data_start = reader.stream_position()?;
        let status = loop {
            match byte(reader)? {
                RECORD_DATA if kind == KIND_FILE => {
                    let len = length(reader, MAX_DATA_LEN)?;
                    let mut remaining = len;
                    let mut buffer = [0; 8192];
                    while remaining > 0 {
                        let n = remaining.min(buffer.len());
                        reader.read_exact(&mut buffer[..n])?;
                        remaining -= n;
                    }
                }
                RECORD_END => {
                    let status = byte(reader)?;
                    if !matches!(status, STATUS_COMPLETE | STATUS_CHANGED | STATUS_UNREADABLE) {
                        return Err(invalid());
                    }
                    break status;
                }
                _ => return Err(invalid()),
            }
        };
        entries.push(Entry {
            path,
            kind,
            executable: executable == 1,
            target,
            status,
            data_start,
        });
    }
    for path in paths.keys() {
        let mut parent = Path::new(path).parent();
        while let Some(part) = parent.filter(|p| !p.as_os_str().is_empty()) {
            if paths
                .get(part.to_str().ok_or_else(invalid)?)
                .is_some_and(|kind| *kind != KIND_DIRECTORY)
            {
                return Err(invalid());
            }
            parent = part.parent();
        }
    }
    Ok(entries)
}

/// Check the completed staging stream without buffering it in memory.
pub(super) async fn verify_digest(staged: &Path, total_length: u64, digest: &str) -> Result<(), ProjectError> {
    let staged = staged.to_path_buf();
    let digest = digest.to_owned();
    tokio::task::spawn_blocking(move || {
        let mut file = File::open(staged)?;
        let mut hasher = blake3::Hasher::new();
        let mut length = 0u64;
        let mut buffer = [0; 65536];
        loop {
            let count = file.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            length = length.checked_add(count as u64).ok_or_else(invalid)?;
            hasher.update(&buffer[..count]);
        }
        if length != total_length || hasher.finalize().to_hex().as_str() != digest {
            return Err(invalid());
        }
        Ok(())
    })
    .await
    .map_err(|_| ProjectError::ContextUnavailable)?
}

/// Allocate a fresh private run directory below the application's data root.
pub(super) fn create_run_root(data_root: &Path, run_id: Uuid) -> Result<PathBuf, ProjectError> {
    let base = Dir::open_ambient_dir(data_root, ambient_authority())?;
    let runs = confined_dir(&base, Path::new("remote-builds"))?;
    let name = run_id.to_string();
    let mut options = DirBuilder::new();
    #[cfg(unix)]
    {
        use cap_std::fs::DirBuilderExt;
        options.mode(0o700);
    }
    runs.create_dir_with(&name, &options)?;
    let run = runs.open_dir_nofollow(&name)?;
    private_permissions(&run)?;
    Ok(data_root.join("remote-builds").join(name))
}

/// Remove both the staging file and the disposable workspace, including partial preparation.
pub(super) async fn remove_run_root(root: &Path) -> Result<(), ProjectError> {
    remove_execution_root(root).await.map_err(Into::into)
}

fn parent_dir(root: &Dir, path: &str) -> Result<Dir, ProjectError> {
    let parent = Path::new(path).parent().ok_or_else(invalid)?;
    private_dir(root, parent)
}

fn private_dir(root: &Dir, path: &Path) -> Result<Dir, ProjectError> {
    let mut dir = root.try_clone()?;
    for component in path.components() {
        let Component::Normal(name) = component else {
            return Err(invalid());
        };
        dir = confined_dir(&dir, Path::new(name))?;
        private_permissions(&dir)?;
    }
    Ok(dir)
}

fn private_permissions(dir: &Dir) -> Result<(), ProjectError> {
    #[cfg(unix)]
    {
        use cap_std::fs::PermissionsExt;
        let mut permissions = dir.dir_metadata()?.permissions();
        permissions.set_mode(0o700);
        dir.set_permissions(".", permissions)?;
    }
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

fn omission(path: &str, reason: &str) -> BuildOmission {
    BuildOmission {
        path: path.to_owned(),
        reason: reason.to_owned(),
    }
}

fn materialize_sync(staged: &Path, root: &Path) -> Result<Vec<BuildOmission>, ProjectError> {
    let mut source = File::open(staged)?;
    let entries = parse(&mut source)?;
    let parent = root.parent().ok_or_else(invalid)?;
    let name = root.file_name().ok_or_else(invalid)?;
    let base = Dir::open_ambient_dir(parent, ambient_authority())?;
    match base.create_dir(name) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    let dir = base.open_dir_nofollow(name)?;
    if dir.entries()?.next().transpose()?.is_some() {
        return Err(invalid());
    }
    private_permissions(&dir)?;
    let omitted_dirs: BTreeSet<&str> = entries
        .iter()
        .filter(|entry| entry.kind == KIND_DIRECTORY && entry.status != STATUS_COMPLETE)
        .map(|entry| entry.path.as_str())
        .collect();
    let mut omissions = Vec::new();
    let mut index = LinkIndex::default();
    for entry in &entries {
        let blocked = Path::new(&entry.path)
            .ancestors()
            .skip(1)
            .any(|p| p.to_str().is_some_and(|p| omitted_dirs.contains(p)));
        if entry.status != STATUS_COMPLETE || blocked {
            omissions.push(omission(
                &entry.path,
                if blocked {
                    labels::OMISSION_PARENT_OMITTED
                } else if entry.status == STATUS_CHANGED {
                    labels::OMISSION_CHANGED_WHILE_READ
                } else {
                    labels::OMISSION_UNREADABLE
                },
            ));
            continue;
        }
        let path = Path::new(&entry.path);
        for ancestor in path
            .ancestors()
            .skip(1)
            .filter(|p| !p.as_os_str().is_empty())
        {
            index
                .directories
                .insert(ancestor.to_str().ok_or_else(invalid)?.to_owned());
        }
        match entry.kind {
            KIND_DIRECTORY => {
                private_dir(&dir, path)?;
                index.directories.insert(entry.path.clone());
            }
            KIND_FILE => {
                let parent = parent_dir(&dir, &entry.path)?;
                let mut options = OpenOptions::new();
                options
                    .write(true)
                    .create_new(true)
                    .follow(FollowSymlinks::No);
                let mut output = parent.open_with(path.file_name().ok_or_else(invalid)?, &options)?;
                #[cfg(unix)]
                {
                    use cap_std::fs::PermissionsExt;
                    let mut permissions = output.metadata()?.permissions();
                    permissions.set_mode(if entry.executable { 0o700 } else { 0o600 });
                    output.set_permissions(permissions)?;
                }
                source.seek(SeekFrom::Start(entry.data_start))?;
                loop {
                    match byte(&mut source)? {
                        RECORD_DATA => {
                            let len = length(&mut source, MAX_DATA_LEN)? as u64;
                            let copied = io::copy(&mut (&mut source).take(len), &mut output)?;
                            if copied != len {
                                return Err(invalid());
                            }
                        }
                        RECORD_END if byte(&mut source)? == STATUS_COMPLETE => break,
                        _ => return Err(invalid()),
                    }
                }
                output.flush()?;
                index.files.insert(entry.path.clone());
            }
            KIND_LINK => {
                index.links.insert(entry.path.clone(), entry.target.clone());
            }
            _ => return Err(invalid()),
        }
    }
    let kept = kept_links(&index);
    for (path, target) in &index.links {
        if !kept.contains(path) {
            omissions.push(omission(path, labels::OMISSION_UNSAFE_LINK));
            continue;
        }
        let parent = match parent_dir(&dir, path) {
            Ok(parent) => parent,
            Err(_) => {
                omissions.push(omission(path, labels::OMISSION_LINK_CREATION_FAILED));
                continue;
            }
        };
        #[cfg(unix)]
        let result = parent.symlink_contents(target, Path::new(path).file_name().ok_or_else(invalid)?);
        #[cfg(not(unix))]
        let result: io::Result<()> = Err(io::ErrorKind::Unsupported.into());
        if result.is_err() {
            omissions.push(omission(path, labels::OMISSION_LINK_CREATION_FAILED));
        }
    }
    Ok(omissions)
}

/// Prepare the validated archive in a disposable workspace.
pub(super) async fn materialize(staged: &Path, root: &Path) -> Result<Vec<BuildOmission>, ProjectError> {
    let staged = staged.to_path_buf();
    let root = root.to_path_buf();
    tokio::task::spawn_blocking(move || materialize_sync(&staged, &root))
        .await
        .map_err(|_| ProjectError::ContextUnavailable)?
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::project::remote_build::capture::{EntryKind, EntryStatus, FrameWriter};

    fn header(
        writer: &mut FrameWriter,
        kind: EntryKind,
        path: &str,
        target: Option<&str>,
        status: EntryStatus,
    ) -> Vec<u8> {
        let mut bytes = writer.header(kind, path, false, target);
        bytes.extend(writer.end(status));
        bytes
    }

    #[test]
    fn invalid_paths_and_clashes_are_rejected_before_creating_workspace() {
        for paths in [
            vec!["../outside"],
            vec!["/absolute"],
            vec!["a/.git/config"],
            vec!["dup", "dup"],
            vec!["file", "file/child"],
        ] {
            let temp = tempfile::tempdir().unwrap();
            let mut writer = FrameWriter::new();
            let mut bytes = header(&mut writer, EntryKind::File, "good", None, EntryStatus::Complete);
            for path in paths {
                bytes.extend(header(&mut writer, EntryKind::File, path, None, EntryStatus::Complete));
            }
            let staged = temp.path().join("staged");
            let root = temp.path().join("workspace");
            fs::write(&staged, bytes).unwrap();
            assert!(materialize_sync(&staged, &root).is_err());
            assert!(!root.exists());
        }
    }

    #[test]
    fn incomplete_entries_are_omitted_and_complete_content_is_written() {
        let temp = tempfile::tempdir().unwrap();
        let mut writer = FrameWriter::new();
        let mut bytes = writer.header(EntryKind::File, "omitted", false, None);
        bytes.extend(writer.data(b"partial"));
        bytes.extend(writer.end(EntryStatus::Unreadable));
        bytes.extend(writer.header(EntryKind::File, "run", true, None));
        bytes.extend(writer.data(b"content"));
        bytes.extend(writer.end(EntryStatus::Complete));
        let staged = temp.path().join("staged");
        let root = temp.path().join("workspace");
        fs::write(&staged, bytes).unwrap();
        let omissions = materialize_sync(&staged, &root).unwrap();
        assert_eq!(omissions.len(), 1);
        assert!(!root.join("omitted").exists());
        assert_eq!(fs::read(root.join("run")).unwrap(), b"content");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(root.join("run")).unwrap().permissions().mode() & 0o777,
                0o700
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn receiver_rejects_link_that_escapes_through_another_link() {
        let temp = tempfile::tempdir().unwrap();
        let mut writer = FrameWriter::new();
        let mut bytes = header(&mut writer, EntryKind::Directory, "dir", None, EntryStatus::Complete);
        bytes.extend(header(
            &mut writer,
            EntryKind::Link,
            "dir/parent",
            Some(".."),
            EntryStatus::Complete,
        ));
        bytes.extend(header(
            &mut writer,
            EntryKind::Link,
            "escape",
            Some("dir/parent/.."),
            EntryStatus::Complete,
        ));
        let staged = temp.path().join("staged");
        let root = temp.path().join("workspace");
        fs::write(&staged, bytes).unwrap();
        let omissions = materialize_sync(&staged, &root).unwrap();
        assert!(
            fs::symlink_metadata(root.join("dir/parent"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert!(fs::symlink_metadata(root.join("escape")).is_err());
        assert_eq!(omissions.len(), 1);
    }

    #[tokio::test]
    async fn cleanup_removes_staging_and_partial_workspace() {
        let temp = tempfile::tempdir().unwrap();
        let root = create_run_root(temp.path(), Uuid::new_v4()).unwrap();
        fs::write(root.join("staged"), b"bytes").unwrap();
        fs::create_dir(root.join("workspace")).unwrap();
        fs::write(root.join("workspace/partial"), b"bytes").unwrap();
        remove_run_root(&root).await.unwrap();
        assert!(!root.exists());
        remove_run_root(&root).await.unwrap();
    }

    #[tokio::test]
    async fn digest_requires_exact_length_and_content() {
        let temp = tempfile::tempdir().unwrap();
        let staged = temp.path().join("staged");
        fs::write(&staged, b"archive").unwrap();
        let digest = blake3::hash(b"archive").to_hex().to_string();
        assert!(verify_digest(&staged, 7, &digest).await.is_ok());
        assert!(verify_digest(&staged, 8, &digest).await.is_err());
        assert!(
            verify_digest(&staged, 7, &blake3::hash(b"different").to_hex().to_string())
                .await
                .is_err()
        );
    }
}
