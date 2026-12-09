use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use arrow::array::StringArray;
use arrow::datatypes::Schema;
use arrow::record_batch::RecordBatch;
use aves::auth::{Jwt, MachineIssuerId};
use aves::bus::BusRpcContext;
use aves::flow::{FlowExecutionId, FlowExecutionStatus, FlowId};
use aves::machine::messages::{MachineRequest, MachineRequestPayload, MachineResponse};
use aves::machine::{ContentEnvelope, ContentHash, ContentRoot, MachineDomain, MachineError};
use aves::utils::database::connect_database;
use aves::utils::test_support::MockBus;
use parquet::arrow::ArrowWriter;
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use serde_json::json;
use tempfile::TempDir;
use uuid::Uuid;

use super::{JobRecord, JobRecordStore, LandingCapture, write_record_file};
use crate::project::delegation::client::DelegationClientError;
use crate::project::delegation::{DelegationManifest, DelegationPhase, advance, create};
use crate::project::messages::{
    DelegatedExecutionRecordOpenedOutput, DelegatedExecutionRecordsListedOutput, ListDelegatedExecutionRecordsInput,
    OpenDelegatedExecutionRecordInput,
};
use crate::project::records::{DelegatedExecutionRecord, DelegatedRecordDescriptor};
use crate::project::remote_records::RemoteRecordsPeer;
use crate::project::workspace::WorkspaceError;
use crate::project::workspace::publish::PublishedRecord;
use crate::project::workspace::roots::{RootAssemblyRecord, RootKind};
use crate::utils::database::open_local_db;
use crate::utils::migrations::apply_all_migrations;

const CIPHERTEXT: &[u8] = b"fixture ciphertext";
const WAIT: Duration = Duration::from_secs(5);

struct RecordPeerFixture {
    controller: MachineIssuerId,
    executor: MachineIssuerId,
    record: DelegatedExecutionRecord,
    additional: ContentEnvelope,
    paginated: bool,
    calls: AtomicUsize,
}

impl RemoteRecordsPeer for RecordPeerFixture {
    async fn list(
        &self,
        target: MachineIssuerId,
        input: ListDelegatedExecutionRecordsInput,
    ) -> Result<DelegatedExecutionRecordsListedOutput, DelegationClientError> {
        assert_eq!(input.requester, self.controller);
        assert_eq!(input.project_id, "project-1");
        if target != self.executor {
            return Err(DelegationClientError::RemoteUnavailable);
        }
        self.calls.fetch_add(1, Ordering::Relaxed);
        Ok(DelegatedExecutionRecordsListedOutput {
            records: if input.offset == 0 {
                vec![self.record.clone()]
            } else {
                Vec::new()
            },
            next_offset: self.paginated.then_some(input.offset + 1),
        })
    }

    async fn open(
        &self,
        target: MachineIssuerId,
        input: OpenDelegatedExecutionRecordInput,
    ) -> Result<DelegatedExecutionRecordOpenedOutput, DelegationClientError> {
        assert_eq!(target, self.executor);
        assert_eq!(input.requester, self.controller);
        assert_eq!(input.project_id, "project-1");
        assert_eq!(input.flow_id, self.record.flow_id);
        assert_eq!(input.execution_id, self.record.execution_id);
        Ok(DelegatedExecutionRecordOpenedOutput {
            record: self.record.clone(),
            additional_envelopes: vec![self.additional.clone()],
        })
    }
}

async fn grant_record(
    dir: &Path,
    controller: &MachineIssuerId,
    executor: &MachineIssuerId,
    flow: FlowId,
    execution: FlowExecutionId,
) {
    use aves::flow::FlowDefinition;
    let definition = FlowDefinition {
        flow_id: flow,
        name: "child".into(),
        revision: 1,
        graph: serde_json::from_value(json!({"version": 1, "root": {"type": "Leaf", "node": {
            "node_kind": "EchoNode", "id": Uuid::new_v4(), "label": "echo",
            "constraints": {"runtime": {}, "capabilities": []},
            "data_space": {"code_paths": [], "state_paths": []},
            "configuration": {}, "inputs": [], "outputs": []
        }}}))
        .unwrap(),
        blackboard_defaults: json!({}),
        editor_metadata: json!({}),
        automatic_enabled: true,
        workspace_mappings: Vec::new(),
    };
    let manifest = DelegationManifest {
        purpose: Default::default(),
        project_id: "project-1".into(),
        controller: controller.clone(),
        executor: executor.clone(),
        flow_id: flow,
        base_commit: "a".repeat(40),
        definition,
        interactive_launch: None,
        interactive_subject: None,
        interactive_initial_prompt: None,
        session_name: None,
        transfer_grants: Vec::new(),
    };
    let id = Uuid::new_v4();
    create(dir, id, &manifest).await.unwrap();
    advance(
        dir,
        id,
        DelegationPhase::Prepared,
        DelegationPhase::StartAttempted,
        None,
    )
    .await
    .unwrap();
    advance(
        dir,
        id,
        DelegationPhase::StartAttempted,
        DelegationPhase::Running,
        Some(execution),
    )
    .await
    .unwrap();
}

