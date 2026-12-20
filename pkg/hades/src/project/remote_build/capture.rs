use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ffi::OsStr;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use cap_fs_ext::DirExt as _;
use cap_std::{ambient_authority, fs::Dir};

use crate::labels::builds as labels;
use crate::project::ProjectError;
use crate::ticket::BuildOmission;

const CHUNK_LIMIT: usize = 1024 * 1024;

/// A refusal before the capture has produced any bytes.
#[derive(Debug)]
pub(super) enum CaptureRefused {
    MountCapabilityUnavailable,
    RootInvalid,
}

pub(super) struct CaptureSummary {
    pub(super) total_length: u64,
    pub(super) digest: String,
    pub(super) omissions: Vec<BuildOmission>,
}

struct PendingDirectory {
    dir: Dir,
    path: PathBuf,
}

struct PendingFile {
    file: std::fs::File,
    path: PathBuf,
    before: std::fs::Metadata,
    read: u64,
}

/// A blocking capture; callers drain it off the async executor.
pub(super) struct Capture {
    opener: fn(&Dir, &OsStr) -> io::Result<std::fs::File>,
    directories: Vec<PendingDirectory>,
    entries: VecDeque<(PathBuf, std::ffi::OsString)>,
    current: Option<PendingDirectory>,
    file: Option<PendingFile>,
    links: LinkIndex,
    pending_links: VecDeque<(String, String)>,
    links_ready: bool,
    writer: FrameWriter,
    output: VecDeque<u8>,
    omissions: Vec<BuildOmission>,
}

impl Capture {
    pub(super) fn open(root: &Path) -> Result<Self, CaptureRefused> {
        Self::open_with(root, confined_open)
    }

    fn open_with(root: &Path, opener: fn(&Dir, &OsStr) -> io::Result<std::fs::File>) -> Result<Self, CaptureRefused> {
        let root = std::fs::canonicalize(root).map_err(|_| CaptureRefused::RootInvalid)?;
        let dir = match (root.parent(), root.file_name()) {
            (Some(parent), Some(name)) => {
                Dir::open_ambient_dir(parent, ambient_authority()).and_then(|parent| parent.open_dir_nofollow(name))
            }
            _ => Dir::open_ambient_dir(&root, ambient_authority()),
        }
        .map_err(|_| CaptureRefused::RootInvalid)?;
        opener(&dir, OsStr::new(".")).map_err(|_| CaptureRefused::MountCapabilityUnavailable)?;
        Ok(Self {
            opener,
            directories: vec![PendingDirectory {
                dir,
                path: PathBuf::new(),
            }],
            entries: VecDeque::new(),
            current: None,
            file: None,
            links: LinkIndex::default(),
            pending_links: VecDeque::new(),
            links_ready: false,
            writer: FrameWriter::new(),
            output: VecDeque::new(),
            omissions: Vec::new(),
        })
    }

    pub(super) fn next_chunk(&mut self, max_len: usize) -> Result<Option<Vec<u8>>, ProjectError> {
        if max_len == 0 {
            return Ok(None);
        }
        while self.output.is_empty() {
            if !self.advance()? {
                return Ok(None);
            }
        }
        let count = max_len.min(CHUNK_LIMIT).min(self.output.len());
        Ok(Some(self.output.drain(..count).collect()))
    }

    pub(super) fn finish(self) -> CaptureSummary {
        let (total_length, digest) = self.writer.finish();
        CaptureSummary {
            total_length,
            digest,
            omissions: self.omissions,
        }
    }

    fn omit(&mut self, path: &Path, reason: &str) {
        self.omissions.push(BuildOmission {
            path: path.to_string_lossy().into_owned(),
            reason: reason.to_owned(),
        });
    }

