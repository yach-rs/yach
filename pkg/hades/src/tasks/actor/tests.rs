use std::collections::BTreeMap;

use aves::utils::database::connect_database;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use uuid::Uuid;

use super::TaskActor;
use crate::tasks::messages::{
    AddStageTaskInput, CheckTaskSetupEligibilityInput, ListStageTasksInput, SaveTaskListInput, SaveTaskSchemaInput,
    SetTaskProgressInput, SetTaskSchemaAttachmentsInput, TaskBroadcast,
};
use crate::tasks::seam::{
    SchemaSnapshot, attach_stage_tasks, detach_stage_tasks, reset_stage_tasks, restore_stage_tasks, take_stage_tasks,
};
use crate::tasks::types::{
    StageTaskSetup, StageTasks, TaskEntryDependency, TaskEntryId, TaskError, TaskField, TaskFieldKind, TaskId,
    TaskList, TaskListEntry, TaskListId, TaskPlanId, TaskProgress, TaskSchema, TaskSetupIssue, TaskValidationCode,
};
use crate::ticket::{ProjectId, TicketId};
use crate::utils::database::open_local_db;
use crate::utils::migrations::apply_all_migrations;

fn field() -> TaskField {
    TaskField {
        name: "detail".to_string(),
        kind: TaskFieldKind::Text,
        required: true,
    }
}

fn payload() -> BTreeMap<String, Value> {
    BTreeMap::from([("detail".to_string(), json!("value"))])
}

#[test]
fn capture_values_follow_the_pinned_designation_and_all_agent_fields() {
    use crate::tasks::runtime::capture_values;
    use crate::tasks::types::{StageTask, TaskKind, TaskSchemaId};
    let mut schema = SchemaSnapshot {
        schema_id: TaskSchemaId(Uuid::new_v4()),
        revision: 1,
        fields: vec![
            TaskField {
                name: "first".into(),
                kind: TaskFieldKind::Agent,
                required: false,
            },
            TaskField {
                name: "second".into(),
                kind: TaskFieldKind::Agent,
                required: false,
            },
            TaskField {
                name: "third".into(),
                kind: TaskFieldKind::Agent,
                required: false,
            },
        ],
        document: json!({}),
        capture_field: Some("files".into()),
    };
    let mut task = StageTask {
        id: TaskId(Uuid::new_v4()),
        kind: TaskKind::Dynamic,
        title: "work".into(),
        payload: BTreeMap::from([
            (
                "files".into(),
                json!(["src/a#L1", "`src/b:3-9`", "src/a:1", "src/b#L3-L9"]),
            ),
            ("first".into(), json!("alice")),
            ("second".into(), json!("bob")),
            ("third".into(), json!("alice")),
        ]),
        progress: TaskProgress::Completed,
        superseded_by: None,
        created_at: 0,
        updated_at: 0,
    };
    let (paths, owners) = capture_values(&schema, &task).unwrap();
    assert_eq!(
        paths,
        [std::path::PathBuf::from("src/a"), std::path::PathBuf::from("src/b")]
    );
    assert_eq!(owners, ["alice", "bob"]);
    task.payload.insert(
        "files".into(),
        json!(["src/c#L2–L4", "src/d:0", "src/e:9-3", "src/f:1-2-3"]),
    );
    let (paths, _) = capture_values(&schema, &task).unwrap();
    assert_eq!(
        paths,
        ["src/c", "src/d:0", "src/e:9-3", "src/f:1-2-3"].map(std::path::PathBuf::from)
    );
    task.payload
        .insert("files".into(), json!(["src/g", "../outside", "./a", "src/g#L1"]));
    let (paths, _) = capture_values(&schema, &task).unwrap();
    assert_eq!(paths, ["src/g", "../outside", "./a"].map(std::path::PathBuf::from));
    task.payload.insert("files".into(), json!([]));
    assert!(capture_values(&schema, &task).is_none());
    schema.capture_field = None;
    assert!(capture_values(&schema, &task).is_none());
}

#[test]
fn declaration_value_extraction_rejects_unsafe_and_deduplicates() {
    use crate::tasks::declared_file_paths;
    let payload = json!({"files": ["src/a#L2", "src/a:3", "", "/tmp/a", "../a", "./a", "a\\b", "a:bad", "src/b"]});
    assert_eq!(
        declared_file_paths(&payload, "files"),
        (vec!["src/a".into(), "src/b".into()], 6)
    );
    assert_eq!(declared_file_paths(&json!({"files": "no"}), "files"), (vec![], 0));
    assert_eq!(declared_file_paths(&json!({}), "files"), (vec![], 0));
}

#[test]
fn declaration_paths_normalize_equivalent_spellings_but_preserve_case() {
    use crate::tasks::declared_file_paths;

    let payload = json!({"files": ["src//a", "src/./a", "src/a", "src/A", "Src/a"]});
    assert_eq!(
        declared_file_paths(&payload, "files"),
        (vec!["src/a".into(), "src/A".into(), "Src/a".into()], 0)
    );
    let dot_first = json!({"files": ["src/./a", "src/a"]});
    assert_eq!(declared_file_paths(&dot_first, "files"), (vec!["src/a".into()], 0));
}