struct Fixture {
    dir: TempDir,
    flow: FlowId,
    execution: FlowExecutionId,
    descriptor: PublishedRecord,
    parquet: Vec<u8>,
}

impl Fixture {
    async fn new() -> Self {
        let dir = TempDir::new().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let flow = FlowId(Uuid::new_v4());
        let execution = FlowExecutionId(Uuid::new_v4());
        let record = JobRecord {
            execution_id: execution,
            flow_id: flow,
            outcome: FlowExecutionStatus::Succeeded,
            agents: Vec::new(),
            agent_identity_available: false,
            node_correlations: Vec::new(),
            root: RootAssemblyRecord {
                root_id: "fixture-root".into(),
                execution_id: execution,
                flow_id: flow,
                kind: RootKind::FreshCheckout,
                project_root: dir.path().join("project"),
                mount_point: dir.path().join("execution"),
                managed_parent: None,
                phase_branch: None,
                commit_id: "fixture-commit".into(),
                scope: Vec::new(),
            },
            work: None,
            scope: Vec::new(),
            capture: LandingCapture::Captured {
                stage_ref: None,
                project_id: Some("project-1".into()),
                ticket_id: Some("ticket-1".into()),
                stage_number: Some(1),
                schema_version_id: Some(12),
                ticket_shape: Some(Box::new(json!({
                    "id":"ticket-1", "projectId":"project-1", "title":"Captured",
                    "state":"active", "currentStage":1, "entries":[{
                        "stageNumber":1, "definition":{"stage":{"stage":{
                            "child":{"referenced":{"flow_id":flow}}, "gate":"flowCompletes", "permissionSetIds":[]
                        }}}, "status":"running", "childFlowId":flow, "executionId":execution, "sessionId":null
                    }]
                }))),
                scripts: None,
                schemas: Box::new(json!({"issue": {"type": "string"}})),
                values: Box::new(json!({"issue": "captured"})),
            },
        };
        let path = dir.path().join("fixture.parquet");
        write_record_file(&path, &record).unwrap();
        let parquet = std::fs::read(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        let hash = blake3::hash(CIPHERTEXT).into();
        let machine = MachineIssuerId::from(iroh::SecretKey::from_bytes(&[7; 32]).public());
        let descriptor = PublishedRecord {
            root: ContentRoot::Raw(hash),
            execution_id: execution,
            format_version: 6,
            envelopes: vec![ContentEnvelope {
                signer: machine.clone(),
                recipient: machine,
                ciphertext_hash: ContentHash(hash),
                encapsulated_key: [1; 32],
                wrapped_key: vec![2, 3],
                signature: [4; 64],
            }],
        };
        let database = open_local_db(dir.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        connection.execute(
            "INSERT INTO job_records (execution_id, flow_id, record_location, landing_marker, publication_descriptor_json) VALUES (?1, ?2, '', 1, ?3)",
            (execution.to_string(), flow.to_string(), serde_json::to_string(&descriptor).unwrap()),
        ).await.unwrap();
        Self {
            dir,
            flow,
            execution,
            descriptor,
            parquet,
        }
    }

    async fn update(&self, sql: &str, value: impl Into<String>) {
        let database = open_local_db(self.dir.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        connection
            .execute(sql, (value.into(), self.execution.to_string()))
            .await
            .unwrap();
    }

    fn context(&self) -> (BusRpcContext, MockBus) {
        let (sender, bus) = MockBus::new(4);
        (
            BusRpcContext::authenticated(sender, Jwt::from_opaque("reader-test".into())),
            bus,
        )
    }

    async fn peer(&self, paginated: bool) -> RecordPeerFixture {
        let controller = MachineIssuerId::from(iroh::SecretKey::from_bytes(&[8; 32]).public());
        let executor = self.descriptor.envelopes[0].signer.clone();
        grant_record(self.dir.path(), &controller, &executor, self.flow, self.execution).await;
        let descriptor = DelegatedRecordDescriptor {
            root: self.descriptor.root,
            execution_id: self.execution,
            format_version: self.descriptor.format_version,
            envelopes: self.descriptor.envelopes.clone(),
        };
        let mut additional = self.descriptor.envelopes[0].clone();
        additional.recipient = controller.clone();
        RecordPeerFixture {
            controller,
            executor,
            additional,
            paginated,
            calls: AtomicUsize::new(0),
            record: DelegatedExecutionRecord {
                project_id: "project-1".into(),
                ticket_id: Some("ticket-1".into()),
                stage_number: Some(1),
                flow_id: self.flow,
                execution_id: self.execution,
                outcome: Some(FlowExecutionStatus::Succeeded),
                complete: true,
                disposition: None,
                retention_deadline: None,
                landed_at: None,
                descriptor: Some(descriptor),
            },
        }
    }
}

fn entries(path: &Path) -> Vec<std::ffi::OsString> {
    let mut names: Vec<_> = std::fs::read_dir(path)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    names.sort();
    names
}

async fn read_with_plaintext(
    fixture: &Fixture,
    plaintext: Vec<u8>,
) -> Result<Option<super::RecordColumns>, WorkspaceError> {
    let (context, mut bus) = fixture.context();
    let store = JobRecordStore::new(fixture.dir.path());
    let read = store.read_columns(&context, fixture.flow, fixture.execution);
    let respond = async {
        let request = bus
            .expect_request::<MachineDomain, MachineRequest>(WAIT)
            .await;
        assert!(matches!(request.payload, MachineRequestPayload::ReadContent { .. }));
        request
            .reply_to
            .send(Ok(MachineResponse::ContentBytes {
                bytes: CIPHERTEXT.to_vec(),
            }))
            .unwrap();
        let request = bus
            .expect_request::<MachineDomain, MachineRequest>(WAIT)
            .await;
        assert!(matches!(request.payload, MachineRequestPayload::DecryptContent { .. }));
        request
            .reply_to
            .send(Ok(MachineResponse::ContentDecrypted { plaintext }))
            .unwrap();
    };
    let (result, ()) = tokio::join!(read, respond);
    result
}

#[tokio::test]
async fn absent_peer_service_names_all_authorized_executors() {
    let fixture = Fixture::new().await;
    let peer = fixture.peer(false).await;
    let other = MachineIssuerId::from(iroh::SecretKey::from_bytes(&[9; 32]).public());
    grant_record(
        fixture.dir.path(),
        &peer.controller,
        &other,
        FlowId(Uuid::new_v4()),
        FlowExecutionId(Uuid::new_v4()),
    )
    .await;
    let (records, unavailable, truncated) = crate::project::remote_records::list_for_requester::<RecordPeerFixture>(
        fixture.dir.path(),
        None,
        "project-1",
        &peer.controller,
    )
    .await
    .unwrap();
    assert!(records.is_empty());
    assert!(!truncated);
    assert_eq!(unavailable.len(), 2);
    assert!(
        unavailable
            .iter()
            .any(|item| item.executor == peer.executor)
    );
    assert!(unavailable.iter().any(|item| item.executor == other));
}

#[tokio::test]
async fn list_combines_success_unavailable_peer_and_truncated_pagination() {
    let fixture = Fixture::new().await;
    let peer = fixture.peer(true).await;
    let other = MachineIssuerId::from(iroh::SecretKey::from_bytes(&[9; 32]).public());
    grant_record(
        fixture.dir.path(),
        &peer.controller,
        &other,
        FlowId(Uuid::new_v4()),
        FlowExecutionId(Uuid::new_v4()),
    )
    .await;
    let (records, unavailable, truncated) = crate::project::remote_records::list_for_requester(
        fixture.dir.path(),
        Some(&peer),
        "project-1",
        &peer.controller,
    )
    .await
    .unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].executor, peer.executor);
    assert_eq!(records[0].record.execution_id, fixture.execution);
    assert_eq!(unavailable.len(), 1);
    assert_eq!(unavailable[0].executor, other);
    assert!(truncated);
    assert_eq!(peer.calls.load(Ordering::Relaxed), 64);
}

#[tokio::test]
async fn remote_descriptor_reads_original_and_added_envelopes_before_hydration() {
    let fixture = Fixture::new().await;
    let peer = fixture.peer(false).await;
    let (context, mut bus) = fixture.context();
    let descriptor = &fixture.descriptor;
    let read = crate::project::remote_records::open_for_requester(
        fixture.dir.path(),
        &context,
        &peer,
        "project-1",
        fixture.flow,
        fixture.execution,
        &peer.controller,
    );
    let respond = async {
        let request = bus
            .expect_request::<MachineDomain, MachineRequest>(WAIT)
            .await;
        assert!(matches!(
            request.payload,
            MachineRequestPayload::FetchContentFromPeer { .. }
        ));
        request
            .reply_to
            .send(Ok(MachineResponse::ContentImported { root: descriptor.root }))
            .unwrap();
        let request = bus
            .expect_request::<MachineDomain, MachineRequest>(WAIT)
            .await;
        assert!(matches!(request.payload, MachineRequestPayload::ReadContent { .. }));
        request
            .reply_to
            .send(Ok(MachineResponse::ContentBytes {
                bytes: CIPHERTEXT.to_vec(),
            }))
            .unwrap();
        let request = bus
            .expect_request::<MachineDomain, MachineRequest>(WAIT)
            .await;
        match &request.payload {
            MachineRequestPayload::DecryptContent { content } => {
                assert_eq!(content.envelopes.len(), 2);
                assert_eq!(content.envelopes[1].recipient, peer.controller);
            }
            _ => panic!("expected decrypt request"),
        }
        request
            .reply_to
            .send(Ok(MachineResponse::ContentDecrypted {
                plaintext: fixture.parquet.clone(),
            }))
            .unwrap();
        let request = bus
            .expect_request::<MachineDomain, MachineRequest>(WAIT)
            .await;
        assert!(matches!(request.payload, MachineRequestPayload::UnpinContent { .. }));
        request.reply_to.send(Ok(MachineResponse::Success)).unwrap();
    };
    let (columns, ()) = tokio::join!(read, respond);
    let detail = crate::ticket::archived_detail(
        columns.unwrap(),
        "project-1",
        "Project".into(),
        fixture.flow,
        fixture.execution,
    );
    assert!(detail.is_some());
}

#[tokio::test]
async fn remote_fetch_rejects_wrong_ciphertext_and_unpins_without_decrypting() {
    let fixture = Fixture::new().await;
    let (context, mut bus) = fixture.context();
    let descriptor = &fixture.descriptor;
    let executor = descriptor.envelopes[0].signer.clone();
    let wire = DelegatedRecordDescriptor {
        root: descriptor.root,
        execution_id: descriptor.execution_id,
        format_version: descriptor.format_version,
        envelopes: descriptor.envelopes.clone(),
    };
    let read = crate::project::remote_records::fetch_columns(
        fixture.dir.path(),
        &context,
        &executor,
        crate::project::remote_records::RemoteColumns {
            descriptor: wire,
            additional_envelopes: Vec::new(),
            retention_deadline: None,
            flow_id: fixture.flow,
            execution_id: fixture.execution,
        },
    );
    let respond = async {
        let request = bus
            .expect_request::<MachineDomain, MachineRequest>(WAIT)
            .await;
        assert!(matches!(
            request.payload,
            MachineRequestPayload::FetchContentFromPeer { .. }
        ));
        request
            .reply_to
            .send(Ok(MachineResponse::ContentImported { root: descriptor.root }))
            .unwrap();
        let request = bus
            .expect_request::<MachineDomain, MachineRequest>(WAIT)
            .await;
        assert!(matches!(request.payload, MachineRequestPayload::ReadContent { .. }));
        request
            .reply_to
            .send(Ok(MachineResponse::ContentBytes {
                bytes: b"wrong".to_vec(),
            }))
            .unwrap();
        let request = bus
            .expect_request::<MachineDomain, MachineRequest>(WAIT)
            .await;
        assert!(matches!(request.payload, MachineRequestPayload::UnpinContent { .. }));
        request.reply_to.send(Ok(MachineResponse::Success)).unwrap();
    };
    let (result, ()) = tokio::join!(read, respond);
    assert!(matches!(result, Err(crate::project::ProjectError::Workspace(error))
        if matches!(*error, WorkspaceError::JobRecordDescriptorMismatch)));
}

fn parquet_with_wrong_metadata(fixture: &Fixture) -> Vec<u8> {
    let source = fixture.dir.path().join("source.parquet");
    let destination = fixture.dir.path().join("modified.parquet");
    std::fs::write(&source, &fixture.parquet).unwrap();
    let mut reader = ParquetRecordBatchReaderBuilder::try_new(std::fs::File::open(&source).unwrap())
        .unwrap()
        .build()
        .unwrap();
    let batch = reader.next().unwrap().unwrap();
    let source_schema = batch.schema();
    let mut metadata = source_schema.metadata().clone();
    metadata.insert(String::from("yach.job_record.schema_version"), String::from("4"));
    let schema = Arc::new(Schema::new_with_metadata(source_schema.fields().clone(), metadata));
    let batch = RecordBatch::try_new(schema.clone(), batch.columns().to_vec()).unwrap();
    let file = std::fs::File::create(&destination).unwrap();
    let mut writer = ArrowWriter::try_new(file, schema, None).unwrap();
    writer.write(&batch).unwrap();
    writer.close().unwrap();
    let bytes = std::fs::read(&destination).unwrap();
    std::fs::remove_file(source).unwrap();
    std::fs::remove_file(destination).unwrap();
    bytes
}

fn parquet_as_version_five(fixture: &Fixture) -> Vec<u8> {
    let source = fixture.dir.path().join("source-v5.parquet");
    let destination = fixture.dir.path().join("legacy.parquet");
    std::fs::write(&source, &fixture.parquet).unwrap();
    let mut reader = ParquetRecordBatchReaderBuilder::try_new(std::fs::File::open(&source).unwrap())
        .unwrap()
        .build()
        .unwrap();
    let batch = reader.next().unwrap().unwrap();
    let original = batch.schema();
    let mut metadata = original.metadata().clone();
    metadata.insert(String::from("yach.job_record.schema_version"), String::from("5"));
    let schema = Arc::new(Schema::new_with_metadata(original.fields().clone(), metadata));
    let mut arrays = batch.columns().to_vec();
    arrays[schema.index_of("schema_version").unwrap()] = Arc::new(StringArray::from(vec![Some("5")]));
    let legacy = RecordBatch::try_new(schema.clone(), arrays).unwrap();
    let mut writer = ArrowWriter::try_new(std::fs::File::create(&destination).unwrap(), schema, None).unwrap();
    writer.write(&legacy).unwrap();
    writer.close().unwrap();
    let bytes = std::fs::read(&destination).unwrap();
    std::fs::remove_file(source).unwrap();
    std::fs::remove_file(destination).unwrap();
    bytes
}

#[tokio::test]
async fn encrypted_v5_record_decodes_but_never_hydrates_as_archived_ticket() {
    let fixture = Fixture::new().await;
    let mut descriptor = fixture.descriptor.clone();
    descriptor.format_version = 5;
    fixture
        .update(
            "UPDATE job_records SET publication_descriptor_json = ?1 WHERE execution_id = ?2",
            serde_json::to_string(&descriptor).unwrap(),
        )
        .await;
    let before = entries(fixture.dir.path());
    let plaintext = parquet_as_version_five(&fixture);
    let columns = read_with_plaintext(&fixture, plaintext)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(columns.schema_version.as_deref(), Some("5"));
    assert!(
        crate::ticket::archived_detail(columns, "project-1", "Project".into(), fixture.flow, fixture.execution)
            .is_none()
    );
    assert_eq!(entries(fixture.dir.path()), before);
}

#[tokio::test]
async fn project_opens_frozen_archive_without_an_intent_binding_or_live_ticket() {
    use crate::project::ProjectResponse;
    use crate::project::actor::Actor;
    use aves::runtime::ServiceReader;
    use jj_lib::config::{ConfigLayer, ConfigSource, StackedConfig};
    use jj_lib::settings::UserSettings;
    use tokio::sync::mpsc;

    let fixture = Fixture::new().await;
    let database = open_local_db(fixture.dir.path()).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    connection
        .execute(
            "INSERT INTO projects (id, name, created_at) VALUES ('project-1', 'Project', 1)",
            (),
        )
        .await
        .unwrap();
    connection.execute("UPDATE job_records SET captured_project_id = 'project-1', captured_ticket_id = 'ticket-1', captured_stage_number = 1 WHERE execution_id = ?1", (fixture.execution.to_string(),)).await.unwrap();
    let mut user = ConfigLayer::empty(ConfigSource::User);
    user.set_value("user.name", "Fixture").unwrap();
    user.set_value("user.email", "fixture@example.invalid")
        .unwrap();
    let mut config = StackedConfig::with_defaults();
    config.add_layer(user);
    let settings = UserSettings::from_config_and_home_dir(config, None).unwrap();
    let (context, mut bus) = fixture.context();
    let (_requests_tx, requests) = mpsc::channel(4);
    let (broadcasts, _broadcasts_rx) = mpsc::channel(4);
    let actor = Actor::new(
        crate::app::ProfileRoots::new(fixture.dir.path().to_path_buf(), fixture.dir.path().join("cache")),
        settings,
        requests,
        broadcasts,
        ServiceReader::from_published_test_service(crate::ticket::unavailable_test_service()),
        context,
    );
    let open = actor.open_execution_record("project-1".into(), fixture.flow, fixture.execution);
    let respond = async {
        let read = bus
            .expect_request::<MachineDomain, MachineRequest>(WAIT)
            .await;
        assert!(matches!(read.payload, MachineRequestPayload::ReadContent { .. }));
        read.reply_to
            .send(Ok(MachineResponse::ContentBytes {
                bytes: CIPHERTEXT.to_vec(),
            }))
            .unwrap();
        let decrypt = bus
            .expect_request::<MachineDomain, MachineRequest>(WAIT)
            .await;
        assert!(matches!(decrypt.payload, MachineRequestPayload::DecryptContent { .. }));
        decrypt
            .reply_to
            .send(Ok(MachineResponse::ContentDecrypted {
                plaintext: fixture.parquet.clone(),
            }))
            .unwrap();
    };
    let (result, ()) = tokio::join!(open, respond);
    let ProjectResponse::ExecutionRecordOpened {
        columns: original_columns,
        detail: Some(detail),
    } = result.unwrap()
    else {
        panic!("expected archived projection")
    };
    assert!(detail.archived);
    assert_eq!(detail.view.ticket.title, "Captured");
    assert_eq!(
        detail.stages.unwrap()[0]
            .captured
            .as_ref()
            .unwrap()
            .schema_version_id,
        Some(12)
    );
    connection.execute("INSERT INTO tickets (id, project_id, title, state, current_stage, shape_path) VALUES ('ticket-1', 'project-1', 'Ticket', '\"active\"', 1, '')", ()).await.unwrap();
    connection
        .execute("INSERT INTO ticket_archives (ticket_id) VALUES ('ticket-1')", ())
        .await
        .unwrap();
    connection.execute("INSERT INTO ticket_archive_index (ticket_id, artifact_locator, artifact_digest, change_id) VALUES ('ticket-1', 'missing.parquet', 'digest', 'change-1')", ()).await.unwrap();
    let open = actor.open_execution_record("project-1".into(), fixture.flow, fixture.execution);
    let respond = async {
        let read = bus
            .expect_request::<MachineDomain, MachineRequest>(WAIT)
            .await;
        read.reply_to
            .send(Ok(MachineResponse::ContentBytes {
                bytes: CIPHERTEXT.to_vec(),
            }))
            .unwrap();
        let decrypt = bus
            .expect_request::<MachineDomain, MachineRequest>(WAIT)
            .await;
        decrypt
            .reply_to
            .send(Ok(MachineResponse::ContentDecrypted {
                plaintext: fixture.parquet.clone(),
            }))
            .unwrap();
    };
    let (result, ()) = tokio::join!(open, respond);
    let ProjectResponse::ExecutionRecordOpened { columns, detail } = result.unwrap() else {
        panic!("expected record")
    };
    assert_eq!(columns, original_columns);
    assert!(detail.is_none());
}

#[tokio::test]
async fn decrypted_record_with_wrong_identity_or_version_is_rejected() {
    let fixture = Fixture::new().await;
    let other = Fixture::new().await;
    let before = entries(fixture.dir.path());
    assert!(matches!(
        read_with_plaintext(&fixture, other.parquet.clone()).await,
        Err(WorkspaceError::JobRecordExecutionMismatch)
    ));
    let wrong_version = parquet_with_wrong_metadata(&fixture);
    assert!(matches!(
        read_with_plaintext(&fixture, wrong_version).await,
        Err(WorkspaceError::JobRecordDescriptorMismatch)
    ));
    assert_eq!(entries(fixture.dir.path()), before);
}

#[tokio::test]
async fn unavailable_bus_context_is_not_reported_as_a_verified_record() {
    let fixture = Fixture::new().await;
    let result = JobRecordStore::new(fixture.dir.path())
        .read_columns(&BusRpcContext::unavailable(), fixture.flow, fixture.execution)
        .await;
    assert!(matches!(result, Err(WorkspaceError::RecordUnavailable(_))));
}

#[tokio::test]
async fn descriptor_read_decrypts_and_decodes_captured_record() {
    let fixture = Fixture::new().await;
    let before = entries(fixture.dir.path());
    let (context, mut bus) = fixture.context();
    let store = JobRecordStore::new(fixture.dir.path());
    let read = store.read_columns(&context, fixture.flow, fixture.execution);
    let respond = async {
        let request = bus
            .expect_request::<MachineDomain, MachineRequest>(WAIT)
            .await;
        let ContentRoot::Raw(expected) = fixture.descriptor.root else {
            unreachable!()
        };
        assert!(
            matches!(request.payload, MachineRequestPayload::ReadContent { hash } if hash == ContentHash(expected))
        );
        request
            .reply_to
            .send(Ok(MachineResponse::ContentBytes {
                bytes: CIPHERTEXT.to_vec(),
            }))
            .unwrap();
        let request = bus
            .expect_request::<MachineDomain, MachineRequest>(WAIT)
            .await;
        match request.payload {
            MachineRequestPayload::DecryptContent { content } => {
                assert_eq!(content.execution_id, fixture.execution.to_string());
                assert_eq!(content.format_version, 6);
                assert_eq!(content.ciphertext, CIPHERTEXT);
                assert_eq!(content.envelopes, fixture.descriptor.envelopes);
            }
            _ => panic!("expected decryption request"),
        }
        request
            .reply_to
            .send(Ok(MachineResponse::ContentDecrypted {
                plaintext: fixture.parquet.clone(),
            }))
            .unwrap();
    };
    let (result, ()) = tokio::join!(read, respond);
    let columns = result.unwrap().unwrap();
    assert_eq!(columns.schema_version.as_deref(), Some("6"));
    assert_eq!(columns.columns["capture_status"], [Some("captured".into())]);
    assert_eq!(columns.columns["canvas_scripts"], [None]);
    assert_eq!(columns.columns["project_schema_version"], [Some("12".into())]);
    let archived = crate::ticket::archived_detail(
        columns.clone(),
        "project-1",
        "Project".into(),
        fixture.flow,
        fixture.execution,
    )
    .unwrap();
    assert!(archived.archived);
    assert_eq!(archived.view.ticket.title, "Captured");
    assert_eq!(
        archived.stages.as_ref().unwrap()[0]
            .captured
            .as_ref()
            .unwrap()
            .schema_version_id,
        Some(12)
    );
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(columns.columns["slot_schemas"][0].as_ref().unwrap()).unwrap(),
        json!({"issue": {"type": "string"}})
    );
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(columns.columns["ticket_values"][0].as_ref().unwrap()).unwrap(),
        json!({"issue": "captured"})
    );
    assert_eq!(entries(fixture.dir.path()), before);
}

