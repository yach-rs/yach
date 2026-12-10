use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use tokio::sync::mpsc;
use uuid::Uuid;

use super::ReviewsActor;
use crate::documents::{BundlePinState, TicketBundle};
use crate::project::{ResolvedWorkbooks, Workbook, WorkbookLevel as ProjectWorkbookLevel};
use crate::reviews::messages::{ReviewBroadcast, ReviewRequestPayload};
use crate::reviews::references::ReferenceLookup;
use crate::reviews::types::{
    DecisionKind, FindingDraft, Review, ReviewActor, ReviewBinding, ReviewError, ReviewId, ReviewResult,
};
use crate::tasks::{StageTask, StageTaskDetail, TaskId, TaskKind, TaskProgress};
use crate::ticket::{ProjectId, Ticket, TicketId, TicketState};
use crate::utils::migrations::apply_all_migrations;
use crate::utils::session_attribution::UnresolvedSessionClass;

fn ticket(id: &str) -> TicketId {
    TicketId(id.to_owned())
}

fn binding(id: &str) -> ReviewBinding {
    ReviewBinding {
        ticket_id: ticket(id),
        stage_number: 1,
        actor: ReviewActor::Agent {
            provider: "provider".into(),
            name: "reviewer".into(),
            session_id: "session".into(),
        },
    }
}

fn draft() -> FindingDraft {
    FindingDraft {
        title: "title".into(),
        expected: "expected".into(),
        actual: "actual".into(),
        impact: "impact".into(),
        risk: "risk".into(),
        evidence: "evidence".into(),
        fields: Default::default(),
        tasks: vec![],
    }
}

#[derive(Default)]
struct Lookups {
    tasks: Mutex<HashMap<TaskId, StageTaskDetail>>,
    calls: Mutex<HashMap<TaskId, usize>>,
    workbooks: Mutex<Vec<Workbook>>,
    workbook_id: Mutex<Option<Uuid>>,
    gallery: Mutex<HashMap<TicketId, Vec<crate::documents::GalleryImage>>>,
}

#[async_trait::async_trait]
impl ReferenceLookup for Lookups {
    async fn task(&self, id: TaskId) -> Result<Option<StageTaskDetail>, ReviewError> {
        *self.calls.lock().unwrap().entry(id).or_default() += 1;
        Ok(self.tasks.lock().unwrap().get(&id).cloned())
    }

    async fn ticket(&self, id: &TicketId) -> Result<Ticket, ReviewError> {
        Ok(Ticket {
            creation_key: None,
            just_do_it: false,
            id: id.clone(),
            project_id: ProjectId("project".into()),
            title: "Ticket".into(),
            work_instruction: None,
            tags: Vec::new(),
            state: TicketState::Active,
            current_stage: 1,
            entries: vec![],
            closed_at: None,
        })
    }

    async fn workbooks(&self) -> Result<Vec<Workbook>, ReviewError> {
        Ok(self.workbooks.lock().unwrap().clone())
    }

    async fn bundle(&self, id: &TicketId) -> Result<TicketBundle, ReviewError> {
        let gallery = self.gallery.lock().unwrap().get(id).cloned();
        Ok(TicketBundle {
            workbook_id: *self.workbook_id.lock().unwrap(),
            pin_state: BundlePinState::Pinned,
            slots: vec![],
            other: vec![],
            estimated_total: 0,
            has_gallery: gallery.is_some(),
            gallery: gallery.unwrap_or_default(),
        })
    }
}

fn insert_task(lookups: &Lookups, id: TaskId, owner: &str, title: &str, stage: u32) {
    lookups.tasks.lock().unwrap().insert(
        id,
        StageTaskDetail {
            ticket_id: ticket(owner),
            stage_number: stage,
            task: StageTask {
                id,
                kind: TaskKind::Dynamic,
                title: title.into(),
                payload: Default::default(),
                progress: TaskProgress::Pending,
                superseded_by: None,
                created_at: 0,
                updated_at: 0,
            },
            workbooks: ResolvedWorkbooks::default(),
            filed: vec![],
            gallery: vec![],
        },
    );
}

fn workbook(id: Uuid) -> Workbook {
    Workbook {
        updated_at: None,
        id,
        level: ProjectWorkbookLevel::Global,
        project_id: None,
        name: "Workbook".into(),
        description: String::new(),
        files: vec![],
        byte_size_total: 0,
        estimated_tokens_total: 0,
    }
}

#[tokio::test]
async fn new_reviews_belong_to_the_verified_phase() {
    let (_dir, actor, _events) = setup().await;
    let review = actor
        .create_review(
            ticket("ticket"),
            "request".into(),
            vec![],
            vec![],
            vec![],
            binding("ticket"),
        )
        .await
        .unwrap();

    assert_eq!(
        actor.list_reviews(ticket("ticket")).await.unwrap()[0].stage_number,
        Some(1)
    );
    let mut other_phase = binding("ticket");
    other_phase.stage_number = 2;
    assert!(matches!(
        actor
            .add_findings(review.id, vec![draft()], other_phase)
            .await,
        Err(ReviewError::BindingMismatch)
    ));
}

#[tokio::test]
async fn reference_lists_validate_persist_and_degrade_in_order() {
    use crate::reviews::types::{ReviewTaskRef, ReviewWorkbookRef, WorkbookLevel};

    let (_dir, actor, _events) = setup().await;
    let lookups = Arc::new(Lookups::default());
    let actor = actor.with_lookups(lookups.clone());
    let first = TaskId(Uuid::new_v4());
    let second = TaskId(Uuid::new_v4());
    let other = TaskId(Uuid::new_v4());
    let missing = TaskId(Uuid::new_v4());
    insert_task(&lookups, first, "ticket", "first", 2);
    insert_task(&lookups, second, "ticket", "second", 3);
    insert_task(&lookups, other, "other", "other", 1);
    let global = Uuid::new_v4();
    let own = Uuid::new_v4();
    lookups.workbooks.lock().unwrap().push(workbook(global));
    *lookups.workbook_id.lock().unwrap() = Some(own);
    for (id, expected) in [(missing, "task_unavailable"), (other, "task_wrong_ticket")] {
        assert_eq!(
            actor
                .create_review(
                    ticket("ticket"),
                    "request".into(),
                    vec![id],
                    vec![],
                    vec![],
                    binding("ticket")
                )
                .await
                .unwrap_err()
                .rpc_code(),
            expected
        );
    }
    assert!(matches!(
        actor
            .create_review(
                ticket("ticket"),
                "request".into(),
                vec![],
                vec![Uuid::new_v4()],
                vec![],
                binding("ticket")
            )
            .await,
        Err(ReviewError::WorkbookUnavailable)
    ));
    let review = actor
        .create_review(
            ticket("ticket"),
            "request".into(),
            vec![second, first],
            vec![own, global],
            vec![],
            binding("ticket"),
        )
        .await
        .unwrap();
    assert_eq!(review.tasks, vec![second, first]);
    assert_eq!(review.workbooks, vec![own, global]);
    let detail = actor.read_review(review.id).await.unwrap();
    assert!(
        matches!(&detail.tasks[0], ReviewTaskRef::Resolved { id, title, stage_number: 3 } if *id == second && title == "second")
    );
    assert!(
        matches!(&detail.tasks[1], ReviewTaskRef::Resolved { id, title, stage_number: 2 } if *id == first && title == "first")
    );
    assert!(
        matches!(&detail.workbooks[0], ReviewWorkbookRef::Resolved { id, level: WorkbookLevel::Ticket, .. } if *id == own)
    );
    assert!(
        matches!(&detail.workbooks[1], ReviewWorkbookRef::Resolved { id, level: WorkbookLevel::Global, .. } if *id == global)
    );
    lookups.tasks.lock().unwrap().remove(&second);
    lookups.workbooks.lock().unwrap().clear();
    let detail = actor.read_review(review.id).await.unwrap();
    assert!(matches!(detail.tasks[0], ReviewTaskRef::Unavailable { id } if id == second));
    assert!(matches!(detail.workbooks[1], ReviewWorkbookRef::Unavailable { id } if id == global));
}