#[tokio::test]
async fn ticket_file_declarations_read_pinned_stages_and_exclude_cancelled() {
    let (_dir, actor, _) = setup().await;
    seed(&actor).await;
    let schema = actor
        .save_task_schema(SaveTaskSchemaInput {
            id: None,
            name: "Files".into(),
            fields: vec![TaskField {
                name: "files".into(),
                kind: TaskFieldKind::FileList,
                required: false,
            }],
        })
        .await
        .unwrap();
    actor
        .set_capture_field(schema.id, Some("files".into()))
        .await
        .unwrap();
    attach_schema(&actor, &schema).await;
    for stage in [1, 2] {
        attach(&actor, stage, &StageTaskSetup::Dynamic { schema_id: schema.id }).await;
    }
    let db = open_local_db(&actor.config_dir).await.unwrap();
    let conn = connect_database(&db).await.unwrap();
    for (id, stage, data, cancelled, superseded) in [
        (
            "one",
            1_i64,
            r#"{"files":["src/a#L1","src/a:2","../bad"]}"#,
            0_i64,
            None,
        ),
        ("two", 2, r#"{"files":["src/a"]}"#, 0, None),
        ("cancelled", 1, r#"{"files":["/bad"]}"#, 1, None),
        ("superseded", 1, r#"{"files":["/bad"]}"#, 1, Some("one")),
    ] {
        conn.execute("INSERT INTO todo_todos (id,ticket_id,stage_number,kind,title,payload,progress,created_at,updated_at,cancelled,superseded_by) VALUES (?1,'ticket',?2,'dynamic','work',?3,'pending',10,20,?4,?5)", (id, stage, data, cancelled, superseded)).await.unwrap();
    }
    let (declarations, omitted) = actor
        .read_ticket_file_declarations(&ticket())
        .await
        .unwrap();
    assert_eq!(omitted, 1);
    assert_eq!(declarations.len(), 2);
    assert_eq!(declarations[0].task_id, "one");
    assert_eq!(
        (
            declarations[0].stage_number,
            declarations[0].created_at_ms,
            declarations[0].updated_at_ms
        ),
        (1, 10, 20)
    );
    assert_eq!(declarations[0].paths, ["src/a"]);
    assert_eq!(declarations[1].task_id, "two");
    assert_eq!(
        (
            declarations[1].stage_number,
            declarations[1].created_at_ms,
            declarations[1].updated_at_ms
        ),
        (2, 10, 20)
    );
    assert_eq!(declarations[1].paths, ["src/a"]);
}

fn entry(title: &str) -> TaskListEntry {
    TaskListEntry {
        id: TaskEntryId(Uuid::new_v4()),
        title: title.to_string(),
        payload: payload(),
    }
}

fn project() -> ProjectId {
    ProjectId("project".to_string())
}
fn ticket() -> TicketId {
    TicketId("ticket".to_string())
}

async fn setup() -> (tempfile::TempDir, TaskActor, mpsc::Receiver<TaskBroadcast>) {
    let dir = tempfile::tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let (sender, receiver) = mpsc::channel(128);
    let actor = TaskActor::new(dir.path().to_owned(), sender);
    (dir, actor, receiver)
}

#[tokio::test]
async fn completion_capture_is_admitted_once_and_failure_is_silent() {
    use crate::project::{ProjectError, ProjectRequestPayload, ProjectResponse, recording_test_service};
    use crate::tasks::types::TaskCompleter;
    use aves::runtime::ServiceReader;
    use std::path::PathBuf;
    use std::time::Duration;

    let (_dir, actor, _events) = setup().await;
    let (service, mut requests) = recording_test_service();
    let actor = actor.with_project(ServiceReader::from_published_test_service(service));
    seed(&actor).await;
    let schema = actor
        .save_task_schema(SaveTaskSchemaInput {
            id: None,
            name: "Capture".into(),
            fields: vec![
                TaskField {
                    name: "files".into(),
                    kind: TaskFieldKind::FileList,
                    required: false,
                },
                TaskField {
                    name: "owner".into(),
                    kind: TaskFieldKind::Agent,
                    required: false,
                },
                TaskField {
                    name: "other".into(),
                    kind: TaskFieldKind::Agent,
                    required: false,
                },
            ],
        })
        .await
        .unwrap();
    attach_schema(&actor, &schema).await;
    let setup = StageTaskSetup::Dynamic { schema_id: schema.id };
    attach(&actor, 2, &setup).await;
    actor
        .set_capture_field(schema.id, Some("files".into()))
        .await
        .unwrap();
    attach(&actor, 1, &setup).await;
    let plan = read_stage(&actor, 1).await.plan.unwrap().plan_id;
    let no_capture_plan = read_stage(&actor, 2).await.plan.unwrap().plan_id;
    let create = |stage, plan_id, files| AddStageTaskInput {
        ticket_id: ticket(),
        stage_number: stage,
        plan_id,
        title: "Capture subject".into(),
        payload: BTreeMap::from([
            ("files".into(), files),
            ("owner".into(), json!("alice")),
            ("other".into(), json!("alice")),
        ]),
        depends_on: vec![],
    };
    let task = actor
        .add_stage_task(create(1, plan, json!(["src/a.rs#L1", "src/b.rs:3-9", "src/a.rs:2"])))
        .await
        .unwrap();
    let empty = actor
        .add_stage_task(create(1, plan, json!([])))
        .await
        .unwrap();
    let undesignated = actor
        .add_stage_task(create(2, no_capture_plan, json!(["src/a.rs"])))
        .await
        .unwrap();
    let failed = actor
        .add_stage_task(create(1, plan, json!(["src/a.rs"])))
        .await
        .unwrap();
    let complete = |task_id| SetTaskProgressInput {
        task_id,
        progress: TaskProgress::Completed,
        superseded_by: None,
    };
    let completer = TaskCompleter {
        provider: "provider".into(),
        agent_name: "agent".into(),
        session_id: "session".into(),
    };
    let respond = async {
        let request = tokio::time::timeout(Duration::from_secs(2), requests.recv())
            .await
            .unwrap()
            .unwrap();
        match request.payload {
            ProjectRequestPayload::CaptureTask {
                ticket_id,
                stage_number,
                task_id,
                paths,
                subject,
                owners,
                completer,
            } => {
                assert_eq!(ticket_id, ticket());
                assert_eq!(stage_number, 1);
                assert_eq!(task_id, task.id);
                assert_eq!(paths, [PathBuf::from("src/a.rs"), PathBuf::from("src/b.rs")]);
                assert_eq!(subject, "Capture subject");
                assert_eq!(owners, ["alice"]);
                let completer = completer.unwrap();
                assert_eq!(
                    (
                        completer.provider.as_str(),
                        completer.agent_name.as_str(),
                        completer.session_id.as_str()
                    ),
                    ("provider", "agent", "session")
                );
            }
            _ => panic!("expected capture request"),
        }
        request
            .reply_to
            .send(Ok(ProjectResponse::TaskCaptureAdmitted))
            .unwrap();
    };
    let (result, ()) = tokio::join!(
        actor.set_task_progress_attributed(complete(task.id), Some(completer)),
        respond
    );
    assert_eq!(result.unwrap().progress, TaskProgress::Completed);
    for id in [task.id, empty.id, undesignated.id] {
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), actor.set_task_progress(complete(id)))
                .await
                .unwrap()
                .unwrap()
                .progress,
            TaskProgress::Completed
        );
        assert!(requests.try_recv().is_err());
    }
    let respond_failure = async {
        let request = tokio::time::timeout(Duration::from_secs(2), requests.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(request.payload, ProjectRequestPayload::CaptureTask { task_id, .. } if task_id == failed.id));
        request.reply_to.send(Err(ProjectError::NotFound)).unwrap();
    };
    let (result, ()) = tokio::join!(actor.set_task_progress(complete(failed.id)), respond_failure);
    assert_eq!(result.unwrap().progress, TaskProgress::Completed);
}

