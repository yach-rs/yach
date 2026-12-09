//! Encoding of an ordered task-capture patch series.

use std::fs::File;
use std::io::Write as _;
use std::path::Path;
use std::sync::Arc;

use arrow::array::{Array, ArrayRef, BinaryArray, Int64Array};
use arrow::datatypes::{DataType, Field, Metadata, Schema};
use arrow::record_batch::RecordBatch;
use flate2::Compression as ZlibCompression;
use flate2::write::ZlibEncoder;
use jj_lib::diff_presentation::LineCompareMode;
use jj_lib::diff_presentation::unified::{DiffLineType, GitDiffPart, unified_diff_hunks};
use jj_lib::merge::Diff;
use parquet::arrow::ArrowWriter;
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use parquet::basic::{Compression, ZstdLevel};
use parquet::file::properties::WriterProperties;

use super::super::WorkspaceError;

/// One materialized file change in a task commit, without rename detection.
pub(crate) struct PatchFile {
    pub(crate) path: String,
    pub(crate) before: GitDiffPart,
    pub(crate) after: GitDiffPart,
    /// Full Git blob IDs, needed for binary patch application; absent sides use zero IDs.
    pub(crate) before_id: String,
    pub(crate) after_id: String,
}

/// Renders a task commit from its author, description and materialized parent diff.
/// The caller must supply a validated single-parent chain in capture order.
pub(crate) fn render(
    commit: &str,
    author: &str,
    date: &str,
    description: &str,
    files: &[PatchFile],
) -> Result<Vec<u8>, WorkspaceError> {
    if commit.is_empty() || author.contains(['\r', '\n']) || date.contains(['\r', '\n']) {
        return Err(WorkspaceError::JobRecordDescriptorInvalid);
    }
    let (subject, body) = description.split_once('\n').unwrap_or((description, ""));
    let mut out = Vec::new();
    writeln!(
        out,
        "From {commit} Mon Sep 17 00:00:00 2001\nFrom: {author}\nDate: {date}\nSubject: [PATCH] {subject}\n"
    )
    .map_err(error)?;
    if !body.is_empty() {
        out.extend_from_slice(body.trim_start_matches('\n').as_bytes());
        if !out.ends_with(b"\n") {
            out.push(b'\n');
        }
        out.push(b'\n');
    }
    out.extend_from_slice(b"---\n");
    for file in files {
        render_file(&mut out, file)?;
    }
    Ok(out)
}

fn quoted_path(prefix: &str, path: &str) -> String {
    let mut result = String::from("\"");
    for byte in prefix.bytes().chain(path.bytes()) {
        match byte {
            b'\\' | b'"' => {
                result.push('\\');
                result.push(char::from(byte));
            }
            32..=126 => result.push(char::from(byte)),
            _ => {
                use std::fmt::Write as _;
                let _ = write!(result, "\\{byte:03o}");
            }
        }
    }
    result.push('"');
    result
}

fn render_file(out: &mut Vec<u8>, file: &PatchFile) -> Result<(), WorkspaceError> {
    let before = &file.before;
    let after = &file.after;
    if before.mode.is_none() && after.mode.is_none() {
        return Err(WorkspaceError::JobRecordDescriptorInvalid);
    }
    let a = quoted_path("a/", &file.path);
    let b = quoted_path("b/", &file.path);
    writeln!(out, "diff --git {a} {b}").map_err(error)?;
    match (before.mode, after.mode) {
        (None, Some(mode)) => writeln!(out, "new file mode {mode}").map_err(error)?,
        (Some(mode), None) => writeln!(out, "deleted file mode {mode}").map_err(error)?,
        (Some(old), Some(new)) if old != new => writeln!(out, "old mode {old}\nnew mode {new}").map_err(error)?,
        _ => {}
    }
    if before.content.contents == after.content.contents {
        return Ok(());
    }
    if file.before_id.is_empty() || file.after_id.is_empty() {
        return Err(WorkspaceError::JobRecordDescriptorInvalid);
    }
    write!(out, "index {}..{}", file.before_id, file.after_id).map_err(error)?;
    if before.mode == after.mode
        && let Some(mode) = before.mode
    {
        write!(out, " {mode}").map_err(error)?;
    }
    out.push(b'\n');
    if before.content.is_binary || after.content.is_binary {
        out.extend_from_slice(b"GIT binary patch\n");
        binary_literal(out, after.content.contents.as_ref())?;
        binary_literal(out, before.content.contents.as_ref())?;
        return Ok(());
    }
    let old = if before.mode.is_none() { "/dev/null" } else { &a };
    let new = if after.mode.is_none() { "/dev/null" } else { &b };
    writeln!(out, "--- {old}\n+++ {new}").map_err(error)?;
    let contents = Diff::new(before.content.contents.as_ref(), after.content.contents.as_ref());
    for hunk in unified_diff_hunks(contents, 3, LineCompareMode::Exact) {
        let left_len = hunk.left_line_range.len();
        let right_len = hunk.right_line_range.len();
        let left_start = hunk.left_line_range.start + usize::from(left_len != 0);
        let right_start = hunk.right_line_range.start + usize::from(right_len != 0);
        writeln!(out, "@@ -{left_start},{left_len} +{right_start},{right_len} @@").map_err(error)?;
        for (kind, tokens) in hunk.lines {
            out.push(match kind {
                DiffLineType::Context => b' ',
                DiffLineType::Removed => b'-',
                DiffLineType::Added => b'+',
            });
            let mut newline = false;
            for (_, token) in tokens {
                out.extend_from_slice(token);
                newline = token.ends_with(b"\n");
            }
            if !newline {
                out.extend_from_slice(b"\n\\ No newline at end of file\n");
            }
        }
    }
    Ok(())
}