#[tokio::test]
async fn remediation_links_replace_project_once_and_respect_finalization() {
    use crate::reviews::types::{DecisionKind, ReviewTaskRef};

    let (_dir, actor, mut events) = setup().await;
    let lookups = Arc::new(Lookups::default());
    let actor = actor.with_lookups(lookups.clone());
    let first = TaskId(Uuid::new_v4());
    let second = TaskId(Uuid::new_v4());
    let other = TaskId(Uuid::new_v4());
    insert_task(&lookups, first, "ticket", "first", 2);
    insert_task(&lookups, second, "ticket", "second", 3);
    insert_task(&lookups, other, "other", "other", 1);
    let review = actor
        .create_review(
            ticket("ticket"),
            "request".into(),
            vec![second],
            vec![],
            vec![],
            binding("ticket"),
        )
        .await
        .unwrap();
    changed(&mut events, "ticket");
    let finding = actor
        .add_findings(review.id, vec![draft()], binding("ticket"))
        .await
        .unwrap()
        .remove(0);
    changed(&mut events, "ticket");
    assert!(matches!(
        actor
            .link_remediation_task(finding.id, other, binding("ticket"))
            .await,
        Err(ReviewError::TaskWrongTicket)
    ));
    assert!(events.try_recv().is_err());
    let linked = actor
        .link_remediation_task(finding.id, first, binding("ticket"))
        .await
        .unwrap();
    assert_eq!(linked.remediation_task, Some(first));
    assert!(linked.decisions.is_empty());
    changed(&mut events, "ticket");
    assert_eq!(
        actor
            .link_remediation_task(finding.id, second, binding("ticket"))
            .await
            .unwrap()
            .remediation_task,
        Some(second)
    );
    changed(&mut events, "ticket");
    lookups.calls.lock().unwrap().clear();
    let detail = actor.read_review(review.id).await.unwrap();
    assert_eq!(lookups.calls.lock().unwrap().get(&second), Some(&1));
    assert_eq!(detail.findings[0].finding.remediation_task, Some(second));
    assert!(
        matches!(&detail.findings[0].remediation, Some(ReviewTaskRef::Resolved { id, title, stage_number: 3 }) if *id == second && title == "second")
    );
    lookups.tasks.lock().unwrap().remove(&second);
    let detail = actor.read_review(review.id).await.unwrap();
    assert_eq!(detail.findings[0].finding.remediation_task, Some(second));
    assert!(matches!(detail.findings[0].remediation, Some(ReviewTaskRef::Unavailable { id }) if id == second));
    actor
        .decide_finding(finding.id, DecisionKind::NoFix, None, None)
        .await
        .unwrap();
    changed(&mut events, "ticket");
    actor.finalize_review(review.id, None).await.unwrap();
    changed(&mut events, "ticket");
    assert!(matches!(
        actor
            .link_remediation_task(finding.id, first, binding("ticket"))
            .await,
        Err(ReviewError::ReviewNotPending)
    ));
    assert!(events.try_recv().is_err());
}

