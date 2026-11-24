use std::collections::BTreeMap;

use aves::utils::database::connect_database;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use uuid::Uuid;

use super::TodoActor;
use crate::ticket::{ProjectId, TicketId};
use crate::todo::messages::{
    AddStageTodoInput, CheckTodoSetupEligibilityInput, ListStageTodosInput, SaveTodoListInput, SaveTodoSchemaInput,
    SetTodoProgressInput, SetTodoSchemaAttachmentsInput, TodoBroadcast,
};
use crate::todo::seam::{
    attach_stage_todos, detach_stage_todos, reset_stage_todos, restore_stage_todos, take_stage_todos,
};
use crate::todo::types::{
    StageTodoSetup, TodoEntryDependency, TodoEntryId, TodoError, TodoField, TodoFieldKind, TodoId, TodoList,
    TodoListEntry, TodoListId, TodoPlanId, TodoProgress, TodoSchema, TodoSetupIssue, TodoValidationCode,
};
use crate::utils::database::open_local_db;
use crate::utils::migrations::apply_all_migrations;

fn field() -> TodoField {
    TodoField {
        name: "detail".to_string(),
        kind: TodoFieldKind::Text,
        required: true,
    }
}

fn payload() -> BTreeMap<String, Value> {
    BTreeMap::from([("detail".to_string(), json!("value"))])
}

fn entry(title: &str) -> TodoListEntry {
    TodoListEntry {
        id: TodoEntryId(Uuid::new_v4()),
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

async fn setup() -> (tempfile::TempDir, TodoActor, mpsc::Receiver<TodoBroadcast>) {
    let dir = tempfile::tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let (sender, receiver) = mpsc::channel(128);
    let actor = TodoActor::new(dir.path().to_owned(), sender);
    (dir, actor, receiver)
}

async fn schema(actor: &TodoActor) -> TodoSchema {
    actor
        .save_todo_schema(SaveTodoSchemaInput {
            id: None,
            name: "Schema".to_string(),
            fields: vec![field()],
        })
        .await
        .unwrap()
}

async fn attach_schema(actor: &TodoActor, schema: &TodoSchema) {
    let result = actor
        .set_todo_schema_attachments(SetTodoSchemaAttachmentsInput {
            schema_id: schema.id,
            project_ids: vec![project()],
        })
        .await
        .unwrap();
    assert_eq!(result.revision, schema.revision);
}

async fn list(actor: &TodoActor, schema: &TodoSchema) -> TodoList {
    let first = entry("First");
    let second = entry("Second");
    let dependencies = vec![TodoEntryDependency {
        entry_id: second.id,
        depends_on: first.id,
    }];
    actor
        .save_todo_list(SaveTodoListInput {
            id: None,
            name: "List".to_string(),
            schema_id: schema.id,
            entries: vec![first, second],
            dependencies,
        })
        .await
        .unwrap()
}

async fn seed(actor: &TodoActor) {
    let db = open_local_db(&actor.config_dir).await.unwrap();
    let conn = connect_database(&db).await.unwrap();
    conn.execute("INSERT INTO tickets (id, project_id, title, state, current_stage, shape_path) VALUES ('ticket', 'project', 'Ticket', '\"active\"', 1, 'shape')", ()).await.unwrap();
    for stage in [1_i64, 2, 3] {
        conn.execute("INSERT INTO ticket_stages (ticket_id, stage_number, definition, status) VALUES ('ticket', ?1, '{}', '\"upcoming\"')", (stage,)).await.unwrap();
    }
}

async fn attach(actor: &TodoActor, stage: u32, setup: &StageTodoSetup) {
    let db = open_local_db(&actor.config_dir).await.unwrap();
    let mut conn = connect_database(&db).await.unwrap();
    let tx = conn.transaction().await.unwrap();
    attach_stage_todos(&tx, &project(), &ticket(), stage, setup)
        .await
        .unwrap();
    tx.commit().await.unwrap();
}

async fn read_stage(actor: &TodoActor, stage: u32) -> crate::todo::types::StageTodos {
    actor
        .list_stage_todos(ListStageTodosInput {
            ticket_id: ticket(),
            stage_number: stage,
        })
        .await
        .unwrap()
}

fn add_input(stage: u32, plan_id: TodoPlanId) -> AddStageTodoInput {
    AddStageTodoInput {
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
        .save_todo_schema(SaveTodoSchemaInput {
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
                .save_todo_schema(SaveTodoSchemaInput {
                    id: None,
                    name: name.to_string(),
                    fields: vec![]
                })
                .await,
            Err(TodoError::InvalidInput)
        ));
    }
    assert!(matches!(
        actor
            .save_todo_schema(SaveTodoSchemaInput {
                id: None,
                name: "Other".to_string(),
                fields: vec![field(), field()]
            })
            .await,
        Err(TodoError::InvalidInput)
    ));
}

#[tokio::test]
async fn list_validation_and_revision_pinning() {
    let (_dir, actor, _events) = setup().await;
    let schema = schema(&actor).await;
    let a = entry("A");
    let b = entry("B");
    let make = |entries, dependencies| SaveTodoListInput {
        id: None,
        name: "List".to_string(),
        schema_id: schema.id,
        entries,
        dependencies,
    };
    let mut blank = a.clone();
    blank.title.clear();
    assert!(matches!(
        actor.save_todo_list(make(vec![blank], vec![])).await,
        Err(TodoError::TitleRequired)
    ));
    let mut missing = a.clone();
    missing.payload.clear();
    let Err(TodoError::SchemaValidation { issues }) = actor.save_todo_list(make(vec![missing], vec![])).await else {
        panic!("expected schema validation")
    };
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].field, "detail");
    assert_eq!(issues[0].code, TodoValidationCode::Missing);
    let unknown = TodoEntryId(Uuid::new_v4());
    for dependencies in [
        vec![TodoEntryDependency {
            entry_id: a.id,
            depends_on: a.id,
        }],
        vec![TodoEntryDependency {
            entry_id: a.id,
            depends_on: unknown,
        }],
        vec![
            TodoEntryDependency {
                entry_id: a.id,
                depends_on: b.id,
            },
            TodoEntryDependency {
                entry_id: b.id,
                depends_on: a.id,
            },
        ],
    ] {
        assert!(matches!(
            actor
                .save_todo_list(make(vec![a.clone(), b.clone()], dependencies))
                .await,
            Err(TodoError::DependencyNotAllowed)
        ));
    }
    let saved = actor.save_todo_list(make(vec![a], vec![])).await.unwrap();
    assert_eq!(saved.schema_revision, 1);
    assert!(matches!(
        actor.save_todo_list(make(vec![], vec![])).await,
        Err(TodoError::InvalidInput)
    ));
    let mut empty_name = make(vec![], vec![]);
    empty_name.name.clear();
    assert!(matches!(
        actor.save_todo_list(empty_name).await,
        Err(TodoError::InvalidInput)
    ));
}

