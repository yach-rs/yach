use std::fs::File;
use std::io::{self, BufRead, BufReader, Read};
use std::ops::ControlFlow;
use std::path::{Component, Path, PathBuf};

use cap_fs_ext::{DirExt as _, FollowSymlinks, OpenOptionsFollowExt as _, OpenOptionsSyncExt as _};
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use cap_std_ext::dirext::{CapStdExtDirExt as _, WalkConfiguration};
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::fs;

use super::actor::Actor;
use super::types::ProjectError;
use super::vaults::resolve_root;
use crate::documents::estimate_tokens;
use crate::labels::project as labels;

/// Maximum size of a repository text file read for display or attribution.
pub const TEXT_LIMIT: u64 = 1024 * 1024;

/// A confined repository read failed or exceeded the text limit.
#[derive(Debug, Error)]
pub enum RepositoryTextError {
    /// The file exceeded the maximum size.
    #[error("{}", labels::REPOSITORY_TEXT_OVERSIZED)]
    Oversized,
    /// The path or file could not be read.
    #[error("{0}")]
    Project(#[from] ProjectError),
}

/// Read bounded bytes from a project-relative path on a blocking worker.
pub fn read_repository_text(root: &Path, path: &Path) -> Result<Vec<u8>, RepositoryTextError> {
    let target = confined(root, path).map_err(RepositoryTextError::Project)?;
    let file = File::open(target).map_err(|error| RepositoryTextError::Project(error.into()))?;
    let mut bytes = Vec::new();
    file.take(TEXT_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| RepositoryTextError::Project(error.into()))?;
    if bytes.len() as u64 > TEXT_LIMIT {
        return Err(RepositoryTextError::Oversized);
    }
    Ok(bytes)
}

/// Reads a raster image beneath the configured provider image directory without following child symlinks.
pub fn read_provider_image_bytes(root: &Path, path: &Path, limit: u64) -> Result<Vec<u8>, RepositoryTextError> {
    let invalid = || RepositoryTextError::Project(ProjectError::InvalidContextPath);
    let io = |error: io::Error| RepositoryTextError::Project(error.into());
    let relative = path.strip_prefix(root).map_err(|_| invalid())?;
    if !root.is_absolute()
        || !relative
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
    {
        return Err(invalid());
    }
    let mut dir = Dir::open_ambient_dir(root, ambient_authority()).map_err(io)?;
    for part in relative.parent().ok_or_else(invalid)?.components() {
        dir = dir.open_dir_nofollow(part.as_os_str()).map_err(io)?;
    }
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No).nonblock(true);
    let file = dir
        .open_with(relative.file_name().ok_or_else(invalid)?, &options)
        .map_err(io)?;
    if !file.metadata().map_err(io)?.is_file() {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    file.take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(io)?;
    if bytes.len() as u64 > limit {
        return Err(RepositoryTextError::Oversized);
    }
    if !matches!(
        image::guess_format(&bytes),
        Ok(image::ImageFormat::Png | image::ImageFormat::Jpeg | image::ImageFormat::Gif | image::ImageFormat::WebP)
    ) {
        return Err(invalid());
    }
    Ok(bytes)
}

/// Read a linked or phase file confined to its handed-over root.
pub async fn read_confined_file(root: &Path, path: &str) -> Result<String, ProjectError> {
    let root = fs::canonicalize(root).await?;
    let target = fs::canonicalize(root.join(path)).await?;
    if !target.starts_with(&root) {
        return Err(ProjectError::InvalidContextPath);
    }
    Ok(fs::read_to_string(target).await?)
}

/// An instruction file's role in a folder preview.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum InstructionKind {
    Agents,
    Design,
    Product,
}

/// A rule file and its estimated size, not evidence of delivery.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct InstructionEntry {
    pub path: PathBuf,
    pub kind: InstructionKind,
    pub byte_size: u64,
    pub estimated_tokens: usize,
    /// File modification time in Unix milliseconds, when available.
    #[serde(default)]
    pub modified_at: Option<i64>,
}

/// Applicable files for one selected folder.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct InstructionInventory {
    pub applicable_files: Vec<InstructionEntry>,
    pub estimated_tokens_total: usize,
    pub truncated: bool,
}

/// A bounded in-place text read.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ProjectText {
    pub text: String,
    pub truncated: bool,
}

