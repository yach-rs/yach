use std::error::Error as StdError;
use std::future::Future;
use std::io::ErrorKind;
use std::path::Path;

use aves::bus::BusRpcContext;
use aves::flow::FlowExecutionId;
use aves::machine::messages::{UnpinContentInput, dispatch_unpin_content};
use aves::machine::{ContentRoot, MachineError};
use aves::utils::database::connect_database;

use crate::project::types::ProjectLanding;
use crate::project::types::created_at;
use crate::utils::database::open_local_db;

use super::WorkspaceError;
use super::publish::{PublishedRecord, record_tag};
use super::record::hex_id;

const EXPIRED_SQL: &str = include_str!("queries/retention_expired.sql");
const CLEAR_SQL: &str = include_str!("queries/retention_clear.sql");
const CLEAR_RECIPIENTS_SQL: &str = include_str!("queries/retention_clear_recipients.sql");

trait Unpin: Sync {
    fn unpin(&self, tag: String) -> impl Future<Output = Result<(), MachineError>> + Send;
}

struct BusUnpin<'a>(&'a BusRpcContext);

impl Unpin for BusUnpin<'_> {
    async fn unpin(&self, tag: String) -> Result<(), MachineError> {
        dispatch_unpin_content(self.0, UnpinContentInput { tag }).await?;
        Ok(())
    }
}

/// Reclaims expired discarded records; unpin makes blob content eligible for Machine GC.
pub(crate) async fn sweep_expired_records(config_dir: &Path, bus: &BusRpcContext) -> Result<(), WorkspaceError> {
    let now = created_at().map_err(|_| WorkspaceError::RetentionClock)?;
    sweep_at(config_dir, &BusUnpin(bus), now).await
}

struct ExpiredRecord {
    execution: String,
    location: String,
    descriptor: Option<String>,
    result: Option<String>,
    flow: String,
}