#[tokio::test]
async fn completion_forward_resolves_identity_and_passes_other_requests_through() {
    use crate::tasks::capture_ingress::forward;
    use crate::tasks::messages::{TaskRequest, TaskRequestPayload};
    use aves::auth::{AuthProjection, MachineIssuerId};
    use aves::runtime::ServiceReader;
    use corv::{DiscussError, DiscussIdentityService, ResolveSessionIdentityInput, SessionIdentityResolvedOutput};
    use std::sync::Arc;
    use tokio::sync::oneshot;

    struct Identity {
        reject: bool,
    }
    #[async_trait::async_trait]
    impl DiscussIdentityService for Identity {
        async fn resolve_session_identity(
            &self,
            input: ResolveSessionIdentityInput,
        ) -> Result<SessionIdentityResolvedOutput, DiscussError> {
            assert_eq!(input.subject, "verified-subject");
            if self.reject {
                return Err(DiscussError::SessionIdentityUnknown);
            }
            Ok(SessionIdentityResolvedOutput {
                active_agent: None,
                discuss_session_id: "00000000-0000-4000-8000-000000000001".parse().unwrap(),
                agent_provider: "provider".into(),
                agent_name: "agent".into(),
                node_execution_id: None,
            })
        }
    }
    for reject in [false, true] {
        let (sender, receiver) = mpsc::channel(4);
        let (forwarded, mut passed) = mpsc::channel(4);
        let (actor, mut attributed) = mpsc::channel(4);
        let identity: ServiceReader<dyn DiscussIdentityService> =
            ServiceReader::from_published_test_service(Arc::new(Identity { reject }));
        let worker = tokio::spawn(forward(receiver, forwarded, actor, identity));
        let projection = || {
            AuthProjection::new(
                MachineIssuerId::from(iroh::SecretKey::from_bytes(&[1; 32]).public()),
                "verified-subject".into(),
                Vec::new(),
            )
        };
        let id = TaskId(Uuid::new_v4());
        let (reply_to, _reply) = oneshot::channel();
        sender
            .send((
                TaskRequest {
                    payload: TaskRequestPayload::SetTaskProgress {
                        task_id: id,
                        progress: TaskProgress::Completed,
                        superseded_by: None,
                    },
                    reply_to,
                },
                projection(),
            ))
            .await
            .unwrap();
        let request = attributed.recv().await.unwrap();
        let TaskRequestPayload::AttributedCompletion { task_id, completer, .. } = request.payload else {
            panic!("expected attributed completion")
        };
        assert_eq!(task_id, id);
        if reject {
            assert!(completer.is_none());
        } else {
            let completer = completer.unwrap();
            assert_eq!(
                (
                    completer.provider.as_str(),
                    completer.agent_name.as_str(),
                    completer.session_id.as_str()
                ),
                ("provider", "agent", "00000000-0000-4000-8000-000000000001")
            );
        }
        let (reply_to, _reply) = oneshot::channel();
        sender
            .send((
                TaskRequest {
                    payload: TaskRequestPayload::SetTaskProgress {
                        task_id: id,
                        progress: TaskProgress::Claimed,
                        superseded_by: None,
                    },
                    reply_to,
                },
                projection(),
            ))
            .await
            .unwrap();
        let (request, auth) = passed.recv().await.unwrap();
        assert!(
            matches!(request.payload, TaskRequestPayload::SetTaskProgress { task_id, progress: TaskProgress::Claimed, superseded_by: None } if task_id == id)
        );
        assert_eq!(auth.sub, "verified-subject");
        let (reply_to, _reply) = oneshot::channel();
        sender
            .send((
                TaskRequest {
                    payload: TaskRequestPayload::GetStageTask { task_id: id },
                    reply_to,
                },
                projection(),
            ))
            .await
            .unwrap();
        let (request, _) = passed.recv().await.unwrap();
        assert!(matches!(request.payload, TaskRequestPayload::GetStageTask { task_id } if task_id == id));
        drop(sender);
        worker.await.unwrap();
    }
}

