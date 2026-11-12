use std::collections::BTreeMap;
use std::error::Error as StdError;
use std::fs::{self, File, OpenOptions};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use arrow::array::{Array as _, ArrayRef, BooleanArray, StringArray};
use arrow::datatypes::{Field, Metadata, Schema};
use arrow::record_batch::RecordBatch;
use aves::flow::{FlowExecutionId, FlowExecutionStatus, FlowId, FlowNodeId, NodeExecutionId};
use aves::utils::database::connect_database;
use parquet::arrow::ArrowWriter;
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use parquet::basic::{Compression, ZstdLevel};
use parquet::file::properties::WriterProperties;
use serde::{Deserialize, Serialize};

use crate::project::types::{ProjectLanding, ProjectLandingState, ProjectWorkIdentity};
use crate::utils::database::open_local_db;

use super::roots::RootKind;
use super::{
    COMMIT_BACK_JOB_GET_SQL, DELETE_JOB_RECORD_SQL, GET_JOB_LANDING_SQL, INSERT_JOB_LANDING_SQL, RootAssemblyRecord,
    WorkspaceError,
};

const RECORD_SCHEMA_VERSION: &str = "5";

/// Landing data is absent with a reason rather than fabricated on capture failure.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) enum LandingCapture {
    Captured {
        scripts: Option<Box<serde_json::Value>>,
        schemas: Box<serde_json::Value>,
        values: Box<serde_json::Value>,
    },
    Absent {
        reason: CaptureAbsentReason,
    },
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) enum CaptureAbsentReason {
    TicketServiceUnavailable,
    TicketCaptureFailed,
    NoTicketAssociation,
    ProjectCaptureFailed,
}

/// Provider/agent identity and correlated flow/node execution identities, not session identifiers.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct AgentIdentity {
    pub(crate) provider: String,
    pub(crate) agent: String,
    pub(crate) nodes: Vec<NodeCorrelation>,
}

/// Typed node identity correlation for a participating agent.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct NodeCorrelation {
    pub(crate) flow_node_id: FlowNodeId,
    pub(crate) node_execution_id: NodeExecutionId,
}

/// Logical work, versioned work state, and physical workspace identities remain distinct.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct WorkIdentity {
    pub(crate) logical: String,
    pub(crate) state: String,
    pub(crate) physical: String,
}

/// Typed input for one self-describing, versioned Parquet landing record.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct JobRecord {
    pub(crate) execution_id: FlowExecutionId,
    pub(crate) flow_id: FlowId,
    pub(crate) outcome: FlowExecutionStatus,
    pub(crate) agents: Vec<AgentIdentity>,
    pub(crate) agent_identity_available: bool,
    pub(crate) node_correlations: Vec<NodeCorrelation>,
    pub(crate) root: RootAssemblyRecord,
    pub(crate) work: Option<WorkIdentity>,
    pub(crate) scope: Vec<PathBuf>,
    pub(crate) capture: LandingCapture,
}

/// Writes immutable job files and their completion marker in the local workspace database.
pub(crate) struct JobRecordStore {
    config_dir: PathBuf,
}

/// Parquet columns as written, without assuming a newer capture schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct RecordColumns {
    pub schema_version: Option<String>,
    pub columns: BTreeMap<String, Vec<Option<String>>>,
    pub column_types: BTreeMap<String, String>,
    pub column_errors: BTreeMap<String, String>,
}

pub(crate) fn read_columns(path: &Path, metadata_key: &str) -> Result<RecordColumns, WorkspaceError> {
    let builder =
        ParquetRecordBatchReaderBuilder::try_new(File::open(path).map_err(record_error)?).map_err(record_error)?;
    let schema_version = builder.schema().metadata().get(metadata_key).cloned();
    let column_types = builder
        .schema()
        .fields()
        .iter()
        .map(|field| (field.name().clone(), field.data_type().to_string()))
        .collect();
    let mut reader = builder.build().map_err(record_error)?;
    let mut columns = BTreeMap::new();
    let mut column_errors = BTreeMap::new();
    for batch in &mut reader {
        let batch = batch.map_err(record_error)?;
        for (field, array) in batch.schema().fields().iter().zip(batch.columns()) {
            let values = columns.entry(field.name().clone()).or_insert_with(Vec::new);
            for row in 0..array.len() {
                values.push(if array.is_null(row) {
                    None
                } else {
                    match arrow::util::display::array_value_to_string(array.as_ref(), row) {
                        Ok(value) => Some(value),
                        Err(_) => {
                            column_errors.insert(
                                field.name().clone(),
                                crate::application_ui::labels::ticket::RECORD_COLUMN_UNSUPPORTED.to_owned(),
                            );
                            None
                        }
                    }
                });
            }
        }
    }
    if columns.is_empty() || columns.values().any(Vec::is_empty) {
        return Err(WorkspaceError::CommitBackRecordInvalid);
    }
    Ok(RecordColumns {
        schema_version,
        columns,
        column_types,
        column_errors,
    })
}

