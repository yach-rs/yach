//! Path parsing for captured received patches.

use serde::{Deserialize, Serialize};

use super::super::types::{ReviewDiffLine, ReviewDiffLineKind, ReviewHunk};
use crate::ticket::archive_artifact::collaborator::CollaboratorArtifact;

/// A section retains its coordinates even when its content cannot be identified.
pub(super) struct ReceivedPatchSection {
    pub stage: u32,
    pub patch_index: usize,
    pub section_index: usize,
    pub parsed: Option<ReceivedParsedSection>,
    name: Option<String>,
    is_new: bool,
    raw: String,
}

pub(super) struct ReceivedParsedSection {
    pub old_path: String,
    pub new_path: String,
    pub is_new: bool,
    pub content: ReceivedPatchContent,
}

pub(super) enum ReceivedPatchContent {
    Text(Vec<ReviewHunk>),
    Binary,
}

fn patch_range(value: &str, prefix: char) -> Option<(u32, u32)> {
    let (start, len) = value.strip_prefix(prefix)?.split_once(',')?;
    if start.is_empty()
        || len.is_empty()
        || !start.bytes().all(|c| c.is_ascii_digit())
        || !len.bytes().all(|c| c.is_ascii_digit())
    {
        return None;
    }
    let start: u32 = start.parse().ok()?;
    let len: u32 = len.parse().ok()?;
    if len != 0 && start == 0 {
        return None;
    }
    start.checked_add(len)?;
    Some((start, len))
}

fn section_path(line: &str) -> Option<String> {
    let header = line.strip_prefix("diff --git ")?;
    let (old, rest) = patch_path(header)?;
    let (new, rest) = patch_path(rest.strip_prefix(' ')?)?;
    if !rest.is_empty() {
        return None;
    }
    let old = file_path(&old, "a/")?;
    let new = file_path(&new, "b/")?;
    // The producer does not detect renames.
    if old != new {
        return None;
    }
    Some(new)
}