#[tokio::test]
async fn malformed_identity_version_expiry_and_incomplete_fail_before_bus() {
    let fixture = Fixture::new().await;
    let (context, mut bus) = fixture.context();
    let store = JobRecordStore::new(fixture.dir.path());
    assert!(matches!(
        store
            .read_columns(&context, FlowId(Uuid::new_v4()), fixture.execution)
            .await,
        Err(WorkspaceError::JobRecordExecutionMismatch)
    ));
    fixture
        .update(
            "UPDATE job_records SET publication_descriptor_json = ?1 WHERE execution_id = ?2",
            "invalid-json",
        )
        .await;
    assert!(matches!(
        store
            .read_columns(&context, fixture.flow, fixture.execution)
            .await,
        Err(WorkspaceError::JobRecordDescriptorInvalid)
    ));
    let mut descriptor = fixture.descriptor.clone();
    descriptor.execution_id = FlowExecutionId(Uuid::new_v4());
    fixture
        .update(
            "UPDATE job_records SET publication_descriptor_json = ?1 WHERE execution_id = ?2",
            serde_json::to_string(&descriptor).unwrap(),
        )
        .await;
    assert!(matches!(
        store
            .read_columns(&context, fixture.flow, fixture.execution)
            .await,
        Err(WorkspaceError::JobRecordDescriptorMismatch)
    ));
    descriptor.execution_id = fixture.execution;
    descriptor.format_version = 4;
    fixture
        .update(
            "UPDATE job_records SET publication_descriptor_json = ?1 WHERE execution_id = ?2",
            serde_json::to_string(&descriptor).unwrap(),
        )
        .await;
    assert!(matches!(
        store
            .read_columns(&context, fixture.flow, fixture.execution)
            .await,
        Err(WorkspaceError::JobRecordDescriptorMismatch)
    ));
    descriptor.format_version = 6;
    descriptor.root = ContentRoot::Collection(fixture.descriptor.root.hash());
    fixture
        .update(
            "UPDATE job_records SET publication_descriptor_json = ?1 WHERE execution_id = ?2",
            serde_json::to_string(&descriptor).unwrap(),
        )
        .await;
    assert!(matches!(
        store
            .read_columns(&context, fixture.flow, fixture.execution)
            .await,
        Err(WorkspaceError::JobRecordDescriptorInvalid)
    ));
    fixture
        .update(
            "UPDATE job_records SET publication_descriptor_json = ?1 WHERE execution_id = ?2",
            serde_json::to_string(&fixture.descriptor).unwrap(),
        )
        .await;
    fixture
        .update(
            "UPDATE job_records SET discard_retention_deadline = CAST(?1 AS INTEGER) WHERE execution_id = ?2",
            "1",
        )
        .await;
    assert!(matches!(
        store
            .read_columns(&context, fixture.flow, fixture.execution)
            .await,
        Err(WorkspaceError::RecordExpired)
    ));
    fixture
        .update(
            "UPDATE job_records SET publication_descriptor_json = NULL WHERE execution_id = ?2 AND ?1 = 'clear'",
            "clear",
        )
        .await;
    assert!(matches!(
        store
            .read_columns(&context, fixture.flow, fixture.execution)
            .await,
        Err(WorkspaceError::RecordExpired)
    ));
    fixture
        .update(
            "UPDATE job_records SET landing_marker = CAST(?1 AS INTEGER) WHERE execution_id = ?2",
            "0",
        )
        .await;
    assert!(matches!(
        store
            .read_columns(&context, fixture.flow, fixture.execution)
            .await,
        Err(WorkspaceError::JobRecordIncompleteMarker)
    ));
    bus.assert_no_request(Duration::from_millis(20)).await;
}