impl JobRecordStore {
    pub(crate) fn new(config_dir: &Path) -> Self {
        Self {
            config_dir: config_dir.to_path_buf(),
        }
    }

    /// Reads an indexed completed record with its own Arrow schema.
    pub(crate) async fn read_columns(
        &self,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    ) -> Result<Option<RecordColumns>, WorkspaceError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let execution = execution_id.to_string();
        let mut rows = connection
            .query(COMMIT_BACK_JOB_GET_SQL, (execution.as_str(),))
            .await
            .map_err(record_error)?;
        let Some(row) = rows.next().await.map_err(record_error)? else {
            return Ok(None);
        };
        if row.get::<String>(0).map_err(record_error)? != flow_id.to_string() {
            return Err(WorkspaceError::JobRecordExecutionMismatch);
        }
        if row.get::<i64>(2).map_err(record_error)? != 1 {
            return Err(WorkspaceError::JobRecordIncompleteMarker);
        }
        let location = row.get::<String>(1).map_err(record_error)?;
        let mut expected = self.config_dir.join("job_records").join(hex_id(&execution));
        expected.set_extension("parquet");
        if Path::new(&location) != expected {
            return Err(WorkspaceError::CommitBackRecordInvalid);
        }
        tokio::task::spawn_blocking(move || {
            read_columns(Path::new(&location), "yach.job_record.schema_version").map(Some)
        })
        .await
        .map_err(WorkspaceError::JobRecordWorker)?
    }

    /// Reads only a completed job index entry and its corresponding record.
    pub(crate) async fn read_landing(
        &self,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    ) -> Result<ProjectLandingState, WorkspaceError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let execution = execution_id.to_string();
        let mut rows = connection
            .query(COMMIT_BACK_JOB_GET_SQL, (execution.as_str(),))
            .await
            .map_err(record_error)?;
        let Some(row) = rows.next().await.map_err(record_error)? else {
            return Ok(ProjectLandingState::NotLanded { reason: None });
        };
        if row.get::<String>(0).map_err(record_error)? != flow_id.to_string() {
            return Err(WorkspaceError::JobRecordExecutionMismatch);
        }
        if row.get::<i64>(2).map_err(record_error)? != 1 {
            return Ok(ProjectLandingState::Unavailable);
        }
        let location = row.get::<String>(1).map_err(record_error)?;
        let mut expected = self.config_dir.join("job_records").join(hex_id(&execution));
        expected.set_extension("parquet");
        if Path::new(&location) != expected {
            return Err(WorkspaceError::CommitBackRecordInvalid);
        }
        tokio::task::spawn_blocking(move || read_landing_file(location, flow_id, execution_id))
            .await
            .map_err(WorkspaceError::JobRecordWorker)?
    }

    /// Atomically writes a Parquet file, then inserts the landing marker as the final step.
    pub(crate) async fn land(&self, record: &JobRecord) -> Result<(), WorkspaceError> {
        if record.execution_id != record.root.execution_id {
            return Err(WorkspaceError::JobRecordExecutionMismatch);
        }
        if !is_terminal(&record.outcome) {
            return Err(WorkspaceError::JobRecordNonterminal);
        }
        let execution_id = record.execution_id.to_string();
        let flow_id = record.flow_id.to_string();
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(GET_JOB_LANDING_SQL, (execution_id.as_str(),))
            .await
            .map_err(record_error)?;
        if let Some(row) = rows.next().await.map_err(record_error)? {
            if row.get::<i64>(0).map_err(record_error)? == 1 {
                return Ok(());
            }
            return Err(WorkspaceError::JobRecordIncompleteMarker);
        }
        let directory = self.config_dir.join("job_records");
        fs::create_dir_all(&directory).map_err(record_error)?;
        let name = hex_id(&execution_id);
        let destination = directory.join([name.as_str(), ".parquet"].concat());
        let write_file = match fs::symlink_metadata(&destination) {
            Ok(metadata) if metadata.file_type().is_file() => false,
            Ok(_) => return Err(WorkspaceError::JobRecordPathInvalid),
            Err(error) if error.kind() == ErrorKind::NotFound => true,
            Err(error) => return Err(record_error(error)),
        };
        if write_file {
            let temporary =
                directory.join([".", name.as_str(), ".", &uuid::Uuid::new_v4().to_string(), ".tmp"].concat());
            let write_path = temporary.clone();
            let write_record = record.clone();
            match tokio::task::spawn_blocking(move || write_record_file(&write_path, &write_record)).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    let _ = fs::remove_file(&temporary);
                    return Err(error);
                }
                Err(error) => {
                    let _ = fs::remove_file(&temporary);
                    return Err(WorkspaceError::JobRecordWorker(error));
                }
            }
            fs::rename(&temporary, &destination).map_err(record_error)?;
        }
        let landed_at: i64 = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(record_error)?
            .as_millis()
            .try_into()
            .map_err(record_error)?;
        let root_id = &record.root.root_id;
        let scope_json = serde_json::to_string(&record.scope).map_err(record_error)?;
        let root_kind = match record.root.kind {
            RootKind::FreshCheckout => "FreshCheckout",
            RootKind::RecordedRoot => "RecordedRoot",
        };
        let root_mount = record
            .root
            .mount_point
            .to_str()
            .ok_or(WorkspaceError::JobRecordPathInvalid)?;
        let record_location = destination
            .to_str()
            .ok_or(WorkspaceError::JobRecordPathInvalid)?
            .to_owned();
        connection
            .execute(
                INSERT_JOB_LANDING_SQL,
                (
                    execution_id.as_str(),
                    flow_id.as_str(),
                    record_location,
                    landed_at,
                    root_id.as_str(),
                    scope_json,
                    root_kind,
                    root_mount,
                    record.root.commit_id.as_str(),
                ),
            )
            .await
            .map_err(record_error)?;
        Ok(())
    }

    /// Deletes a record and its index row; missing files and rows are harmless.
    pub(crate) async fn delete(&self, execution_id: FlowExecutionId) -> Result<(), WorkspaceError> {
        let execution_id = execution_id.to_string();
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut location = self
            .config_dir
            .join("job_records")
            .join(hex_id(&execution_id));
        location.set_extension("parquet");
        fs::remove_file(location)
            .or_else(|error| {
                if error.kind() == ErrorKind::NotFound {
                    Ok(())
                } else {
                    Err(error)
                }
            })
            .map_err(record_error)?;
        connection
            .execute(DELETE_JOB_RECORD_SQL, (execution_id.as_str(),))
            .await
            .map_err(record_error)?;
        Ok(())
    }
}