async fn schema(actor: &TaskActor) -> TaskSchema {
    actor
        .save_task_schema(SaveTaskSchemaInput {
            id: None,
            name: "Schema".to_string(),
            fields: vec![field()],
        })
        .await
        .unwrap()
}

#[tokio::test]
async fn capture_designation_is_validated_and_revision_specific() {
    let (_dir, actor, _receiver) = setup().await;
    let files = TaskField {
        name: "files".into(),
        kind: TaskFieldKind::FileList,
        required: false,
    };
    let first = actor
        .save_task_schema(SaveTaskSchemaInput {
            id: None,
            name: "Capture".into(),
            fields: vec![field(), files.clone()],
        })
        .await
        .unwrap();
    for invalid in ["missing", "detail"] {
        assert!(matches!(
            actor
                .set_capture_field(first.id, Some(invalid.into()))
                .await,
            Err(TaskError::CaptureFieldInvalid)
        ));
    }
    actor
        .set_capture_field(first.id, Some("files".into()))
        .await
        .unwrap();
    assert_eq!(actor.capture_fields().await.unwrap()[0].revision, first.revision);
    attach_schema(&actor, &first).await;
    seed(&actor).await;
    let setup = StageTaskSetup::Dynamic { schema_id: first.id };
    attach(&actor, 1, &setup).await;
    let second = actor
        .save_task_schema(SaveTaskSchemaInput {
            id: Some(first.id),
            name: "Capture".into(),
            fields: vec![files],
        })
        .await
        .unwrap();
    assert!(actor.capture_fields().await.unwrap().is_empty());
    attach(&actor, 2, &setup).await;
    let db = open_local_db(&actor.config_dir).await.unwrap();
    let conn = connect_database(&db).await.unwrap();
    let mut rows = conn
        .query(
            "SELECT dynamic_schema FROM todo_stage_plans WHERE ticket_id = 'ticket' ORDER BY stage_number",
            (),
        )
        .await
        .unwrap();
    let first_snapshot: Value = serde_json::from_str(
        &rows
            .next()
            .await
            .unwrap()
            .unwrap()
            .get::<String>(0)
            .unwrap(),
    )
    .unwrap();
    let second_snapshot: Value = serde_json::from_str(
        &rows
            .next()
            .await
            .unwrap()
            .unwrap()
            .get::<String>(0)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(first_snapshot["capture_field"], "files");
    assert!(second_snapshot["capture_field"].is_null());
    let mut legacy = first_snapshot;
    legacy.as_object_mut().unwrap().remove("capture_field");
    let legacy: SchemaSnapshot = serde_json::from_value(legacy).unwrap();
    assert!(legacy.capture_field.is_none());
    drop(rows);
    actor
        .set_capture_field(second.id, Some("files".into()))
        .await
        .unwrap();
    actor.set_capture_field(second.id, None).await.unwrap();
    assert!(actor.capture_fields().await.unwrap().is_empty());
}

async fn attach_schema(actor: &TaskActor, schema: &TaskSchema) {
    let result = actor
        .set_task_schema_attachments(SetTaskSchemaAttachmentsInput {
            schema_id: schema.id,
            project_ids: vec![project()],
        })
        .await
        .unwrap();
    assert_eq!(result.revision, schema.revision);
}

async fn list(actor: &TaskActor, schema: &TaskSchema) -> TaskList {
    let first = entry("First");
    let second = entry("Second");
    let dependencies = vec![TaskEntryDependency {
        entry_id: second.id,
        depends_on: first.id,
    }];
    actor
        .save_task_list(SaveTaskListInput {
            id: None,
            name: "List".to_string(),
            schema_id: schema.id,
            entries: vec![first, second],
            dependencies,
        })
        .await
        .unwrap()
}

async fn seed(actor: &TaskActor) {
    let db = open_local_db(&actor.config_dir).await.unwrap();
    let conn = connect_database(&db).await.unwrap();
    conn.execute("INSERT INTO tickets (id, project_id, title, state, current_stage, shape_path) VALUES ('ticket', 'project', 'Ticket', '\"active\"', 1, 'shape')", ()).await.unwrap();
    for stage in [1_i64, 2, 3] {
        conn.execute("INSERT INTO ticket_stages (ticket_id, stage_number, definition, status) VALUES ('ticket', ?1, '{}', '\"upcoming\"')", (stage,)).await.unwrap();
    }
}

#[tokio::test]
async fn archive_purge_is_scoped_repeatable_and_rejects_cross_ticket_dependencies() {
    use crate::tasks::purge_ticket_tasks;
    let (_dir, actor, _) = setup().await;
    seed(&actor).await;
    let db = open_local_db(&actor.config_dir).await.unwrap();
    let mut conn = connect_database(&db).await.unwrap();
    conn.execute("INSERT INTO todo_schemas (id, name, current_revision, created_at, updated_at) VALUES ('schema', 'schema', 1, 0, 0)", ()).await.unwrap();
    conn.execute("INSERT INTO todo_lists (id, name, schema_id, current_revision, created_at, updated_at) VALUES ('list', 'list', 'schema', 1, 0, 0)", ()).await.unwrap();
    conn.execute("INSERT INTO tickets (id, project_id, title, state, current_stage, shape_path) VALUES ('other', 'project', 'Other', '\"active\"', 1, 'shape')", ()).await.unwrap();
    conn.execute("INSERT INTO ticket_stages (ticket_id, stage_number, definition, status) VALUES ('other', 1, '{}', '\"upcoming\"')", ()).await.unwrap();
    for id in ["ticket", "other"] {
        conn.execute("INSERT INTO todo_stage_plans (ticket_id, stage_number, plan_id, mode, created_at) VALUES (?1, 1, ?1, 'dynamic', 0)", (id,)).await.unwrap();
        conn.execute("INSERT INTO todo_todos (id, ticket_id, stage_number, kind, title, payload, progress, created_at, updated_at) VALUES (?1, ?1, 1, 'dynamic', 'task', '{}', 'pending', 0, 0)", (id,)).await.unwrap();
    }
    conn.execute("INSERT INTO todo_dependencies VALUES ('other', 'ticket')", ())
        .await
        .unwrap();
    let tx = conn.transaction().await.unwrap();
    assert!(purge_ticket_tasks(&tx, &ticket()).await.is_err());
    tx.rollback().await.unwrap();
    conn.execute("DELETE FROM todo_dependencies", ())
        .await
        .unwrap();
    let tx = conn.transaction().await.unwrap();
    assert_eq!(purge_ticket_tasks(&tx, &ticket()).await.unwrap(), [0, 1, 1]);
    assert_eq!(purge_ticket_tasks(&tx, &ticket()).await.unwrap(), [0, 0, 0]);
    tx.commit().await.unwrap();
    let mut rows = conn
        .query("SELECT ticket_id FROM todo_todos", ())
        .await
        .unwrap();
    assert_eq!(
        rows.next()
            .await
            .unwrap()
            .unwrap()
            .get::<String>(0)
            .unwrap(),
        "other"
    );
    drop(rows);
    let mut rows = conn
        .query(
            "SELECT (SELECT COUNT(*) FROM todo_schemas), (SELECT COUNT(*) FROM todo_lists)",
            (),
        )
        .await
        .unwrap();
    let row = rows.next().await.unwrap().unwrap();
    assert_eq!((row.get::<i64>(0).unwrap(), row.get::<i64>(1).unwrap()), (1, 1));
}

async fn attach(actor: &TaskActor, stage: u32, setup: &StageTaskSetup) {
    let db = open_local_db(&actor.config_dir).await.unwrap();
    let mut conn = connect_database(&db).await.unwrap();
    let tx = conn.transaction().await.unwrap();
    attach_stage_tasks(&tx, &project(), &ticket(), stage, setup)
        .await
        .unwrap();
    tx.commit().await.unwrap();
}

async fn read_stage(actor: &TaskActor, stage: u32) -> StageTasks {
    actor
        .list_stage_tasks(ListStageTasksInput {
            ticket_id: ticket(),
            stage_number: stage,
        })
        .await
        .unwrap()
}

fn add_input(stage: u32, plan_id: TaskPlanId) -> AddStageTaskInput {
    AddStageTaskInput {
        ticket_id: ticket(),
        stage_number: stage,
        plan_id,
        title: "Dynamic".to_string(),
        payload: payload(),
        depends_on: vec![],
    }
}

#[tokio::test]
async fn schema_revisions_and_name_validation() {
    let (_dir, actor, _events) = setup().await;
    let original = schema(&actor).await;
    assert_eq!(original.revision, 1);
    let updated = actor
        .save_task_schema(SaveTaskSchemaInput {
            id: Some(original.id),
            name: original.name.clone(),
            fields: vec![],
        })
        .await
        .unwrap();
    assert_eq!(updated.revision, 2);
    let db = open_local_db(&actor.config_dir).await.unwrap();
    let conn = connect_database(&db).await.unwrap();
    let mut rows = conn
        .query(
            "SELECT count(*) FROM todo_schema_revisions WHERE schema_id = ?1",
            (original.id.0.to_string(),),
        )
        .await
        .unwrap();
    assert_eq!(rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(), 2);
    drop(rows);
    for name in ["", "Schema"] {
        assert!(matches!(
            actor
                .save_task_schema(SaveTaskSchemaInput {
                    id: None,
                    name: name.to_string(),
                    fields: vec![]
                })
                .await,
            Err(TaskError::InvalidInput)
        ));
    }
    assert!(matches!(
        actor
            .save_task_schema(SaveTaskSchemaInput {
                id: None,
                name: "Other".to_string(),
                fields: vec![field(), field()]
            })
            .await,
        Err(TaskError::InvalidInput)
    ));
}

#[tokio::test]
async fn list_validation_and_revision_pinning() {
    let (_dir, actor, _events) = setup().await;
    let schema = schema(&actor).await;
    let a = entry("A");
    let b = entry("B");
    let make = |entries, dependencies| SaveTaskListInput {
        id: None,
        name: "List".to_string(),
        schema_id: schema.id,
        entries,
        dependencies,
    };
    let mut blank = a.clone();
    blank.title.clear();
    assert!(matches!(
        actor.save_task_list(make(vec![blank], vec![])).await,
        Err(TaskError::TitleRequired)
    ));
    let mut missing = a.clone();
    missing.payload.clear();
    let Err(TaskError::SchemaValidation { issues }) = actor.save_task_list(make(vec![missing], vec![])).await else {
        panic!("expected schema validation")
    };
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].field, "detail");
    assert_eq!(issues[0].code, TaskValidationCode::Missing);
    let unknown = TaskEntryId(Uuid::new_v4());
    for dependencies in [
        vec![TaskEntryDependency {
            entry_id: a.id,
            depends_on: a.id,
        }],
        vec![TaskEntryDependency {
            entry_id: a.id,
            depends_on: unknown,
        }],
        vec![
            TaskEntryDependency {
                entry_id: a.id,
                depends_on: b.id,
            },
            TaskEntryDependency {
                entry_id: b.id,
                depends_on: a.id,
            },
        ],
    ] {
        assert!(matches!(
            actor
                .save_task_list(make(vec![a.clone(), b.clone()], dependencies))
                .await,
            Err(TaskError::DependencyNotAllowed)
        ));
    }
    let saved = actor.save_task_list(make(vec![a], vec![])).await.unwrap();
    assert_eq!(saved.schema_revision, 1);
    assert!(matches!(
        actor.save_task_list(make(vec![], vec![])).await,
        Err(TaskError::InvalidInput)
    ));
    let mut empty_name = make(vec![], vec![]);
    empty_name.name.clear();
    assert!(matches!(
        actor.save_task_list(empty_name).await,
        Err(TaskError::InvalidInput)
    ));
}

