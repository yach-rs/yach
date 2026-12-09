//! Versioned, private ticket artifact and crash-safe local persistence.

use std::fs::{self, File};
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use arrow::array::{Array, ArrayRef, BinaryArray, Int64Array, StringArray};
use arrow::datatypes::{DataType, Field, Metadata, Schema};
use arrow::record_batch::RecordBatch;
use parquet::arrow::ArrowWriter;
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use parquet::basic::{Compression, ZstdLevel};
use parquet::file::properties::WriterProperties;
use serde::{Deserialize, Serialize};

use crate::labels::ticket_archive_artifact as labels;

const VERSION: &str = "1";
const VERSION_KEY: &str = "yach.ticket_archive.schema_version";
const ID_KEY: &str = "yach.ticket_archive.ticket_id";
const DIGEST_KEY: &str = "yach.ticket_archive.content_digest";

#[derive(Debug, thiserror::Error)]
pub(super) enum ArtifactError {
    #[error("{}", labels::INVALID)]
    Invalid,
    #[error("{}: {}", labels::IO, .0)]
    Io(#[from] std::io::Error),
    #[error("{}: {}", labels::ENCODING, .0)]
    Arrow(#[from] arrow::error::ArrowError),
    #[error("{}: {}", labels::ENCODING, .0)]
    Parquet(#[from] parquet::errors::ParquetError),
    #[error("{}: {}", labels::ENCODING, .0)]
    Json(#[from] serde_json::Error),
}

/// Explicit archive sections; no live authority or gate decision records belong here.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PrivateArtifact {
    pub ticket: TicketRow,
    pub fields: Vec<FieldRow>,
    pub shapes: Vec<ShapeRow>,
    pub reopen_history: Vec<ReopenRow>,
    pub provenance: Vec<ProvenanceRow>,
    pub receipts: Vec<ReceiptRow>,
    pub tasks: Vec<TaskRow>,
    pub stage_plans: Vec<StagePlanRow>,
    pub reviews: Vec<ReviewRow>,
    pub builds: Vec<BuildRow>,
    pub documents: Vec<DocumentRow>,
    pub gallery: Vec<GalleryRow>,
    pub chats: Vec<ChatRow>,
    pub patches: Vec<PatchSeriesRow>,
    pub accepted_tree: Option<Availability<AcceptedTree>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct TicketRow {
    pub id: String,
    pub project_id: String,
    pub title: String,
    pub final_state: String,
    pub current_stage: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct FieldRow {
    pub name: String,
    pub schema: serde_json::Value,
    pub value: serde_json::Value,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct ShapeRow {
    pub revision: i64,
    pub created_at: Option<i64>,
    pub shape: serde_json::Value,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct ReopenRow {
    pub stage: u32,
    pub reason: String,
    pub created_at: Option<i64>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct ProvenanceRow {
    pub stage: u32,
    pub takeoff_branch: Option<String>,
    pub takeoff_commit: Option<String>,
    pub branch_override: Option<String>,
    pub landing_destination_override: Option<String>,
    pub merge_back_destination: Option<String>,
    pub merge_back_outcome: Option<String>,
    pub returned_commit: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct ReceiptRow {
    pub stage: u32,
    pub provider: String,
    pub destination: String,
    pub outcome: String,
    pub items: Vec<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct TaskRow {
    pub id: String,
    pub stage: Option<u32>,
    pub title: String,
    pub fields: serde_json::Value,
    pub progress: String,
    pub dependencies: Vec<String>,
    pub created_at: i64,
    pub updated_at: i64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct StagePlanRow {
    pub stage: u32,
    pub plan: serde_json::Value,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct ReviewRow {
    pub id: String,
    pub stage: Option<u32>,
    pub request: String,
    pub result: String,
    pub findings: serde_json::Value,
    pub attempts: serde_json::Value,
    pub created_at: i64,
    pub finalized_at: Option<i64>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct BuildRow {
    pub id: String,
    pub stage: Option<u32>,
    pub name: String,
    pub outcome: String,
    pub exit_code: Option<i32>,
    pub started_at: i64,
    pub finished_at: i64,
    pub logs: Option<Availability<BuildLogs>>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct BuildLogs {
    #[serde(skip)]
    pub stdout: Option<Vec<u8>>,
    #[serde(skip)]
    pub stderr: Option<Vec<u8>>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) enum Availability<T> {
    Present(T),
    Absent { reason: String },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct DocumentRow {
    pub id: String,
    pub title: String,
    pub versions: Vec<DocumentVersionRow>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct DocumentVersionRow {
    pub version: i64,
    #[serde(skip)]
    pub content: Vec<u8>,
    pub created_at: i64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct GalleryRow {
    pub id: String,
    pub label: String,
    pub caption: String,
    #[serde(skip)]
    pub image: Vec<u8>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct ChatRow {
    pub id: String,
    pub parent_id: Option<String>,
    pub recovery: bool,
    pub provider: String,
    pub session_metadata: serde_json::Value,
    pub messages: Vec<ChatEventRow>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct ChatEventRow {
    pub kind: ChatEventKind,
    pub position: i64,
    pub timestamp: Option<i64>,
    pub content: serde_json::Value,
    #[serde(skip)]
    pub attachments: Vec<Vec<u8>>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) enum ChatEventKind {
    Message,
    ToolActivity,
    Question,
    Permission,
    ElicitationAnswer,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct PatchSeriesRow {
    pub stage: u32,
    pub execution_id: String,
    pub series: Availability<PatchSeries>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct PatchSeries {
    pub replay_base: String,
    #[serde(skip)]
    pub patches: Vec<Vec<u8>>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct AcceptedTree {
    pub commit_id: String,
    pub files: Vec<TreeFile>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct TreeFile {
    pub path: String,
    pub mode: u32,
    #[serde(skip)]
    pub bytes: Vec<u8>,
}

/// Verified file identity and the digest of its serialized content.
pub(super) struct ArtifactLocation {
    pub path: PathBuf,
    pub digest: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Row {
    section: String,
    ordinal: i64,
    parent: Option<String>,
    metadata: String,
    payload: Option<Vec<u8>>,
}

fn push<T: Serialize>(rows: &mut Vec<Row>, section: &str, ordinal: usize, value: &T) -> Result<(), ArtifactError> {
    rows.push(Row {
        section: section.into(),
        ordinal: ordinal as i64,
        parent: None,
        metadata: serde_json::to_string(value)?,
        payload: None,
    });
    Ok(())
}

fn bytes(rows: &mut Vec<Row>, section: &str, parent: String, ordinal: usize, payload: &[u8]) {
    rows.push(Row {
        section: section.into(),
        ordinal: ordinal as i64,
        parent: Some(parent),
        metadata: "null".into(),
        payload: Some(payload.to_vec()),
    });
}

fn rows_for(a: &PrivateArtifact) -> Result<Vec<Row>, ArtifactError> {
    let mut rows = Vec::new();
    push(&mut rows, "ticket", 0, &a.ticket)?;
    macro_rules! section {
        ($name:literal, $values:expr) => {
            for (i, value) in $values.iter().enumerate() {
                push(&mut rows, $name, i, value)?;
            }
        };
    }
    section!("field", a.fields);
    section!("shape", a.shapes);
    section!("reopen", a.reopen_history);
    section!("provenance", a.provenance);
    section!("receipt", a.receipts);
    section!("task", a.tasks);
    section!("stage_plan", a.stage_plans);
    section!("review", a.reviews);
    section!("build", a.builds);
    section!("document", a.documents);
    section!("gallery", a.gallery);
    section!("chat", a.chats);
    section!("patch_series", a.patches);
    if let Some(tree) = &a.accepted_tree {
        push(&mut rows, "tree", 0, tree)?;
    }
    for (i, build) in a.builds.iter().enumerate() {
        if let Some(Availability::Present(logs)) = &build.logs {
            if let Some(data) = &logs.stdout {
                bytes(&mut rows, "stdout", i.to_string(), 0, data);
            }
            if let Some(data) = &logs.stderr {
                bytes(&mut rows, "stderr", i.to_string(), 0, data);
            }
        }
    }
    for (i, doc) in a.documents.iter().enumerate() {
        for (j, version) in doc.versions.iter().enumerate() {
            bytes(&mut rows, "document_content", i.to_string(), j, &version.content);
        }
    }
    for (i, image) in a.gallery.iter().enumerate() {
        bytes(&mut rows, "image", i.to_string(), 0, &image.image);
    }
    for (i, chat) in a.chats.iter().enumerate() {
        for (j, event) in chat.messages.iter().enumerate() {
            for (k, attachment) in event.attachments.iter().enumerate() {
                bytes(
                    &mut rows,
                    "attachment",
                    [i.to_string(), j.to_string()].join(":"),
                    k,
                    attachment,
                );
            }
        }
    }
    for (i, series) in a.patches.iter().enumerate() {
        if let Availability::Present(series) = &series.series {
            for (j, patch) in series.patches.iter().enumerate() {
                bytes(&mut rows, "patch", i.to_string(), j, patch);
            }
        }
    }
    if let Some(Availability::Present(tree)) = &a.accepted_tree {
        for (i, file) in tree.files.iter().enumerate() {
            bytes(&mut rows, "tree_file", "0".into(), i, &file.bytes);
        }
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

fn decode(rows: &[Row]) -> Result<PrivateArtifact, ArtifactError> {
    fn entries<T: serde::de::DeserializeOwned>(rows: &[Row], section: &str) -> Result<Vec<T>, ArtifactError> {
        rows.iter()
            .filter(|r| r.section == section)
            .enumerate()
            .map(|(i, row)| {
                if row.ordinal != i as i64 || row.parent.is_some() || row.payload.is_some() {
                    return Err(ArtifactError::Invalid);
                }
                Ok(serde_json::from_str(&row.metadata)?)
            })
            .collect()
    }
    let mut tickets: Vec<TicketRow> = entries(rows, "ticket")?;
    if tickets.len() != 1 {
        return Err(ArtifactError::Invalid);
    }
    let mut trees: Vec<Availability<AcceptedTree>> = entries(rows, "tree")?;
    if trees.len() > 1 {
        return Err(ArtifactError::Invalid);
    }
    let mut a = PrivateArtifact {
        ticket: tickets.remove(0),
        fields: entries(rows, "field")?,
        shapes: entries(rows, "shape")?,
        reopen_history: entries(rows, "reopen")?,
        provenance: entries(rows, "provenance")?,
        receipts: entries(rows, "receipt")?,
        tasks: entries(rows, "task")?,
        stage_plans: entries(rows, "stage_plan")?,
        reviews: entries(rows, "review")?,
        builds: entries(rows, "build")?,
        documents: entries(rows, "document")?,
        gallery: entries(rows, "gallery")?,
        chats: entries(rows, "chat")?,
        patches: entries(rows, "patch_series")?,
        accepted_tree: trees.pop(),
    };
    for row in rows.iter().filter(|r| r.payload.is_some()) {
        let parent = row.parent.as_deref().ok_or(ArtifactError::Invalid)?;
        let mut indices = parent.split(':');
        let i: usize = indices
            .next()
            .ok_or(ArtifactError::Invalid)?
            .parse()
            .map_err(|_| ArtifactError::Invalid)?;
        let n: usize = row.ordinal.try_into().map_err(|_| ArtifactError::Invalid)?;
        let data = row.payload.clone().ok_or(ArtifactError::Invalid)?;
        match row.section.as_str() {
            "stdout" | "stderr" if n == 0 => {
                let Some(Availability::Present(logs)) = &mut a.builds.get_mut(i).ok_or(ArtifactError::Invalid)?.logs
                else {
                    return Err(ArtifactError::Invalid);
                };
                if row.section == "stdout" {
                    logs.stdout = Some(data);
                } else {
                    logs.stderr = Some(data);
                }
            }
            "document_content" => {
                a.documents
                    .get_mut(i)
                    .and_then(|d| d.versions.get_mut(n))
                    .ok_or(ArtifactError::Invalid)?
                    .content = data
            }
            "image" if n == 0 => a.gallery.get_mut(i).ok_or(ArtifactError::Invalid)?.image = data,
            "attachment" => {
                let j: usize = indices
                    .next()
                    .ok_or(ArtifactError::Invalid)?
                    .parse()
                    .map_err(|_| ArtifactError::Invalid)?;
                let list = &mut a
                    .chats
                    .get_mut(i)
                    .and_then(|c| c.messages.get_mut(j))
                    .ok_or(ArtifactError::Invalid)?
                    .attachments;
                if n != list.len() {
                    return Err(ArtifactError::Invalid);
                }
                list.push(data);
            }
            "patch" => {
                let Availability::Present(series) = &mut a.patches.get_mut(i).ok_or(ArtifactError::Invalid)?.series
                else {
                    return Err(ArtifactError::Invalid);
                };
                if n != series.patches.len() {
                    return Err(ArtifactError::Invalid);
                }
                series.patches.push(data);
            }
            "tree_file" if i == 0 => {
                let Some(Availability::Present(tree)) = &mut a.accepted_tree else {
                    return Err(ArtifactError::Invalid);
                };
                tree.files.get_mut(n).ok_or(ArtifactError::Invalid)?.bytes = data;
            }
            _ => return Err(ArtifactError::Invalid),
        }
    }
    if rows_for(&a)? != rows {
        return Err(ArtifactError::Invalid);
    }
    Ok(a)
}

fn path_for(root: &Path, id: &str) -> Result<PathBuf, ArtifactError> {
    let mut parts = Path::new(id).components();
    if !matches!(parts.next(), Some(Component::Normal(_))) || parts.next().is_some() || id.is_empty() {
        return Err(ArtifactError::Invalid);
    }
    Ok(root.join("ticket_archives").join([id, ".parquet"].concat()))
}

/// Reads and verifies the stored payload without consulting its original sources.
pub(super) fn read(root: &Path, id: &str) -> Result<(PrivateArtifact, ArtifactLocation), ArtifactError> {
    let path = path_for(root, id)?;
    let metadata = fs::symlink_metadata(&path)?;
    if !metadata.file_type().is_file() {
        return Err(ArtifactError::Invalid);
    }
    let builder = ParquetRecordBatchReaderBuilder::try_new(File::open(&path)?)?;
    let schema = builder.schema();
    let meta = schema.metadata();
    if meta.get(VERSION_KEY).map(String::as_str) != Some(VERSION)
        || meta.get(ID_KEY).map(String::as_str) != Some(id)
        || schema.fields().len() != 5
        || schema.field(0).name() != "section"
        || schema.field(1).name() != "ordinal"
        || schema.field(2).name() != "parent"
        || schema.field(3).name() != "metadata"
        || schema.field(4).name() != "payload"
    {
        return Err(ArtifactError::Invalid);
    }
    let digest = meta
        .get(DIGEST_KEY)
        .cloned()
        .ok_or(ArtifactError::Invalid)?;
    let mut rows = Vec::new();
    for batch in builder.build()? {
        let batch = batch?;
        let section = batch
            .column(0)
            .as_any()
            .downcast_ref::<StringArray>()
            .ok_or(ArtifactError::Invalid)?;
        let ordinal = batch
            .column(1)
            .as_any()
            .downcast_ref::<Int64Array>()
            .ok_or(ArtifactError::Invalid)?;
        let parent = batch
            .column(2)
            .as_any()
            .downcast_ref::<StringArray>()
            .ok_or(ArtifactError::Invalid)?;
        let metadata = batch
            .column(3)
            .as_any()
            .downcast_ref::<StringArray>()
            .ok_or(ArtifactError::Invalid)?;
        let payload = batch
            .column(4)
            .as_any()
            .downcast_ref::<BinaryArray>()
            .ok_or(ArtifactError::Invalid)?;
        for i in 0..batch.num_rows() {
            if section.is_null(i) || ordinal.is_null(i) || metadata.is_null(i) {
                return Err(ArtifactError::Invalid);
            }
            rows.push(Row {
                section: section.value(i).into(),
                ordinal: ordinal.value(i),
                parent: (!parent.is_null(i)).then(|| parent.value(i).to_owned()),
                metadata: metadata.value(i).into(),
                payload: (!payload.is_null(i)).then(|| payload.value(i).to_vec()),
            });
        }
    }
    if self::digest(&rows) != digest {
        return Err(ArtifactError::Invalid);
    }
    let artifact = decode(&rows)?;
    if artifact.ticket.id != id {
        return Err(ArtifactError::Invalid);
    }
    Ok((artifact, ArtifactLocation { path, digest }))
}

/// Call only under the ticket pipeline lock, before an index has been committed.
/// Existing verified artifacts are adopted, even if the new collection differs.
pub(super) fn adopt_or_write(root: &Path, artifact: &PrivateArtifact) -> Result<ArtifactLocation, ArtifactError> {
    let path = path_for(root, &artifact.ticket.id)?;
    let parent = path.parent().ok_or(ArtifactError::Invalid)?;
    fs::create_dir_all(parent)?;
    let replace = match read(root, &artifact.ticket.id) {
        Ok((_, location)) => return Ok(location),
        Err(ArtifactError::Io(error)) if error.kind() == ErrorKind::NotFound => false,
        Err(ArtifactError::Invalid | ArtifactError::Arrow(_) | ArtifactError::Parquet(_) | ArtifactError::Json(_)) => {
            true
        }
        Err(error) => return Err(error),
    };
    let temporary = parent.join([".", &uuid::Uuid::new_v4().to_string(), ".tmp"].concat());
    let result = (|| {
        write_file(&temporary, artifact)?;
        if replace {
            fs::rename(&temporary, &path)?;
        } else {
            match fs::hard_link(&temporary, &path) {
                Ok(()) => (),
                Err(error) if error.kind() == ErrorKind::AlreadyExists => (),
                Err(error) => return Err(error.into()),
            }
        }
        File::open(parent)?.sync_all()?;
        read(root, &artifact.ticket.id).map(|(_, location)| location)
    })();
    let _ = fs::remove_file(&temporary);
    result
}

fn write_file(path: &Path, artifact: &PrivateArtifact) -> Result<(), ArtifactError> {
    let rows = rows_for(artifact)?;
    let digest = digest(&rows);
    let schema = Arc::new(Schema::new_with_metadata(
        vec![
            Field::new("section", DataType::Utf8, false),
            Field::new("ordinal", DataType::Int64, false),
            Field::new("parent", DataType::Utf8, true),
            Field::new("metadata", DataType::Utf8, false),
            Field::new("payload", DataType::Binary, true),
        ],
        Metadata::from([
            (VERSION_KEY.to_owned(), VERSION.to_owned()),
            (ID_KEY.to_owned(), artifact.ticket.id.clone()),
            (DIGEST_KEY.to_owned(), digest),
        ]),
    ));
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
    let mut writer = ArrowWriter::try_new(File::create_new(path)?, schema, Some(properties))?;
    writer.write(&batch)?;
    writer.close()?;
    File::open(path)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::{
        AcceptedTree, Availability, BuildLogs, BuildRow, ChatEventKind, ChatEventRow, ChatRow, DocumentRow,
        DocumentVersionRow, GalleryRow, PatchSeries, PatchSeriesRow, PrivateArtifact, TicketRow, TreeFile,
        adopt_or_write, read,
    };

    fn fixture() -> PrivateArtifact {
        PrivateArtifact {
            ticket: TicketRow {
                id: "ticket-1".into(),
                project_id: "project-1".into(),
                title: "Original".into(),
                final_state: "closed".into(),
                current_stage: 1,
            },
            fields: vec![],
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
    fn verified_orphan_is_adopted_and_corruption_rebuilt() {
        let root = tempfile::tempdir().unwrap();
        let mut input = fixture();
        let first = adopt_or_write(root.path(), &input).unwrap();
        input.ticket.title = "Changed".into();
        let adopted = adopt_or_write(root.path(), &input).unwrap();
        assert_eq!(first.digest, adopted.digest);
        assert_eq!(read(root.path(), "ticket-1").unwrap().0.ticket.title, "Original");
        fs::write(&first.path, b"damaged").unwrap();
        let rebuilt = adopt_or_write(root.path(), &input).unwrap();
        assert_ne!(first.digest, rebuilt.digest);
        assert_eq!(read(root.path(), "ticket-1").unwrap().0.ticket.title, "Changed");
    }

    #[test]
    fn invalid_ticket_path_and_write_failure_are_errors() {
        let root = tempfile::tempdir().unwrap();
        let mut input = fixture();
        input.ticket.id = "../other".into();
        assert!(adopt_or_write(root.path(), &input).is_err());
        input.ticket.id = "ticket-1".into();
        fs::write(root.path().join("ticket_archives"), b"not a directory").unwrap();
        assert!(adopt_or_write(root.path(), &input).is_err());
    }

    #[test]
    fn binary_sections_and_absence_round_trip() {
        let root = tempfile::tempdir().unwrap();
        let mut input = fixture();
        input.builds.push(BuildRow {
            id: "build".into(),
            stage: Some(1),
            name: "check".into(),
            outcome: "passed".into(),
            exit_code: Some(0),
            started_at: 1,
            finished_at: 2,
            logs: Some(Availability::Present(BuildLogs {
                stdout: Some(vec![0, 255]),
                stderr: None,
            })),
        });
        input.documents.push(DocumentRow {
            id: "doc".into(),
            title: "doc".into(),
            versions: vec![DocumentVersionRow {
                version: 1,
                content: vec![1, 2],
                created_at: 3,
            }],
        });
        input.gallery.push(GalleryRow {
            id: "image".into(),
            label: "image".into(),
            caption: "".into(),
            image: vec![3, 4],
        });
        input.chats.push(ChatRow {
            id: "chat".into(),
            parent_id: None,
            recovery: false,
            provider: "test".into(),
            session_metadata: serde_json::json!({}),
            messages: vec![ChatEventRow {
                kind: ChatEventKind::ElicitationAnswer,
                position: 5,
                timestamp: Some(6),
                content: serde_json::json!("answer"),
                attachments: vec![vec![5, 6]],
            }],
        });
        input.patches.push(PatchSeriesRow {
            stage: 1,
            execution_id: "run".into(),
            series: Availability::Present(PatchSeries {
                replay_base: "base".into(),
                patches: vec![vec![7, 8]],
            }),
        });
        input.patches.push(PatchSeriesRow {
            stage: 2,
            execution_id: "run2".into(),
            series: Availability::Absent {
                reason: "unavailable".into(),
            },
        });
        input.accepted_tree = Some(Availability::Present(AcceptedTree {
            commit_id: "commit".into(),
            files: vec![TreeFile {
                path: "file".into(),
                mode: 0o100644,
                bytes: vec![9, 10],
            }],
        }));
        adopt_or_write(root.path(), &input).unwrap();
        let (output, _) = read(root.path(), "ticket-1").unwrap();
        assert_eq!(super::rows_for(&input).unwrap(), super::rows_for(&output).unwrap());
    }

    #[test]
    fn stage_plan_round_trips() {
        let root = tempfile::tempdir().unwrap();
        let mut input = fixture();
        input.stage_plans.push(super::StagePlanRow {
            stage: 2,
            plan: serde_json::json!({"mode": "dynamic"}),
        });
        adopt_or_write(root.path(), &input).unwrap();
        let (output, _) = read(root.path(), "ticket-1").unwrap();
        assert_eq!(output.stage_plans[0].stage, 2);
        assert_eq!(output.stage_plans[0].plan, input.stage_plans[0].plan);
    }
}