    fn advance(&mut self) -> Result<bool, ProjectError> {
        loop {
            if self.file.is_some() {
                self.advance_file();
                return Ok(true);
            }
            if let Some((parent, name)) = self.entries.pop_front() {
                self.visit(parent, name)?;
                if !self.output.is_empty() {
                    return Ok(true);
                }
                continue;
            }
            if let Some(directory) = self.directories.pop() {
                match directory.dir.entries() {
                    Ok(entries) => {
                        for entry in entries {
                            match entry {
                                Ok(entry) => self
                                    .entries
                                    .push_back((directory.path.clone(), entry.file_name())),
                                Err(_) => self.omit(&directory.path, labels::OMISSION_DIRECTORY_ENTRY_UNREADABLE),
                            }
                        }
                    }
                    Err(_) => self.omit(&directory.path, labels::OMISSION_DIRECTORY_UNREADABLE),
                }
                self.current = Some(directory);
                continue;
            }
            if !self.links_ready {
                let kept = kept_links(&self.links);
                let links = std::mem::take(&mut self.links.links);
                for (path, target) in links {
                    if kept.contains(&path) {
                        self.pending_links.push_back((path, target));
                    } else {
                        self.omit(Path::new(&path), labels::OMISSION_LINK_ESCAPES_OR_CYCLIC);
                    }
                }
                self.links_ready = true;
            }
            if let Some((path, target)) = self.pending_links.pop_front() {
                self.output.extend(
                    self.writer
                        .header(EntryKind::Link, &path, false, Some(&target)),
                );
                self.output.extend(self.writer.end(EntryStatus::Complete));
                return Ok(true);
            }
            return Ok(false);
        }
    }

    fn visit(&mut self, parent: PathBuf, name: std::ffi::OsString) -> Result<(), ProjectError> {
        if name == ".git" || name == ".jj" {
            return Ok(());
        }
        let path = parent.join(&name);
        let Some(text) = path.to_str().filter(|text| text.len() <= MAX_TEXT_LEN) else {
            self.omit(&path, labels::OMISSION_UNREPRESENTABLE_NAME);
            return Ok(());
        };
        let Some(directory) = self.current.as_ref() else {
            return Ok(());
        };
        match (self.opener)(&directory.dir, &name) {
            Ok(mut file) => {
                let metadata = match file.metadata() {
                    Ok(metadata) => metadata,
                    Err(_) => {
                        self.omit(&path, labels::OMISSION_METADATA_UNREADABLE);
                        return Ok(());
                    }
                };
                if metadata.is_dir() {
                    self.links.directories.insert(text.to_owned());
                    self.output
                        .extend(self.writer.header(EntryKind::Directory, text, false, None));
                    self.output.extend(self.writer.end(EntryStatus::Complete));
                    self.directories.push(PendingDirectory {
                        dir: Dir::from_std_file(file),
                        path,
                    });
                } else if metadata.is_file() {
                    self.links.files.insert(text.to_owned());
                    #[cfg(unix)]
                    let executable = {
                        use std::os::unix::fs::PermissionsExt;
                        metadata.permissions().mode() & 0o111 != 0
                    };
                    #[cfg(not(unix))]
                    let executable = false;
                    let first = read_first(&mut file);
                    self.output
                        .extend(self.writer.header(EntryKind::File, text, executable, None));
                    match first {
                        Ok((before, bytes)) => {
                            if !bytes.is_empty() {
                                self.output.extend(self.writer.data(&bytes));
                            }
                            self.file = Some(PendingFile {
                                file,
                                path,
                                before,
                                read: bytes.len() as u64,
                            });
                        }
                        Err(_) => {
                            self.output.extend(self.writer.end(EntryStatus::Unreadable));
                            self.omit(&path, labels::OMISSION_FILE_UNREADABLE);
                        }
                    }
                } else {
                    self.omit(&path, labels::OMISSION_SPECIAL_FILE);
                }
            }
            Err(error) if is_link_error(&error) => match directory.dir.read_link(&name) {
                Ok(target) => match target
                    .to_str()
                    .filter(|target| target.len() <= MAX_TEXT_LEN)
                {
                    Some(target) => {
                        self.links.links.insert(text.to_owned(), target.to_owned());
                    }
                    None => self.omit(&path, labels::OMISSION_UNREPRESENTABLE_LINK_TARGET),
                },
                Err(_) => self.omit(&path, labels::OMISSION_LINK_UNREADABLE_OR_VANISHED),
            },
            Err(error) if is_mount_error(&error) => self.omit(&path, labels::OMISSION_MOUNT_BOUNDARY),
            Err(_) => self.omit(&path, labels::OMISSION_ENTRY_UNREADABLE_OR_VANISHED),
        }
        Ok(())
    }