#[tokio::test]
async fn eligibility_resolves_old_list_schema_and_attachments() {
    let (_dir, actor, _events) = setup().await;
    let schema = schema(&actor).await;
    let list = list(&actor, &schema).await;
    actor
        .save_task_schema(SaveTaskSchemaInput {
            id: Some(schema.id),
            name: schema.name.clone(),
            fields: vec![],
        })
        .await
        .unwrap();
    let unknown = TaskListId(Uuid::new_v4());
    let setups = vec![
        StageTaskSetup::Unconfigured,
        StageTaskSetup::Dynamic { schema_id: schema.id },
        StageTaskSetup::Affixed { list_id: list.id },
        StageTaskSetup::Affixed { list_id: unknown },
    ];
    let issues = actor
        .check_task_setup_eligibility(CheckTaskSetupEligibilityInput {
            project_id: project(),
            setups,
        })
        .await
        .unwrap();
    assert_eq!(
        issues,
        vec![
            TaskSetupIssue::UnattachedSchema { schema_id: schema.id },
            TaskSetupIssue::UnknownList { list_id: unknown }
        ]
    );
    attach_schema(
        &actor,
        &TaskSchema {
            revision: 2,
            ..schema.clone()
        },
    )
    .await;
    let issues = actor
        .check_task_setup_eligibility(CheckTaskSetupEligibilityInput {
            project_id: project(),
            setups: vec![
                StageTaskSetup::Unconfigured,
                StageTaskSetup::Affixed { list_id: list.id },
            ],
        })
        .await
        .unwrap();
    assert!(issues.is_empty());
}