fn patch_section(lines: &[&str], path: &str) -> Option<ReceivedParsedSection> {
    let old = path.to_owned();
    let new = path.to_owned();
    let mut index = 1;
    let mut new_file = false;
    let mut deleted_file = false;
    let mut mode_changed = false;
    if lines
        .get(index)
        .is_some_and(|line| line.starts_with("new file mode ") || line.starts_with("deleted file mode "))
    {
        mode_changed = true;
        new_file = lines[index].starts_with("new file mode ");
        deleted_file = !new_file;
        let mode = lines[index].rsplit_once(' ')?.1;
        if mode.is_empty() || !mode.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
            return None;
        }
        index += 1;
    } else if lines
        .get(index)
        .is_some_and(|line| line.starts_with("old mode "))
    {
        mode_changed = true;
        let before = lines[index].strip_prefix("old mode ")?;
        let after = lines.get(index + 1)?.strip_prefix("new mode ")?;
        if [before, after]
            .iter()
            .any(|mode| mode.is_empty() || !mode.bytes().all(|b| (b'0'..=b'7').contains(&b)))
        {
            return None;
        }
        index += 2;
    }
    let mut hunks = Vec::new();
    if index == lines.len() {
        return mode_changed.then_some(ReceivedParsedSection {
            old_path: old,
            new_path: new,
            is_new: new_file,
            content: ReceivedPatchContent::Text(hunks),
        });
    }
    let ids = lines.get(index)?.strip_prefix("index ")?;
    let ids = if let Some((ids, mode)) = ids.split_once(' ') {
        if mode.is_empty() || !mode.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
            return None;
        }
        ids
    } else {
        ids
    };
    let (a, b) = ids.split_once("..")?;
    if [a, b]
        .iter()
        .any(|id| id.is_empty() || !id.bytes().all(|c| c.is_ascii_hexdigit()))
    {
        return None;
    }
    index += 1;
    if lines.get(index) == Some(&"GIT binary patch") {
        if !binary_literals(&lines[index + 1..]) {
            return None;
        }
        return Some(ReceivedParsedSection {
            old_path: old,
            new_path: new,
            is_new: new_file,
            content: ReceivedPatchContent::Binary,
        });
    }
    let before = lines.get(index)?.strip_prefix("--- ")?;
    let after = lines.get(index + 1)?.strip_prefix("+++ ")?;
    let check_marker = |marker: &str, prefix: &str, path: &str| {
        marker == "/dev/null"
            || patch_path(marker)
                .is_some_and(|(value, rest)| rest.is_empty() && file_path(&value, prefix).as_deref() == Some(path))
    };
    if !check_marker(before, "a/", &old)
        || !check_marker(after, "b/", &new)
        || (before == "/dev/null") != new_file
        || (after == "/dev/null") != deleted_file
    {
        return None;
    }
    index += 2;
    while index < lines.len() {
        let header = lines[index].strip_prefix("@@ ")?.strip_suffix(" @@")?;
        let (left, right) = header.split_once(' ')?;
        let (old_start, old_len) = patch_range(left, '-')?;
        let (new_start, new_len) = patch_range(right, '+')?;
        let (mut old_line, mut new_line) = (old_start, new_start);
        if old_len == 0 && new_len == 0 {
            return None;
        }
        let (mut old_seen, mut new_seen) = (0u32, 0u32);
        let mut hunk = Vec::new();
        index += 1;
        while index < lines.len() && !lines[index].starts_with("@@ ") {
            let line = lines[index];
            let (old_pos, new_pos) = match line.as_bytes().first()? {
                b' ' => (true, true),
                b'-' => (true, false),
                b'+' => (false, true),
                _ => return None,
            };
            let old_position = old_pos.then_some(old_line);
            let new_position = new_pos.then_some(new_line);
            if old_pos {
                old_seen = old_seen.checked_add(1)?;
                old_line = old_line.checked_add(1)?;
            }
            if new_pos {
                new_seen = new_seen.checked_add(1)?;
                new_line = new_line.checked_add(1)?;
            }
            if old_seen > old_len || new_seen > new_len {
                return None;
            }
            hunk.push(ReviewDiffLine {
                kind: match line.as_bytes()[0] {
                    b'+' => ReviewDiffLineKind::Added,
                    b'-' => ReviewDiffLineKind::Removed,
                    _ => ReviewDiffLineKind::Context,
                },
                old_line: old_position,
                new_line: new_position,
                text: line[1..].to_owned(),
            });
            index += 1;
            if lines.get(index) == Some(&"\\ No newline at end of file") {
                index += 1;
            }
        }
        if old_seen != old_len || new_seen != new_len {
            return None;
        }
        hunks.push(ReviewHunk {
            old_start,
            old_len,
            new_start,
            new_len,
            lines: hunk,
            tasks: Vec::new(),
        });
    }
    if hunks.is_empty() {
        return None;
    }
    Some(ReceivedParsedSection {
        old_path: old,
        new_path: new,
        is_new: new_file,
        content: ReceivedPatchContent::Text(hunks),
    })
}

fn binary_literals(lines: &[&str]) -> bool {
    let mut index = 0;
    for _ in 0..2 {
        let Some(length) = lines
            .get(index)
            .and_then(|line| line.strip_prefix("literal "))
        else {
            return false;
        };
        if length.is_empty() || !length.bytes().all(|byte| byte.is_ascii_digit()) {
            return false;
        }
        index += 1;
        let start = index;
        while let Some(line) = lines.get(index).filter(|line| !line.is_empty()) {
            let Some((&first, data)) = line.as_bytes().split_first() else {
                return false;
            };
            let size = match first {
                b'A'..=b'Z' => usize::from(first - b'A' + 1),
                b'a'..=b'z' => usize::from(first - b'a' + 27),
                _ => return false,
            };
            const ALPHABET: &[u8] =
                b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz!#$%&()*+-;<=>?@^_`{|}~";
            if data.len() != size.div_ceil(4) * 5 || !data.iter().all(|byte| ALPHABET.contains(byte)) {
                return false;
            }
            index += 1;
        }
        if index == start || lines.get(index) != Some(&"") {
            return false;
        }
        index += 1;
    }
    index == lines.len()
}