fn read_landing_file(
    location: String,
    flow_id: FlowId,
    execution_id: FlowExecutionId,
) -> Result<ProjectLandingState, WorkspaceError> {
    let mut reader = ParquetRecordBatchReaderBuilder::try_new(File::open(&location).map_err(record_error)?)
        .map_err(record_error)?
        .build()
        .map_err(record_error)?;
    let batch = reader
        .next()
        .ok_or(WorkspaceError::CommitBackRecordInvalid)?
        .map_err(record_error)?;
    let text = |name: &str| -> Result<Option<String>, WorkspaceError> {
        let index = batch.schema().index_of(name).map_err(record_error)?;
        let column = batch
            .column(index)
            .as_any()
            .downcast_ref::<StringArray>()
            .ok_or(WorkspaceError::CommitBackRecordInvalid)?;
        if column.len() != 1 {
            return Err(WorkspaceError::CommitBackRecordInvalid);
        }
        Ok((!column.is_null(0)).then(|| column.value(0).to_owned()))
    };
    if text("execution_id")?.as_deref() != Some(execution_id.to_string().as_str())
        || text("flow_id")?.as_deref() != Some(flow_id.to_string().as_str())
    {
        return Err(WorkspaceError::JobRecordExecutionMismatch);
    }
    let root: RootAssemblyRecord =
        serde_json::from_str(&text("root_record")?.ok_or(WorkspaceError::CommitBackRecordInvalid)?)
            .map_err(record_error)?;
    if root.flow_id != flow_id || root.execution_id != execution_id {
        return Err(WorkspaceError::JobRecordExecutionMismatch);
    }
    let work = match (
        text("work_logical_id")?,
        text("work_state_id")?,
        text("work_physical_id")?,
    ) {
        (Some(logical), Some(state), Some(physical)) => Some(ProjectWorkIdentity {
            logical,
            state,
            physical,
        }),
        (None, None, None) => None,
        _ => return Err(WorkspaceError::CommitBackRecordInvalid),
    };
    Ok(ProjectLandingState::Landed {
        landing: ProjectLanding {
            flow_id,
            execution_id,
            record_location: location,
            root_id: root.root_id,
            workspace_path: root.mount_point,
            work,
        },
    })
}