#[tokio::test]
async fn seam_rejects_invalid_setups_without_writes() {
    let (_dir, actor, _events) = setup().await;
    seed(&actor).await;
    let schema = schema(&actor).await;
    let unknown = TaskListId(Uuid::new_v4());
    let db = open_local_db(&actor.config_dir).await.unwrap();
    let mut conn = connect_database(&db).await.unwrap();
    let tx = conn.transaction().await.unwrap();
    attach_stage_tasks(&tx, &project(), &ticket(), 1, &StageTaskSetup::Unconfigured)
        .await
        .unwrap();
    for (setup, expected) in [
        (
            StageTaskSetup::Dynamic { schema_id: schema.id },
            TaskSetupIssue::UnattachedSchema { schema_id: schema.id },
        ),
        (
            StageTaskSetup::Affixed { list_id: unknown },
            TaskSetupIssue::UnknownList { list_id: unknown },
        ),
    ] {
        let Err(TaskError::SetupRejected { issues }) = attach_stage_tasks(&tx, &project(), &ticket(), 1, &setup).await
        else {
            panic!("expected setup rejection")
        };
        assert!(issues.contains(&expected));
    }
    tx.commit().await.unwrap();
    let result = read_stage(&actor, 1).await;
    assert!(result.plan.is_none());
    assert!(result.tasks.is_empty());
    assert!(result.dependencies.is_empty());
}