/// Parse only proven sections from the captured patch; malformed sections are never guessed.
fn parse_received_patch(bytes: &[u8], stage: u32, patch_index: usize) -> Vec<ReceivedPatchSection> {
    let invalid = || {
        vec![ReceivedPatchSection {
            stage,
            patch_index,
            section_index: 0,
            parsed: None,
            name: None,
            is_new: false,
            raw: String::from_utf8_lossy(bytes).into_owned(),
        }]
    };
    let Ok(text) = std::str::from_utf8(bytes) else {
        return invalid();
    };
    if !text.ends_with('\n') {
        return invalid();
    }
    let mut separators = text.match_indices("\n---\n");
    let Some((separator, _)) = separators.next() else {
        return invalid();
    };
    if separators.next().is_some() {
        return invalid();
    }
    let body = &text[separator + 5..];
    if body.is_empty() {
        return Vec::new();
    }
    let lines: Vec<_> = body
        .strip_suffix('\n')
        .unwrap_or(body)
        .split('\n')
        .collect();
    let mut sections = Vec::new();
    let mut start = 0;
    for index in 1..=lines.len() {
        if index == lines.len() || lines[index].starts_with("diff --git ") {
            let part = &lines[start..index];
            let name = section_path(part[0]);
            let parsed = name.as_deref().and_then(|path| patch_section(part, path));
            let mut raw = part.join("\n");
            raw.push('\n');
            let is_new = part
                .get(1)
                .is_some_and(|line| line.starts_with("new file mode "));
            sections.push(ReceivedPatchSection {
                stage,
                patch_index,
                section_index: sections.len(),
                parsed,
                name,
                is_new,
                raw,
            });
            start = index;
        }
    }
    sections
}

/// Walk exact patch sections in stage and patch order, preserving malformed text.
pub(super) fn received_sections(artifact: &CollaboratorArtifact) -> Vec<ReceivedPatchSection> {
    let mut stages: Vec<_> = artifact.patches.iter().collect();
    stages.sort_by_key(|stage| stage.stage);
    let mut result = Vec::new();
    for stage in stages {
        let duplicated = artifact
            .patches
            .iter()
            .filter(|item| item.stage == stage.stage)
            .count()
            > 1;
        for (patch_index, patch) in stage.patches.iter().enumerate() {
            let mut sections = parse_received_patch(patch, stage.stage, patch_index);
            if duplicated {
                for section in &mut sections {
                    section.parsed = None;
                }
            }
            result.extend(sections);
        }
    }
    result
}

/// A patch-named path or one section whose identity could not be established.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum ReceivedPathEntry {
    File {
        path: String,
        is_new: bool,
        reviewable: bool,
    },
    Unidentified,
}

/// Evidence for one path, without inventing a combined revision.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum ReceivedFileDiff {
    Sections(Vec<ReceivedFileSection>),
    TreeOnly(Vec<u8>),
    NotEvidenced,
}

/// A section's artifact coordinates are the identity used by line anchors.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ReceivedFileSection {
    pub stage: u32,
    pub patch_index: usize,
    pub section_index: usize,
    pub content: ReceivedFileSectionContent,
}

/// Parsed hunks never contain task attribution; binary and unparsed sections have no line anchors.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum ReceivedFileSectionContent {
    Parsed {
        old_path: String,
        new_path: String,
        hunks: Vec<ReviewHunk>,
    },
    Binary,
    Unparsed(String),
}