    fn advance_file(&mut self) {
        let Some(mut pending) = self.file.take() else {
            return;
        };
        let mut bytes = [0u8; MAX_DATA_LEN];
        match pending.file.read(&mut bytes) {
            Ok(count) if count > 0 => {
                pending.read += count as u64;
                self.output.extend(self.writer.data(&bytes[..count]));
                self.file = Some(pending);
            }
            Ok(_) => {
                let stable = pending.file.metadata().is_ok_and(|after| {
                    pending.before.len() == after.len()
                        && pending.read == after.len()
                        && pending
                            .before
                            .modified()
                            .ok()
                            .zip(after.modified().ok())
                            .is_some_and(|(a, b)| a == b)
                });
                let status = if stable {
                    EntryStatus::Complete
                } else {
                    EntryStatus::ChangedWhileRead
                };
                self.output.extend(self.writer.end(status));
                if !stable {
                    self.omit(&pending.path, labels::OMISSION_FILE_CHANGED_WHILE_READ);
                }
            }
            Err(_) => {
                self.output.extend(self.writer.end(EntryStatus::Unreadable));
                self.omit(&pending.path, labels::OMISSION_FILE_UNREADABLE);
            }
        }
    }
}

fn read_first(file: &mut std::fs::File) -> io::Result<(std::fs::Metadata, Vec<u8>)> {
    let mut last_error = io::Error::other("file unreadable");
    for _ in 0..3 {
        let attempt = (|| -> io::Result<(std::fs::Metadata, Vec<u8>)> {
            file.seek(SeekFrom::Start(0))?;
            let before = file.metadata()?;
            let mut bytes = vec![0; MAX_DATA_LEN];
            let count = file.read(&mut bytes)?;
            bytes.truncate(count);
            Ok((before, bytes))
        })();
        match attempt {
            Ok(result) => return Ok(result),
            Err(error) => last_error = error,
        }
    }
    Err(last_error)
}

#[cfg(target_os = "linux")]
fn is_link_error(error: &io::Error) -> bool {
    error.raw_os_error() == Some(libc::ELOOP)
}
#[cfg(not(target_os = "linux"))]
fn is_link_error(_: &io::Error) -> bool {
    false
}
#[cfg(target_os = "linux")]
fn is_mount_error(error: &io::Error) -> bool {
    error.raw_os_error() == Some(libc::EXDEV)
}
#[cfg(not(target_os = "linux"))]
fn is_mount_error(_: &io::Error) -> bool {
    false
}

#[cfg(target_os = "linux")]
fn confined_open(dir: &Dir, name: &OsStr) -> io::Result<std::fs::File> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;

    let name = CString::new(name.as_bytes()).map_err(|_| io::ErrorKind::InvalidInput)?;
    // SAFETY: open_how is a plain C struct for which all-zero bytes are valid.
    let mut how: libc::open_how = unsafe { std::mem::zeroed() };
    how.flags = (libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK) as u64;
    how.mode = 0;
    how.resolve = libc::RESOLVE_NO_XDEV | libc::RESOLVE_NO_SYMLINKS | libc::RESOLVE_BENEATH;
    // SAFETY: the directory descriptor and pointers remain valid throughout the syscall.
    let fd = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            dir.as_raw_fd(),
            name.as_ptr(),
            &how,
            std::mem::size_of::<libc::open_how>(),
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a successful openat2 returns a new owned descriptor.
    let fd = unsafe { OwnedFd::from_raw_fd(fd as i32) };
    Ok(std::fs::File::from(fd))
}

#[cfg(not(target_os = "linux"))]
fn confined_open(_: &Dir, _: &OsStr) -> io::Result<std::fs::File> {
    Err(io::ErrorKind::Unsupported.into())
}

