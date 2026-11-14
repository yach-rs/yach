use std::collections::BTreeMap;
use std::error::Error as StdError;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use arrow::array::{Array as _, ArrayRef, BooleanArray, StringArray};
use arrow::datatypes::{Field, Metadata, Schema};
use arrow::record_batch::RecordBatch;
use aves::bus::BusRpcContext;
use aves::flow::{FlowExecutionId, FlowExecutionStatus, FlowId, FlowNodeId, NodeExecutionId};
use aves::machine::messages::{DecryptContentInput, ReadContentInput, dispatch_decrypt_content, dispatch_read_content};
use aves::machine::{ContentHash, ContentRoot, EncryptedContent};
use aves::utils::database::connect_database;
use parquet::arrow::ArrowWriter;
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use parquet::basic::{Compression, ZstdLevel};
use parquet::file::properties::WriterProperties;
use serde::{Deserialize, Serialize};

use crate::project::types::{ProjectLanding, ProjectLandingState, ProjectRestartFacts, ProjectWorkIdentity};
use crate::utils::database::open_local_db;

use super::landing::LANDING_STATE_GET_SQL;
use super::publish::PublishedRecord;
use super::roots::RootKind;
use super::{
    COMMIT_BACK_JOB_GET_SQL, GET_JOB_LANDING_SQL, INSERT_JOB_LANDING_SQL, JOB_DESCRIPTOR_GET_SQL, RootAssemblyRecord,
    WorkspaceError,
};

const RECORD_SCHEMA_VERSION: &str = "6";
/// Plaintext record format version a publication descriptor must name.
pub(super) const DESCRIPTOR_FORMAT_VERSION: u32 = 6;
const RELEASE_STATE_SQL: &str = include_str!("queries/job_record_release_state.sql");
const FREEZE_RESULT_SQL: &str = include_str!("queries/job_record_freeze_result.sql");
const RELEASE_DISCARD_INPUTS_SQL: &str = include_str!("queries/job_record_release_discard_inputs.sql");