async fn sweep_at<M: Unpin>(config_dir: &Path, machine: &M, now: i64) -> Result<(), WorkspaceError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(EXPIRED_SQL, (now,))
        .await
        .map_err(record_error)?;
    let mut records = Vec::new();
    while let Some(row) = rows.next().await.map_err(record_error)? {
        records.push(ExpiredRecord {
            execution: row.get(0).map_err(record_error)?,
            location: row.get(1).map_err(record_error)?,
            descriptor: row.get(2).map_err(record_error)?,
            result: row.get(3).map_err(record_error)?,
            flow: row.get(4).map_err(record_error)?,
        });
    }
    drop(rows);
    let mut first_error = None;
    for record in records {
        let tombstone = match cleanup_record(config_dir, machine, &record).await {
            Ok(tombstone) => tombstone,
            Err(error) => {
                tracing::warn!(execution_id = %record.execution, %error, "discarded record cleanup deferred");
                if first_error.is_none() {
                    first_error = Some(error);
                }
                continue;
            }
        };
        if let Err(error) = connection
            .execute(
                CLEAR_RECIPIENTS_SQL,
                (
                    record.execution.as_str(),
                    now,
                    record.descriptor.as_deref(),
                    record.result.as_deref(),
                ),
            )
            .await
        {
            if first_error.is_none() {
                first_error = Some(record_error(error));
            }
            continue;
        }
        let update = connection
            .execute(
                CLEAR_SQL,
                (record.execution, now, tombstone, record.descriptor, record.result),
            )
            .await;
        if first_error.is_none() {
            match update {
                Ok(1) => {}
                Ok(_) => first_error = Some(WorkspaceError::JobRecordDescriptorMismatch),
                Err(error) => first_error = Some(record_error(error)),
            }
        }
    }
    match first_error {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

async fn cleanup_record<M: Unpin>(
    config_dir: &Path,
    machine: &M,
    record: &ExpiredRecord,
) -> Result<String, WorkspaceError> {
    let id = uuid::Uuid::parse_str(&record.execution).map_err(record_error)?;
    let execution = FlowExecutionId(id);
    if execution.to_string() != record.execution {
        return Err(WorkspaceError::JobRecordExecutionMismatch);
    }
    let descriptor: PublishedRecord = serde_json::from_str(
        record
            .descriptor
            .as_deref()
            .ok_or(WorkspaceError::JobRecordDescriptorInvalid)?,
    )
    .map_err(|_| WorkspaceError::JobRecordDescriptorInvalid)?;
    if descriptor.execution_id != execution || !matches!(descriptor.format_version, 5 | 6) {
        return Err(WorkspaceError::JobRecordDescriptorMismatch);
    }
    if !matches!(&descriptor.root, ContentRoot::Raw(_)) {
        return Err(WorkspaceError::JobRecordDescriptorInvalid);
    }
    let result = record
        .result
        .as_deref()
        .ok_or(WorkspaceError::LandingIncomplete)?;
    let landing: ProjectLanding = serde_json::from_str(result).map_err(record_error)?;
    if landing.execution_id != execution || landing.flow_id.to_string() != record.flow || landing.work.is_some() {
        return Err(WorkspaceError::JobRecordDescriptorMismatch);
    }
    let existing: serde_json::Value = serde_json::from_str(result).map_err(record_error)?;
    if existing.get("record_ref").is_some() {
        return Err(WorkspaceError::JobRecordDescriptorMismatch);
    }
    let mut tombstone = serde_json::to_value(&landing).map_err(record_error)?;
    let object = tombstone
        .as_object_mut()
        .ok_or(WorkspaceError::LandingIncomplete)?;
    object.insert(
        "record_ref".to_owned(),
        serde_json::to_value(descriptor.root).map_err(record_error)?,
    );
    let tombstone = serde_json::to_string(&tombstone).map_err(record_error)?;
    let directory = config_dir.join("job_records");
    let name = hex_id(&record.execution);
    let parquet = directory.join([name.as_str(), ".parquet"].concat());
    if !record.location.is_empty() && Path::new(&record.location) != parquet {
        return Err(WorkspaceError::JobRecordPathInvalid);
    }
    validate_directory(&directory)?;
    machine
        .unpin(record_tag(execution))
        .await
        .map_err(|error| WorkspaceError::PublishMachine(Box::new(error)))?;
    remove_file(&parquet)?;
    remove_file(&parquet.with_extension("prepared.json"))?;
    remove_record_temporaries(&directory, &name)?;
    Ok(tombstone)
}

fn validate_directory(directory: &Path) -> Result<(), WorkspaceError> {
    match std::fs::symlink_metadata(directory) {
        Ok(metadata) if metadata.file_type().is_dir() => Ok(()),
        Ok(_) => Err(WorkspaceError::JobRecordPathInvalid),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(source) => Err(WorkspaceError::WorkspaceIo {
            path: directory.to_path_buf(),
            source,
        }),
    }
}

fn remove_file(path: &Path) -> Result<(), WorkspaceError> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(source) => Err(WorkspaceError::WorkspaceIo {
            path: path.to_path_buf(),
            source,
        }),
    }
}

pub(super) fn remove_record_temporaries(directory: &Path, name: &str) -> Result<(), WorkspaceError> {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(source) => {
            return Err(WorkspaceError::WorkspaceIo {
                path: directory.to_path_buf(),
                source,
            });
        }
    };
    let prefix = [".", name, "."].concat();
    for entry in entries {
        let entry = entry.map_err(record_error)?;
        let filename = entry.file_name();
        let Some(filename) = filename.to_str() else { continue };
        if filename.starts_with(&prefix) && filename.ends_with(".tmp") {
            remove_file(&entry.path())?;
        }
    }
    Ok(())
}