// Integers in this format are unsigned little-endian u32 values. A header is
// tag, kind, executable, path length, path, target length, target. Data is
// tag, length, bytes; an end is tag, status. There is no archive terminator.
pub(super) const RECORD_HEADER: u8 = 1;
pub(super) const RECORD_DATA: u8 = 2;
pub(super) const RECORD_END: u8 = 3;
pub(super) const KIND_FILE: u8 = 1;
pub(super) const KIND_DIRECTORY: u8 = 2;
pub(super) const KIND_LINK: u8 = 3;
pub(super) const STATUS_COMPLETE: u8 = 1;
pub(super) const STATUS_CHANGED: u8 = 2;
pub(super) const STATUS_UNREADABLE: u8 = 3;
pub(super) const MAX_DATA_LEN: usize = 64 * 1024;
pub(super) const MAX_TEXT_LEN: usize = 64 * 1024;

#[derive(Clone, Copy)]
pub(super) enum EntryKind {
    File,
    Directory,
    Link,
}

#[derive(Clone, Copy)]
pub(super) enum EntryStatus {
    Complete,
    ChangedWhileRead,
    Unreadable,
}

pub(super) struct FrameWriter {
    hash: blake3::Hasher,
    length: u64,
}

impl FrameWriter {
    pub(super) fn new() -> Self {
        Self {
            hash: blake3::Hasher::new(),
            length: 0,
        }
    }

    pub(super) fn header(
        &mut self,
        kind: EntryKind,
        path: &str,
        executable: bool,
        link_target: Option<&str>,
    ) -> Vec<u8> {
        assert!(path.len() <= MAX_TEXT_LEN);
        let target = link_target.unwrap_or("");
        assert!(target.len() <= MAX_TEXT_LEN);
        assert!(matches!(kind, EntryKind::Link) == link_target.is_some());
        let kind = match kind {
            EntryKind::File => KIND_FILE,
            EntryKind::Directory => KIND_DIRECTORY,
            EntryKind::Link => KIND_LINK,
        };
        let mut bytes = vec![RECORD_HEADER, kind, u8::from(executable)];
        bytes.extend_from_slice(&(path.len() as u32).to_le_bytes());
        bytes.extend_from_slice(path.as_bytes());
        bytes.extend_from_slice(&(target.len() as u32).to_le_bytes());
        bytes.extend_from_slice(target.as_bytes());
        self.record(bytes)
    }

    pub(super) fn data(&mut self, data: &[u8]) -> Vec<u8> {
        assert!(data.len() <= MAX_DATA_LEN);
        let mut bytes = Vec::with_capacity(5 + data.len());
        bytes.push(RECORD_DATA);
        bytes.extend_from_slice(&(data.len() as u32).to_le_bytes());
        bytes.extend_from_slice(data);
        self.record(bytes)
    }

    pub(super) fn end(&mut self, status: EntryStatus) -> Vec<u8> {
        self.record(vec![
            RECORD_END,
            match status {
                EntryStatus::Complete => STATUS_COMPLETE,
                EntryStatus::ChangedWhileRead => STATUS_CHANGED,
                EntryStatus::Unreadable => STATUS_UNREADABLE,
            },
        ])
    }

    pub(super) fn finish(self) -> (u64, String) {
        (self.length, self.hash.finalize().to_hex().to_string())
    }

    fn record(&mut self, bytes: Vec<u8>) -> Vec<u8> {
        self.length = self
            .length
            .checked_add(bytes.len() as u64)
            .expect("archive length overflow");
        self.hash.update(&bytes);
        bytes
    }
}

#[derive(Default)]
pub(super) struct LinkIndex {
    pub(super) directories: BTreeSet<String>,
    pub(super) files: BTreeSet<String>,
    pub(super) links: BTreeMap<String, String>,
}

enum Step {
    Component(String),
    LeaveLink(String),
}

/// Resolves links against the surviving set, removing unsafe links together until stable.
pub(super) fn kept_links(index: &LinkIndex) -> BTreeSet<String> {
    let mut kept: BTreeSet<String> = index.links.keys().cloned().collect();
    loop {
        let rejected: Vec<String> = kept
            .iter()
            .filter(|name| !contained(name, index, &kept))
            .cloned()
            .collect();
        if rejected.is_empty() {
            return kept;
        }
        for name in rejected {
            kept.remove(&name);
        }
    }
}