/// Git's binary literal uses zlib bytes encoded in 52-byte base85 lines.
fn binary_literal(out: &mut Vec<u8>, data: &[u8]) -> Result<(), WorkspaceError> {
    writeln!(out, "literal {}", data.len()).map_err(error)?;
    let mut encoder = ZlibEncoder::new(Vec::new(), ZlibCompression::default());
    encoder.write_all(data).map_err(error)?;
    let zlib = encoder.finish().map_err(error)?;
    const ALPHABET: &[u8; 85] =
        b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz!#$%&()*+-;<=>?@^_`{|}~";
    for line in zlib.chunks(52) {
        let len = u8::try_from(line.len()).map_err(error)?;
        out.push(if len <= 26 { b'A' + len - 1 } else { b'a' + len - 27 });
        for group in line.chunks(4) {
            let mut bytes = [0; 4];
            bytes[..group.len()].copy_from_slice(group);
            let mut value = u32::from_be_bytes(bytes);
            let mut encoded = [0; 5];
            for digit in encoded.iter_mut().rev() {
                *digit = ALPHABET[(value % 85) as usize];
                value /= 85;
            }
            out.extend_from_slice(&encoded);
        }
        out.push(b'\n');
    }
    out.push(b'\n');
    Ok(())
}

/// Encodes one mbox per ordinal, with its replay base in schema metadata.
pub(crate) fn encode(replay_base: &str, patches: &[Vec<u8>]) -> Result<Vec<u8>, WorkspaceError> {
    if replay_base.is_empty() {
        return Err(WorkspaceError::JobRecordDescriptorInvalid);
    }
    let schema = Arc::new(Schema::new_with_metadata(
        vec![
            Field::new("ordinal", DataType::Int64, false),
            Field::new("patch", DataType::Binary, false),
        ],
        Metadata::from([("replay_base".to_owned(), replay_base.to_owned())]),
    ));
    let ordinals = (0..patches.len())
        .map(|i| i64::try_from(i).map(Some))
        .collect::<Result<Int64Array, _>>()
        .map_err(error)?;
    let columns: Vec<ArrayRef> = vec![
        Arc::new(ordinals),
        Arc::new(
            patches
                .iter()
                .map(|p| Some(p.as_slice()))
                .collect::<BinaryArray>(),
        ),
    ];
    let batch = RecordBatch::try_new(schema.clone(), columns).map_err(error)?;
    let properties = WriterProperties::builder()
        .set_compression(Compression::ZSTD(ZstdLevel::default()))
        .build();
    let mut bytes = Vec::new();
    let mut writer = ArrowWriter::try_new(&mut bytes, schema, Some(properties)).map_err(error)?;
    writer.write(&batch).map_err(error)?;
    writer.close().map_err(error)?;
    Ok(bytes)
}

/// Reads and validates the staged series in ordinal order.
pub(crate) fn decode(path: &Path) -> Result<(String, Vec<Vec<u8>>), WorkspaceError> {
    let builder = ParquetRecordBatchReaderBuilder::try_new(File::open(path).map_err(error)?).map_err(error)?;
    let schema = builder.schema();
    if schema.fields().len() != 2
        || schema.field(0) != &Field::new("ordinal", DataType::Int64, false)
        || schema.field(1) != &Field::new("patch", DataType::Binary, false)
    {
        return Err(WorkspaceError::JobRecordDescriptorInvalid);
    }
    let base = schema
        .metadata()
        .get("replay_base")
        .filter(|s| !s.is_empty())
        .cloned()
        .ok_or(WorkspaceError::JobRecordDescriptorInvalid)?;
    let mut patches = Vec::new();
    for batch in builder.build().map_err(error)? {
        let batch = batch.map_err(error)?;
        let ordinals = batch
            .column(0)
            .as_any()
            .downcast_ref::<Int64Array>()
            .ok_or(WorkspaceError::JobRecordDescriptorInvalid)?;
        let data = batch
            .column(1)
            .as_any()
            .downcast_ref::<BinaryArray>()
            .ok_or(WorkspaceError::JobRecordDescriptorInvalid)?;
        for i in 0..batch.num_rows() {
            if ordinals.is_null(i) || data.is_null(i) || usize::try_from(ordinals.value(i)).ok() != Some(patches.len())
            {
                return Err(WorkspaceError::JobRecordDescriptorInvalid);
            }
            patches.push(data.value(i).to_vec());
        }
    }
    Ok((base, patches))
}

