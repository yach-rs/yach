//! Reduced collaborator artifact.

use std::io::{Seek, SeekFrom, Write};
use std::path::{Component, Path};
use std::sync::Arc;

use arrow::array::{Array, ArrayRef, BinaryArray, Int64Array, StringArray};
use arrow::datatypes::{DataType, Field, Metadata, Schema};
use arrow::record_batch::RecordBatch;
use parquet::arrow::{ArrowWriter, arrow_reader::ParquetRecordBatchReaderBuilder};
use parquet::basic::{Compression, ZstdLevel};
use parquet::file::properties::WriterProperties;
use serde::{Deserialize, Serialize};

use super::artifact::Availability;
use super::index::ArchiveIndex;
use super::reader;
use crate::labels::ticket_archive_share as labels;

/// Format identifier distinct from private and legacy execution artifacts.
pub(crate) const FORMAT_VERSION: u32 = 1041;
const VERSION: &str = "yach.collaborator_archive.schema_version";
const PROJECT: &str = "yach.collaborator_archive.project_id";
const TICKET: &str = "yach.collaborator_archive.ticket_id";
const DIGEST: &str = "yach.collaborator_archive.content_digest";

/// The artifact could not be read or validated.
#[derive(Debug, thiserror::Error)]
pub(crate) enum CollaboratorError {
    #[error("{}", labels::INVALID)]
    Invalid,
    #[error("{}", labels::VERSION)]
    Version,
    #[error("{}", labels::IDENTITY)]
    Identity,
    #[error("{}", labels::DIGEST)]
    Digest,
    #[error("{}: {}", labels::ENCODING, .0)]
    Io(#[from] std::io::Error),
    #[error("{}: {}", labels::ENCODING, .0)]
    Arrow(#[from] arrow::error::ArrowError),
    #[error("{}: {}", labels::ENCODING, .0)]
    Parquet(#[from] parquet::errors::ParquetError),
    #[error("{}: {}", labels::ENCODING, .0)]
    Json(#[from] serde_json::Error),
}

/// Only the sections authorized for a collaborator.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CollaboratorArtifact {
    pub project_id: String,
    pub ticket_id: String,
    pub title: String,
    pub patches: Vec<CollaboratorPatches>,
    pub accepted_tree: Option<CollaboratorTree>,
    pub tasks: Vec<CollaboratorTask>,
    pub documents: Vec<CollaboratorDocument>,
}

#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CollaboratorPatches {
    pub stage: u32,
    pub stage_name: Option<String>,
    pub replay_base: String,
    pub patches: Vec<Vec<u8>>,
}
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CollaboratorTree {
    pub commit_id: String,
    pub files: Vec<CollaboratorFile>,
}
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CollaboratorFile {
    pub path: String,
    pub mode: u32,
    /// File content, symlink target, or the recorded hexadecimal commit ID for a gitlink.
    pub bytes: Vec<u8>,
}
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CollaboratorTask {
    pub id: String,
    pub stage: Option<u32>,
    pub title: String,
    pub fields: serde_json::Value,
    pub progress: String,
    pub dependencies: Vec<String>,
    pub created_at: i64,
    pub updated_at: i64,
}
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CollaboratorDocument {
    pub id: String,
    pub title: String,
    pub version: i64,
    pub created_at: i64,
    pub content: Vec<u8>,
}

/// Construct from the verified indexed private archive, never from live sources.
pub(super) fn build(
    root: &Path,
    ticket_id: &str,
    project_id: &str,
    index: &ArchiveIndex,
) -> Result<CollaboratorArtifact, CollaboratorError> {
    let source = reader::read(root, ticket_id, project_id, index).map_err(|_| CollaboratorError::Invalid)?;
    let shape = source.shapes.iter().max_by_key(|shape| shape.revision);
    let stage_names: std::collections::HashMap<u32, String> = shape
        .and_then(|shape| shape.shape.get("entries"))
        .and_then(|entries| entries.as_array())
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let stage = u32::try_from(entry.get("stageNumber")?.as_u64()?).ok()?;
            let definition = entry.get("definition")?;
            let name = definition
                .get("stage")
                .and_then(|stage| stage.get("stage"))
                .and_then(|stage| stage.get("name"))
                .or_else(|| {
                    definition
                        .get("publication")
                        .and_then(|publication| publication.get("name"))
                })?
                .as_str()?;
            Some((stage, name.to_owned()))
        })
        .collect();
    let patches = source
        .patches
        .into_iter()
        .filter_map(|row| match row.series {
            Availability::Present(series) => Some(CollaboratorPatches {
                stage: row.stage,
                stage_name: stage_names.get(&row.stage).cloned(),
                replay_base: series.replay_base,
                patches: series.patches,
            }),
            Availability::Absent { .. } => None,
        })
        .collect();
    let accepted_tree = match source.accepted_tree {
        Some(Availability::Present(tree)) => Some(CollaboratorTree {
            commit_id: tree.commit_id,
            files: tree
                .files
                .into_iter()
                .map(|file| CollaboratorFile {
                    path: file.path,
                    mode: file.mode,
                    bytes: file.bytes,
                })
                .collect(),
        }),
        _ => None,
    };
    let tasks = source
        .tasks
        .into_iter()
        .map(|task| CollaboratorTask {
            id: task.id,
            stage: task.stage,
            title: task.title,
            fields: task.fields,
            progress: task.progress,
            dependencies: task.dependencies,
            created_at: task.created_at,
            updated_at: task.updated_at,
        })
        .collect();
    let documents = source
        .documents
        .into_iter()
        .filter_map(|doc| {
            doc.versions
                .into_iter()
                .max_by_key(|version| version.version)
                .map(|version| CollaboratorDocument {
                    id: doc.id,
                    title: doc.title,
                    version: version.version,
                    created_at: version.created_at,
                    content: version.content,
                })
        })
        .collect();
    let value = CollaboratorArtifact {
        project_id: source.ticket.project_id,
        ticket_id: source.ticket.id,
        title: source.ticket.title,
        patches,
        accepted_tree,
        tasks,
        documents,
    };
    validate(&value, project_id, ticket_id)?;
    Ok(value)
}