/// Landing data is absent with a reason rather than fabricated on capture failure.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) enum LandingCapture {
    Captured {
        #[serde(default)]
        stage_ref: Option<String>,
        #[serde(default)]
        project_id: Option<String>,
        #[serde(default)]
        ticket_id: Option<String>,
        #[serde(default)]
        stage_number: Option<u32>,
        #[serde(default)]
        schema_version_id: Option<u64>,
        #[serde(default)]
        ticket_shape: Option<Box<serde_json::Value>>,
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

/// A frozen publication descriptor and its discard retention deadline for one execution.
pub(crate) struct RecordDescriptor {
    published: PublishedRecord,
    /// Unix seconds after which a discarded record may be removed; `None` when not discarded.
    retention_deadline: Option<i64>,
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
    read_columns_file(File::open(path).map_err(record_error)?, metadata_key)
}

fn read_columns_file(file: File, metadata_key: &str) -> Result<RecordColumns, WorkspaceError> {
    let builder = ParquetRecordBatchReaderBuilder::try_new(file).map_err(record_error)?;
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

    /// Reads a remotely fetched publication through the same identity and expiry checks as a local record.
    pub(crate) async fn read_remote_columns(
        &self,
        context: &BusRpcContext,
        published: PublishedRecord,
        retention_deadline: Option<i64>,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    ) -> Result<RecordColumns, WorkspaceError> {
        if published.execution_id != execution_id || !matches!(published.format_version, 5 | 6) {
            return Err(WorkspaceError::JobRecordDescriptorMismatch);
        }
        self.read_encrypted_columns(
            context,
            &RecordDescriptor {
                published,
                retention_deadline,
            },
            flow_id,
            execution_id,
        )
        .await
    }

    /// Reads an indexed completed record; a frozen publication descriptor selects the Machine-decrypted path.
    pub(crate) async fn read_columns(
        &self,
        context: &BusRpcContext,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    ) -> Result<Option<RecordColumns>, WorkspaceError> {
        match self.read_descriptor(flow_id, execution_id).await? {
            Some(descriptor) => self
                .read_encrypted_columns(context, &descriptor, flow_id, execution_id)
                .await
                .map(Some),
            None => self.read_local_columns(flow_id, execution_id).await,
        }
    }

    /// Reads the frozen publication descriptor of an indexed execution; `None` when none was written.
    pub(crate) async fn read_descriptor(
        &self,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    ) -> Result<Option<RecordDescriptor>, WorkspaceError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let execution = execution_id.to_string();
        let mut rows = connection
            .query(JOB_DESCRIPTOR_GET_SQL, (execution.as_str(),))
            .await
            .map_err(record_error)?;
        let Some(row) = rows.next().await.map_err(record_error)? else {
            return Ok(None);
        };
        if row.get::<String>(0).map_err(record_error)? != flow_id.to_string() {
            return Err(WorkspaceError::JobRecordExecutionMismatch);
        }
        if row.get::<i64>(3).map_err(record_error)? != 1 {
            return Err(WorkspaceError::JobRecordIncompleteMarker);
        }
        let retention_deadline = row.get::<Option<i64>>(2).map_err(record_error)?;
        ensure_not_expired(retention_deadline)?;
        let Some(json) = row.get::<Option<String>>(1).map_err(record_error)? else {
            return Ok(None);
        };
        let published: PublishedRecord =
            serde_json::from_str(&json).map_err(|_| WorkspaceError::JobRecordDescriptorInvalid)?;
        if published.execution_id != execution_id || !matches!(published.format_version, 5 | 6) {
            return Err(WorkspaceError::JobRecordDescriptorMismatch);
        }
        Ok(Some(RecordDescriptor {
            published,
            retention_deadline,
        }))
    }

    /// Fetches the immutable ciphertext, decrypts it through Machine, and reads plaintext from a confined scratch file.
    async fn read_encrypted_columns(
        &self,
        context: &BusRpcContext,
        descriptor: &RecordDescriptor,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    ) -> Result<RecordColumns, WorkspaceError> {
        ensure_not_expired(descriptor.retention_deadline)?;
        let ContentRoot::Raw(hash) = descriptor.published.root else {
            return Err(WorkspaceError::JobRecordDescriptorInvalid);
        };
        let ciphertext = dispatch_read_content(
            context,
            ReadContentInput {
                hash: ContentHash(hash),
            },
        )
        .await
        .map_err(|error| WorkspaceError::RecordUnavailable(Box::new(error)))?
        .bytes;
        if blake3::hash(&ciphertext).as_bytes() != hash.as_bytes() {
            return Err(WorkspaceError::JobRecordDescriptorMismatch);
        }
        let content = EncryptedContent {
            execution_id: execution_id.to_string(),
            format_version: descriptor.published.format_version,
            ciphertext,
            envelopes: descriptor.published.envelopes.clone(),
        };
        let plaintext = zeroize::Zeroizing::new(
            dispatch_decrypt_content(context, DecryptContentInput { content })
                .await
                .map_err(|error| WorkspaceError::RecordDecrypt(Box::new(error)))?
                .plaintext,
        );
        let directory = self.config_dir.clone();
        let retention_deadline = descriptor.retention_deadline;
        let version = descriptor.published.format_version;
        tokio::task::spawn_blocking(move || {
            let columns = read_scratch_columns(&directory, &plaintext)?;
            validate_record_identity(&columns, flow_id, execution_id, true)?;
            if columns.schema_version.as_deref() != Some(version.to_string().as_str()) {
                return Err(WorkspaceError::JobRecordDescriptorMismatch);
            }
            ensure_not_expired(retention_deadline)?;
            Ok(columns)
        })
        .await
        .map_err(WorkspaceError::JobRecordWorker)?
    }

    /// Reads the plaintext local Parquet record for executions without a publication descriptor.
    async fn read_local_columns(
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
            let columns = read_columns(Path::new(&location), "yach.job_record.schema_version")?;
            validate_record_identity(&columns, flow_id, execution_id, false)?;
            Ok(Some(columns))
        })
        .await
        .map_err(WorkspaceError::JobRecordWorker)?
    }

    /// Reads the frozen result of a completed landing without requiring the released Parquet file.
    pub(crate) async fn read_landing(
        &self,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    ) -> Result<ProjectLandingState, WorkspaceError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let execution = execution_id.to_string();
        let mut rows = connection
            .query(LANDING_STATE_GET_SQL, (execution.as_str(),))
            .await
            .map_err(record_error)?;
        let Some(row) = rows.next().await.map_err(record_error)? else {
            return Ok(ProjectLandingState::NotLanded { reason: None });
        };
        if row.get::<String>(0).map_err(record_error)? != flow_id.to_string() {
            return Err(WorkspaceError::JobRecordExecutionMismatch);
        }
        let phase = row.get::<String>(3).map_err(record_error)?;
        // Parquet completion alone is not a finished landing; only a done ceremony reads as Landed.
        if row.get::<i64>(2).map_err(record_error)? != 1 || phase != "done" {
            return Ok(ProjectLandingState::NotLanded { reason: Some(phase) });
        }
        let location: String = row.get(1).map_err(record_error)?;
        let result: Option<String> = row.get(4).map_err(record_error)?;
        let landing = self.decode_landing(flow_id, execution_id, &location, result.as_deref())?;
        let decision: Option<String> = row.get(5).map_err(record_error)?;
        Self::validate_landing_decision(decision.as_deref(), &landing)?;
        let deadline: Option<i64> = row.get(6).map_err(record_error)?;
        if location.is_empty() {
            let now: i64 = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(record_error)?
                .as_secs()
                .try_into()
                .map_err(record_error)?;
            if decision.as_deref() != Some("discarded") || !deadline.is_some_and(|deadline| now >= deadline) {
                return Err(WorkspaceError::LandingIncomplete);
            }
        }
        Ok(ProjectLandingState::Landed { landing })
    }

    fn validate_landing_decision(decision: Option<&str>, landing: &ProjectLanding) -> Result<(), WorkspaceError> {
        match decision {
            Some("accepted") if landing.work.is_some() => Ok(()),
            Some("discarded") if landing.work.is_none() => Ok(()),
            _ => Err(WorkspaceError::LandingIncomplete),
        }
    }

    fn decode_landing(
        &self,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
        location: &str,
        result: Option<&str>,
    ) -> Result<ProjectLanding, WorkspaceError> {
        let json = result.ok_or(WorkspaceError::LandingIncomplete)?;
        let landing: ProjectLanding =
            serde_json::from_str(json).map_err(|_| WorkspaceError::CommitBackRecordInvalid)?;
        if landing.flow_id != flow_id || landing.execution_id != execution_id {
            return Err(WorkspaceError::JobRecordExecutionMismatch);
        }
        let mut expected = self
            .config_dir
            .join("job_records")
            .join(hex_id(&execution_id.to_string()));
        expected.set_extension("parquet");
        if Path::new(&landing.record_location) != expected
            || (!location.is_empty() && location != landing.record_location)
        {
            return Err(WorkspaceError::CommitBackRecordInvalid);
        }
        Ok(landing)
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
            if row.get::<String>(1).map_err(record_error)? != flow_id {
                return Err(WorkspaceError::JobRecordExecutionMismatch);
            }
            if row.get::<i64>(0).map_err(record_error)? == 1 {
                return Ok(());
            }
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
        let changed = connection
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
        if changed != 1 {
            return Err(WorkspaceError::JobRecordExecutionMismatch);
        }
        Ok(())
    }

    /// Freezes the completed-landing projection from the already frozen and landed record.
    pub(super) async fn freeze_landing_result(&self, record: &JobRecord) -> Result<(), WorkspaceError> {
        if record.root.flow_id != record.flow_id || record.root.execution_id != record.execution_id {
            return Err(WorkspaceError::JobRecordExecutionMismatch);
        }
        let frozen_record =
            super::landing::frozen_record(&self.config_dir, record.flow_id, record.execution_id).await?;
        if frozen_record.record.as_ref() != Some(record) {
            return Err(WorkspaceError::LandingIncomplete);
        }
        let mut path = self
            .config_dir
            .join("job_records")
            .join(hex_id(&record.execution_id.to_string()));
        path.set_extension("parquet");
        let landing = ProjectLanding {
            flow_id: record.flow_id,
            execution_id: record.execution_id,
            record_location: path
                .to_str()
                .ok_or(WorkspaceError::JobRecordPathInvalid)?
                .to_owned(),
            root_id: record.root.root_id.clone(),
            workspace_path: record.root.mount_point.clone(),
            work: record.work.as_ref().map(|work| ProjectWorkIdentity {
                logical: work.logical.clone(),
                state: work.state.clone(),
                physical: work.physical.clone(),
                restart: Some(ProjectRestartFacts {
                    project_root: record.root.project_root.clone(),
                    scope: record.scope.clone(),
                }),
            }),
        };
        let decision = if record.work.is_some() { "accepted" } else { "discarded" };
        let json = serde_json::to_string(&landing).map_err(record_error)?;
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let execution = record.execution_id.to_string();
        let frozen = serde_json::to_string(record).map_err(record_error)?;
        connection
            .execute(
                FREEZE_RESULT_SQL,
                (
                    execution.as_str(),
                    record.flow_id.to_string(),
                    decision,
                    json.as_str(),
                    landing.record_location.as_str(),
                    frozen.as_str(),
                ),
            )
            .await
            .map_err(record_error)?;
        let mut rows = connection
            .query(LANDING_STATE_GET_SQL, (execution.as_str(),))
            .await
            .map_err(record_error)?;
        let row = rows
            .next()
            .await
            .map_err(record_error)?
            .ok_or(WorkspaceError::LandingIncomplete)?;
        if row.get::<String>(0).map_err(record_error)? != record.flow_id.to_string() {
            return Err(WorkspaceError::JobRecordExecutionMismatch);
        }
        let location: String = row.get(1).map_err(record_error)?;
        let stored: Option<String> = row.get(4).map_err(record_error)?;
        if row.get::<i64>(2).map_err(record_error)? != 1
            || row
                .get::<Option<String>>(5)
                .map_err(record_error)?
                .as_deref()
                != Some(decision)
        {
            return Err(WorkspaceError::LandingIncomplete);
        }
        let stored = self.decode_landing(record.flow_id, record.execution_id, &location, stored.as_deref())?;
        if serde_json::to_value(&stored).map_err(record_error)?
            != serde_json::to_value(&landing).map_err(record_error)?
        {
            return Err(WorkspaceError::CommitBackRecordInvalid);
        }
        Ok(())
    }

    /// Removes local preparation files only after the durable landing and return are complete.
    pub(crate) async fn release_payload(
        &self,
        flow_id: FlowId,
        execution_id: FlowExecutionId,
    ) -> Result<(), WorkspaceError> {
        let execution = execution_id.to_string();
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(RELEASE_STATE_SQL, (execution.as_str(),))
            .await
            .map_err(record_error)?;
        let Some(row) = rows.next().await.map_err(record_error)? else {
            return Err(WorkspaceError::LandingIncomplete);
        };
        if row.get::<String>(0).map_err(record_error)? != flow_id.to_string() {
            return Err(WorkspaceError::JobRecordExecutionMismatch);
        }
        let phase: String = row.get(1).map_err(record_error)?;
        let decision: Option<String> = row.get(2).map_err(record_error)?;
        let marker: i64 = row.get(3).map_err(record_error)?;
        let descriptor: Option<String> = row.get(4).map_err(record_error)?;
        let deadline: Option<i64> = row.get(5).map_err(record_error)?;
        let location: String = row.get(6).map_err(record_error)?;
        let result: Option<String> = row.get(7).map_err(record_error)?;
        if phase != "done" || marker != 1 {
            return Err(WorkspaceError::LandingIncomplete);
        }
        match decision.as_deref() {
            Some("accepted") if deadline.is_none() => {}
            Some("discarded") if deadline.is_some() => {}
            _ => return Err(WorkspaceError::LandingIncomplete),
        }
        let landing = self.decode_landing(flow_id, execution_id, &location, result.as_deref())?;
        Self::validate_landing_decision(decision.as_deref(), &landing)?;
        match descriptor {
            Some(json) => {
                let published: PublishedRecord =
                    serde_json::from_str(&json).map_err(|_| WorkspaceError::JobRecordDescriptorInvalid)?;
                if published.execution_id != execution_id || published.format_version != DESCRIPTOR_FORMAT_VERSION {
                    return Err(WorkspaceError::JobRecordDescriptorMismatch);
                }
            }
            // Expiry clears the descriptor and location together, but keeps the completed cancellation.
            None if decision.as_deref() == Some("discarded") && location.is_empty() => {
                let now: i64 = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_err(record_error)?
                    .as_secs()
                    .try_into()
                    .map_err(record_error)?;
                if deadline.is_some_and(|deadline| now >= deadline) {
                    return Ok(());
                }
                return Err(WorkspaceError::LandingIncomplete);
            }
            None => return Err(WorkspaceError::LandingIncomplete),
        }
        let mut parquet = self.config_dir.join("job_records").join(hex_id(&execution));
        parquet.set_extension("parquet");
        if Path::new(&location) != parquet {
            return Err(WorkspaceError::JobRecordPathInvalid);
        }
        let directory = self.config_dir.join("job_records");
        match fs::symlink_metadata(&directory) {
            Ok(metadata) if metadata.file_type().is_dir() => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Ok(_) => return Err(WorkspaceError::JobRecordPathInvalid),
            Err(error) => return Err(record_error(error)),
        }
        for path in [parquet.clone(), parquet.with_extension("prepared.json")] {
            match fs::remove_file(path) {
                Ok(()) => {}
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err(record_error(error)),
            }
        }
        super::retention::remove_record_temporaries(&directory, &hex_id(&execution))?;
        if decision.as_deref() == Some("discarded") {
            connection
                .execute(RELEASE_DISCARD_INPUTS_SQL, (execution.as_str(),))
                .await
                .map_err(record_error)?;
        }
        Ok(())
    }
}

