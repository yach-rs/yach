//! Encoding of a committed accepted source tree.

use std::fs::File;
use std::path::Path;
use std::sync::Arc;

use arrow::array::{Array, ArrayRef, BinaryArray, Int64Array, StringArray};
use arrow::datatypes::{DataType, Field, Metadata, Schema};
use arrow::record_batch::RecordBatch;
use futures_util::StreamExt as _;
use jj_lib::backend::{BackendError, CommitId};
use jj_lib::conflicts::{MaterializedTreeValue, materialize_tree_value};
use jj_lib::object_id::ObjectId as _;
use jj_lib::repo::Repo as _;
use jj_lib::settings::UserSettings;
use parquet::arrow::ArrowWriter;
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use parquet::basic::{Compression, ZstdLevel};
use parquet::file::properties::WriterProperties;

use super::super::WorkspaceError;

/// One committed tree entry, including its Git mode.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct TreeFile {
    pub(crate) path: String,
    pub(crate) mode: u32,
    pub(crate) bytes: Vec<u8>,
}

/// Reads only entries belonging to the committed landing tree, never the checkout.
pub(in crate::project::workspace) async fn committed_files(
    settings: &UserSettings,
    mount: &Path,
    commit_id: &str,
) -> Result<Vec<TreeFile>, WorkspaceError> {
    let (_, repo) = super::super::jj::load_workspace_for_landing(settings, mount).await?;
    let id = CommitId::try_from_hex(commit_id).ok_or(WorkspaceError::RootGitCommitKeyInvalid)?;
    let commit = repo
        .store()
        .get_commit_async(&id)
        .await
        .map_err(backend_error)?;
    let tree = commit.tree();
    if tree.has_conflict() {
        return Err(WorkspaceError::LandingIncomplete);
    }
    let mut entries = tree.entries();
    let mut files = Vec::new();
    while let Some((path, value)) = entries.next().await {
        let value = materialize_tree_value(repo.store(), &path, value.map_err(backend_error)?, tree.labels())
            .await
            .map_err(backend_error)?;
        let (mode, bytes) = match value {
            MaterializedTreeValue::File(mut file) => {
                let mode = if file.executable { 0o100755 } else { 0o100644 };
                (mode, file.read_all(&path).await.map_err(backend_error)?)
            }
            MaterializedTreeValue::Symlink { target, .. } => (0o120000, target.into_bytes()),
            MaterializedTreeValue::GitSubmodule(id) => (0o160000, id.hex().into_bytes()),
            MaterializedTreeValue::AccessDenied(source) => return Err(WorkspaceError::Jj(source)),
            _ => return Err(WorkspaceError::LandingIncomplete),
        };
        files.push(TreeFile {
            path: path.as_internal_file_string().to_owned(),
            mode,
            bytes,
        });
    }
    Ok(files)
}

fn backend_error(source: BackendError) -> WorkspaceError {
    if matches!(source, BackendError::ObjectNotFound { .. }) {
        WorkspaceError::BackingObjectsMissing(Box::new(source))
    } else {
        WorkspaceError::Jj(Box::new(source))
    }
}

/// Encodes committed files and their owning commit identity.
pub(crate) fn encode(commit_id: &str, files: &[TreeFile]) -> Result<Vec<u8>, WorkspaceError> {
    if commit_id.is_empty() {
        return Err(WorkspaceError::JobRecordDescriptorInvalid);
    }
    let schema = Arc::new(Schema::new_with_metadata(
        vec![
            Field::new("path", DataType::Utf8, false),
            Field::new("mode", DataType::Int64, false),
            Field::new("bytes", DataType::Binary, false),
        ],
        Metadata::from([("commit_id".to_owned(), commit_id.to_owned())]),
    ));
    let columns: Vec<ArrayRef> = vec![
        Arc::new(
            files
                .iter()
                .map(|f| Some(f.path.as_str()))
                .collect::<StringArray>(),
        ),
        Arc::new(
            files
                .iter()
                .map(|f| Some(i64::from(f.mode)))
                .collect::<Int64Array>(),
        ),
        Arc::new(
            files
                .iter()
                .map(|f| Some(f.bytes.as_slice()))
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

/// Reads and validates a staged committed tree.
pub(crate) fn decode(path: &Path) -> Result<(String, Vec<TreeFile>), WorkspaceError> {
    let builder = ParquetRecordBatchReaderBuilder::try_new(File::open(path).map_err(error)?).map_err(error)?;
    let schema = builder.schema();
    if schema.fields().len() != 3
        || schema.field(0) != &Field::new("path", DataType::Utf8, false)
        || schema.field(1) != &Field::new("mode", DataType::Int64, false)
        || schema.field(2) != &Field::new("bytes", DataType::Binary, false)
    {
        return Err(WorkspaceError::JobRecordDescriptorInvalid);
    }
    let commit = schema
        .metadata()
        .get("commit_id")
        .filter(|s| !s.is_empty())
        .cloned()
        .ok_or(WorkspaceError::JobRecordDescriptorInvalid)?;
    let mut files = Vec::new();
    for batch in builder.build().map_err(error)? {
        let batch = batch.map_err(error)?;
        let paths = batch
            .column(0)
            .as_any()
            .downcast_ref::<StringArray>()
            .ok_or(WorkspaceError::JobRecordDescriptorInvalid)?;
        let modes = batch
            .column(1)
            .as_any()
            .downcast_ref::<Int64Array>()
            .ok_or(WorkspaceError::JobRecordDescriptorInvalid)?;
        let data = batch
            .column(2)
            .as_any()
            .downcast_ref::<BinaryArray>()
            .ok_or(WorkspaceError::JobRecordDescriptorInvalid)?;
        for i in 0..batch.num_rows() {
            if paths.is_null(i) || modes.is_null(i) || data.is_null(i) {
                return Err(WorkspaceError::JobRecordDescriptorInvalid);
            }
            files.push(TreeFile {
                path: paths.value(i).into(),
                mode: u32::try_from(modes.value(i)).map_err(error)?,
                bytes: data.value(i).to_vec(),
            });
        }
    }
    Ok((commit, files))
}

fn error(error: impl std::error::Error + Send + Sync + 'static) -> WorkspaceError {
    WorkspaceError::JobRecord(Box::new(error))
}

#[cfg(test)]
mod tests {
    use super::{TreeFile, decode, encode};

    #[test]
    fn committed_entries_round_trip() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let files = vec![TreeFile {
            path: "src/main".into(),
            mode: 0o100755,
            bytes: vec![0, 255],
        }];
        std::fs::write(file.path(), encode("commit", &files).unwrap()).unwrap();
        assert_eq!(decode(file.path()).unwrap(), ("commit".into(), files));
    }
}