fn error(error: impl std::error::Error + Send + Sync + 'static) -> WorkspaceError {
    WorkspaceError::JobRecord(Box::new(error))
}

#[cfg(test)]
mod tests {
    use jj_lib::diff_presentation::FileContent;
    use jj_lib::diff_presentation::unified::GitDiffPart;

    use super::{PatchFile, decode, encode, render};

    fn part(mode: Option<&'static str>, content: &[u8]) -> GitDiffPart {
        GitDiffPart {
            mode,
            hash: "1234567890".into(),
            content: FileContent {
                is_binary: false,
                contents: content.to_vec().into(),
            },
        }
    }

    #[test]
    fn renders_commit_message_and_parent_diff() {
        let files = [PatchFile {
            path: "source file".into(),
            before: part(Some("100644"), b"old\n"),
            after: part(Some("100644"), b"new\n"),
            before_id: "1234567890".into(),
            after_id: "abcdef1234".into(),
        }];
        let patch = render(
            "abc",
            "Alice <alice@example.invalid>",
            "Tue, 14 Nov 2023 22:13:20 +0000",
            "subject\n\nbody",
            &files,
        )
        .unwrap();
        let text = std::str::from_utf8(&patch).unwrap();
        assert!(text.contains("From: Alice <alice@example.invalid>\n"));
        assert!(text.contains("Subject: [PATCH] subject\n\nbody\n\n---\n"));
        assert!(text.contains("diff --git \"a/source file\" \"b/source file\"\n"));
        assert!(text.contains("@@ -1,1 +1,1 @@\n-old\n+new\n"));
    }

    #[test]
    fn binary_patches_replay_with_git_am() {
        use std::path::Path;
        use std::process::Command;

        fn git(dir: &Path, args: &[&str]) -> String {
            let output = Command::new("git")
                .current_dir(dir)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .args(["-c", "commit.gpgsign=false"])
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8(output.stdout).unwrap().trim().to_owned()
        }

        fn binary_part(mode: Option<&'static str>, bytes: &[u8]) -> GitDiffPart {
            let mut result = part(mode, bytes);
            result.content.is_binary = true;
            result
        }

        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        git(dir, &["init", "-q"]);
        git(dir, &["config", "user.name", "Test"]);
        git(dir, &["config", "user.email", "test@example.invalid"]);
        git(dir, &["commit", "--allow-empty", "-qm", "base"]);
        let large: Vec<u8> = (0..150_000_u32)
            .map(|i| (i.wrapping_mul(73) ^ (i >> 8)) as u8)
            .collect();
        let mut previous = Vec::new();
        let mut present = false;
        for (index, next) in [
            Some(large.as_slice()),
            Some(b"\0updated".as_slice()),
            Some(b"".as_slice()),
            None,
        ]
        .into_iter()
        .enumerate()
        {
            let before_id = if present {
                git(dir, &["rev-parse", "HEAD:binary"])
            } else {
                "0".repeat(40)
            };
            let bytes = next.unwrap_or_default();
            let after_id = if next.is_some() {
                std::fs::write(dir.join("blob"), bytes).unwrap();
                git(dir, &["hash-object", "-w", "blob"])
            } else {
                "0".repeat(40)
            };
            let file = PatchFile {
                path: "binary".into(),
                before: binary_part(present.then_some("100644"), &previous),
                after: binary_part(next.map(|_| "100644"), bytes),
                before_id,
                after_id,
            };
            let patch = render(
                "abc",
                "Alice <alice@example.invalid>",
                "Tue, 14 Nov 2023 22:13:20 +0000",
                "binary change",
                &[file],
            )
            .unwrap();
            let patch_path = dir.join("change.patch");
            std::fs::write(&patch_path, patch).unwrap();
            git(dir, &["am", patch_path.to_str().unwrap()]);
            if next.is_some() {
                assert_eq!(std::fs::read(dir.join("binary")).unwrap(), bytes, "step {index}");
            } else {
                assert!(!dir.join("binary").exists());
            }
            previous = bytes.to_vec();
            present = next.is_some();
        }
    }

    #[test]
    fn ordered_binary_patches_round_trip() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let patches = vec![vec![0, 255], b"second".to_vec()];
        std::fs::write(file.path(), encode("base", &patches).unwrap()).unwrap();
        assert_eq!(decode(file.path()).unwrap(), ("base".into(), patches));
    }
}