/// Reject absolute and parent components before resolving existing symlinks.
pub(super) fn confined(root: &Path, path: &Path) -> Result<PathBuf, ProjectError> {
    if path.is_absolute()
        || path
            .components()
            .any(|part| !matches!(part, Component::Normal(_) | Component::CurDir))
    {
        return Err(ProjectError::InvalidContextPath);
    }
    std::fs::metadata(root)?;
    resolve_root(root, Some(path)).map_err(|_| ProjectError::InvalidContextPath)
}

/// A workspace listing. Truncation includes an unfinished directory.
#[derive(Clone, Debug)]
pub struct WorkspaceFiles {
    /// Paths relative to the workspace root, in breadth-first order.
    pub paths: Vec<PathBuf>,
    /// Whether a limit stopped the walk before it completed.
    pub truncated: bool,
}

/// List regular files beneath a relative workspace directory with peer reply limits.
pub fn list_workspace_files(root: &Path, folder: &Path) -> Result<WorkspaceFiles, ProjectError> {
    walk_workspace_files(root, folder, true)
}

/// Index all regular, non-dot files in the local workspace on a blocking worker.
pub fn index_workspace_files(root: &Path) -> Result<WorkspaceFiles, ProjectError> {
    walk_workspace_files(root, Path::new(""), false)
}

fn walk_workspace_files(root: &Path, folder: &Path, bounded: bool) -> Result<WorkspaceFiles, ProjectError> {
    if folder.is_absolute()
        || folder
            .components()
            .any(|part| !matches!(part, Component::Normal(_) | Component::CurDir))
    {
        return Err(ProjectError::InvalidContextPath);
    }
    let root = std::fs::canonicalize(root)?;
    let folder_depth = folder
        .components()
        .filter(|part| matches!(part, Component::Normal(_)))
        .count();
    if bounded && folder_depth >= 8 {
        return Ok(WorkspaceFiles {
            paths: Vec::new(),
            truncated: true,
        });
    }
    let root_dir = match (root.parent(), root.file_name()) {
        (Some(parent), Some(name)) => Dir::open_ambient_dir(parent, ambient_authority())?.open_dir_nofollow(name)?,
        _ => Dir::open_ambient_dir(&root, ambient_authority())?,
    };
    let mut dir = root_dir.try_clone()?;
    for part in folder.components() {
        if let Component::Normal(name) = part {
            dir = dir
                .open_dir_nofollow(name)
                .map_err(|_| ProjectError::InvalidContextPath)?;
        }
    }
    let folder: PathBuf = folder
        .components()
        .filter_map(|part| match part {
            Component::Normal(name) => Some(name),
            _ => None,
        })
        .collect();
    let mut result = WorkspaceFiles {
        paths: Vec::new(),
        truncated: false,
    };
    let mut visited = 0;
    let mut rules: Vec<(PathBuf, Gitignore)> = Vec::new();
    let config = WalkConfiguration::default().path_base(&folder);
    let config = if bounded { config.sort_by_file_name() } else { config };
    let walked = dir.walk(&config, |entry| {
        if bounded {
            if visited == 4000 {
                return Err(WorkspaceWalkError::Limit);
            }
            visited += 1;
        }
        let is_dir = entry.file_type.is_dir();
        if entry.filename.to_string_lossy().starts_with('.') || entry.file_type.is_symlink() {
            return Ok(skip_workspace_entry(is_dir));
        }
        let parent = entry.path.parent().unwrap_or(Path::new(""));
        while rules
            .last()
            .is_some_and(|(base, _)| !parent.starts_with(base))
        {
            rules.pop();
        }
        if rules.last().is_none_or(|(base, _)| base != parent) {
            rules.push((parent.to_path_buf(), workspace_ignore(entry.dir)?));
        }
        if rules
            .iter()
            .rev()
            .filter_map(|(base, matcher)| {
                entry
                    .path
                    .strip_prefix(base)
                    .ok()
                    .map(|path| matcher.matched(path, is_dir))
            })
            .find(|matched| !matched.is_none())
            .is_some_and(|matched| matched.is_ignore())
        {
            return Ok(skip_workspace_entry(is_dir));
        }
        if bounded && is_dir && entry.path.components().count() >= 8 {
            result.truncated = true;
            return Ok(ControlFlow::Break(()));
        }
        if entry.file_type.is_file() {
            if bounded && result.paths.len() == 1000 {
                return Err(WorkspaceWalkError::Limit);
            }
            result.paths.push(entry.path.to_path_buf());
        }
        Ok(ControlFlow::Continue(()))
    });
    match walked {
        Ok(()) => {}
        Err(WorkspaceWalkError::Limit) => result.truncated = true,
        Err(WorkspaceWalkError::Io(error)) => return Err(error.into()),
    }
    result.paths.sort_by(|a, b| {
        a.components()
            .count()
            .cmp(&b.components().count())
            .then_with(|| a.cmp(b))
    });
    Ok(result)
}