async fn setup() -> (tempfile::TempDir, ReviewsActor, mpsc::Receiver<ReviewBroadcast>) {
    let dir = tempfile::tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let (sender, receiver) = mpsc::channel(128);
    let actor = ReviewsActor::new(dir.path().to_owned(), sender);
    let conn = actor.connection().await.unwrap();
    for id in ["ticket", "other"] {
        conn.execute("INSERT INTO tickets (id, project_id, title, state, current_stage, shape_path) VALUES (?1, 'project', 'Ticket', '\"active\"', 1, 'shape')", (id,)).await.unwrap();
        conn.execute(
            "INSERT INTO ticket_stages (ticket_id, stage_number, definition, status) VALUES (?1, 1, ?2, '\"upcoming\"')",
            (id, r#"{"stage":{"stage":{"child":{"referenced":{"flow_id":"00000000-0000-0000-0000-000000000000"}},"gate":"userOpen","permissionSetIds":[]}}}"#),
        ).await.unwrap();
    }
    (dir, actor, receiver)
}

#[tokio::test]
async fn archive_purge_rejects_cross_ticket_links_and_is_repeatable() {
    use crate::reviews::purge_ticket_reviews;
    let (_dir, actor, _) = setup().await;
    let mut conn = actor.connection().await.unwrap();
    conn.execute(
        "INSERT INTO review_schemas (id, name, revision, fields_json) VALUES ('schema', 'schema', 1, '[]')",
        (),
    )
    .await
    .unwrap();
    for id in ["ticket", "other"] {
        conn.execute(
            "INSERT INTO reviews (id, ticket_id, request, requested_at) VALUES (?1, ?1, 'review', 0)",
            (id,),
        )
        .await
        .unwrap();
        conn.execute("INSERT INTO findings (id, review_id, actor_kind, title, expected, actual, impact, risk, evidence, position, requested_at) VALUES (?1, ?1, 'user', 'title', '', '', '', '', '', 0, 0)", (id,)).await.unwrap();
        conn.execute("INSERT INTO decisions (finding_id, sequence, actor_kind, kind, decided_at) VALUES (?1, 1, 'user', 'fix', 0)", (id,)).await.unwrap();
    }
    conn.execute("INSERT INTO review_verifications VALUES ('other', 'ticket')", ())
        .await
        .unwrap();
    let tx = conn.transaction().await.unwrap();
    assert!(purge_ticket_reviews(&tx, &ticket("ticket")).await.is_err());
    tx.rollback().await.unwrap();
    conn.execute("DELETE FROM review_verifications", ())
        .await
        .unwrap();
    let tx = conn.transaction().await.unwrap();
    assert_eq!(
        purge_ticket_reviews(&tx, &ticket("ticket")).await.unwrap(),
        [0, 0, 0, 1, 0, 0, 0, 1, 1]
    );
    assert_eq!(purge_ticket_reviews(&tx, &ticket("ticket")).await.unwrap(), [0; 9]);
    tx.commit().await.unwrap();
    let mut rows = conn
        .query("SELECT ticket_id FROM reviews", ())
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
        .query("SELECT COUNT(*) FROM review_schemas", ())
        .await
        .unwrap();
    assert_eq!(rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(), 1);
}

#[tokio::test]
async fn gallery_references_only_resolve_in_the_callers_ticket() {
    use crate::documents::GalleryImage;
    use crate::reviews::ReviewFieldValue;

    let (_dir, actor, _events) = setup().await;
    let lookups = Arc::new(Lookups::default());
    let id = Uuid::new_v4();
    lookups.gallery.lock().unwrap().insert(
        ticket("ticket"),
        vec![GalleryImage {
            id,
            label: "Comp".into(),
            caption: "Agreed layout".into(),
            filer_agent: "Designer".into(),
            filer_provider: "fixture".into(),
            stage_number: 1,
            created_at: 1,
        }],
    );
    let actor = actor.with_lookups(lookups);
    let field = ReviewFieldValue::GalleryImages(vec![id]);
    let ids = ReviewsActor::gallery_ids(std::iter::once(&field));
    actor
        .validate_gallery_refs(&ticket("ticket"), ids.clone())
        .await
        .unwrap();
    assert!(matches!(
        actor.validate_gallery_refs(&ticket("other"), ids).await,
        Err(ReviewError::FindingSchemaMismatch)
    ));
}

#[tokio::test]
async fn finalization_creates_only_fix_tasks_on_an_unconfigured_phase() {
    use crate::reviews::types::{DecisionKind, ReviewField, ReviewTask};
    use crate::tasks::TaskSchemaId;

    let (_dir, actor, _events) = setup().await;
    let conn = actor.connection().await.unwrap();
    let id = TaskSchemaId(Uuid::new_v4());
    let key = id.0.to_string();
    conn.execute(
        "INSERT INTO todo_schemas VALUES (?1, 'Remediation', 1, 0, 0)",
        (key.as_str(),),
    )
    .await
    .unwrap();
    conn.execute(
        "INSERT INTO todo_schema_revisions VALUES (?1, 1, '[]', ?2, 0)",
        (key.as_str(), r#"{"type":"object","additionalProperties":false}"#),
    )
    .await
    .unwrap();
    let schema = actor
        .save_schema(
            None,
            "UI".into(),
            vec![ReviewField {
                name: "Proof".into(),
                required: true,
                kind: Default::default(),
            }],
            Some(id),
            false,
            Some(crate::reviews::ReviewFinalizationMessage::Prompt(
                "Address the fixes.".into(),
            )),
        )
        .await
        .unwrap();
    let review = actor
        .create_review_with_schema(
            ticket("ticket"),
            "request".into(),
            vec![],
            vec![],
            vec![],
            binding("ticket"),
            Some(schema.id),
            None,
        )
        .await
        .unwrap();
    actor
        .save_schema(Some(schema.id), "UI".into(), vec![], None, false, None)
        .await
        .unwrap();
    assert_eq!(
        review
            .schema
            .as_ref()
            .and_then(|schema| schema.finalization_message.as_ref()),
        Some(&crate::reviews::ReviewFinalizationMessage::Prompt(
            "Address the fixes.".into()
        )),
    );
    conn.execute(
        "INSERT INTO todo_schema_revisions VALUES (?1, 2, '[]', ?2, 0)",
        (key.as_str(), r#"{"type":"object","required":["newField"]}"#),
    )
    .await
    .unwrap();
    conn.execute(
        "UPDATE todo_schemas SET current_revision = 2 WHERE id = ?1",
        (key.as_str(),),
    )
    .await
    .unwrap();
    assert!(matches!(
        actor
            .add_findings(review.id, vec![draft()], binding("ticket"))
            .await,
        Err(ReviewError::FindingSchemaMismatch),
    ));
    let proposed = |title: &str| {
        let mut draft = draft();
        draft.fields.insert(
            "Proof".into(),
            crate::reviews::ReviewFieldValue::Text("Observed on screen".into()),
        );
        draft.tasks.push(ReviewTask {
            title: title.into(),
            payload: Default::default(),
        });
        draft
    };
    let findings = actor
        .add_findings(
            review.id,
            vec![proposed("Fix layout"), proposed("Leave unchanged")],
            binding("ticket"),
        )
        .await
        .unwrap();
    let titles = || async {
        let mut rows = conn
            .query(
                "SELECT title FROM todo_todos WHERE ticket_id = 'ticket' AND stage_number = 1",
                (),
            )
            .await
            .unwrap();
        let mut titles = Vec::<String>::new();
        while let Some(row) = rows.next().await.unwrap() {
            titles.push(row.get(0).unwrap());
        }
        titles
    };
    assert!(titles().await.is_empty());
    actor
        .decide_finding(findings[0].id, DecisionKind::Fix, None, None)
        .await
        .unwrap();
    actor
        .decide_finding(findings[1].id, DecisionKind::NoFix, None, None)
        .await
        .unwrap();
    assert!(titles().await.is_empty());
    actor.finalize_review(review.id, None).await.unwrap();
    assert!(matches!(
        actor.finalize_review(review.id, None).await,
        Err(ReviewError::ReviewNotPending)
    ));
    assert_eq!(titles().await, ["Fix layout"]);
}

async fn create(actor: &ReviewsActor, id: &str, parents: Vec<ReviewId>) -> Review {
    actor
        .create_review(ticket(id), "request".into(), vec![], vec![], parents, binding(id))
        .await
        .unwrap()
}

#[tokio::test]
async fn deferred_tree_is_adjudicated_by_root_without_child_verdicts() {
    let (_dir, actor, _events) = setup().await;
    let root = create(&actor, "ticket", vec![]).await;
    let schema = actor
        .save_schema(None, "Child".into(), vec![], None, true, None)
        .await
        .unwrap();
    let create_child = |parent| {
        actor.create_review_with_schema(
            ticket("ticket"),
            "Child".into(),
            vec![],
            vec![],
            vec![],
            binding("ticket"),
            Some(schema.id),
            Some(parent),
        )
    };
    let child = create_child(root.id).await.unwrap();
    let leaf = create_child(child.id).await.unwrap();
    assert!(matches!(
        actor.finalize_review(child.id, None).await,
        Err(ReviewError::ReviewNotFinalizable)
    ));
    let finding = actor
        .add_findings(leaf.id, vec![draft()], binding("ticket"))
        .await
        .unwrap()
        .remove(0);
    assert!(matches!(
        actor
            .decide_finding(finding.id, DecisionKind::Fix, None, None)
            .await,
        Err(ReviewError::FindingNotAtRoot)
    ));
    assert_eq!(
        actor.finalize_review(leaf.id, None).await.unwrap().result,
        ReviewResult::DeferredToParent
    );
    assert!(matches!(
        actor
            .decide_finding(finding.id, DecisionKind::Fix, None, None)
            .await,
        Err(ReviewError::FindingNotAtRoot)
    ));
    assert!(
        actor
            .read_review(root.id)
            .await
            .unwrap()
            .findings
            .is_empty()
    );
    assert_eq!(
        actor.finalize_review(child.id, None).await.unwrap().result,
        ReviewResult::DeferredToParent
    );
    let detail = actor.read_review(root.id).await.unwrap();
    assert_eq!(detail.findings[0].finding.id, finding.id);
    assert_eq!(detail.findings[0].finding.actor, finding.actor);
    assert!(matches!(
        actor.finalize_review(root.id, None).await,
        Err(ReviewError::ReviewNotFinalizable)
    ));
    actor
        .decide_finding(finding.id, DecisionKind::Fix, None, None)
        .await
        .unwrap();
    assert_eq!(
        actor.finalize_review(root.id, None).await.unwrap().result,
        ReviewResult::Fail
    );
    assert_eq!(
        actor.read_review(leaf.id).await.unwrap().result,
        ReviewResult::DeferredToParent
    );
    assert!(matches!(
        actor
            .decide_finding(finding.id, DecisionKind::NoFix, None, None)
            .await,
        Err(ReviewError::ReviewNotPending)
    ));
}

#[tokio::test]
async fn only_root_written_and_adopted_fix_proposals_become_phase_tasks() {
    use crate::reviews::types::ReviewTask;
    use crate::tasks::TaskSchemaId;

    let (_dir, actor, _events) = setup().await;
    let conn = actor.connection().await.unwrap();
    let task_schema = TaskSchemaId(Uuid::new_v4());
    let key = task_schema.0.to_string();
    conn.execute(
        "INSERT INTO todo_schemas VALUES (?1, 'Remediation', 1, 0, 0)",
        (key.as_str(),),
    )
    .await
    .unwrap();
    conn.execute(
        "INSERT INTO todo_schema_revisions VALUES (?1, 1, '[]', ?2, 0)",
        (key.as_str(), r#"{"type":"object"}"#),
    )
    .await
    .unwrap();
    let schema = actor
        .save_schema(None, "Tree".into(), vec![], Some(task_schema), true, None)
        .await
        .unwrap();
    let create_review = |parent| {
        actor.create_review_with_schema(
            ticket("ticket"),
            "Review".into(),
            vec![],
            vec![],
            vec![],
            binding("ticket"),
            Some(schema.id),
            parent,
        )
    };
    let root = create_review(None).await.unwrap();
    let child = create_review(Some(root.id)).await.unwrap();
    let proposed = |title: &str| {
        let mut input = draft();
        input.tasks.push(ReviewTask {
            title: title.into(),
            payload: Default::default(),
        });
        input
    };
    let child_finding = actor
        .add_findings(child.id, vec![proposed("Child proposal")], binding("ticket"))
        .await
        .unwrap()
        .remove(0);
    let unadopted = actor
        .add_findings(child.id, vec![proposed("Left behind")], binding("ticket"))
        .await
        .unwrap()
        .remove(0);
    let root_finding = actor
        .add_findings(root.id, vec![proposed("Root proposal")], binding("ticket"))
        .await
        .unwrap()
        .remove(0);
    assert_eq!(child_finding.tasks[0].title, "Child proposal");
    assert!(matches!(
        actor
            .adopt_finding(root.id, child_finding.id, binding("ticket"))
            .await,
        Err(ReviewError::InvalidAdoption)
    ));
    actor.finalize_review(child.id, None).await.unwrap();
    for _ in 0..2 {
        actor
            .adopt_finding(root.id, child_finding.id, binding("ticket"))
            .await
            .unwrap();
        actor
            .adopt_task(root.id, child_finding.id, 0, child_finding.id, binding("ticket"))
            .await
            .unwrap();
    }
    let detail = actor.read_review(root.id).await.unwrap();
    assert_eq!(detail.adopted_findings, [child_finding.id]);
    assert_eq!(detail.adopted_tasks.len(), 1);
    assert_eq!(
        detail
            .findings
            .iter()
            .filter(|item| item.finding.id == child_finding.id)
            .count(),
        1
    );
    for id in [child_finding.id, root_finding.id, unadopted.id] {
        actor
            .decide_finding(id, DecisionKind::Fix, None, None)
            .await
            .unwrap();
    }
    actor.finalize_review(root.id, None).await.unwrap();
    let mut rows = conn
        .query(
            "SELECT title FROM todo_todos WHERE ticket_id = 'ticket' AND stage_number = 1 ORDER BY title",
            (),
        )
        .await
        .unwrap();
    assert_eq!(
        rows.next()
            .await
            .unwrap()
            .unwrap()
            .get::<String>(0)
            .unwrap(),
        "Child proposal"
    );
    assert_eq!(
        rows.next()
            .await
            .unwrap()
            .unwrap()
            .get::<String>(0)
            .unwrap(),
        "Root proposal"
    );
    assert!(rows.next().await.unwrap().is_none());
}

#[tokio::test]
async fn finding_schema_validates_locations_and_refuses_caller_reviewer_identity() {
    use crate::reviews::{ReviewField, ReviewFieldKind, ReviewFieldValue, ReviewLocation};

    let (_dir, actor, _events) = setup().await;
    let fields = [
        ("Severity", ReviewFieldKind::Severity),
        ("Locations", ReviewFieldKind::Locations),
        ("Reviewer", ReviewFieldKind::Reviewer),
    ]
    .into_iter()
    .map(|(name, kind)| ReviewField {
        name: name.into(),
        kind,
        required: true,
    })
    .collect();
    let schema = actor
        .save_schema(None, "Structured".into(), fields, None, false, None)
        .await
        .unwrap();
    let review = actor
        .create_review_with_schema(
            ticket("ticket"),
            "request".into(),
            vec![],
            vec![],
            vec![],
            binding("ticket"),
            Some(schema.id),
            None,
        )
        .await
        .unwrap();
    let mut input = draft();
    input
        .fields
        .insert("Severity".into(), ReviewFieldValue::Text("high".into()));
    for path in ["../outside.rs", "src/view.rs"] {
        input.fields.insert(
            "Locations".into(),
            ReviewFieldValue::Locations(vec![ReviewLocation {
                path: path.into(),
                start_line: Some(2),
                end_line: Some(4),
            }]),
        );
        if path.starts_with("..") {
            assert!(matches!(
                actor
                    .add_findings(review.id, vec![input.clone()], binding("ticket"))
                    .await,
                Err(ReviewError::FindingSchemaMismatch)
            ));
        }
    }
    input
        .fields
        .insert("Reviewer".into(), ReviewFieldValue::Text("someone else".into()));
    assert!(matches!(
        actor
            .add_findings(review.id, vec![input.clone()], binding("ticket"))
            .await,
        Err(ReviewError::FindingSchemaMismatch)
    ));
    input.fields.remove("Reviewer");
    let stored = actor
        .add_findings(review.id, vec![input], binding("ticket"))
        .await
        .unwrap()
        .remove(0);
    assert_eq!(stored.actor, binding("ticket").actor);
    assert!(
        matches!(stored.fields.get("Locations"), Some(ReviewFieldValue::Locations(locations)) if locations[0].path == "src/view.rs")
    );
}

#[tokio::test]
async fn a_later_finalized_review_resolves_fix_without_rewriting_the_result() {
    use crate::reviews::types::{DecisionKind, EffectiveState};

    let (_dir, actor, _events) = setup().await;
    let original = create(&actor, "ticket", vec![]).await;
    let finding = actor
        .add_findings(original.id, vec![draft()], binding("ticket"))
        .await
        .unwrap()
        .remove(0);
    actor
        .decide_finding(finding.id, DecisionKind::Fix, None, None)
        .await
        .unwrap();
    actor.finalize_review(original.id, None).await.unwrap();

    let later = create(&actor, "ticket", vec![original.id]).await;
    actor
        .verify_fix_finding(later.id, finding.id, binding("ticket"))
        .await
        .unwrap();
    let pending = actor.read_review(original.id).await.unwrap();
    assert!(!pending.resolved);
    assert!(pending.findings[0].finding.verified_by.is_empty());

    actor.finalize_review(later.id, None).await.unwrap();
    let resolved = actor.read_review(original.id).await.unwrap();
    assert_eq!(resolved.result, ReviewResult::Fail);
    assert!(resolved.resolved);
    assert_eq!(resolved.findings[0].finding.effective, EffectiveState::Fix);
    assert_eq!(resolved.findings[0].finding.verified_by, vec![later.id]);
}

fn changed(events: &mut mpsc::Receiver<ReviewBroadcast>, id: &str) {
    assert!(matches!(events.try_recv(), Ok(ReviewBroadcast::ReviewsChanged { ticket_id }) if ticket_id == ticket(id)));
    assert!(events.try_recv().is_err());
}

#[tokio::test]
async fn requests_bindings_and_finalization() {
    let (_dir, actor, mut events) = setup().await;
    for request in ["", " \t"] {
        assert!(matches!(
            actor
                .create_review(
                    ticket("ticket"),
                    request.into(),
                    vec![],
                    vec![],
                    vec![],
                    binding("ticket")
                )
                .await,
            Err(ReviewError::RequestEmpty)
        ));
    }
    assert!(matches!(
        actor
            .create_review(
                ticket("ticket"),
                "request".into(),
                vec![],
                vec![],
                vec![],
                binding("other")
            )
            .await,
        Err(ReviewError::BindingMismatch)
    ));
    let payload = ReviewRequestPayload::CreateReview {
        ticket_id: ticket("ticket"),
        request: "request".into(),
        schema_id: None,
        child_of: None,
        tasks: vec![],
        workbooks: vec![],
        parent_of: vec![],
    };
    assert!(matches!(
        actor.handle_message(payload).await,
        Err(ReviewError::SessionUnresolved(UnresolvedSessionClass::Unrecorded))
    ));
    assert!(events.try_recv().is_err());
    let review = create(&actor, "ticket", vec![]).await;
    changed(&mut events, "ticket");
    assert!(matches!(
        actor
            .update_review(review.id, Some(" ".into()), None, None, None, binding("ticket"))
            .await,
        Err(ReviewError::RequestEmpty)
    ));
    let updated = actor
        .update_review(review.id, Some("updated".into()), None, None, None, binding("ticket"))
        .await
        .unwrap();
    assert_eq!(updated.request, "updated");
    changed(&mut events, "ticket");
    let finalized = actor
        .finalize_review(review.id, Some(binding("ticket")))
        .await
        .unwrap();
    assert_eq!(finalized.result, ReviewResult::Pass);
    changed(&mut events, "ticket");
    assert!(matches!(
        actor
            .update_review(review.id, None, None, None, None, binding("ticket"))
            .await,
        Err(ReviewError::ReviewNotPending)
    ));
    assert!(matches!(
        actor
            .add_findings(review.id, vec![draft()], binding("ticket"))
            .await,
        Err(ReviewError::ReviewNotPending)
    ));
    actor.list_reviews(ticket("ticket")).await.unwrap();
    actor.read_review(review.id).await.unwrap();
    assert!(events.try_recv().is_err());
}

#[tokio::test]
async fn parent_links_preserve_order_and_reject_invalid_edges() {
    let (_dir, actor, _events) = setup().await;
    let first = create(&actor, "ticket", vec![]).await;
    let second = create(&actor, "ticket", vec![]).await;
    let other = create(&actor, "other", vec![]).await;
    let parent = create(&actor, "ticket", vec![second.id, first.id]).await;
    assert_eq!(parent.parent_of, vec![second.id, first.id]);
    for invalid in [parent.id, other.id] {
        assert!(matches!(
            actor
                .update_review(parent.id, None, None, None, Some(vec![invalid]), binding("ticket"))
                .await,
            Err(ReviewError::ParentInvalid)
        ));
    }
    assert!(matches!(
        actor
            .update_review(first.id, None, None, None, Some(vec![parent.id]), binding("ticket"))
            .await,
        Err(ReviewError::ParentInvalid)
    ));
    assert_eq!(
        actor
            .read_review(parent.id)
            .await
            .unwrap()
            .children
            .iter()
            .map(|child| child.id)
            .collect::<Vec<_>>(),
        vec![second.id, first.id]
    );
}

#[tokio::test]
async fn findings_are_atomic_and_record_verified_author() {
    let (_dir, actor, mut events) = setup().await;
    let review = create(&actor, "ticket", vec![]).await;
    changed(&mut events, "ticket");
    let mut invalid = draft();
    invalid.title = "  ".into();
    assert!(matches!(
        actor
            .add_findings(review.id, vec![draft(), invalid], binding("ticket"))
            .await,
        Err(ReviewError::FindingFieldEmpty)
    ));
    assert!(
        actor
            .read_review(review.id)
            .await
            .unwrap()
            .findings
            .is_empty()
    );
    assert!(events.try_recv().is_err());
    let findings = actor
        .add_findings(review.id, vec![draft()], binding("ticket"))
        .await
        .unwrap();
    assert_eq!(findings[0].actor, binding("ticket").actor);
    changed(&mut events, "ticket");
}

#[tokio::test]
async fn schema_less_finding_accepts_only_a_title() {
    let (_dir, actor, _) = setup().await;
    let review = create(&actor, "ticket", vec![]).await;
    let draft = serde_json::from_value(serde_json::json!({"title": "A finding"})).unwrap();
    let findings = actor
        .add_findings(review.id, vec![draft], binding("ticket"))
        .await
        .unwrap();
    assert_eq!(findings[0].title, "A finding");
    assert!(findings[0].evidence.is_empty());
}

#[tokio::test]
async fn ticket_guard_preserves_reads_and_prioritizes_archival() {
    let (_dir, actor, mut events) = setup().await;
    let lookups = Arc::new(Lookups::default());
    insert_task(&lookups, TaskId(Uuid::nil()), "ticket", "task", 1);
    let actor = actor.with_lookups(lookups);
    let review = create(&actor, "ticket", vec![]).await;
    changed(&mut events, "ticket");
    let finding = actor
        .add_findings(review.id, vec![draft()], binding("ticket"))
        .await
        .unwrap()
        .remove(0);
    changed(&mut events, "ticket");
    let conn = actor.connection().await.unwrap();
    assert!(matches!(
        actor
            .create_review(
                ticket("missing"),
                "request".into(),
                vec![],
                vec![],
                vec![],
                binding("missing")
            )
            .await,
        Err(ReviewError::TicketNotFound)
    ));
    conn.execute("UPDATE tickets SET state = '\"closed\"' WHERE id = 'ticket'", ())
        .await
        .unwrap();
    assert_guarded_writes(&actor, review.id, finding.id, "ticket_not_active").await;
    assert_eq!(actor.list_reviews(ticket("ticket")).await.unwrap().len(), 1);
    assert_eq!(actor.read_review(review.id).await.unwrap().id, review.id);
    for finalized in [0_i64, 1] {
        conn.execute(
            "INSERT INTO ticket_archives (ticket_id, finalized, sessions_stopped) VALUES ('ticket', ?1, 1)",
            (finalized,),
        )
        .await
        .unwrap();
        assert_guarded_writes(&actor, review.id, finding.id, "ticket_archived").await;
        assert_eq!(actor.list_reviews(ticket("ticket")).await.unwrap().len(), 1);
        assert_eq!(actor.read_review(review.id).await.unwrap().id, review.id);
        conn.execute("DELETE FROM ticket_archives WHERE ticket_id = 'ticket'", ())
            .await
            .unwrap();
    }
    assert!(events.try_recv().is_err());
}

async fn assert_guarded_writes(
    actor: &ReviewsActor,
    review: ReviewId,
    finding: crate::reviews::types::FindingId,
    code: &str,
) {
    use crate::reviews::revise::FindingPatch;
    use crate::reviews::types::DecisionKind;

    assert_eq!(
        actor
            .link_remediation_task(finding, TaskId(Uuid::nil()), binding("ticket"))
            .await
            .unwrap_err()
            .rpc_code(),
        code
    );
    assert_eq!(
        actor
            .create_review(
                ticket("ticket"),
                "request".into(),
                vec![],
                vec![],
                vec![],
                binding("ticket")
            )
            .await
            .unwrap_err()
            .rpc_code(),
        code
    );
    assert_eq!(
        actor
            .update_review(review, None, None, None, None, binding("ticket"))
            .await
            .unwrap_err()
            .rpc_code(),
        code
    );
    assert_eq!(
        actor
            .add_findings(review, vec![draft()], binding("ticket"))
            .await
            .unwrap_err()
            .rpc_code(),
        code
    );
    for caller in [None, Some(binding("ticket"))] {
        assert_eq!(
            actor
                .decide_finding(finding, DecisionKind::Reject, None, caller.clone())
                .await
                .unwrap_err()
                .rpc_code(),
            code
        );
        assert_eq!(
            actor
                .finalize_review(review, caller)
                .await
                .unwrap_err()
                .rpc_code(),
            code
        );
    }
    let patch = FindingPatch {
        title: None,
        expected: None,
        actual: None,
        impact: None,
        risk: None,
        evidence: None,
        fields: None,
        tasks: None,
    };
    assert_eq!(
        actor
            .revise_finding(finding, 1, patch, binding("ticket"))
            .await
            .unwrap_err()
            .rpc_code(),
        code
    );
}

#[tokio::test]
async fn agent_revision_and_decisions_each_broadcast_once() {
    use crate::reviews::revise::FindingPatch;
    use crate::reviews::types::DecisionKind;

    let (_dir, actor, mut events) = setup().await;
    let review = create(&actor, "ticket", vec![]).await;
    changed(&mut events, "ticket");
    let finding = actor
        .add_findings(review.id, vec![draft()], binding("ticket"))
        .await
        .unwrap()
        .remove(0);
    changed(&mut events, "ticket");
    actor
        .decide_finding(
            finding.id,
            DecisionKind::Modify,
            Some("change".into()),
            Some(binding("ticket")),
        )
        .await
        .unwrap();
    changed(&mut events, "ticket");
    let patch = FindingPatch {
        title: Some("revised".into()),
        expected: None,
        actual: None,
        impact: None,
        risk: None,
        evidence: None,
        fields: None,
        tasks: None,
    };
    actor
        .revise_finding(finding.id, 1, patch, binding("ticket"))
        .await
        .unwrap();
    changed(&mut events, "ticket");
    actor
        .decide_finding(finding.id, DecisionKind::NoFix, None, Some(binding("ticket")))
        .await
        .unwrap();
    changed(&mut events, "ticket");
    actor
        .finalize_review(review.id, Some(binding("ticket")))
        .await
        .unwrap();
    changed(&mut events, "ticket");
}

#[tokio::test]
async fn decisions_emit_one_event_and_failed_writes_emit_none() {
    use crate::reviews::types::DecisionKind;

    let (_dir, actor, mut events) = setup().await;
    let review = create(&actor, "ticket", vec![]).await;
    changed(&mut events, "ticket");
    let finding = actor
        .add_findings(review.id, vec![draft()], binding("ticket"))
        .await
        .unwrap()
        .remove(0);
    changed(&mut events, "ticket");
    assert!(matches!(
        actor
            .decide_finding(finding.id, DecisionKind::Modify, None, None)
            .await,
        Err(ReviewError::ReasonRequired)
    ));
    assert!(events.try_recv().is_err());
    actor
        .decide_finding(finding.id, DecisionKind::Reject, None, None)
        .await
        .unwrap();
    changed(&mut events, "ticket");
    actor.finalize_review(review.id, None).await.unwrap();
    changed(&mut events, "ticket");
}

#[tokio::test]
async fn archive_preserves_records_and_ticket_delete_cascades_both_parent_directions() {
    use crate::reviews::types::DecisionKind;

    let (_dir, actor, _events) = setup().await;
    let first = create(&actor, "ticket", vec![]).await;
    let second = create(&actor, "ticket", vec![]).await;
    let survivor = create(&actor, "other", vec![]).await;
    let finding = actor
        .add_findings(first.id, vec![draft()], binding("ticket"))
        .await
        .unwrap()
        .remove(0);
    actor
        .decide_finding(finding.id, DecisionKind::Reject, None, None)
        .await
        .unwrap();
    let conn = actor.connection().await.unwrap();
    let a = first.id.0.to_string();
    let b = second.id.0.to_string();
    let c = survivor.id.0.to_string();
    conn.execute("INSERT INTO review_parents (review_id, position, parent_review_id) VALUES (?1, 0, ?2), (?2, 0, ?3), (?3, 0, ?1)", (a.as_str(), b.as_str(), c.as_str())).await.unwrap();
    conn.execute(
        "INSERT INTO review_tasks (review_id, position, task_id) VALUES (?1, 0, 'task')",
        (a.as_str(),),
    )
    .await
    .unwrap();
    conn.execute(
        "INSERT INTO review_workbooks (review_id, position, workbook_id) VALUES (?1, 0, 'workbook')",
        (a.as_str(),),
    )
    .await
    .unwrap();
    conn.execute(
        "INSERT INTO ticket_archives (ticket_id, finalized) VALUES ('ticket', 0)",
        (),
    )
    .await
    .unwrap();
    for (sql, expected) in [
        ("SELECT count(*) FROM reviews", 3_i64),
        ("SELECT count(*) FROM findings", 1),
        ("SELECT count(*) FROM decisions", 1),
        ("SELECT count(*) FROM review_tasks", 1),
        ("SELECT count(*) FROM review_workbooks", 1),
        ("SELECT count(*) FROM review_parents", 3),
    ] {
        let mut rows = conn.query(sql, ()).await.unwrap();
        assert_eq!(rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(), expected);
    }
    // Ticket stages are not cascade-owned by reviews and must be removed first.
    conn.execute("DELETE FROM ticket_stages WHERE ticket_id = ?1", ("ticket",))
        .await
        .unwrap();
    conn.execute("DELETE FROM tickets WHERE id = ?1", ("ticket",))
        .await
        .unwrap();
    for (sql, expected) in [
        ("SELECT count(*) FROM reviews", 1_i64),
        ("SELECT count(*) FROM findings", 0),
        ("SELECT count(*) FROM decisions", 0),
        ("SELECT count(*) FROM review_tasks", 0),
        ("SELECT count(*) FROM review_workbooks", 0),
        ("SELECT count(*) FROM review_parents", 0),
    ] {
        let mut rows = conn.query(sql, ()).await.unwrap();
        assert_eq!(rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(), expected);
    }
    assert_eq!(actor.read_review(survivor.id).await.unwrap().id, survivor.id);
}

fn empty_patch() -> crate::reviews::revise::FindingPatch {
    crate::reviews::revise::FindingPatch {
        title: None,
        expected: None,
        actual: None,
        impact: None,
        risk: None,
        evidence: None,
        fields: None,
        tasks: None,
    }
}

#[tokio::test]
async fn decisions_keep_independent_append_only_histories() {
    use crate::reviews::types::DecisionKind;

    let (_dir, actor, _events) = setup().await;
    let review = create(&actor, "ticket", vec![]).await;
    let findings = actor
        .add_findings(review.id, vec![draft(), draft()], binding("ticket"))
        .await
        .unwrap();
    for reason in [None, Some(" \t".into())] {
        assert!(matches!(
            actor
                .decide_finding(findings[0].id, DecisionKind::Modify, reason, None)
                .await,
            Err(ReviewError::ReasonRequired)
        ));
    }
    let first = actor
        .decide_finding(findings[0].id, DecisionKind::Modify, Some("first".into()), None)
        .await
        .unwrap();
    let second = actor
        .decide_finding(
            findings[0].id,
            DecisionKind::Fix,
            Some(" kept ".into()),
            Some(binding("ticket")),
        )
        .await
        .unwrap();
    let third = actor
        .decide_finding(findings[0].id, DecisionKind::Reject, None, None)
        .await
        .unwrap();
    let independent = actor
        .decide_finding(findings[1].id, DecisionKind::NoFix, None, None)
        .await
        .unwrap();
    assert_eq!(
        third
            .decisions
            .iter()
            .map(|d| d.sequence)
            .collect::<Vec<_>>(),
        vec![1, 2, 3]
    );
    assert_eq!(independent.decisions[0].sequence, 1);
    assert_eq!(third.decisions[0].kind, first.decisions[0].kind);
    assert_eq!(third.decisions[0].reason, first.decisions[0].reason);
    assert_eq!(third.decisions[0].decided_at, first.decisions[0].decided_at);
    assert_eq!(third.decisions[0].actor, ReviewActor::User);
    assert_eq!(third.decisions[1].actor, binding("ticket").actor);
    assert_eq!(third.decisions[1].reason.as_deref(), Some(" kept "));
    assert_eq!(third.decisions[1].decided_at, second.decisions[1].decided_at);
    for kind in [DecisionKind::Fix, DecisionKind::NoFix, DecisionKind::Reject] {
        let result = actor
            .decide_finding(findings[1].id, kind, Some("reason".into()), None)
            .await
            .unwrap();
        assert_eq!(result.decisions.last().unwrap().reason.as_deref(), Some("reason"));
        actor
            .decide_finding(findings[1].id, kind, None, None)
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn revision_requires_author_and_latest_outstanding_decision() {
    use crate::reviews::types::{DecisionKind, EffectiveState};

    let (_dir, actor, _events) = setup().await;
    let review = create(&actor, "ticket", vec![]).await;
    let finding = actor
        .add_findings(review.id, vec![draft()], binding("ticket"))
        .await
        .unwrap()
        .remove(0);
    assert!(matches!(
        actor
            .revise_finding(finding.id, 1, empty_patch(), binding("ticket"))
            .await,
        Err(ReviewError::NotOutstanding)
    ));
    actor
        .decide_finding(finding.id, DecisionKind::Modify, Some("one".into()), None)
        .await
        .unwrap();
    for other in [
        ReviewActor::Agent {
            provider: "other".into(),
            name: "reviewer".into(),
            session_id: "session".into(),
        },
        ReviewActor::Agent {
            provider: "provider".into(),
            name: "other".into(),
            session_id: "session".into(),
        },
    ] {
        let mut caller = binding("ticket");
        caller.actor = other;
        assert!(matches!(
            actor
                .revise_finding(finding.id, 1, empty_patch(), caller)
                .await,
            Err(ReviewError::NotAuthor)
        ));
    }
    actor
        .decide_finding(finding.id, DecisionKind::Modify, Some("two".into()), None)
        .await
        .unwrap();
    assert!(matches!(
        actor
            .revise_finding(finding.id, 1, empty_patch(), binding("ticket"))
            .await,
        Err(ReviewError::DecisionStale)
    ));
    let revised = actor
        .revise_finding(finding.id, 2, empty_patch(), binding("ticket"))
        .await
        .unwrap();
    assert_eq!(revised.effective, EffectiveState::Undecided);
    assert_eq!(revised.title, finding.title);
    assert_eq!(revised.evidence, finding.evidence);
    assert!(matches!(
        actor
            .revise_finding(finding.id, 2, empty_patch(), binding("ticket"))
            .await,
        Err(ReviewError::NotOutstanding)
    ));
    actor
        .decide_finding(finding.id, DecisionKind::Modify, Some("three".into()), None)
        .await
        .unwrap();
    let mut patch = empty_patch();
    patch.title = Some("new title".into());
    let revised = actor
        .revise_finding(finding.id, 3, patch, binding("ticket"))
        .await
        .unwrap();
    assert_eq!(revised.title, "new title");
    assert_eq!(revised.expected, finding.expected);
    assert_eq!(revised.actual, finding.actual);
    assert_eq!(revised.impact, finding.impact);
    assert_eq!(revised.risk, finding.risk);
    assert_eq!(revised.evidence, finding.evidence);
    actor
        .decide_finding(finding.id, DecisionKind::Reject, None, None)
        .await
        .unwrap();
    assert!(matches!(
        actor
            .revise_finding(finding.id, 4, empty_patch(), binding("ticket"))
            .await,
        Err(ReviewError::NotOutstanding)
    ));
    let conn = actor.connection().await.unwrap();
    conn.execute("UPDATE findings SET actor_kind = 'user', actor_provider = NULL, actor_name = NULL, actor_session_id = NULL WHERE id = ?1", (finding.id.0.to_string(),)).await.unwrap();
    assert!(matches!(
        actor
            .revise_finding(finding.id, 4, empty_patch(), binding("ticket"))
            .await,
        Err(ReviewError::NotAuthor)
    ));
}

#[tokio::test]
async fn finalization_uses_current_findings_and_seals_writes() {
    use crate::reviews::types::DecisionKind;

    let (_dir, actor, _events) = setup().await;
    let review = create(&actor, "ticket", vec![]).await;
    let findings = actor
        .add_findings(review.id, vec![draft(), draft()], binding("ticket"))
        .await
        .unwrap();
    let stale = actor.read_review(review.id).await.unwrap();
    assert_eq!(stale.findings.len(), 2);
    assert!(matches!(
        actor.finalize_review(review.id, None).await,
        Err(ReviewError::ReviewNotFinalizable)
    ));
    actor
        .decide_finding(findings[0].id, DecisionKind::Modify, Some("change".into()), None)
        .await
        .unwrap();
    actor
        .decide_finding(findings[1].id, DecisionKind::Reject, None, None)
        .await
        .unwrap();
    assert!(matches!(
        actor.finalize_review(review.id, None).await,
        Err(ReviewError::ReviewNotFinalizable)
    ));
    actor
        .decide_finding(findings[0].id, DecisionKind::Fix, None, None)
        .await
        .unwrap();
    let result = actor.finalize_review(review.id, None).await.unwrap();
    assert_eq!(result.result, ReviewResult::Fail);
    let detail = actor.read_review(review.id).await.unwrap();
    assert!(detail.finalized_at.is_some());
    assert!(
        detail
            .findings
            .iter()
            .all(|f| f.finding.finalized_at == detail.finalized_at)
    );
    for caller in [None, Some(binding("ticket"))] {
        assert!(matches!(
            actor
                .decide_finding(findings[0].id, DecisionKind::Reject, None, caller.clone())
                .await,
            Err(ReviewError::ReviewNotPending)
        ));
        assert!(matches!(
            actor.finalize_review(review.id, caller).await,
            Err(ReviewError::ReviewNotPending)
        ));
    }
    assert!(matches!(
        actor
            .revise_finding(findings[0].id, 2, empty_patch(), binding("ticket"))
            .await,
        Err(ReviewError::ReviewNotPending)
    ));
    assert!(matches!(
        actor
            .update_review(review.id, None, None, None, None, binding("ticket"))
            .await,
        Err(ReviewError::ReviewNotPending)
    ));
    assert!(matches!(
        actor
            .add_findings(review.id, vec![draft()], binding("ticket"))
            .await,
        Err(ReviewError::ReviewNotPending)
    ));
}

#[tokio::test]
async fn reads_separate_children_and_count_current_progress() {
    use crate::reviews::types::DecisionKind;

    let (_dir, actor, _events) = setup().await;
    let child = create(&actor, "ticket", vec![]).await;
    let child_finding = actor
        .add_findings(child.id, vec![draft()], binding("ticket"))
        .await
        .unwrap()
        .remove(0);
    actor
        .decide_finding(child_finding.id, DecisionKind::Fix, None, None)
        .await
        .unwrap();
    assert_eq!(
        actor.finalize_review(child.id, None).await.unwrap().result,
        ReviewResult::Fail
    );
    let parent = create(&actor, "ticket", vec![child.id]).await;
    let findings = actor
        .add_findings(parent.id, vec![draft(), draft(), draft()], binding("ticket"))
        .await
        .unwrap();
    actor
        .decide_finding(findings[0].id, DecisionKind::NoFix, None, None)
        .await
        .unwrap();
    actor
        .decide_finding(findings[1].id, DecisionKind::Modify, Some("one".into()), None)
        .await
        .unwrap();
    actor
        .decide_finding(findings[1].id, DecisionKind::Modify, Some("two".into()), None)
        .await
        .unwrap();
    let conn = actor.connection().await.unwrap();
    conn.execute(
        "UPDATE reviews SET requested_at = 1 WHERE id = ?1",
        (child.id.0.to_string(),),
    )
    .await
    .unwrap();
    conn.execute(
        "UPDATE reviews SET requested_at = 2 WHERE id = ?1",
        (parent.id.0.to_string(),),
    )
    .await
    .unwrap();
    let list = actor.list_reviews(ticket("ticket")).await.unwrap();
    assert_eq!(list.iter().map(|r| r.id).collect::<Vec<_>>(), vec![parent.id, child.id]);
    assert_eq!((list[0].finding_terminal, list[0].finding_total), (1, 3));
    let detail = actor.read_review(parent.id).await.unwrap();
    assert!(detail.tasks.is_empty() && detail.workbooks.is_empty());
    assert_eq!(
        detail
            .findings
            .iter()
            .map(|item| item.finding_number)
            .collect::<Vec<_>>(),
        vec![Some(1), Some(2), Some(3)]
    );
    assert_eq!(
        detail
            .findings
            .iter()
            .map(|f| f.finding.id)
            .collect::<Vec<_>>(),
        findings.iter().map(|f| f.id).collect::<Vec<_>>()
    );
    assert_eq!(detail.children[0].result, ReviewResult::Fail);
    actor
        .decide_finding(findings[1].id, DecisionKind::Reject, None, None)
        .await
        .unwrap();
    actor
        .decide_finding(findings[2].id, DecisionKind::NoFix, None, None)
        .await
        .unwrap();
    assert_eq!(
        actor.finalize_review(parent.id, None).await.unwrap().result,
        ReviewResult::Pass
    );
}

#[tokio::test]
async fn privileged_router_obeys_guards_without_touching_gates() {
    use crate::reviews::messages::ReviewResponse;
    use crate::reviews::types::DecisionKind;

    let (_dir, actor, _events) = setup().await;
    let conn = actor.connection().await.unwrap();
    let mut rows = conn.query("SELECT (SELECT count(*) FROM gate_instances), (SELECT count(*) FROM gate_votes), (SELECT count(*) FROM gate_openings)", ()).await.unwrap();
    let row = rows.next().await.unwrap().unwrap();
    let before = (
        row.get::<i64>(0).unwrap(),
        row.get::<i64>(1).unwrap(),
        row.get::<i64>(2).unwrap(),
    );
    drop(rows);
    let review = create(&actor, "ticket", vec![]).await;
    let finding = actor
        .add_findings(review.id, vec![draft()], binding("ticket"))
        .await
        .unwrap()
        .remove(0);
    conn.execute(
        "INSERT INTO ticket_archives (ticket_id, finalized) VALUES ('ticket', 0)",
        (),
    )
    .await
    .unwrap();
    assert!(matches!(
        actor
            .handle_message(ReviewRequestPayload::FinalizeReviewAsUser { review_id: review.id })
            .await,
        Err(ReviewError::TicketArchived)
    ));
    conn.execute("DELETE FROM ticket_archives WHERE ticket_id = 'ticket'", ())
        .await
        .unwrap();
    let response = actor
        .handle_message(ReviewRequestPayload::DecideFindingAsUser {
            finding_id: finding.id,
            decision: DecisionKind::NoFix,
            reason: None,
        })
        .await
        .unwrap();
    assert!(
        matches!(response, ReviewResponse::FindingDecided { finding } if finding.decisions[0].actor == ReviewActor::User)
    );
    actor
        .handle_message(ReviewRequestPayload::FinalizeReviewAsUser { review_id: review.id })
        .await
        .unwrap();
    assert!(matches!(
        actor
            .handle_message(ReviewRequestPayload::DecideFindingAsUser {
                finding_id: finding.id,
                decision: DecisionKind::Reject,
                reason: None
            })
            .await,
        Err(ReviewError::ReviewNotPending)
    ));
    let mut rows = conn.query("SELECT (SELECT count(*) FROM gate_instances), (SELECT count(*) FROM gate_votes), (SELECT count(*) FROM gate_openings)", ()).await.unwrap();
    let row = rows.next().await.unwrap().unwrap();
    assert_eq!(
        (
            row.get::<i64>(0).unwrap(),
            row.get::<i64>(1).unwrap(),
            row.get::<i64>(2).unwrap()
        ),
        before
    );
}

mod forwarder_tests {
    use std::sync::Arc;

    use aves::auth::{AuthProjection, MachineIssuerId};
    use aves::flow::NodeExecutionId;
    use aves::runtime::ServiceReader;
    use corv::{
        DiscussError, DiscussIdentityService, DiscussSessionId, ResolveSessionIdentityInput,
        SessionIdentityResolvedOutput,
    };
    use tokio::sync::{mpsc, oneshot};
    use uuid::Uuid;

    use crate::reviews::forwarder::forward;
    use crate::reviews::messages::{ReviewRequest, ReviewRequestPayload};
    use crate::reviews::types::{DecisionKind, FindingId, ReviewActor, ReviewError, ReviewId};
    use crate::tasks::TaskId;
    use crate::ticket::{SessionStageResolution, TicketError, TicketId};
    use crate::utils::session_attribution::{StageResolver, UnresolvedSessionClass};

    const SESSION: &str = "00000000-0000-4000-8000-000000000001";

    struct Identity {
        flow_node: bool,
    }

    #[async_trait::async_trait]
    impl DiscussIdentityService for Identity {
        async fn resolve_session_identity(
            &self,
            input: ResolveSessionIdentityInput,
        ) -> Result<SessionIdentityResolvedOutput, DiscussError> {
            assert_eq!(input.subject, "verified-subject");
            Ok(SessionIdentityResolvedOutput {
                active_agent: None,
                discuss_session_id: SESSION.parse().unwrap(),
                agent_provider: "provider".into(),
                agent_name: "agent".into(),
                node_execution_id: self.flow_node.then(|| NodeExecutionId(Uuid::nil())),
            })
        }
    }

    #[derive(Clone)]
    struct Stages(SessionStageResolution);

    #[async_trait::async_trait]
    impl StageResolver for Stages {
        async fn resolve_stage(&self, session: DiscussSessionId) -> Result<SessionStageResolution, TicketError> {
            assert_eq!(session.to_string(), SESSION);
            Ok(self.0.clone())
        }
    }

    fn projection() -> AuthProjection {
        AuthProjection::new(
            MachineIssuerId::from(iroh::SecretKey::from_bytes(&[1; 32]).public()),
            "verified-subject".into(),
            Vec::new(),
        )
    }

    fn identity(flow_node: bool) -> ServiceReader<dyn DiscussIdentityService> {
        ServiceReader::from_published_test_service(Arc::new(Identity { flow_node }))
    }

    fn writes() -> Vec<ReviewRequestPayload> {
        let review_id = ReviewId(Uuid::nil());
        let finding_id = FindingId(Uuid::nil());
        vec![
            ReviewRequestPayload::CreateReview {
                ticket_id: TicketId("ticket".into()),
                request: "request".into(),
                schema_id: None,
                child_of: None,
                tasks: vec![],
                workbooks: vec![],
                parent_of: vec![],
            },
            ReviewRequestPayload::UpdateReview {
                review_id,
                request: None,
                tasks: None,
                workbooks: None,
                parent_of: None,
            },
            ReviewRequestPayload::AddFindings {
                review_id,
                findings: vec![],
            },
            ReviewRequestPayload::DecideFinding {
                finding_id,
                decision: DecisionKind::Reject,
                reason: None,
            },
            ReviewRequestPayload::ReviseFinding {
                finding_id,
                responds_to: 1,
                title: None,
                expected: None,
                actual: None,
                impact: None,
                risk: None,
                evidence: None,
                fields: None,
                tasks: None,
            },
            ReviewRequestPayload::LinkRemediationTask {
                finding_id,
                task_id: TaskId(Uuid::nil()),
            },
            ReviewRequestPayload::FinalizeReview { review_id },
        ]
    }

    #[tokio::test]
    async fn routes_only_agent_writes_with_verified_attribution() {
        let (incoming, incoming_rx) = mpsc::channel(16);
        let (forwarded, mut forwarded_rx) = mpsc::channel(16);
        let (actor, mut actor_rx) = mpsc::channel(16);
        let runner = tokio::spawn(forward(
            incoming_rx,
            forwarded,
            actor,
            identity(false),
            Stages(SessionStageResolution::Resolved {
                ticket_id: TicketId("resolved".into()),
                stage_number: 7,
            }),
        ));
        for payload in writes() {
            let expected = std::mem::discriminant(&payload);
            let (reply_to, _reply) = oneshot::channel();
            assert!(
                incoming
                    .send((ReviewRequest { payload, reply_to }, projection()))
                    .await
                    .is_ok()
            );
            let request = actor_rx.recv().await.unwrap();
            let ReviewRequestPayload::AttributedWrite { payload, binding } = request.payload else {
                panic!("write was not attributed")
            };
            assert_eq!(std::mem::discriminant(payload.as_ref()), expected);
            assert_eq!(binding.ticket_id, TicketId("resolved".into()));
            assert_eq!(binding.stage_number, 7);
            assert_eq!(
                binding.actor,
                ReviewActor::Agent {
                    provider: "provider".into(),
                    name: "agent".into(),
                    session_id: SESSION.into()
                }
            );
        }
        let review_id = ReviewId(Uuid::nil());
        let finding_id = FindingId(Uuid::nil());
        for payload in [
            ReviewRequestPayload::ListReviews {
                ticket_id: TicketId("ticket".into()),
            },
            ReviewRequestPayload::ReadReview { review_id },
            ReviewRequestPayload::DecideFindingAsUser {
                finding_id,
                decision: DecisionKind::Reject,
                reason: None,
            },
            ReviewRequestPayload::FinalizeReviewAsUser { review_id },
        ] {
            let expected = std::mem::discriminant(&payload);
            let (reply_to, _reply) = oneshot::channel();
            assert!(
                incoming
                    .send((ReviewRequest { payload, reply_to }, projection()))
                    .await
                    .is_ok()
            );
            let (request, _) = forwarded_rx.recv().await.unwrap();
            assert_eq!(std::mem::discriminant(&request.payload), expected);
        }
        assert!(actor_rx.try_recv().is_err());
        assert!(forwarded_rx.try_recv().is_err());
        drop(incoming);
        runner.await.unwrap();
    }

    #[tokio::test]
    async fn rejects_flow_agents_and_unassociated_sessions() {
        for (flow_node, resolution, expected) in [
            (
                true,
                SessionStageResolution::Resolved {
                    ticket_id: TicketId("ticket".into()),
                    stage_number: 1,
                },
                UnresolvedSessionClass::ReviewerFlowAgent,
            ),
            (
                false,
                SessionStageResolution::Absent {
                    class: UnresolvedSessionClass::WorkshopResearcher,
                },
                UnresolvedSessionClass::WorkshopResearcher,
            ),
        ] {
            let (incoming, incoming_rx) = mpsc::channel(1);
            let (forwarded, mut forwarded_rx) = mpsc::channel(1);
            let (actor, mut actor_rx) = mpsc::channel(1);
            let runner = tokio::spawn(forward(
                incoming_rx,
                forwarded,
                actor,
                identity(flow_node),
                Stages(resolution),
            ));
            let (reply_to, reply) = oneshot::channel();
            assert!(
                incoming
                    .send((
                        ReviewRequest {
                            payload: writes().remove(0),
                            reply_to
                        },
                        projection()
                    ))
                    .await
                    .is_ok()
            );
            assert!(matches!(reply.await.unwrap(), Err(ReviewError::SessionUnresolved(class)) if class == expected));
            assert!(actor_rx.try_recv().is_err());
            assert!(forwarded_rx.try_recv().is_err());
            drop(incoming);
            runner.await.unwrap();
        }
    }
}