#[tokio::test]
async fn read_failure_and_wrong_ciphertext_never_reach_decrypt() {
    let fixture = Fixture::new().await;
    for unavailable in [true, false] {
        let (context, mut bus) = fixture.context();
        let store = JobRecordStore::new(fixture.dir.path());
        let read = store.read_columns(&context, fixture.flow, fixture.execution);
        let respond = async {
            let request = bus
                .expect_request::<MachineDomain, MachineRequest>(WAIT)
                .await;
            assert!(matches!(request.payload, MachineRequestPayload::ReadContent { .. }));
            if unavailable {
                request
                    .reply_to
                    .send(Err(MachineError::ContentUnavailable))
                    .unwrap();
            } else {
                request
                    .reply_to
                    .send(Ok(MachineResponse::ContentBytes {
                        bytes: b"wrong".to_vec(),
                    }))
                    .unwrap();
            }
        };
        let (result, ()) = tokio::join!(read, respond);
        if unavailable {
            assert!(matches!(result, Err(WorkspaceError::RecordUnavailable(_))));
        } else {
            assert!(matches!(result, Err(WorkspaceError::JobRecordDescriptorMismatch)));
        }
        bus.assert_no_request(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn decrypt_failure_and_invalid_parquet_leave_no_scratch_files() {
    let fixture = Fixture::new().await;
    for decrypt_fails in [true, false] {
        let before = entries(fixture.dir.path());
        let (context, mut bus) = fixture.context();
        let store = JobRecordStore::new(fixture.dir.path());
        let read = store.read_columns(&context, fixture.flow, fixture.execution);
        let respond = async {
            let request = bus
                .expect_request::<MachineDomain, MachineRequest>(WAIT)
                .await;
            request
                .reply_to
                .send(Ok(MachineResponse::ContentBytes {
                    bytes: CIPHERTEXT.to_vec(),
                }))
                .unwrap();
            let request = bus
                .expect_request::<MachineDomain, MachineRequest>(WAIT)
                .await;
            assert!(matches!(request.payload, MachineRequestPayload::DecryptContent { .. }));
            if decrypt_fails {
                request
                    .reply_to
                    .send(Err(MachineError::ContentNoLocalRecipient))
                    .unwrap();
            } else {
                request
                    .reply_to
                    .send(Ok(MachineResponse::ContentDecrypted {
                        plaintext: b"not parquet".to_vec(),
                    }))
                    .unwrap();
            }
        };
        let (result, ()) = tokio::join!(read, respond);
        if decrypt_fails {
            assert!(matches!(result, Err(WorkspaceError::RecordDecrypt(_))));
        } else {
            assert!(result.is_err());
        }
        assert_eq!(entries(fixture.dir.path()), before);
    }
}
