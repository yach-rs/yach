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
    attach_stage_tasks, detach_stage_tasks, reset_stage_tasks, restore_stage_tasks, take_stage_tasks,
};
use crate::tasks::types::{
    StageTaskSetup, TaskEntryDependency, TaskEntryId, TaskError, TaskField, TaskFieldKind, TaskId, TaskList,
    TaskListEntry, TaskListId, TaskPlanId, TaskProgress, TaskSchema, TaskSetupIssue, TaskValidationCode,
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

async fn attach(actor: &TaskActor, stage: u32, setup: &StageTaskSetup) {
    let db = open_local_db(&actor.config_dir).await.unwrap();
    let mut conn = connect_database(&db).await.unwrap();
    let tx = conn.transaction().await.unwrap();
    attach_stage_tasks(&tx, &project(), &ticket(), stage, setup)
        .await
        .unwrap();
    tx.commit().await.unwrap();
}

async fn read_stage(actor: &TaskActor, stage: u32) -> crate::tasks::types::StageTasks {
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