/// Refuses records whose frozen retention deadline has passed.
fn ensure_not_expired(deadline: Option<i64>) -> Result<(), WorkspaceError> {
    if let Some(deadline) = deadline {
        let now: i64 = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(record_error)?
            .as_secs()
            .try_into()
            .map_err(record_error)?;
        if now >= deadline {
            return Err(WorkspaceError::RecordExpired);
        }
    }
    Ok(())
}

/// Reads through a private unnamed file whose OS-owned lifetime closes on every exit path.
fn read_scratch_columns(directory: &Path, plaintext: &[u8]) -> Result<RecordColumns, WorkspaceError> {
    let mut file = tempfile::tempfile_in(directory).map_err(record_error)?;
    file.write_all(plaintext).map_err(record_error)?;
    read_columns_file(file, "yach.job_record.schema_version")
}

fn validate_record_identity(
    columns: &RecordColumns,
    flow_id: FlowId,
    execution_id: FlowExecutionId,
    published: bool,
) -> Result<(), WorkspaceError> {
    let value = |name: &str| {
        if columns.column_errors.contains_key(name) {
            return None;
        }
        match columns.columns.get(name).map(Vec::as_slice) {
            Some([Some(value)]) => Some(value.as_str()),
            _ => None,
        }
    };
    if value("flow_id") != Some(flow_id.to_string().as_str())
        || value("execution_id") != Some(execution_id.to_string().as_str())
    {
        return Err(WorkspaceError::JobRecordExecutionMismatch);
    }
    if published
        && (!matches!(columns.schema_version.as_deref(), Some("5" | "6"))
            || value("schema_version") != columns.schema_version.as_deref())
    {
        return Err(WorkspaceError::JobRecordDescriptorMismatch);
    }
    Ok(())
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
    let (project_id, ticket_id, stage_number, schema_version_id, ticket_shape) = match &record.capture {
        LandingCapture::Captured {
            project_id,
            ticket_id,
            stage_number,
            schema_version_id,
            ticket_shape,
            ..
        } => (
            project_id.as_deref(),
            ticket_id.as_deref(),
            stage_number.map(|number| number.to_string()),
            schema_version_id.map(|number| number.to_string()),
            ticket_shape
                .as_ref()
                .map(serde_json::to_string)
                .transpose()
                .map_err(record_error)?,
        ),
        LandingCapture::Absent { .. } => (None, None, None, None, None),
    };
    let (capture_status, capture_reason, scripts, schemas, values) = match &record.capture {
        LandingCapture::Captured {
            scripts,
            schemas,
            values,
            ..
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
    let columns: [(&str, ArrayRef); 26] = [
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
        ("project_id", strings([project_id])),
        ("ticket_id", strings([ticket_id])),
        ("stage_number", strings([stage_number.as_deref()])),
        ("project_schema_version", strings([schema_version_id.as_deref()])),
        ("ticket_shape", strings([ticket_shape.as_deref()])),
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
                        | "project_id"
                        | "ticket_id"
                        | "stage_number"
                        | "project_schema_version"
                        | "ticket_shape"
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
pub(super) fn hex_id(value: &str) -> String {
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
#[path = "record_reader_tests.rs"]
mod reader_tests;

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use aves::auth::Jwt;
    use aves::bus::BusRpcContext;
    use aves::flow::{FlowExecutionId, FlowExecutionStatus, FlowId};
    use aves::utils::test_support::MockBus;
    use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
    use tempfile::TempDir;
    use uuid::Uuid;

    use super::{
        CaptureAbsentReason, JobRecord, JobRecordStore, LandingCapture, RecordColumns, WorkIdentity,
        read_scratch_columns, validate_record_identity,
    };
    use crate::project::workspace::WorkspaceError;
    use crate::project::workspace::landing;
    use crate::project::workspace::roots::{RootAssemblyRecord, RootKind};
    use crate::utils::migrations::apply_all_migrations;

    #[test]
    fn malformed_plaintext_leaves_no_named_scratch_file() {
        let temp = TempDir::new().unwrap();
        assert!(read_scratch_columns(temp.path(), b"not parquet").is_err());
        assert_eq!(std::fs::read_dir(temp.path()).unwrap().count(), 0);
    }

    #[test]
    fn published_record_requires_exact_identity_and_version() {
        let flow = FlowId(Uuid::new_v4());
        let execution = FlowExecutionId(Uuid::new_v4());
        let mut columns = RecordColumns {
            schema_version: Some("5".into()),
            columns: BTreeMap::from([
                ("flow_id".into(), vec![Some(flow.to_string())]),
                ("execution_id".into(), vec![Some(execution.to_string())]),
                ("schema_version".into(), vec![Some("5".into())]),
            ]),
            column_types: BTreeMap::new(),
            column_errors: BTreeMap::new(),
        };
        assert!(validate_record_identity(&columns, flow, execution, true).is_ok());
        columns.columns.insert("execution_id".into(), vec![None]);
        assert!(matches!(
            validate_record_identity(&columns, flow, execution, true),
            Err(WorkspaceError::JobRecordExecutionMismatch)
        ));
        columns
            .columns
            .insert("execution_id".into(), vec![Some(execution.to_string())]);
        columns.schema_version = Some("4".into());
        assert!(matches!(
            validate_record_identity(&columns, flow, execution, true),
            Err(WorkspaceError::JobRecordDescriptorMismatch)
        ));
    }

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
        landing::begin(temp.path(), flow_id, execution_id)
            .await
            .unwrap();
        JobRecordStore::new(temp.path())
            .land(&record)
            .await
            .unwrap();
        let landing_row = landing::read_row(temp.path(), execution_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(landing_row.flow_id, flow_id.to_string());
        assert!(landing_row.decision.is_none());
        let mut other_flow = record.clone();
        other_flow.flow_id = FlowId(Uuid::new_v4());
        other_flow.root.flow_id = other_flow.flow_id;
        assert!(matches!(
            JobRecordStore::new(temp.path()).land(&other_flow).await,
            Err(crate::project::workspace::WorkspaceError::JobRecordExecutionMismatch)
        ));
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
        let (sender, _bus) = MockBus::new(4);
        let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned()));
        let columns = JobRecordStore::new(temp.path())
            .read_columns(&context, flow_id, execution_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(columns.columns["flow_id"], vec![Some(flow_id.to_string())]);
        assert_eq!(columns.columns["execution_id"], vec![Some(execution_id.to_string())]);
    }
}