#[tokio::test]
async fn affixed_seam_pins_moves_resets_and_detaches() {
    let (_dir, actor, _events) = setup().await;
    seed(&actor).await;
    let schema = schema(&actor).await;
    let list = list(&actor, &schema).await;
    attach_schema(&actor, &schema).await;
    actor
        .save_task_schema(SaveTaskSchemaInput {
            id: Some(schema.id),
            name: schema.name.clone(),
            fields: vec![],
        })
        .await
        .unwrap();
    let setup = StageTaskSetup::Affixed { list_id: list.id };
    attach(&actor, 1, &setup).await;
    let before = read_stage(&actor, 1).await;
    assert_eq!(before.plan.as_ref().unwrap().affixed_fields, Some(vec![field()]));
    assert_eq!(before.tasks.len(), 2);
    assert!(
        before
            .tasks
            .iter()
            .all(|task| task.progress == TaskProgress::Pending)
    );
    let first = before
        .tasks
        .iter()
        .find(|task| task.title == "First")
        .unwrap();
    let second = before
        .tasks
        .iter()
        .find(|task| task.title == "Second")
        .unwrap();
    assert_eq!(before.dependencies.len(), 1);
    assert_eq!(before.dependencies[0].task_id, second.id);
    assert_eq!(before.dependencies[0].depends_on, first.id);
    actor
        .set_task_progress(SetTaskProgressInput {
            task_id: first.id,
            progress: TaskProgress::Completed,
            superseded_by: None,
        })
        .await
        .unwrap();
    let before = read_stage(&actor, 1).await;
    let db = open_local_db(&actor.config_dir).await.unwrap();
    let mut conn = connect_database(&db).await.unwrap();
    let tx = conn.transaction().await.unwrap();
    let held = take_stage_tasks(&tx, &ticket(), 1).await.unwrap().unwrap();
    restore_stage_tasks(&tx, &ticket(), 2, held).await.unwrap();
    tx.commit().await.unwrap();
    let moved = read_stage(&actor, 2).await;
    assert_eq!(moved.plan, before.plan);
    assert_eq!(moved.tasks, before.tasks);
    assert_eq!(moved.dependencies, before.dependencies);
    let tx = conn.transaction().await.unwrap();
    reset_stage_tasks(&tx, &project(), &ticket(), 2, &setup)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let reset = read_stage(&actor, 2).await;
    assert_ne!(reset.plan.unwrap().plan_id, moved.plan.unwrap().plan_id);
    assert!(
        reset
            .tasks
            .iter()
            .all(|new| moved.tasks.iter().all(|old| old.id != new.id))
    );
    let tx = conn.transaction().await.unwrap();
    detach_stage_tasks(&tx, &ticket(), 2).await.unwrap();
    tx.commit().await.unwrap();
    let empty = read_stage(&actor, 2).await;
    assert!(empty.plan.is_none() && empty.tasks.is_empty() && empty.dependencies.is_empty());
}

#[tokio::test]
async fn dynamic_writes_validate_identity_payload_dependencies_and_broadcast() {
    let (_dir, actor, mut events) = setup().await;
    seed(&actor).await;
    let schema = schema(&actor).await;
    attach_schema(&actor, &schema).await;
    let setup = StageTaskSetup::Dynamic { schema_id: schema.id };
    attach(&actor, 1, &setup).await;
    attach(&actor, 2, &setup).await;
    let empty = read_stage(&actor, 1).await;
    assert!(empty.tasks.is_empty());
    let plan = empty.plan.unwrap();
    assert_eq!(plan.dynamic_fields, Some(vec![field()]));
    let task = actor
        .add_stage_task(add_input(1, plan.plan_id))
        .await
        .unwrap();
    assert_eq!(task.progress, TaskProgress::Pending);
    assert!(matches!(events.recv().await, Some(TaskBroadcast::TasksChanged { ticket_id }) if ticket_id == ticket()));
    assert!(matches!(
        actor
            .add_stage_task(add_input(1, TaskPlanId(Uuid::new_v4())))
            .await,
        Err(TaskError::PlanStale)
    ));
    let mut invalid = add_input(1, plan.plan_id);
    invalid.payload.clear();
    assert!(matches!(
        actor.add_stage_task(invalid).await,
        Err(TaskError::SchemaValidation { .. })
    ));
    let other_plan = read_stage(&actor, 2).await.plan.unwrap().plan_id;
    let mut cross_stage = add_input(2, other_plan);
    cross_stage.depends_on.push(task.id);
    assert!(matches!(
        actor.add_stage_task(cross_stage).await,
        Err(TaskError::DependencyNotAllowed)
    ));
    let db = open_local_db(&actor.config_dir).await.unwrap();
    let mut conn = connect_database(&db).await.unwrap();
    let tx = conn.transaction().await.unwrap();
    detach_stage_tasks(&tx, &ticket(), 1).await.unwrap();
    attach_stage_tasks(&tx, &project(), &ticket(), 1, &setup)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert!(matches!(
        actor.add_stage_task(add_input(1, plan.plan_id)).await,
        Err(TaskError::PlanStale)
    ));
}