fn contained(name: &str, index: &LinkIndex, kept: &BTreeSet<String>) -> bool {
    let mut location: Vec<String> = name.split('/').map(str::to_owned).collect();
    location.pop();
    let mut active = BTreeSet::new();
    let mut pending = VecDeque::from([Step::Component(name.rsplit('/').next().unwrap_or("").to_owned())]);
    while let Some(step) = pending.pop_front() {
        let part = match step {
            Step::LeaveLink(link) => {
                active.remove(&link);
                continue;
            }
            Step::Component(part) => part,
        };
        match part.as_str() {
            "" | "." => continue,
            ".." => {
                if location.pop().is_none() {
                    return false;
                }
            }
            _ => {
                location.push(part);
                let path = location.join("/");
                if kept.contains(&path) {
                    let target = &index.links[&path];
                    if target.starts_with('/') || !active.insert(path.clone()) {
                        return false;
                    }
                    location.pop();
                    pending.push_front(Step::LeaveLink(path));
                    for component in target.split('/').rev() {
                        pending.push_front(Step::Component(component.to_owned()));
                    }
                } else if !index.directories.contains(&path) {
                    // A file or a missing component terminates path resolution.
                    return true;
                }
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    fn mount_seam(dir: &Dir, name: &OsStr) -> io::Result<std::fs::File> {
        if name == "mounted" || name == "mounted-file" {
            return Err(io::Error::from_raw_os_error(libc::EXDEV));
        }
        if name == "vanished" {
            return Err(io::Error::from(io::ErrorKind::NotFound));
        }
        confined_open(dir, name)
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn capture_skips_mounts_and_keeps_local_files() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("mounted")).unwrap();
        std::fs::write(root.path().join("mounted/secret"), b"never-read").unwrap();
        std::fs::write(root.path().join("local"), b"local-content").unwrap();
        std::fs::write(root.path().join("mounted-file"), b"mount-file-secret").unwrap();
        std::fs::write(root.path().join("vanished"), b"vanished-secret").unwrap();
        let mut capture = Capture::open_with(root.path(), mount_seam).unwrap();
        let mut stream = Vec::new();
        while let Some(chunk) = capture.next_chunk(17).unwrap() {
            assert!(chunk.len() <= 17);
            stream.extend(chunk);
        }
        let summary = capture.finish();
        assert!(stream.windows(13).any(|bytes| bytes == b"local-content"));
        assert!(!stream.windows(10).any(|bytes| bytes == b"never-read"));
        assert!(
            summary
                .omissions
                .iter()
                .any(|entry| entry.path == "mounted" && entry.reason == "mount boundary")
        );
        assert!(
            summary
                .omissions
                .iter()
                .any(|entry| entry.path == "mounted-file" && entry.reason == "mount boundary")
        );
        assert!(
            summary
                .omissions
                .iter()
                .any(|entry| entry.path == "vanished")
        );
        assert!(
            !stream
                .windows(17)
                .any(|bytes| bytes == b"mount-file-secret")
        );
        assert_eq!(summary.total_length, stream.len() as u64);
        assert_eq!(summary.digest, blake3::hash(&stream).to_hex().to_string());
    }

    #[test]
    fn unavailable_probe_refuses_capture() {
        fn unavailable(_: &Dir, _: &OsStr) -> io::Result<std::fs::File> {
            Err(io::ErrorKind::Unsupported.into())
        }
        let root = tempfile::tempdir().unwrap();
        assert!(matches!(
            Capture::open_with(root.path(), unavailable),
            Err(CaptureRefused::MountCapabilityUnavailable)
        ));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn capture_excludes_metadata_and_escaping_links() {
        use std::os::unix::fs::symlink;
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join(".git")).unwrap();
        std::fs::write(root.path().join(".git/secret"), b"git-secret").unwrap();
        std::fs::write(root.path().join("ignored"), b"generated-content").unwrap();
        symlink("/outside", root.path().join("escape")).unwrap();
        let mut capture = Capture::open(root.path()).unwrap();
        let mut stream = Vec::new();
        while let Some(chunk) = capture.next_chunk(CHUNK_LIMIT).unwrap() {
            stream.extend(chunk);
        }
        let summary = capture.finish();
        assert!(
            stream
                .windows(17)
                .any(|bytes| bytes == b"generated-content")
        );
        assert!(!stream.windows(10).any(|bytes| bytes == b"git-secret"));
        assert!(summary.omissions.iter().any(|entry| entry.path == "escape"));
    }

    #[cfg(target_os = "linux")]
    fn parse_stream(stream: &[u8]) -> Vec<(String, u8, bool, Vec<u8>, u8)> {
        let mut cursor = 0;
        let mut records = Vec::new();
        while cursor < stream.len() {
            assert_eq!(stream[cursor], RECORD_HEADER);
            let kind = stream[cursor + 1];
            let executable = stream[cursor + 2] != 0;
            cursor += 3;
            let mut text = || {
                let len = u32::from_le_bytes(stream[cursor..cursor + 4].try_into().unwrap()) as usize;
                cursor += 4;
                let value = std::str::from_utf8(&stream[cursor..cursor + len])
                    .unwrap()
                    .to_owned();
                cursor += len;
                value
            };
            let path = text();
            let _target = text();
            let mut data = Vec::new();
            while stream[cursor] == RECORD_DATA {
                cursor += 1;
                let len = u32::from_le_bytes(stream[cursor..cursor + 4].try_into().unwrap()) as usize;
                assert!(len <= MAX_DATA_LEN);
                cursor += 4;
                data.extend_from_slice(&stream[cursor..cursor + len]);
                cursor += len;
            }
            assert_eq!(stream[cursor], RECORD_END);
            let status = stream[cursor + 1];
            cursor += 2;
            records.push((path, kind, executable, data, status));
        }
        records
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn captures_all_workspace_content_without_modifying_it() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let root = tempfile::tempdir().unwrap();
        for (name, data) in [
            ("edited", "new"),
            ("untracked", "new file"),
            ("ignored", "ignored file"),
            ("generated", "generated file"),
        ] {
            std::fs::write(root.path().join(name), data).unwrap();
        }
        std::fs::write(root.path().join("deleted"), "old").unwrap();
        std::fs::remove_file(root.path().join("deleted")).unwrap();
        std::fs::write(root.path().join(".gitignore"), "ignored\n").unwrap();
        std::fs::set_permissions(root.path().join("edited"), std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::create_dir_all(root.path().join("nested/.jj")).unwrap();
        std::fs::write(root.path().join("nested/.jj/internal"), "excluded").unwrap();
        symlink("../../outside", root.path().join("nested/escape")).unwrap();
        let before = std::fs::metadata(root.path().join("edited"))
            .unwrap()
            .modified()
            .unwrap();
        let mut capture = Capture::open(root.path()).unwrap();
        let mut bytes = Vec::new();
        while let Some(chunk) = capture.next_chunk(111).unwrap() {
            bytes.extend(chunk);
        }
        let summary = capture.finish();
        let records = parse_stream(&bytes);
        for (name, expected) in [
            ("edited", "new"),
            ("untracked", "new file"),
            ("ignored", "ignored file"),
            ("generated", "generated file"),
        ] {
            assert!(
                records
                    .iter()
                    .any(|record| record.0 == name && record.3 == expected.as_bytes() && record.4 == STATUS_COMPLETE)
            );
        }
        assert!(
            records
                .iter()
                .any(|record| record.0 == "edited" && record.2)
        );
        assert!(!records.iter().any(|record| record.0.contains(".jj")));
        assert!(!records.iter().any(|record| record.0 == "deleted"));
        assert!(
            summary
                .omissions
                .iter()
                .any(|omission| omission.path == "nested/escape")
        );
        assert_eq!(std::fs::read(root.path().join("edited")).unwrap(), b"new");
        assert_eq!(
            std::fs::metadata(root.path().join("edited"))
                .unwrap()
                .modified()
                .unwrap(),
            before
        );
        assert_eq!(
            std::fs::read(root.path().join("nested/.jj/internal")).unwrap(),
            b"excluded"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn mutation_during_stream_ends_changed_and_preserves_framing() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("changing");
        std::fs::write(&path, vec![1; MAX_DATA_LEN * 2]).unwrap();
        let mut capture = Capture::open(root.path()).unwrap();
        let mut bytes = capture.next_chunk(CHUNK_LIMIT).unwrap().unwrap();
        std::fs::write(&path, b"changed").unwrap();
        while let Some(chunk) = capture.next_chunk(CHUNK_LIMIT).unwrap() {
            bytes.extend(chunk);
        }
        let summary = capture.finish();
        let records = parse_stream(&bytes);
        assert_eq!(records[0].4, STATUS_CHANGED);
        assert!(
            summary
                .omissions
                .iter()
                .any(|entry| entry.path == "changing")
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn special_files_are_omitted() {
        use std::os::unix::ffi::OsStrExt;
        let root = tempfile::tempdir().unwrap();
        let path = std::ffi::CString::new(root.path().join("pipe").as_os_str().as_bytes()).unwrap();
        // SAFETY: path is a valid NUL-terminated temporary fixture path.
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
        let mut capture = Capture::open(root.path()).unwrap();
        while capture.next_chunk(CHUNK_LIMIT).unwrap().is_some() {}
        assert!(
            capture
                .finish()
                .omissions
                .iter()
                .any(|entry| entry.path == "pipe" && entry.reason == "special file")
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn unrepresentable_names_are_omitted() {
        use std::os::unix::ffi::OsStringExt;
        let root = tempfile::tempdir().unwrap();
        let name = std::ffi::OsString::from_vec(vec![b'n', 0xff]);
        std::fs::write(root.path().join(name), b"not representable").unwrap();
        let mut capture = Capture::open(root.path()).unwrap();
        while capture.next_chunk(CHUNK_LIMIT).unwrap().is_some() {}
        assert!(
            capture
                .finish()
                .omissions
                .iter()
                .any(|entry| entry.reason == "unrepresentable name")
        );
    }

    #[test]
    fn links_are_checked_together_and_removal_is_stable() {
        let mut index = LinkIndex::default();
        index.directories.insert("dir".into());
        index.links.insert("dir/parent".into(), "..".into());
        assert_eq!(kept_links(&index), BTreeSet::from(["dir/parent".into()]));
        index.links.insert("escape".into(), "dir/parent/..".into());
        index.links.insert("safe".into(), "dir/parent/dir".into());
        assert_eq!(kept_links(&index), BTreeSet::from(["dir/parent".into(), "safe".into()]));
        index.links.retain(|name, _| name != "escape");
        assert_eq!(kept_links(&index), BTreeSet::from(["dir/parent".into(), "safe".into()]));
    }

    #[test]
    fn cycles_and_absolute_links_are_removed_but_dangling_links_remain() {
        let mut index = LinkIndex::default();
        index.links.extend([
            ("a".into(), "b".into()),
            ("b".into(), "a".into()),
            ("absolute".into(), "/outside".into()),
            ("dangling".into(), "missing/../../outside".into()),
        ]);
        assert_eq!(kept_links(&index), BTreeSet::from(["dangling".into()]));
    }

    #[test]
    fn omitted_entry_is_self_delimiting_and_digest_covers_stream() {
        let mut writer = FrameWriter::new();
        let mut stream = writer.header(EntryKind::File, "bad", false, None);
        stream.extend(writer.data(b"partial"));
        stream.extend(writer.end(EntryStatus::Unreadable));
        stream.extend(writer.header(EntryKind::Directory, "ok", false, None));
        stream.extend(writer.end(EntryStatus::Complete));
        let (length, digest) = writer.finish();
        assert_eq!(length, stream.len() as u64);
        assert_eq!(digest, blake3::hash(&stream).to_hex().to_string());
        let mut cursor = 0;
        let mut ends = Vec::new();
        while cursor < stream.len() {
            let tag = stream[cursor];
            cursor += 1;
            match tag {
                RECORD_HEADER => {
                    cursor += 2;
                    for _ in 0..2 {
                        let len = u32::from_le_bytes(stream[cursor..cursor + 4].try_into().unwrap()) as usize;
                        cursor += 4 + len;
                    }
                }
                RECORD_DATA => {
                    let len = u32::from_le_bytes(stream[cursor..cursor + 4].try_into().unwrap()) as usize;
                    cursor += 4 + len;
                }
                RECORD_END => {
                    ends.push(stream[cursor]);
                    cursor += 1;
                }
                _ => panic!("unknown record"),
            }
        }
        assert_eq!(ends, [STATUS_UNREADABLE, STATUS_COMPLETE]);
    }
}