/// Validate the typed handoff and safe, unambiguous tree paths.
pub(crate) fn validate(
    value: &CollaboratorArtifact,
    project_id: &str,
    ticket_id: &str,
) -> Result<(), CollaboratorError> {
    if project_id.is_empty() || ticket_id.is_empty() || value.project_id != project_id || value.ticket_id != ticket_id {
        return Err(CollaboratorError::Identity);
    }
    if value
        .patches
        .iter()
        .any(|series| series.replay_base.is_empty())
    {
        return Err(CollaboratorError::Invalid);
    }
    if let Some(tree) = &value.accepted_tree {
        let mut paths = std::collections::HashSet::new();
        if tree.commit_id.is_empty()
            || tree.files.iter().any(|file| {
                file.path.is_empty()
                    || !Path::new(&file.path)
                        .components()
                        .all(|part| matches!(part, Component::Normal(_)))
                    || !paths.insert(&file.path)
                    || !matches!(file.mode, 0o100644 | 0o100755 | 0o120000 | 0o160000)
            })
        {
            return Err(CollaboratorError::Invalid);
        }
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
struct Row {
    section: String,
    ordinal: i64,
    parent: Option<String>,
    metadata: String,
    payload: Option<Vec<u8>>,
}

fn row<T: Serialize>(
    section: &str,
    ordinal: usize,
    parent: Option<String>,
    value: &T,
    payload: Option<Vec<u8>>,
) -> Result<Row, CollaboratorError> {
    Ok(Row {
        section: section.into(),
        ordinal: ordinal as i64,
        parent,
        metadata: serde_json::to_string(value)?,
        payload,
    })
}

fn rows(value: &CollaboratorArtifact) -> Result<Vec<Row>, CollaboratorError> {
    let mut rows = vec![row(
        "ticket",
        0,
        None,
        &(
            value.project_id.as_str(),
            value.ticket_id.as_str(),
            value.title.as_str(),
        ),
        None,
    )?];
    for (i, series) in value.patches.iter().enumerate() {
        let mut metadata = series.clone();
        metadata.patches.clear();
        rows.push(row("patch_series", i, None, &metadata, None)?);
        for (j, patch) in series.patches.iter().enumerate() {
            rows.push(row("patch", j, Some(i.to_string()), &(), Some(patch.clone()))?);
        }
    }
    if let Some(tree) = &value.accepted_tree {
        let mut metadata = tree.clone();
        metadata.files.clear();
        rows.push(row("tree", 0, None, &metadata, None)?);
        for (i, file) in tree.files.iter().enumerate() {
            let mut metadata = file.clone();
            metadata.bytes.clear();
            rows.push(row(
                "tree_file",
                i,
                Some("0".into()),
                &metadata,
                Some(file.bytes.clone()),
            )?);
        }
    }
    for (i, task) in value.tasks.iter().enumerate() {
        rows.push(row("task", i, None, task, None)?);
    }
    for (i, doc) in value.documents.iter().enumerate() {
        let mut metadata = doc.clone();
        metadata.content.clear();
        rows.push(row("document", i, None, &metadata, Some(doc.content.clone()))?);
    }
    Ok(rows)
}

fn digest(rows: &[Row]) -> String {
    let mut hash = blake3::Hasher::new();
    for row in rows {
        for value in [
            Some(row.section.as_bytes()),
            Some(row.ordinal.to_le_bytes().as_slice()),
            row.parent.as_deref().map(str::as_bytes),
            Some(row.metadata.as_bytes()),
            row.payload.as_deref(),
        ] {
            match value {
                Some(value) => {
                    hash.update(&[1]);
                    hash.update(&(value.len() as u64).to_le_bytes());
                    hash.update(value);
                }
                None => {
                    hash.update(&[0]);
                }
            }
        }
    }
    hash.finalize().to_hex().to_string()
}

fn fields() -> Vec<Field> {
    vec![
        Field::new("section", DataType::Utf8, false),
        Field::new("ordinal", DataType::Int64, false),
        Field::new("parent", DataType::Utf8, true),
        Field::new("metadata", DataType::Utf8, false),
        Field::new("payload", DataType::Binary, true),
    ]
}

/// Encode an independent Zstandard-compressed Parquet artifact.
pub(crate) fn encode(value: &CollaboratorArtifact) -> Result<Vec<u8>, CollaboratorError> {
    validate(value, &value.project_id, &value.ticket_id)?;
    let rows = rows(value)?;
    let metadata = Metadata::from([
        (VERSION.to_owned(), FORMAT_VERSION.to_string()),
        (PROJECT.to_owned(), value.project_id.to_owned()),
        (TICKET.to_owned(), value.ticket_id.to_owned()),
        (DIGEST.to_owned(), digest(&rows)),
    ]);
    let schema = Arc::new(Schema::new_with_metadata(fields(), metadata));
    let columns: Vec<ArrayRef> = vec![
        Arc::new(
            rows.iter()
                .map(|r| Some(r.section.as_str()))
                .collect::<StringArray>(),
        ),
        Arc::new(rows.iter().map(|r| Some(r.ordinal)).collect::<Int64Array>()),
        Arc::new(
            rows.iter()
                .map(|r| r.parent.as_deref())
                .collect::<StringArray>(),
        ),
        Arc::new(
            rows.iter()
                .map(|r| Some(r.metadata.as_str()))
                .collect::<StringArray>(),
        ),
        Arc::new(
            rows.iter()
                .map(|r| r.payload.as_deref())
                .collect::<BinaryArray>(),
        ),
    ];
    let batch = RecordBatch::try_new(schema.clone(), columns)?;
    let properties = WriterProperties::builder()
        .set_compression(Compression::ZSTD(ZstdLevel::default()))
        .build();
    let mut output = Vec::new();
    let mut writer = ArrowWriter::try_new(&mut output, schema, Some(properties))?;
    writer.write(&batch)?;
    writer.close()?;
    Ok(output)
}

/// Decode a self-identifying collaborator artifact without a live ticket.
pub(crate) fn decode(bytes: &[u8], version: u32) -> Result<CollaboratorArtifact, CollaboratorError> {
    if version != FORMAT_VERSION {
        return Err(CollaboratorError::Version);
    }
    let mut file = tempfile::tempfile()?;
    file.write_all(bytes)?;
    file.seek(SeekFrom::Start(0))?;
    let builder = ParquetRecordBatchReaderBuilder::try_new(file)?;
    let schema = builder.schema();
    let metadata = schema.metadata();
    if metadata.get(VERSION).map(String::as_str) != Some("1041") {
        return Err(CollaboratorError::Version);
    }
    if schema
        .fields()
        .iter()
        .map(|field| field.as_ref())
        .ne(fields().iter())
        || metadata.len() != 4
    {
        return Err(CollaboratorError::Invalid);
    }
    let project = metadata
        .get(PROJECT)
        .cloned()
        .ok_or(CollaboratorError::Identity)?;
    let ticket = metadata
        .get(TICKET)
        .cloned()
        .ok_or(CollaboratorError::Identity)?;
    let expected_digest = metadata
        .get(DIGEST)
        .cloned()
        .ok_or(CollaboratorError::Digest)?;
    let mut decoded = Vec::new();
    for batch in builder.build()? {
        let batch = batch?;
        let section = batch
            .column(0)
            .as_any()
            .downcast_ref::<StringArray>()
            .ok_or(CollaboratorError::Invalid)?;
        let ordinal = batch
            .column(1)
            .as_any()
            .downcast_ref::<Int64Array>()
            .ok_or(CollaboratorError::Invalid)?;
        let parent = batch
            .column(2)
            .as_any()
            .downcast_ref::<StringArray>()
            .ok_or(CollaboratorError::Invalid)?;
        let metadata = batch
            .column(3)
            .as_any()
            .downcast_ref::<StringArray>()
            .ok_or(CollaboratorError::Invalid)?;
        let payload = batch
            .column(4)
            .as_any()
            .downcast_ref::<BinaryArray>()
            .ok_or(CollaboratorError::Invalid)?;
        for i in 0..batch.num_rows() {
            if section.is_null(i) || ordinal.is_null(i) || metadata.is_null(i) {
                return Err(CollaboratorError::Invalid);
            }
            decoded.push(Row {
                section: section.value(i).into(),
                ordinal: ordinal.value(i),
                parent: (!parent.is_null(i)).then(|| parent.value(i).to_owned()),
                metadata: metadata.value(i).into(),
                payload: (!payload.is_null(i)).then(|| payload.value(i).to_vec()),
            });
        }
    }
    if digest(&decoded) != expected_digest {
        return Err(CollaboratorError::Digest);
    }
    let first = decoded.first().ok_or(CollaboratorError::Invalid)?;
    let (actual_project, actual_ticket, title): (String, String, String) = serde_json::from_str(&first.metadata)?;
    let mut value = CollaboratorArtifact {
        project_id: actual_project,
        ticket_id: actual_ticket,
        title,
        patches: Vec::new(),
        accepted_tree: None,
        tasks: Vec::new(),
        documents: Vec::new(),
    };
    for row in decoded.iter().skip(1) {
        match row.section.as_str() {
            "patch_series" => value.patches.push(serde_json::from_str(&row.metadata)?),
            "patch" => {
                let index: usize = row
                    .parent
                    .as_deref()
                    .ok_or(CollaboratorError::Invalid)?
                    .parse()
                    .map_err(|_| CollaboratorError::Invalid)?;
                value
                    .patches
                    .get_mut(index)
                    .ok_or(CollaboratorError::Invalid)?
                    .patches
                    .push(row.payload.clone().ok_or(CollaboratorError::Invalid)?);
            }
            "tree" => {
                if value.accepted_tree.is_some() {
                    return Err(CollaboratorError::Invalid);
                }
                value.accepted_tree = Some(serde_json::from_str(&row.metadata)?);
            }
            "tree_file" => {
                let mut file: CollaboratorFile = serde_json::from_str(&row.metadata)?;
                file.bytes = row.payload.clone().ok_or(CollaboratorError::Invalid)?;
                value
                    .accepted_tree
                    .as_mut()
                    .ok_or(CollaboratorError::Invalid)?
                    .files
                    .push(file);
            }
            "task" => value.tasks.push(serde_json::from_str(&row.metadata)?),
            "document" => {
                let mut doc: CollaboratorDocument = serde_json::from_str(&row.metadata)?;
                doc.content = row.payload.clone().ok_or(CollaboratorError::Invalid)?;
                value.documents.push(doc);
            }
            _ => return Err(CollaboratorError::Invalid),
        }
    }
    validate(&value, &project, &ticket)?;
    if rows(&value)? != decoded {
        return Err(CollaboratorError::Invalid);
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_reject_identity_version_and_corruption() {
        let value = CollaboratorArtifact {
            project_id: "project".into(),
            ticket_id: "ticket".into(),
            title: "title".into(),
            patches: vec![CollaboratorPatches {
                stage: 1,
                stage_name: Some("plan".into()),
                replay_base: "base".into(),
                patches: vec![b"patch".to_vec()],
            }],
            accepted_tree: None,
            tasks: vec![],
            documents: vec![],
        };
        let bytes = encode(&value).unwrap();
        let decoded = decode(&bytes, FORMAT_VERSION).unwrap();
        assert!(decoded.accepted_tree.is_none());
        assert_eq!(decoded.patches[0].patches[0], b"patch");
        assert!(decode(&bytes, 6).is_err());
        assert!(validate(&decoded, "other", "ticket").is_err());
        assert!(validate(&decoded, "project", "other").is_err());
        assert!(decode(b"ciphertext", FORMAT_VERSION).is_err());
    }

    #[test]
    fn committed_gitlink_round_trips_and_invalid_entries_are_rejected() {
        let commit = b"0123456789abcdef0123456789abcdef01234567";
        let mut value = CollaboratorArtifact {
            project_id: "project".into(),
            ticket_id: "ticket".into(),
            title: "title".into(),
            patches: vec![],
            accepted_tree: Some(CollaboratorTree {
                commit_id: "accepted-commit".into(),
                files: vec![
                    CollaboratorFile {
                        path: "src/main.rs".into(),
                        mode: 0o100644,
                        bytes: b"committed file".to_vec(),
                    },
                    CollaboratorFile {
                        path: "vendor/dependency".into(),
                        mode: 0o160000,
                        bytes: commit.to_vec(),
                    },
                ],
            }),
            tasks: vec![],
            documents: vec![],
        };
        let opened = decode(&encode(&value).unwrap(), FORMAT_VERSION).unwrap();
        let tree = opened.accepted_tree.unwrap();
        assert_eq!(tree.commit_id, "accepted-commit");
        assert_eq!(tree.files.len(), 2);
        assert_eq!(tree.files[0].bytes, b"committed file");
        assert_eq!(tree.files[1].path, "vendor/dependency");
        assert_eq!(tree.files[1].mode, 0o160000);
        assert_eq!(tree.files[1].bytes.as_slice(), commit.as_slice());

        let file = &mut value.accepted_tree.as_mut().unwrap().files[1];
        file.mode = 0o040000;
        assert!(encode(&value).is_err());
        let file = &mut value.accepted_tree.as_mut().unwrap().files[1];
        file.mode = 0o160000;
        file.path = "../dependency".into();
        assert!(encode(&value).is_err());
    }
}