/// The change set excludes tree-only paths; unidentified sections remain visible as such.
pub fn received_change_paths(artifact: &CollaboratorArtifact) -> Vec<ReceivedPathEntry> {
    let mut paths = std::collections::BTreeMap::<String, (bool, bool)>::new();
    let mut unidentified = 0usize;
    for section in received_sections(artifact) {
        if let Some(parsed) = section.parsed {
            paths
                .entry(parsed.new_path)
                .and_modify(|value| {
                    value.0 |= parsed.is_new;
                    value.1 = true;
                })
                .or_insert((parsed.is_new, true));
        } else {
            unidentified += 1;
            if let Some(name) = section.name {
                paths
                    .entry(name)
                    .and_modify(|value| value.0 |= section.is_new)
                    .or_insert((section.is_new, false));
            }
        }
    }
    let mut entries: Vec<_> = paths
        .into_iter()
        .map(|(path, (is_new, reviewable))| ReceivedPathEntry::File {
            path,
            is_new,
            reviewable,
        })
        .collect();
    entries.extend(std::iter::repeat_n(ReceivedPathEntry::Unidentified, unidentified));
    entries
}

/// Gather a file's original sections, or its accepted-tree content when no patch names it.
pub fn received_file_diff(artifact: &CollaboratorArtifact, path: &str) -> ReceivedFileDiff {
    let sections: Vec<_> = received_sections(artifact)
        .into_iter()
        .filter_map(|section| {
            let Some(parsed) = section.parsed else {
                return (section.name.as_deref() == Some(path)).then_some(ReceivedFileSection {
                    stage: section.stage,
                    patch_index: section.patch_index,
                    section_index: section.section_index,
                    content: ReceivedFileSectionContent::Unparsed(section.raw),
                });
            };
            if parsed.new_path != path {
                return None;
            }
            let content = match parsed.content {
                ReceivedPatchContent::Text(hunks) => ReceivedFileSectionContent::Parsed {
                    old_path: parsed.old_path,
                    new_path: parsed.new_path,
                    hunks,
                },
                ReceivedPatchContent::Binary => ReceivedFileSectionContent::Binary,
            };
            Some(ReceivedFileSection {
                stage: section.stage,
                patch_index: section.patch_index,
                section_index: section.section_index,
                content,
            })
        })
        .collect();
    if !sections.is_empty() {
        return ReceivedFileDiff::Sections(sections);
    }
    artifact
        .accepted_tree
        .as_ref()
        .and_then(|tree| tree.files.iter().find(|file| file.path == path))
        .map_or(ReceivedFileDiff::NotEvidenced, |file| {
            ReceivedFileDiff::TreeOnly(file.bytes.clone())
        })
}

// The producer quotes paths bytewise, using Git's octal escapes for non-ASCII bytes.
fn patch_path(input: &str) -> Option<(String, &str)> {
    let bytes = input.as_bytes();
    let mut result = Vec::new();
    let mut i = 0;
    if bytes.first() == Some(&b'"') {
        i += 1;
        loop {
            let byte = *bytes.get(i)?;
            i += 1;
            match byte {
                b'"' => break,
                b'\\' => {
                    let escaped = *bytes.get(i)?;
                    i += 1;
                    match escaped {
                        b'\\' | b'"' => result.push(escaped),
                        b'0'..=b'3' => {
                            let second = *bytes.get(i)?;
                            let third = *bytes.get(i + 1)?;
                            if !(b'0'..=b'7').contains(&second) || !(b'0'..=b'7').contains(&third) {
                                return None;
                            }
                            result.push((escaped - b'0') * 64 + (second - b'0') * 8 + third - b'0');
                            i += 2;
                        }
                        _ => return None,
                    }
                }
                32..=126 => result.push(byte),
                _ => return None,
            }
        }
    } else {
        while let Some(&byte) = bytes.get(i) {
            if byte == b' ' {
                break;
            }
            if !(33..=126).contains(&byte) || byte == b'\\' || byte == b'"' {
                return None;
            }
            result.push(byte);
            i += 1;
        }
    }
    let path = String::from_utf8(result).ok()?;
    if path.is_empty() {
        return None;
    }
    Some((path, input.get(i..)?))
}

fn file_path(path: &str, prefix: &str) -> Option<String> {
    let path = path.strip_prefix(prefix)?;
    if path.is_empty()
        || path
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
        || !std::path::Path::new(path)
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
    {
        return None;
    }
    Some(path.to_owned())
}