enum WorkspaceWalkError {
    Limit,
    Io(io::Error),
}

impl From<io::Error> for WorkspaceWalkError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

fn skip_workspace_entry(is_dir: bool) -> ControlFlow<()> {
    if is_dir {
        ControlFlow::Break(())
    } else {
        ControlFlow::Continue(())
    }
}

/// Read ignore rules through the same directory handle as the walk.
fn workspace_ignore(dir: &Dir) -> io::Result<Gitignore> {
    let mut builder = GitignoreBuilder::new("");
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No).nonblock(true);
    if dir
        .symlink_metadata(".gitignore")
        .is_ok_and(|metadata| metadata.is_file())
    {
        let file = dir.open_with(".gitignore", &options)?;
        if file.metadata()?.is_file() {
            for line in BufReader::new(file).lines() {
                let _ = builder.add_line(None, &line?);
            }
        }
    }
    builder.build().map_err(io::Error::other)
}

pub(super) fn read_text(root: &Path, path: &Path) -> Result<ProjectText, ProjectError> {
    let file = std::fs::File::open(confined(root, path)?)?;
    let mut bytes = Vec::new();
    file.take(TEXT_LIMIT + 1).read_to_end(&mut bytes)?;
    let truncated = bytes.len() as u64 > TEXT_LIMIT;
    bytes.truncate(TEXT_LIMIT as usize);
    Ok(ProjectText {
        text: String::from_utf8_lossy(&bytes).into_owned(),
        truncated,
    })
}

pub(super) fn inventory(root: &Path, folder: &Path) -> Result<InstructionInventory, ProjectError> {
    let resolved = confined(root, folder)?;
    if !resolved.is_dir() {
        return Err(ProjectError::ContextUnavailable);
    }
    let mut paths = vec![(PathBuf::from("AGENTS.md"), InstructionKind::Agents)];
    let mut current = PathBuf::new();
    let mut chain_truncated = false;
    for component in folder.components() {
        if let Component::Normal(name) = component {
            if paths.len() >= 500 {
                chain_truncated = true;
                break;
            }
            current.push(name);
            paths.push((current.join("AGENTS.md"), InstructionKind::Agents));
        }
    }
    paths.push((PathBuf::from("DESIGN.md"), InstructionKind::Design));
    paths.push((PathBuf::from("PRODUCT.md"), InstructionKind::Product));
    let mut files = Vec::new();
    let mut truncated = chain_truncated;
    for (path, kind) in paths {
        let target = confined(root, &path)?;
        let metadata = match std::fs::metadata(target) {
            Ok(metadata) if metadata.is_file() => metadata,
            Ok(_) => continue,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        };
        let content = read_text(root, &path)?;
        truncated |= content.truncated;
        files.push(InstructionEntry {
            path,
            kind,
            byte_size: metadata.len(),
            estimated_tokens: estimate_tokens(&content.text),
            modified_at: metadata
                .modified()
                .ok()
                .map(|time| chrono::DateTime::<chrono::Utc>::from(time).timestamp_millis()),
        });
    }
    let estimated_tokens_total = files.iter().map(|entry| entry.estimated_tokens).sum();
    Ok(InstructionInventory {
        applicable_files: files,
        estimated_tokens_total,
        truncated,
    })
}

pub(super) fn is_instruction(path: &Path) -> bool {
    let name = path.file_name().and_then(|name| name.to_str());
    name == Some("AGENTS.md") || (path.components().count() == 1 && matches!(name, Some("DESIGN.md" | "PRODUCT.md")))
}

impl Actor {
    pub(super) async fn context_root(&self, id: &str) -> Result<PathBuf, ProjectError> {
        let project = self.load_project(id).await?.ok_or(ProjectError::NotFound)?;
        Ok(project.local_root()?.to_path_buf())
    }