#[tokio::test]
async fn correction_preserves_identity_and_locks_when_its_own_stage_starts() {
    let (_dir, actor, _events) = setup().await;
    seed(&actor).await;
    let schema = schema(&actor).await;
    attach_schema(&actor, &schema).await;
    attach(&actor, 2, &StageTaskSetup::Dynamic { schema_id: schema.id }).await;
    let plan = read_stage(&actor, 2).await.plan.unwrap().plan_id;
    let first = actor.add_stage_task(add_input(2, plan)).await.unwrap();
    let second = actor.add_stage_task(add_input(2, plan)).await.unwrap();
    let db = open_local_db(&actor.config_dir).await.unwrap();
    let conn = connect_database(&db).await.unwrap();
    let start = "UPDATE ticket_stages SET status = '\"running\"' WHERE ticket_id = 'ticket' AND stage_number = ?1";
    conn.execute(start, (1_i64,)).await.unwrap();
    let corrected = actor
        .write_task(first.id, Some("Corrected".into()), None, Some(vec![second.id]), false)
        .await
        .unwrap();
    assert_eq!(corrected.id, first.id);
    assert_eq!(corrected.title, "Corrected");
    assert_eq!(corrected.payload, first.payload);
    assert!(matches!(
        actor
            .write_task(second.id, Some("Rejected".into()), None, Some(vec![first.id]), false)
            .await,
        Err(TaskError::DependencyNotAllowed)
    ));
    let stage = read_stage(&actor, 2).await;
    assert_eq!(stage.dependencies.len(), 1);
    assert_eq!(
        stage
            .tasks
            .iter()
            .find(|t| t.id == second.id)
            .unwrap()
            .title,
        second.title
    );
    conn.execute(start, (2_i64,)).await.unwrap();
    for payload_only in [false, true] {
        assert!(matches!(
            actor
                .write_task(first.id, None, Some(payload()), None, payload_only)
                .await,
            Err(TaskError::StageNotEnabled)
        ));
    }
}

#[tokio::test]
async fn cancellation_records_a_replacement_without_editing_the_task() {
    let (_dir, actor, _events) = setup().await;
    seed(&actor).await;
    let schema = schema(&actor).await;
    let list = list(&actor, &schema).await;
    attach_schema(&actor, &schema).await;
    attach(&actor, 1, &StageTaskSetup::Affixed { list_id: list.id }).await;
    let stage = read_stage(&actor, 1).await;
    let original = &stage.tasks[0];
    let replacement = stage.tasks[1].id;
    let cancelled = actor
        .set_task_progress(SetTaskProgressInput {
            task_id: original.id,
            progress: TaskProgress::Cancelled,
            superseded_by: Some(replacement),
        })
        .await
        .unwrap();
    assert_eq!(cancelled.progress, TaskProgress::Cancelled);
    assert_eq!(cancelled.superseded_by, Some(replacement));
    assert_eq!(cancelled.title, original.title);
    assert_eq!(cancelled.payload, original.payload);

    assert!(matches!(
        actor
            .set_task_progress(SetTaskProgressInput {
                task_id: replacement,
                progress: TaskProgress::Cancelled,
                superseded_by: Some(original.id),
            })
            .await,
        Err(TaskError::InvalidInput)
    ));
}

#[tokio::test]
async fn runtime_rejects_affixed_add_and_inactive_or_archived_writes() {
    let (_dir, actor, _events) = setup().await;
    seed(&actor).await;
    let schema = schema(&actor).await;
    let list = list(&actor, &schema).await;
    attach_schema(&actor, &schema).await;
    attach(&actor, 1, &StageTaskSetup::Affixed { list_id: list.id }).await;
    attach(&actor, 2, &StageTaskSetup::Dynamic { schema_id: schema.id }).await;
    let affixed = read_stage(&actor, 1).await;
    assert!(matches!(
        actor
            .add_stage_task(add_input(1, affixed.plan.unwrap().plan_id))
            .await,
        Err(TaskError::DynamicWritesRefused)
    ));
    let id = affixed.tasks[0].id;
    for progress in [
        TaskProgress::Completed,
        TaskProgress::Pending,
        TaskProgress::Claimed,
        TaskProgress::Submitted,
        TaskProgress::Approved,
        TaskProgress::Cancelled,
    ] {
        let task = actor
            .set_task_progress(SetTaskProgressInput {
                task_id: id,
                progress,
                superseded_by: None,
            })
            .await
            .unwrap();
        assert_eq!(task.progress, progress);
    }
    assert!(matches!(
        actor
            .set_task_progress(SetTaskProgressInput {
                task_id: TaskId(Uuid::new_v4()),
                progress: TaskProgress::Pending,
                superseded_by: None,
            })
            .await,
        Err(TaskError::NotFound)
    ));
    let plan = read_stage(&actor, 2).await.plan.unwrap().plan_id;
    let db = open_local_db(&actor.config_dir).await.unwrap();
    let conn = connect_database(&db).await.unwrap();
    conn.execute("UPDATE tickets SET state = '\"completed\"' WHERE id = 'ticket'", ())
        .await
        .unwrap();
    assert!(matches!(
        actor.add_stage_task(add_input(2, plan)).await,
        Err(TaskError::StageNotEnabled)
    ));
    conn.execute("UPDATE tickets SET state = '\"active\"' WHERE id = 'ticket'", ())
        .await
        .unwrap();
    conn.execute("INSERT INTO ticket_archives (ticket_id) VALUES ('ticket')", ())
        .await
        .unwrap();
    assert!(matches!(
        actor.add_stage_task(add_input(2, plan)).await,
        Err(TaskError::StageNotEnabled)
    ));
    assert!(matches!(
        actor
            .set_task_progress(SetTaskProgressInput {
                task_id: id,
                progress: TaskProgress::Pending,
                superseded_by: None,
            })
            .await,
        Err(TaskError::StageNotEnabled)
    ));
}