fn record_error(error: impl StdError + Send + Sync + 'static) -> WorkspaceError {
    WorkspaceError::JobRecord(Box::new(error))
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    use aves::flow::{FlowExecutionId, FlowId};
    use aves::machine::{ContentRoot, MachineError};
    use aves::utils::database::connect_database;
    use tempfile::TempDir;
    use uuid::Uuid;

    use super::{Unpin, sweep_at};
    use crate::project::types::ProjectLanding;
    use crate::project::workspace::landing::{FrozenDiscard, decide};
    use crate::project::workspace::publish::{PublishedRecord, record_tag};
    use crate::project::workspace::record::{DESCRIPTOR_FORMAT_VERSION, JobRecordStore, hex_id};
    use crate::project::{LandingOutcome, ProjectLandingState};
    use crate::utils::database::open_local_db;
    use crate::utils::migrations::apply_all_migrations;

    #[derive(Default)]
    struct Machine {
        tags: Mutex<Vec<String>>,
        fail: Mutex<bool>,
    }

    impl Unpin for Machine {
        async fn unpin(&self, tag: String) -> Result<(), MachineError> {
            self.tags.lock().unwrap().push(tag);
            if *self.fail.lock().unwrap() {
                Err(MachineError::ContentUnavailable)
            } else {
                Ok(())
            }
        }
    }

    async fn fixture(
        dir: &Path,
        decision: &str,
        phase: &str,
        marker: i64,
        deadline: i64,
    ) -> (FlowExecutionId, PathBuf) {
        let execution = FlowExecutionId(Uuid::new_v4());
        let flow = FlowId(Uuid::new_v4());
        let directory = dir.join("job_records");
        std::fs::create_dir_all(&directory).unwrap();
        let parquet = directory.join([hex_id(&execution.to_string()).as_str(), ".parquet"].concat());
        std::fs::write(&parquet, b"plain").unwrap();
        std::fs::write(parquet.with_extension("prepared.json"), b"cipher").unwrap();
        let descriptor = PublishedRecord {
            root: ContentRoot::Raw([0_u8; 32].into()),
            execution_id: execution,
            format_version: DESCRIPTOR_FORMAT_VERSION,
            envelopes: Vec::new(),
        };
        let db = open_local_db(dir).await.unwrap();
        let conn = connect_database(&db).await.unwrap();
        conn.execute(
            "INSERT INTO job_records (execution_id, flow_id, record_location, landing_marker, landing_decision, landing_phase, discard_retention_deadline, publication_descriptor_json) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            (execution.to_string(), flow.to_string(), parquet.to_str().unwrap().to_owned(), marker, decision.to_owned(), phase.to_owned(), deadline, serde_json::to_string(&descriptor).unwrap()),
        ).await.unwrap();
        let result = ProjectLanding {
            flow_id: flow,
            execution_id: execution,
            record_location: parquet.to_str().unwrap().to_owned(),
            root_id: "root".to_owned(),
            workspace_path: dir.join("work"),
            work: None,
        };
        conn.execute(
            "UPDATE job_records SET landing_capture_json = ?2, landing_record_json = ?3, landing_result_json = ?4, landing_identity_json = ?5, discarded_at = ?6 WHERE execution_id = ?1",
            (execution.to_string(), "capture payload", "record payload", serde_json::to_string(&result).unwrap(), "immutable identity", 1_i64),
        ).await.unwrap();
        (execution, parquet)
    }

    #[derive(Debug, PartialEq, Eq)]
    struct RetainedFields {
        capture: Option<String>,
        record: Option<String>,
        result: Option<String>,
        identity: Option<String>,
        discarded_at: Option<i64>,
        deadline: Option<i64>,
    }

    async fn retained_fields(dir: &Path, execution: FlowExecutionId) -> RetainedFields {
        let db = open_local_db(dir).await.unwrap();
        let conn = connect_database(&db).await.unwrap();
        let mut rows = conn.query(
            "SELECT landing_capture_json, landing_record_json, landing_result_json, landing_identity_json, discarded_at, discard_retention_deadline FROM job_records WHERE execution_id = ?1",
            (execution.to_string(),),
        ).await.unwrap();
        let row = rows.next().await.unwrap().unwrap();
        RetainedFields {
            capture: row.get(0).unwrap(),
            record: row.get(1).unwrap(),
            result: row.get(2).unwrap(),
            identity: row.get(3).unwrap(),
            discarded_at: row.get(4).unwrap(),
            deadline: row.get(5).unwrap(),
        }
    }

    async fn descriptor_exists(dir: &Path, execution: FlowExecutionId) -> bool {
        let db = open_local_db(dir).await.unwrap();
        let conn = connect_database(&db).await.unwrap();
        let mut rows = conn
            .query(
                "SELECT publication_descriptor_json FROM job_records WHERE execution_id = ?1",
                (execution.to_string(),),
            )
            .await
            .unwrap();
        rows.next()
            .await
            .unwrap()
            .unwrap()
            .get::<Option<String>>(0)
            .unwrap()
            .is_some()
    }

    #[tokio::test]
    async fn frozen_deadline_and_eligibility_are_enforced() {
        let temp = TempDir::new().unwrap();
        apply_all_migrations(temp.path()).await.unwrap();
        let (expired, path) = fixture(temp.path(), "discarded", "done", 1, 100).await;
        let leftover = path
            .parent()
            .unwrap()
            .join([".", hex_id(&expired.to_string()).as_str(), ".prepared.json.example.tmp"].concat());
        std::fs::write(&leftover, b"cipher").unwrap();
        let (accepted, accepted_path) = fixture(temp.path(), "accepted", "done", 1, 100).await;
        let (pending, pending_path) = fixture(temp.path(), "discarded", "decided", 1, 100).await;
        let (unmarked, unmarked_path) = fixture(temp.path(), "discarded", "done", 0, 100).await;
        let db = open_local_db(temp.path()).await.unwrap();
        let conn = connect_database(&db).await.unwrap();
        let descriptor = serde_json::to_string(&PublishedRecord {
            root: ContentRoot::Raw([0_u8; 32].into()),
            execution_id: expired,
            format_version: DESCRIPTOR_FORMAT_VERSION,
            envelopes: Vec::new(),
        })
        .unwrap();
        let inserted = conn
            .execute(
                include_str!("queries/record_recipient_insert.sql"),
                (expired.to_string(), "late-controller", descriptor, "envelope"),
            )
            .await
            .unwrap();
        assert_eq!(inserted, 0);
        conn.execute(
            "INSERT INTO job_record_recipients (execution_id, controller, descriptor_json, envelope_json) VALUES (?1, 'controller', 'descriptor', 'envelope')",
            (expired.to_string(),),
        ).await.unwrap();
        let machine = Machine::default();
        let expired_before = retained_fields(temp.path(), expired).await;
        let accepted_before = retained_fields(temp.path(), accepted).await;
        let pending_before = retained_fields(temp.path(), pending).await;
        let unmarked_before = retained_fields(temp.path(), unmarked).await;
        sweep_at(temp.path(), &machine, 99).await.unwrap();
        assert!(path.exists());
        assert_eq!(retained_fields(temp.path(), expired).await, expired_before);
        assert!(machine.tags.lock().unwrap().is_empty());
        sweep_at(temp.path(), &machine, 100).await.unwrap();
        assert!(!path.exists());
        assert!(!path.with_extension("prepared.json").exists());
        assert!(!leftover.exists());
        assert_eq!(*machine.tags.lock().unwrap(), vec![record_tag(expired)]);
        assert!(!descriptor_exists(temp.path(), expired).await);
        let mut rows = conn
            .query(
                "SELECT COUNT(*) FROM job_record_recipients WHERE execution_id = ?1",
                (expired.to_string(),),
            )
            .await
            .unwrap();
        assert_eq!(rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(), 0);
        let expired_after = retained_fields(temp.path(), expired).await;
        assert_eq!(expired_after.capture, None);
        assert_eq!(expired_after.record, None);
        let tombstone: serde_json::Value = serde_json::from_str(expired_after.result.as_deref().unwrap()).unwrap();
        assert_eq!(
            tombstone["record_ref"],
            serde_json::to_value(ContentRoot::Raw([0_u8; 32].into())).unwrap()
        );
        assert_eq!(expired_after.identity, expired_before.identity);
        assert_eq!(expired_after.discarded_at, Some(1));
        assert_eq!(expired_after.deadline, Some(100));
        let landing: ProjectLanding = serde_json::from_str(expired_after.result.as_deref().unwrap()).unwrap();
        let state = JobRecordStore::new(temp.path())
            .read_landing(landing.flow_id, expired)
            .await
            .unwrap();
        assert!(matches!(state, ProjectLandingState::Landed { .. }));
        assert!(accepted_path.exists() && pending_path.exists() && unmarked_path.exists());
        assert_eq!(retained_fields(temp.path(), accepted).await, accepted_before);
        assert_eq!(retained_fields(temp.path(), pending).await, pending_before);
        assert_eq!(retained_fields(temp.path(), unmarked).await, unmarked_before);
        assert!(descriptor_exists(temp.path(), accepted).await);
        assert!(descriptor_exists(temp.path(), pending).await);
        assert!(descriptor_exists(temp.path(), unmarked).await);
        sweep_at(temp.path(), &machine, 101).await.unwrap();
        assert_eq!(machine.tags.lock().unwrap().len(), 1);
        assert_eq!(retained_fields(temp.path(), expired).await, expired_after);
    }

    #[tokio::test]
    async fn expiry_refuses_a_mismatched_descriptor_before_unpinning() {
        let temp = TempDir::new().unwrap();
        apply_all_migrations(temp.path()).await.unwrap();
        let (execution, path) = fixture(temp.path(), "discarded", "done", 1, 100).await;
        let db = open_local_db(temp.path()).await.unwrap();
        let conn = connect_database(&db).await.unwrap();
        let descriptor = PublishedRecord {
            root: ContentRoot::Raw([0_u8; 32].into()),
            execution_id: FlowExecutionId(Uuid::new_v4()),
            format_version: DESCRIPTOR_FORMAT_VERSION,
            envelopes: Vec::new(),
        };
        conn.execute(
            "UPDATE job_records SET publication_descriptor_json = ?2 WHERE execution_id = ?1",
            (execution.to_string(), serde_json::to_string(&descriptor).unwrap()),
        )
        .await
        .unwrap();
        let machine = Machine::default();
        assert!(sweep_at(temp.path(), &machine, 100).await.is_err());
        assert!(path.exists());
        assert!(machine.tags.lock().unwrap().is_empty());
        assert!(descriptor_exists(temp.path(), execution).await);
    }

    #[tokio::test]
    async fn retries_unpin_and_local_deletion_without_losing_identity() {
        let temp = TempDir::new().unwrap();
        apply_all_migrations(temp.path()).await.unwrap();
        let (execution, path) = fixture(temp.path(), "discarded", "done", 1, 10).await;
        let machine = Machine::default();
        let before = retained_fields(temp.path(), execution).await;
        *machine.fail.lock().unwrap() = true;
        assert!(sweep_at(temp.path(), &machine, 10).await.is_err());
        assert!(path.exists() && descriptor_exists(temp.path(), execution).await);
        assert_eq!(retained_fields(temp.path(), execution).await, before);
        *machine.fail.lock().unwrap() = false;
        std::fs::remove_file(path.with_extension("prepared.json")).unwrap();
        std::fs::create_dir(path.with_extension("prepared.json")).unwrap();
        assert!(sweep_at(temp.path(), &machine, 10).await.is_err());
        assert!(!path.exists() && descriptor_exists(temp.path(), execution).await);
        assert_eq!(retained_fields(temp.path(), execution).await, before);
        std::fs::remove_dir(path.with_extension("prepared.json")).unwrap();
        sweep_at(temp.path(), &machine, 10).await.unwrap();
        assert!(!descriptor_exists(temp.path(), execution).await);
        let after = retained_fields(temp.path(), execution).await;
        assert_eq!(after.capture, None);
        assert_eq!(after.record, None);
        let tombstone: serde_json::Value = serde_json::from_str(after.result.as_deref().unwrap()).unwrap();
        assert_eq!(
            tombstone["record_ref"],
            serde_json::to_value(ContentRoot::Raw([0_u8; 32].into())).unwrap()
        );
        assert_eq!(after.identity, before.identity);
        assert_eq!(after.deadline, before.deadline);
        assert_eq!(machine.tags.lock().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn expiry_keeps_finished_landing_but_removes_frozen_plaintext_inputs() {
        use crate::project::types::{ProjectLanding, ProjectLandingState};
        use crate::project::workspace::record::JobRecordStore;

        let temp = TempDir::new().unwrap();
        apply_all_migrations(temp.path()).await.unwrap();
        let (execution, path) = fixture(temp.path(), "discarded", "done", 1, 100).await;
        let db = open_local_db(temp.path()).await.unwrap();
        let conn = connect_database(&db).await.unwrap();
        let mut rows = conn
            .query(
                "SELECT flow_id FROM job_records WHERE execution_id = ?1",
                (execution.to_string(),),
            )
            .await
            .unwrap();
        let flow = FlowId(
            Uuid::parse_str(
                &rows
                    .next()
                    .await
                    .unwrap()
                    .unwrap()
                    .get::<String>(0)
                    .unwrap(),
            )
            .unwrap(),
        );
        drop(rows);
        let result = serde_json::to_string(&ProjectLanding {
            flow_id: flow,
            execution_id: execution,
            record_location: path.to_str().unwrap().into(),
            root_id: "root".into(),
            workspace_path: temp.path().join("execution"),
            work: None,
        })
        .unwrap();
        conn.execute("UPDATE job_records SET landing_result_json = ?2, landing_capture_json = 'private capture', landing_record_json = 'private record' WHERE execution_id = ?1", (execution.to_string(), result.as_str())).await.unwrap();
        let machine = Machine::default();
        sweep_at(temp.path(), &machine, 100).await.unwrap();
        let store = JobRecordStore::new(temp.path());
        let ProjectLandingState::Landed { landing } = store.read_landing(flow, execution).await.unwrap() else {
            panic!("expected landed")
        };
        assert_eq!(landing.flow_id, flow);
        assert_eq!(landing.execution_id, execution);
        assert_eq!(landing.root_id, "root");
        assert!(landing.work.is_none());
        let mut rows = conn.query("SELECT landing_result_json, landing_capture_json, landing_record_json, discard_retention_deadline FROM job_records WHERE execution_id = ?1", (execution.to_string(),)).await.unwrap();
        let row = rows.next().await.unwrap().unwrap();
        let stored: serde_json::Value = serde_json::from_str(&row.get::<String>(0).unwrap()).unwrap();
        assert_eq!(
            stored["record_ref"],
            serde_json::to_value(ContentRoot::Raw([0_u8; 32].into())).unwrap()
        );
        assert!(row.get::<Option<String>>(1).unwrap().is_none());
        assert!(row.get::<Option<String>>(2).unwrap().is_none());
        assert_eq!(row.get::<i64>(3).unwrap(), 100);
        drop(rows);
        store.release_payload(flow, execution).await.unwrap();
        sweep_at(temp.path(), &machine, 101).await.unwrap();
        assert_eq!(machine.tags.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn changing_retention_after_discard_does_not_move_expiry() {
        let temp = TempDir::new().unwrap();
        apply_all_migrations(temp.path()).await.unwrap();
        let (execution, path) = fixture(temp.path(), "discarded", "done", 1, 100).await;
        let db = open_local_db(temp.path()).await.unwrap();
        let conn = connect_database(&db).await.unwrap();
        conn.execute(
            "UPDATE job_records SET landing_decision = NULL, discard_retention_deadline = NULL WHERE execution_id = ?1",
            (execution.to_string(),),
        )
        .await
        .unwrap();
        decide(
            temp.path(),
            execution,
            LandingOutcome::Discarded,
            Some(FrozenDiscard {
                discarded_at: 1,
                deadline: 100,
            }),
        )
        .await
        .unwrap();
        let frozen = decide(
            temp.path(),
            execution,
            LandingOutcome::Discarded,
            Some(FrozenDiscard {
                discarded_at: 2,
                deadline: 999,
            }),
        )
        .await
        .unwrap();
        assert_eq!(frozen.discard_retention_deadline, Some(100));
        conn.execute(
            "UPDATE job_records SET landing_phase = 'done' WHERE execution_id = ?1",
            (execution.to_string(),),
        )
        .await
        .unwrap();
        sweep_at(temp.path(), &Machine::default(), 100)
            .await
            .unwrap();
        assert!(!path.exists());
        assert!(!descriptor_exists(temp.path(), execution).await);
    }
}