#[tokio::test]
async fn eligibility_resolves_old_list_schema_and_attachments() {
    let (_dir, actor, _events) = setup().await;
    let schema = schema(&actor).await;
    let list = list(&actor, &schema).await;
    actor
        .save_todo_schema(SaveTodoSchemaInput {
            id: Some(schema.id),
            name: schema.name.clone(),
            fields: vec![],
        })
        .await
        .unwrap();
    let unknown = TodoListId(Uuid::new_v4());
    let setups = vec![
        StageTodoSetup::Unconfigured,
        StageTodoSetup::Dynamic { schema_id: schema.id },
        StageTodoSetup::Affixed { list_id: list.id },
        StageTodoSetup::Affixed { list_id: unknown },
    ];
    let issues = actor
        .check_todo_setup_eligibility(CheckTodoSetupEligibilityInput {
            project_id: project(),
            setups,
        })
        .await
        .unwrap();
    assert_eq!(
        issues,
        vec![
            TodoSetupIssue::UnattachedSchema { schema_id: schema.id },
            TodoSetupIssue::UnknownList { list_id: unknown }
        ]
    );
    attach_schema(
        &actor,
        &TodoSchema {
            revision: 2,
            ..schema.clone()
        },
    )
    .await;
    let issues = actor
        .check_todo_setup_eligibility(CheckTodoSetupEligibilityInput {
            project_id: project(),
            setups: vec![
                StageTodoSetup::Unconfigured,
                StageTodoSetup::Affixed { list_id: list.id },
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
    let unknown = TodoListId(Uuid::new_v4());
    let db = open_local_db(&actor.config_dir).await.unwrap();
    let mut conn = connect_database(&db).await.unwrap();
    let tx = conn.transaction().await.unwrap();
    attach_stage_todos(&tx, &project(), &ticket(), 1, &StageTodoSetup::Unconfigured)
        .await
        .unwrap();
    for (setup, expected) in [
        (
            StageTodoSetup::Dynamic { schema_id: schema.id },
            TodoSetupIssue::UnattachedSchema { schema_id: schema.id },
        ),
        (
            StageTodoSetup::Affixed { list_id: unknown },
            TodoSetupIssue::UnknownList { list_id: unknown },
        ),
    ] {
        let Err(TodoError::SetupRejected { issues }) = attach_stage_todos(&tx, &project(), &ticket(), 1, &setup).await
        else {
            panic!("expected setup rejection")
        };
        assert!(issues.contains(&expected));
    }
    tx.commit().await.unwrap();
    let result = read_stage(&actor, 1).await;
    assert!(result.plan.is_none());
    assert!(result.todos.is_empty());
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
        .save_todo_schema(SaveTodoSchemaInput {
            id: Some(schema.id),
            name: schema.name.clone(),
            fields: vec![],
        })
        .await
        .unwrap();
    let setup = StageTodoSetup::Affixed { list_id: list.id };
    attach(&actor, 1, &setup).await;
    let before = read_stage(&actor, 1).await;
    assert_eq!(before.plan.as_ref().unwrap().affixed_fields, Some(vec![field()]));
    assert_eq!(before.todos.len(), 2);
    assert!(
        before
            .todos
            .iter()
            .all(|todo| todo.progress == TodoProgress::Pending)
    );
    let first = before
        .todos
        .iter()
        .find(|todo| todo.title == "First")
        .unwrap();
    let second = before
        .todos
        .iter()
        .find(|todo| todo.title == "Second")
        .unwrap();
    assert_eq!(before.dependencies.len(), 1);
    assert_eq!(before.dependencies[0].todo_id, second.id);
    assert_eq!(before.dependencies[0].depends_on, first.id);
    actor
        .set_todo_progress(SetTodoProgressInput {
            todo_id: first.id,
            progress: TodoProgress::Completed,
        })
        .await
        .unwrap();
    let before = read_stage(&actor, 1).await;
    let db = open_local_db(&actor.config_dir).await.unwrap();
    let mut conn = connect_database(&db).await.unwrap();
    let tx = conn.transaction().await.unwrap();
    let held = take_stage_todos(&tx, &ticket(), 1).await.unwrap().unwrap();
    restore_stage_todos(&tx, &ticket(), 2, held).await.unwrap();
    tx.commit().await.unwrap();
    let moved = read_stage(&actor, 2).await;
    assert_eq!(moved.plan, before.plan);
    assert_eq!(moved.todos, before.todos);
    assert_eq!(moved.dependencies, before.dependencies);
    let tx = conn.transaction().await.unwrap();
    reset_stage_todos(&tx, &project(), &ticket(), 2, &setup)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let reset = read_stage(&actor, 2).await;
    assert_ne!(reset.plan.unwrap().plan_id, moved.plan.unwrap().plan_id);
    assert!(
        reset
            .todos
            .iter()
            .all(|new| moved.todos.iter().all(|old| old.id != new.id))
    );
    let tx = conn.transaction().await.unwrap();
    detach_stage_todos(&tx, &ticket(), 2).await.unwrap();
    tx.commit().await.unwrap();
    let empty = read_stage(&actor, 2).await;
    assert!(empty.plan.is_none() && empty.todos.is_empty() && empty.dependencies.is_empty());
}

#[tokio::test]
async fn dynamic_writes_validate_identity_payload_dependencies_and_broadcast() {
    let (_dir, actor, mut events) = setup().await;
    seed(&actor).await;
    let schema = schema(&actor).await;
    attach_schema(&actor, &schema).await;
    let setup = StageTodoSetup::Dynamic { schema_id: schema.id };
    attach(&actor, 1, &setup).await;
    attach(&actor, 2, &setup).await;
    let empty = read_stage(&actor, 1).await;
    assert!(empty.todos.is_empty());
    let plan = empty.plan.unwrap();
    assert_eq!(plan.dynamic_fields, Some(vec![field()]));
    let todo = actor
        .add_stage_todo(add_input(1, plan.plan_id))
        .await
        .unwrap();
    assert_eq!(todo.progress, TodoProgress::Pending);
    assert!(matches!(events.recv().await, Some(TodoBroadcast::TodosChanged { ticket_id }) if ticket_id == ticket()));
    assert!(matches!(
        actor
            .add_stage_todo(add_input(1, TodoPlanId(Uuid::new_v4())))
            .await,
        Err(TodoError::PlanStale)
    ));
    let mut invalid = add_input(1, plan.plan_id);
    invalid.payload.clear();
    assert!(matches!(
        actor.add_stage_todo(invalid).await,
        Err(TodoError::SchemaValidation { .. })
    ));
    let other_plan = read_stage(&actor, 2).await.plan.unwrap().plan_id;
    let mut cross_stage = add_input(2, other_plan);
    cross_stage.depends_on.push(todo.id);
    assert!(matches!(
        actor.add_stage_todo(cross_stage).await,
        Err(TodoError::DependencyNotAllowed)
    ));
    let db = open_local_db(&actor.config_dir).await.unwrap();
    let mut conn = connect_database(&db).await.unwrap();
    let tx = conn.transaction().await.unwrap();
    detach_stage_todos(&tx, &ticket(), 1).await.unwrap();
    attach_stage_todos(&tx, &project(), &ticket(), 1, &setup)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert!(matches!(
        actor.add_stage_todo(add_input(1, plan.plan_id)).await,
        Err(TodoError::PlanStale)
    ));
}

#[tokio::test]
async fn runtime_rejects_affixed_add_and_inactive_or_archived_writes() {
    let (_dir, actor, _events) = setup().await;
    seed(&actor).await;
    let schema = schema(&actor).await;
    let list = list(&actor, &schema).await;
    attach_schema(&actor, &schema).await;
    attach(&actor, 1, &StageTodoSetup::Affixed { list_id: list.id }).await;
    attach(&actor, 2, &StageTodoSetup::Dynamic { schema_id: schema.id }).await;
    let affixed = read_stage(&actor, 1).await;
    assert!(matches!(
        actor
            .add_stage_todo(add_input(1, affixed.plan.unwrap().plan_id))
            .await,
        Err(TodoError::DynamicWritesRefused)
    ));
    let id = affixed.todos[0].id;
    for progress in [
        TodoProgress::Completed,
        TodoProgress::Pending,
        TodoProgress::Claimed,
        TodoProgress::Submitted,
        TodoProgress::Approved,
    ] {
        let todo = actor
            .set_todo_progress(SetTodoProgressInput { todo_id: id, progress })
            .await
            .unwrap();
        assert_eq!(todo.progress, progress);
    }
    assert!(matches!(
        actor
            .set_todo_progress(SetTodoProgressInput {
                todo_id: TodoId(Uuid::new_v4()),
                progress: TodoProgress::Pending
            })
            .await,
        Err(TodoError::NotFound)
    ));
    let plan = read_stage(&actor, 2).await.plan.unwrap().plan_id;
    let db = open_local_db(&actor.config_dir).await.unwrap();
    let conn = connect_database(&db).await.unwrap();
    conn.execute("UPDATE tickets SET state = '\"completed\"' WHERE id = 'ticket'", ())
        .await
        .unwrap();
    assert!(matches!(
        actor.add_stage_todo(add_input(2, plan)).await,
        Err(TodoError::StageNotEnabled)
    ));
    conn.execute("UPDATE tickets SET state = '\"active\"' WHERE id = 'ticket'", ())
        .await
        .unwrap();
    conn.execute("INSERT INTO ticket_archives (ticket_id) VALUES ('ticket')", ())
        .await
        .unwrap();
    assert!(matches!(
        actor.add_stage_todo(add_input(2, plan)).await,
        Err(TodoError::StageNotEnabled)
    ));
    assert!(matches!(
        actor
            .set_todo_progress(SetTodoProgressInput {
                todo_id: id,
                progress: TodoProgress::Pending
            })
            .await,
        Err(TodoError::StageNotEnabled)
    ));
}