fn write_record_file(path: &Path, record: &JobRecord) -> Result<(), WorkspaceError> {
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(record_error)?;
    let root_json = serde_json::to_string(&record.root).map_err(record_error)?;
    let agents_json = serde_json::to_string(&record.agents).map_err(record_error)?;
    let correlations_json = serde_json::to_string(&record.node_correlations).map_err(record_error)?;
    let scope_json = serde_json::to_string(&record.scope).map_err(record_error)?;
    let (capture_status, capture_reason, scripts, schemas, values) = match &record.capture {
        LandingCapture::Captured {
            scripts,
            schemas,
            values,
        } => (
            "captured",
            None,
            scripts
                .as_ref()
                .map(serde_json::to_string)
                .transpose()
                .map_err(record_error)?,
            Some(serde_json::to_string(schemas).map_err(record_error)?),
            Some(serde_json::to_string(values).map_err(record_error)?),
        ),
        LandingCapture::Absent { reason } => (
            "absent",
            Some(serde_json::to_string(reason).map_err(record_error)?),
            None,
            None,
            None,
        ),
    };
    let root_mount = record
        .root
        .mount_point
        .to_str()
        .ok_or(WorkspaceError::JobRecordPathInvalid)?;
    let execution_id = record.execution_id.to_string();
    let flow_id = record.flow_id.to_string();
    let root_kind = match record.root.kind {
        RootKind::FreshCheckout => "FreshCheckout",
        RootKind::RecordedRoot => "RecordedRoot",
    };
    let columns: [(&str, ArrayRef); 21] = [
        ("schema_version", strings([Some(RECORD_SCHEMA_VERSION)])),
        ("execution_id", strings([Some(execution_id.as_str())])),
        ("flow_id", strings([Some(flow_id.as_str())])),
        ("outcome", strings([Some(outcome_name(&record.outcome))])),
        ("agents", strings([Some(agents_json.as_str())])),
        (
            "agent_identity_available",
            Arc::new(
                [record.agent_identity_available]
                    .into_iter()
                    .collect::<BooleanArray>(),
            ),
        ),
        ("node_correlations", strings([Some(correlations_json.as_str())])),
        ("root_record", strings([Some(root_json.as_str())])),
        ("root_id", strings([Some(record.root.root_id.as_str())])),
        ("root_mount", strings([Some(root_mount)])),
        ("root_kind", strings([Some(root_kind)])),
        ("root_commit", strings([Some(record.root.commit_id.as_str())])),
        (
            "work_logical_id",
            strings([record.work.as_ref().map(|work| work.logical.as_str())]),
        ),
        (
            "work_state_id",
            strings([record.work.as_ref().map(|work| work.state.as_str())]),
        ),
        (
            "work_physical_id",
            strings([record.work.as_ref().map(|work| work.physical.as_str())]),
        ),
        ("scope", strings([Some(scope_json.as_str())])),
        ("capture_status", strings([Some(capture_status)])),
        ("capture_absent_reason", strings([capture_reason.as_deref()])),
        ("canvas_scripts", strings([scripts.as_deref()])),
        ("slot_schemas", strings([schemas.as_deref()])),
        ("ticket_values", strings([values.as_deref()])),
    ];
    let fields = columns
        .iter()
        .map(|(name, array)| {
            Field::new(
                *name,
                array.data_type().clone(),
                matches!(
                    *name,
                    "work_logical_id"
                        | "work_state_id"
                        | "work_physical_id"
                        | "capture_absent_reason"
                        | "canvas_scripts"
                        | "slot_schemas"
                        | "ticket_values"
                ),
            )
        })
        .collect::<Vec<_>>();
    let schema = Arc::new(Schema::new_with_metadata(
        fields,
        Metadata::from([
            (
                "yach.job_record.schema_version".to_owned(),
                RECORD_SCHEMA_VERSION.to_owned(),
            ),
            ("yach.job_record.encoding".to_owned(), "parquet-zstd".to_owned()),
        ]),
    ));
    let batch = RecordBatch::try_new(schema.clone(), columns.into_iter().map(|(_, array)| array).collect())
        .map_err(record_error)?;
    let properties = WriterProperties::builder()
        .set_compression(Compression::ZSTD(ZstdLevel::default()))
        .build();
    let mut writer = ArrowWriter::try_new(file, schema, Some(properties)).map_err(record_error)?;
    writer.write(&batch).map_err(record_error)?;
    writer.close().map_err(record_error)?;
    File::open(path)
        .and_then(|file| file.sync_all())
        .map_err(record_error)?;
    Ok(())
}