    pub(super) async fn instruction_inventory(
        &self,
        id: &str,
        folder: Option<PathBuf>,
    ) -> Result<InstructionInventory, ProjectError> {
        let root = self.context_root(id).await?;
        tokio::task::spawn_blocking(move || inventory(&root, folder.as_deref().unwrap_or(Path::new(""))))
            .await
            .map_err(|_| ProjectError::ContextUnavailable)?
    }

    pub(super) async fn instruction_text(&self, id: &str, path: PathBuf) -> Result<ProjectText, ProjectError> {
        let root = self.context_root(id).await?;
        tokio::task::spawn_blocking(move || {
            if !is_instruction(&path) {
                return Err(ProjectError::InvalidContextPath);
            }
            read_text(&root, &path)
        })
        .await
        .map_err(|_| ProjectError::ContextUnavailable)?
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::fmt::Write as _;
    use std::fs;
    use std::path::{Path, PathBuf};

    use super::{
        ProjectError, RepositoryTextError, index_workspace_files, labels, list_workspace_files,
        read_provider_image_bytes,
    };

    #[test]
    fn provider_image_read_is_bounded_to_its_directory_and_size_limit() {
        let parent = tempfile::tempdir().unwrap();
        let root = parent.path().join("images");
        fs::create_dir(&root).unwrap();
        let inside = root.join("inside.png");
        let outside = parent.path().join("outside.png");
        let header = b"\x89PNG\r\n\x1a\n";
        fs::write(&inside, header).unwrap();
        fs::write(&outside, header).unwrap();

        assert_eq!(read_provider_image_bytes(&root, &inside, 8).unwrap(), header);
        assert!(matches!(
            read_provider_image_bytes(&root, &inside, 7),
            Err(RepositoryTextError::Oversized)
        ));
        assert!(read_provider_image_bytes(&root, &outside, 8).is_err());
        #[cfg(unix)]
        {
            let link = root.join("link.png");
            std::os::unix::fs::symlink(outside, &link).unwrap();
            assert!(read_provider_image_bytes(&root, &link, 8).is_err());
        }
    }

    fn numbered(prefix: &str, n: usize) -> String {
        let mut name = prefix.to_owned();
        write!(&mut name, "{n:04}").unwrap();
        name
    }

    #[test]
    fn workspace_walk_is_breadth_first_and_skips_only_dot_names() {
        let root = tempfile::tempdir().unwrap();
        for dir in ["build", "dist", "target", "node_modules", ".hidden"] {
            fs::create_dir(root.path().join(dir)).unwrap();
            fs::write(root.path().join(dir).join("file"), b"").unwrap();
        }
        fs::write(root.path().join("z"), b"").unwrap();
        fs::write(root.path().join("a"), b"").unwrap();
        fs::write(root.path().join(".secret"), b"").unwrap();
        let result = list_workspace_files(root.path(), Path::new("")).unwrap();
        assert_eq!(
            result.paths,
            ["a", "z", "build/file", "dist/file", "node_modules/file", "target/file"].map(PathBuf::from)
        );
        assert!(!result.truncated);
    }

    #[test]
    fn workspace_walk_rejects_unconfined_paths_and_links() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().join("root");
        fs::create_dir(&root).unwrap();
        fs::write(base.path().join("outside"), b"").unwrap();
        fs::write(root.join("inside"), b"").unwrap();
        assert!(matches!(
            list_workspace_files(&root, Path::new("../")),
            Err(ProjectError::InvalidContextPath)
        ));
        assert!(matches!(
            list_workspace_files(&root, &root),
            Err(ProjectError::InvalidContextPath)
        ));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(base.path(), root.join("escape")).unwrap();
            std::os::unix::fs::symlink(base.path().join("outside"), root.join("link")).unwrap();
            assert!(list_workspace_files(&root, Path::new("escape")).is_err());
        }
        assert_eq!(
            list_workspace_files(&root, Path::new("")).unwrap().paths,
            [PathBuf::from("inside")]
        );
    }

    #[test]
    fn workspace_walk_caps_depth() {
        let root = tempfile::tempdir().unwrap();
        let mut dir = root.path().to_path_buf();
        for _ in 0..8 {
            dir.push("d");
            fs::create_dir(&dir).unwrap();
            fs::write(dir.join("file"), b"").unwrap();
        }
        let result = list_workspace_files(root.path(), Path::new("")).unwrap();
        assert_eq!(result.paths.len(), 7);
        assert!(
            !result
                .paths
                .contains(&PathBuf::from("d/d/d/d/d/d/d/d/file"))
        );
        assert!(result.truncated);
    }

    #[test]
    fn workspace_walk_counts_supplied_folder_depth() {
        let root = tempfile::tempdir().unwrap();
        let seven = Path::new("d/d/d/d/d/d/d");
        let eight = seven.join("d");
        fs::create_dir_all(root.path().join(&eight)).unwrap();
        fs::write(root.path().join(seven).join("visible"), b"").unwrap();
        fs::write(root.path().join(&eight).join("hidden"), b"").unwrap();

        let result = list_workspace_files(root.path(), seven).unwrap();
        assert_eq!(result.paths, [seven.join("visible")]);
        assert!(result.truncated);
        let result = list_workspace_files(root.path(), &eight).unwrap();
        assert!(result.paths.is_empty());
        assert!(result.truncated);
    }

    #[test]
    fn workspace_walk_caps_files() {
        let root = tempfile::tempdir().unwrap();
        for n in 0..1001 {
            fs::write(root.path().join(numbered("", n)), b"").unwrap();
        }
        let result = list_workspace_files(root.path(), Path::new("")).unwrap();
        assert_eq!(result.paths.len(), 1000);
        assert_eq!(result.paths[0], PathBuf::from("0000"));
        assert_eq!(result.paths[999], PathBuf::from("0999"));
        assert!(result.truncated);
    }

    #[test]
    fn local_workspace_index_searches_beyond_all_peer_limits() {
        let root = tempfile::tempdir().unwrap();
        for n in 0..4001 {
            fs::write(root.path().join(numbered("file", n)), b"").unwrap();
        }
        let deep = Path::new("d/d/d/d/d/d/d/d/d");
        fs::create_dir_all(root.path().join(deep)).unwrap();
        let target = deep.join("needle.rs");
        fs::write(root.path().join(&target), b"").unwrap();

        let result = index_workspace_files(root.path()).unwrap();
        assert_eq!(result.paths.len(), 4002);
        assert_eq!(result.paths.last(), Some(&target));
        assert!(!result.truncated);
    }

    #[test]
    fn workspace_index_respects_nested_gitignore_and_negation() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("src")).unwrap();
        fs::create_dir(root.path().join("generated")).unwrap();
        fs::write(root.path().join(".gitignore"), b"/generated/\n*.log\n").unwrap();
        fs::write(root.path().join("src/.gitignore"), b"!keep.log\n/local.rs\n").unwrap();
        for path in [
            "root.rs",
            "root.log",
            "src/keep.log",
            "src/drop.log",
            "src/local.rs",
            "generated/code.rs",
        ] {
            fs::write(root.path().join(path), b"").unwrap();
        }

        let expected = [PathBuf::from("root.rs"), PathBuf::from("src/keep.log")];
        assert_eq!(index_workspace_files(root.path()).unwrap().paths, expected);
        assert_eq!(
            list_workspace_files(root.path(), Path::new(""))
                .unwrap()
                .paths,
            expected
        );
    }

    #[test]
    fn workspace_walk_counts_skipped_entries_and_stops_mid_directory() {
        let root = tempfile::tempdir().unwrap();
        for n in 0..4001 {
            fs::write(root.path().join(numbered(".hidden", n)), b"").unwrap();
        }
        let result = list_workspace_files(root.path(), Path::new("")).unwrap();
        assert!(result.paths.is_empty());
        assert!(result.truncated);
    }

    #[test]
    fn workspace_walk_returns_only_inspected_entries_on_budget_stop() {
        let root = tempfile::tempdir().unwrap();
        for n in 0..4001 {
            fs::write(root.path().join(numbered("file", n)), b"").unwrap();
        }
        let result = list_workspace_files(root.path(), Path::new("")).unwrap();
        assert_eq!(result.paths.len(), 1000);
        assert!(result.truncated);
        assert!(result.paths.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn repository_text_errors_preserve_display_and_project_source() {
        let error = RepositoryTextError::from(ProjectError::InvalidContextPath);
        assert_eq!(error.to_string(), ProjectError::InvalidContextPath.to_string());
        assert!(
            error
                .source()
                .is_some_and(|source| source.is::<ProjectError>())
        );
        assert_eq!(
            RepositoryTextError::Oversized.to_string(),
            labels::REPOSITORY_TEXT_OVERSIZED
        );
        assert!(RepositoryTextError::Oversized.source().is_none());
    }
}
