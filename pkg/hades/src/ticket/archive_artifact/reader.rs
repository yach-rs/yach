//! Private artifact reader.

use std::path::Path;

use super::artifact::{self, ArtifactError, PrivateArtifact};
use super::index::ArchiveIndex;

/// Read the indexed private archive without consulting execution records or live data.
pub(super) fn read(
    root: &Path,
    ticket_id: &str,
    project_id: &str,
    index: &ArchiveIndex,
) -> Result<PrivateArtifact, ArtifactError> {
    let (detail, location) = artifact::read(root, ticket_id)?;
    if detail.ticket.project_id != project_id
        || location.digest != index.digest
        || location.path.file_name() != Some(std::ffi::OsStr::new(&index.locator))
    {
        return Err(ArtifactError::Invalid);
    }
    Ok(detail)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::Arc;

    use arrow::datatypes::Schema;
    use arrow::record_batch::RecordBatch;
    use parquet::arrow::ArrowWriter;
    use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;

    use super::super::artifact::{self, ArtifactError, FieldRow, PrivateArtifact, TicketRow};
    use super::super::index::{ArchiveIndex, PurgeProgress};
    use super::read;

    fn fixture() -> PrivateArtifact {
        PrivateArtifact {
            ticket: TicketRow {
                id: "ticket-1".into(),
                project_id: "project-1".into(),
                title: "Archived".into(),
                final_state: "completed".into(),
                current_stage: 1,
            },
            fields: vec![FieldRow {
                name: "issue".into(),
                schema: serde_json::json!({}),
                value: serde_json::json!("value"),
            }],
            shapes: vec![],
            reopen_history: vec![],
            provenance: vec![],
            receipts: vec![],
            tasks: vec![],
            stage_plans: vec![],
            reviews: vec![],
            builds: vec![],
            documents: vec![],
            gallery: vec![],
            chats: vec![],
            patches: vec![],
            accepted_tree: None,
        }
    }

    #[test]
    fn reads_indexed_detail_without_an_execution_record() {
        let root = tempfile::tempdir().unwrap();
        let location = artifact::adopt_or_write(root.path(), &fixture()).unwrap();
        let index = ArchiveIndex {
            locator: location
                .path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
            digest: location.digest,
            change_id: "change".into(),
            progress: PurgeProgress::default(),
        };
        let detail = read(root.path(), "ticket-1", "project-1", &index).unwrap();
        assert_eq!(detail.ticket.final_state, "completed");
        assert_eq!(detail.fields[0].value, serde_json::json!("value"));
        assert!(detail.patches.is_empty());
    }

    #[test]
    fn rejects_identity_index_mismatch_and_truncation() {
        let root = tempfile::tempdir().unwrap();
        let location = artifact::adopt_or_write(root.path(), &fixture()).unwrap();
        let mut index = ArchiveIndex {
            locator: location
                .path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
            digest: location.digest,
            change_id: "change".into(),
            progress: PurgeProgress::default(),
        };
        assert!(matches!(
            read(root.path(), "ticket-1", "other", &index),
            Err(ArtifactError::Invalid)
        ));
        assert!(read(root.path(), "other", "project-1", &index).is_err());
        index.digest = "wrong".into();
        assert!(matches!(
            read(root.path(), "ticket-1", "project-1", &index),
            Err(ArtifactError::Invalid)
        ));
        index.digest = artifact::read(root.path(), "ticket-1").unwrap().1.digest;
        index.locator = "other".into();
        assert!(matches!(
            read(root.path(), "ticket-1", "project-1", &index),
            Err(ArtifactError::Invalid)
        ));
        index.locator = location
            .path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        fs::write(&location.path, b"PAR1").unwrap();
        assert!(read(root.path(), "ticket-1", "project-1", &index).is_err());
        fs::remove_file(&location.path).unwrap();
        assert!(read(root.path(), "ticket-1", "project-1", &index).is_err());
    }

    #[test]
    fn rejects_an_unknown_artifact_version() {
        let root = tempfile::tempdir().unwrap();
        let location = artifact::adopt_or_write(root.path(), &fixture()).unwrap();
        let index = ArchiveIndex {
            locator: location
                .path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
            digest: location.digest,
            change_id: "change".into(),
            progress: PurgeProgress::default(),
        };
        let mut reader = ParquetRecordBatchReaderBuilder::try_new(fs::File::open(&location.path).unwrap())
            .unwrap()
            .build()
            .unwrap();
        let batch = reader.next().unwrap().unwrap();
        let original = batch.schema();
        let mut metadata = original.metadata().clone();
        metadata.insert("yach.ticket_archive.schema_version".to_owned(), "999".to_owned());
        let schema = Arc::new(Schema::new_with_metadata(original.fields().clone(), metadata));
        let batch = RecordBatch::try_new(schema.clone(), batch.columns().to_vec()).unwrap();
        let mut writer = ArrowWriter::try_new(fs::File::create(&location.path).unwrap(), schema, None).unwrap();
        writer.write(&batch).unwrap();
        writer.close().unwrap();
        assert!(matches!(
            read(root.path(), "ticket-1", "project-1", &index),
            Err(ArtifactError::Invalid)
        ));
    }
}