fn strings<const N: usize>(values: [Option<&str>; N]) -> ArrayRef {
    Arc::new(values.into_iter().collect::<StringArray>())
}
fn outcome_name(outcome: &FlowExecutionStatus) -> &str {
    match outcome {
        FlowExecutionStatus::Succeeded => "Succeeded",
        FlowExecutionStatus::Failed => "Failed",
        FlowExecutionStatus::Aborted => "Aborted",
        FlowExecutionStatus::Active => "Active",
        FlowExecutionStatus::Aborting => "Aborting",
    }
}
fn is_terminal(outcome: &FlowExecutionStatus) -> bool {
    matches!(
        outcome,
        FlowExecutionStatus::Succeeded | FlowExecutionStatus::Failed | FlowExecutionStatus::Aborted
    )
}
fn hex_id(value: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(value.len() * 2);
    for byte in value.bytes() {
        encoded.push(HEX[(byte >> 4) as usize] as char);
        encoded.push(HEX[(byte & 0x0f) as usize] as char);
    }
    encoded
}
fn record_error(error: impl StdError + Send + Sync + 'static) -> WorkspaceError {
    WorkspaceError::JobRecord(Box::new(error))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use aves::flow::{FlowExecutionId, FlowExecutionStatus, FlowId};
    use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
    use tempfile::TempDir;
    use uuid::Uuid;

    use super::{CaptureAbsentReason, JobRecord, JobRecordStore, LandingCapture, WorkIdentity};
    use crate::project::workspace::roots::{RootAssemblyRecord, RootKind};
    use crate::utils::migrations::apply_all_migrations;

    #[tokio::test]
    async fn landing_writes_atomic_parquet_record_with_work_and_root_identity() {
        let temp = TempDir::new().unwrap();
        apply_all_migrations(temp.path()).await.unwrap();
        let execution_id = FlowExecutionId(Uuid::new_v4());
        let flow_id = FlowId(Uuid::new_v4());
        let record = JobRecord {
            execution_id,
            flow_id,
            outcome: FlowExecutionStatus::Succeeded,
            agents: Vec::new(),
            agent_identity_available: false,
            node_correlations: Vec::new(),
            root: RootAssemblyRecord {
                root_id: "root-fixture-identity".to_owned(),
                execution_id,
                flow_id,
                kind: RootKind::FreshCheckout,
                project_root: temp.path().join("project"),
                mount_point: temp.path().join("execution"),
                commit_id: "independent-project-commit".to_owned(),
                scope: vec![PathBuf::from("src")],
                caches: Vec::new(),
            },
            work: Some(WorkIdentity {
                logical: "independent-change-identity".to_owned(),
                state: "independent-commit-identity".to_owned(),
                physical: execution_id.to_string(),
            }),
            scope: vec![PathBuf::from("src")],
            capture: LandingCapture::Absent {
                reason: CaptureAbsentReason::NoTicketAssociation,
            },
        };
        JobRecordStore::new(temp.path())
            .land(&record)
            .await
            .unwrap();
        let files = std::fs::read_dir(temp.path().join("job_records"))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(files.len(), 1);
        assert!(files[0].file_name().to_string_lossy().ends_with(".parquet"));
        let mut reader = ParquetRecordBatchReaderBuilder::try_new(std::fs::File::open(files[0].path()).unwrap())
            .unwrap()
            .build()
            .unwrap();
        let batch = reader.next().unwrap().unwrap();
        let text = |column: &str| {
            let index = batch.schema().index_of(column).unwrap();
            batch
                .column(index)
                .as_any()
                .downcast_ref::<arrow::array::StringArray>()
                .unwrap()
                .value(0)
                .to_owned()
        };
        assert_eq!(text("work_logical_id"), "independent-change-identity");
        assert_eq!(text("work_state_id"), "independent-commit-identity");
        assert_eq!(text("root_id"), "root-fixture-identity");
        assert_eq!(text("root_mount"), temp.path().join("execution").to_str().unwrap());
        assert_eq!(text("root_commit"), "independent-project-commit");
        assert_eq!(text("scope"), "[\"src\"]");
        JobRecordStore::new(temp.path())
            .delete(execution_id)
            .await
            .unwrap();
        JobRecordStore::new(temp.path())
            .delete(execution_id)
            .await
            .unwrap();
        assert!(!files[0].path().exists());
    }
}
