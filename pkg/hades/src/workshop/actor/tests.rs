use std::path::Path;

use aves::bus::BusRpcContext;
use aves::runtime::ServiceReader;
use aves::utils::database::connect_database;
use tempfile::tempdir;
use tokio::sync::mpsc;

use super::Actor;
use crate::app::ProfileRoots;
use crate::tasks::StageTaskSetup;
use crate::user::WorkshopRoom;
use crate::utils::{database::open_local_db, migrations::apply_all_migrations};
use crate::workshop::messages::{WorkshopRequestPayload, WorkshopResponse};
use crate::workshop::types::{RoomPayload, WorkshopError};

#[tokio::test]
async fn direct_briefs_stay_ordered_while_target_is_closed_and_refuse_overflow() {
    use crate::user::Researcher;
    use crate::workshop::WorkshopColleague;
    use crate::workshop::direct_briefs::{MAX_TEXT_BYTES, key, marker, pending, store};

    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let sender = WorkshopColleague::AppSonya;
    let target = WorkshopColleague::Researcher(Researcher::Phases);
    let first = store(dir.path(), sender, target, "first".into())
        .await
        .unwrap();
    let second = store(dir.path(), sender, target, "second".into())
        .await
        .unwrap();
    let rows = pending(dir.path(), key(target)).await.unwrap();
    assert_eq!(rows.iter().map(|row| row.0).collect::<Vec<_>>(), vec![first, second]);
    assert!(rows[0].1.contains(&marker(first)));
    assert!(rows[0].1.contains("first"));
    assert!(matches!(
        store(dir.path(), sender, target, "x".repeat(MAX_TEXT_BYTES + 1)).await,
        Err(WorkshopError::DirectBriefTooLong)
    ));
    assert!(matches!(
        store(dir.path(), sender, sender, "self".into()).await,
        Err(WorkshopError::DirectBriefSelf)
    ));
    for _ in 2..100 {
        store(dir.path(), sender, target, "more".into())
            .await
            .unwrap();
    }
    assert!(matches!(
        store(dir.path(), sender, target, "overflow".into()).await,
        Err(WorkshopError::DirectBriefCapacity)
    ));
    let rows = pending(dir.path(), key(target)).await.unwrap();
    assert_eq!(rows.len(), 100);
    assert_eq!(rows[0].0, first);
    assert_eq!(rows[1].0, second);
}

#[tokio::test]
async fn waking_an_unreserved_colleague_never_opens_a_session_or_discards_the_brief() {
    use crate::user::Researcher;
    use crate::utils::session_enqueue::SessionEnqueueHandle;
    use crate::workshop::WorkshopColleague;
    use crate::workshop::direct_briefs::{deliver, key, pending, session, store};
    use std::collections::HashSet;

    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let target = WorkshopColleague::Researcher(Researcher::Context);
    let id = store(dir.path(), WorkshopColleague::AppSonya, target, "hello".into())
        .await
        .unwrap();
    deliver(
        dir.path(),
        &BusRpcContext::unavailable(),
        &SessionEnqueueHandle::default(),
        &mut HashSet::new(),
        None,
    )
    .await
    .unwrap();
    assert!(session(dir.path(), key(target)).await.unwrap().is_none());
    assert_eq!(pending(dir.path(), key(target)).await.unwrap()[0].0, id);
}

#[tokio::test]
async fn direct_brief_mailbox_coalesces_wakes_without_waiting_for_delivery() {
    use crate::user::Researcher;
    use crate::workshop::WorkshopColleague;

    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let (wake, mut wakes) = mpsc::channel(1);
    let actor = actor(dir.path()).with_direct_wake(wake);
    let response = actor
        .handle_message(WorkshopRequestPayload::StoreDirectBrief {
            sender: WorkshopColleague::AppSonya,
            target: WorkshopColleague::Researcher(Researcher::Phases),
            text: "hello".into(),
        })
        .await
        .unwrap();
    assert!(matches!(response, WorkshopResponse::DirectBriefStored { .. }));
    let response = actor
        .handle_message(WorkshopRequestPayload::WakeDirectBriefs { session_id: None })
        .await
        .unwrap();
    assert!(matches!(response, WorkshopResponse::DirectBriefsWoken));
    assert_eq!(wakes.try_recv(), Ok(()));
    assert!(wakes.try_recv().is_err());
}

mod direct_brief_delivery_tests {
    use std::collections::HashSet;
    use std::path::Path;
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    };

    use aves::utils::database::connect_database;
    use corv::DiscussSessionId;
    use tempfile::tempdir;
    use uuid::Uuid;

    use crate::user::Researcher;
    use crate::utils::database::open_local_db;
    use crate::utils::migrations::apply_all_migrations;
    use crate::utils::session_enqueue::{EnqueueOutcome, SessionEligibility, SessionEnqueue, SessionEnqueueHandle};
    use crate::workshop::direct_briefs::{BriefReader, deliver_with, key, marker, pending, store};
    use crate::workshop::{WorkshopColleague, WorkshopError};

    #[derive(Default)]
    struct Conversation {
        queued: Mutex<Vec<String>>,
        readable: AtomicBool,
        publish_on_enqueue: AtomicBool,
    }

    #[async_trait::async_trait]
    impl SessionEnqueue for Conversation {
        fn eligibility(&self, _: DiscussSessionId) -> SessionEligibility {
            SessionEligibility {
                ready: true,
                admitted: true,
                busy: false,
            }
        }
        async fn enqueue(&self, _: DiscussSessionId, text: String) -> EnqueueOutcome {
            self.queued.lock().unwrap().push(text);
            if self.publish_on_enqueue.load(Ordering::SeqCst) {
                self.readable.store(true, Ordering::SeqCst);
            }
            EnqueueOutcome::Queued
        }
    }

    #[async_trait::async_trait]
    impl BriefReader for Conversation {
        async fn readable(&self, _: DiscussSessionId, id: Uuid) -> bool {
            self.readable.load(Ordering::SeqCst)
                && self
                    .queued
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|text| text.lines().any(|line| line == marker(id)))
        }
    }

    async fn setup(root: &Path) -> (DiscussSessionId, Arc<Conversation>, SessionEnqueueHandle) {
        apply_all_migrations(root).await.unwrap();
        let session = DiscussSessionId::new();
        let db = open_local_db(root).await.unwrap();
        connect_database(&db).await.unwrap().execute(
            "INSERT INTO sonya_scope_sessions (scope_kind, provider, session_id, created_at, updated_at) VALUES ('application', 'test', ?1, 0, 0)",
            (session.to_string(),),
        ).await.unwrap();
        let conversation = Arc::new(Conversation::default());
        let handle = SessionEnqueueHandle::default();
        handle.bind(conversation.clone());
        (session, conversation, handle)
    }

    async fn add(root: &Path, text: &str) -> Uuid {
        store(
            root,
            WorkshopColleague::Researcher(Researcher::Phases),
            WorkshopColleague::AppSonya,
            text.into(),
        )
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn queued_brief_is_not_delivered_until_a_later_read_sees_it() {
        let dir = tempdir().unwrap();
        let (session, conversation, handle) = setup(dir.path()).await;
        let id = add(dir.path(), "hello").await;
        let mut inflight = HashSet::new();
        deliver_with(dir.path(), conversation.as_ref(), &handle, &mut inflight, Some(session))
            .await
            .unwrap();
        assert_eq!(
            pending(dir.path(), key(WorkshopColleague::AppSonya))
                .await
                .unwrap()[0]
                .0,
            id
        );
        assert_eq!(conversation.queued.lock().unwrap().len(), 1);
        deliver_with(dir.path(), conversation.as_ref(), &handle, &mut inflight, Some(session))
            .await
            .unwrap();
        assert_eq!(conversation.queued.lock().unwrap().len(), 1);
        conversation.readable.store(true, Ordering::SeqCst);
        deliver_with(dir.path(), conversation.as_ref(), &handle, &mut inflight, Some(session))
            .await
            .unwrap();
        assert!(
            pending(dir.path(), key(WorkshopColleague::AppSonya))
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn wake_enqueues_all_closed_room_briefs_in_insertion_order() {
        let dir = tempdir().unwrap();
        let (session, conversation, handle) = setup(dir.path()).await;
        let first = add(dir.path(), "first").await;
        let second = add(dir.path(), "second").await;
        let mut inflight = HashSet::new();
        deliver_with(dir.path(), conversation.as_ref(), &handle, &mut inflight, Some(session))
            .await
            .unwrap();
        let queued = conversation.queued.lock().unwrap();
        assert_eq!(queued.len(), 2);
        assert!(queued[0].contains(&marker(first)));
        assert!(queued[1].contains(&marker(second)));
        drop(queued);
        assert_eq!(
            pending(dir.path(), key(WorkshopColleague::AppSonya))
                .await
                .unwrap()
                .len(),
            2
        );
        conversation.readable.store(true, Ordering::SeqCst);
        deliver_with(dir.path(), conversation.as_ref(), &handle, &mut inflight, Some(session))
            .await
            .unwrap();
        assert!(
            pending(dir.path(), key(WorkshopColleague::AppSonya))
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn restart_reenqueues_a_brief_not_yet_readable() {
        let dir = tempdir().unwrap();
        let (session, conversation, handle) = setup(dir.path()).await;
        let id = add(dir.path(), "retry").await;
        deliver_with(
            dir.path(),
            conversation.as_ref(),
            &handle,
            &mut HashSet::new(),
            Some(session),
        )
        .await
        .unwrap();
        deliver_with(
            dir.path(),
            conversation.as_ref(),
            &handle,
            &mut HashSet::new(),
            Some(session),
        )
        .await
        .unwrap();
        let queued = conversation.queued.lock().unwrap();
        assert_eq!(queued.len(), 2);
        assert!(queued.iter().all(|text| text.contains(&marker(id))));
        drop(queued);
        assert_eq!(
            pending(dir.path(), key(WorkshopColleague::AppSonya))
                .await
                .unwrap()
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn capacity_refusal_preserves_every_accepted_brief() {
        let dir = tempdir().unwrap();
        let _ = setup(dir.path()).await;
        let mut ids = Vec::new();
        for _ in 0..100 {
            ids.push(add(dir.path(), "kept").await);
        }
        let refused = store(
            dir.path(),
            WorkshopColleague::Researcher(Researcher::Phases),
            WorkshopColleague::AppSonya,
            "refused".into(),
        )
        .await;
        assert!(matches!(refused, Err(WorkshopError::DirectBriefCapacity)));
        let actual: Vec<_> = pending(dir.path(), key(WorkshopColleague::AppSonya))
            .await
            .unwrap()
            .into_iter()
            .map(|row| row.0)
            .collect();
        assert_eq!(actual, ids);
    }
}

// --- project patch (subtask 13) ---
#[tokio::test]
async fn proposed_patch_is_listed_and_dismissal_blocks_approval() {
    use crate::workshop::types::{Attribution, ProjectPatch, ProjectPatchStatus};
    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let actor = actor(dir.path());
    let patch = ProjectPatch::Placement {
        project_id: "project".into(),
        target: crate::workshop::types::PlacementTarget::Stage {
            ticket_id: "t".into(),
            stage: 1,
        },
        expected_machine: None,
        machine: None,
    };
    let id = actor
        .propose_project_patch(
            WorkshopRoom::Terrain,
            patch,
            "why".into(),
            Attribution {
                session_id: Some("session".into()),
                provider: None,
                agent: None,
            },
        )
        .await
        .unwrap();
    let rows = actor
        .list_project_patches(Some("project"), Some(ProjectPatchStatus::Proposed))
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, id);
    assert_eq!(rows[0].rationale, "why");
    actor.dismiss_project_patch(id).await.unwrap();
    assert!(matches!(
        actor.approve_project_patch(id).await,
        Err(WorkshopError::InvalidTransition)
    ));
}

// --- bill evidence (subtask 14) ---
#[tokio::test]
async fn bill_evidence_migration_preserves_submission_and_verdict() {
    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let connection = connect_database(&open_local_db(dir.path()).await.unwrap())
        .await
        .unwrap();
    connection.execute(
        "INSERT INTO workshop_bill_evidence (id, room, reason, evidence_json, attribution_json, verdict, failure, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        ("id", "context", "reason", "{}", "{}", "rejected", "evidence_unavailable", 1_i64),
    ).await.unwrap();
    let mut rows = connection.query(
        "SELECT room, reason, evidence_json, attribution_json, verdict, failure, created_at FROM workshop_bill_evidence WHERE id = ?1",
        ("id",),
    ).await.unwrap();
    let row = rows.next().await.unwrap().unwrap();
    assert_eq!(row.get::<String>(0).unwrap(), "context");
    assert_eq!(row.get::<String>(1).unwrap(), "reason");
    assert_eq!(row.get::<String>(2).unwrap(), "{}");
    assert_eq!(row.get::<String>(3).unwrap(), "{}");
    assert_eq!(row.get::<String>(4).unwrap(), "rejected");
    assert_eq!(row.get::<String>(5).unwrap(), "evidence_unavailable");
    assert_eq!(row.get::<i64>(6).unwrap(), 1);
}

// --- bill evidence (subtask 14) ---
mod bill_evidence_tests {
    use crate::gate::GatePolicySelection;
    use crate::project::workspace::WorkspaceOwnerKind;
    use crate::tasks::StageTaskSetup;
    use crate::ticket::{ChildSource, SequenceDefinition, StageDefinition, TicketDetail, TicketId, WorkshopProvenance};
    use crate::user::WorkshopRoom;
    use crate::utils::{database::open_local_db, migrations::apply_all_migrations};
    use crate::workshop::bill_evidence::{BillAwards, RoomBillEvidence, award_if_needed};
    use crate::workshop::bill_verify::{BillVerifier, EvidenceReads, RoomEvidenceVerifier, VerificationContext};
    use crate::workshop::types::{RoomPayload, StagePayload, StageStep, WorkshopError};
    use async_trait::async_trait;
    use aves::flow::{
        FlowDefinition, FlowExecutionId, FlowExecutionSnapshot, FlowExecutionStatus, FlowId, FlowInvocationKind,
        FlowTimestamp,
    };
    use aves::utils::database::connect_database;
    use serde_json::json;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use uuid::Uuid;

    struct Fake {
        detail: TicketDetail,
        execution: FlowExecutionSnapshot,
        owner: WorkspaceOwnerKind,
        unlocked: AtomicBool,
        awards: AtomicUsize,
        machine: String,
    }
    #[async_trait]
    impl EvidenceReads for Fake {
        async fn ticket(&self, _: TicketId) -> Result<TicketDetail, WorkshopError> {
            Ok(self.detail.clone())
        }
        async fn execution(&self, _: FlowExecutionId) -> Result<FlowExecutionSnapshot, WorkshopError> {
            Ok(self.execution.clone())
        }
        async fn own_execution(&self, _: &str, _: FlowExecutionId) -> Result<bool, WorkshopError> {
            Ok(true)
        }
        async fn owner(&self, _: FlowId) -> Result<Option<WorkspaceOwnerKind>, WorkshopError> {
            Ok(Some(self.owner))
        }
        async fn terrain_execution(
            &self,
            _: &str,
            _: &TicketId,
            _: u32,
            _: FlowId,
            _: FlowExecutionId,
            machine: &str,
        ) -> Result<bool, WorkshopError> {
            Ok(self.machine == machine)
        }
    }
    #[async_trait]
    impl BillAwards for Fake {
        async fn unlocked(&self, _: WorkshopRoom) -> Result<bool, WorkshopError> {
            Ok(self.unlocked.load(Ordering::SeqCst))
        }
        async fn award(&self, _: WorkshopRoom, _: &str) -> Result<(), WorkshopError> {
            self.awards.fetch_add(1, Ordering::SeqCst);
            self.unlocked.store(true, Ordering::SeqCst);
            Ok(())
        }
    }
    fn definition() -> FlowDefinition {
        FlowDefinition {
            flow_id: FlowId(Uuid::from_u128(1)), name: "fixture".into(), revision: 1,
            graph: serde_json::from_value(json!({"version":1,"root":{"type":"Leaf","node":{"node_kind":"EchoNode","id":Uuid::from_u128(2),"label":"echo","constraints":{"runtime":{},"capabilities":[]},"data_space":{"code_paths":[],"state_paths":[]},"configuration":{},"inputs":[],"outputs":[]}}})).unwrap(),
            blackboard_defaults: json!({}), editor_metadata: json!({}), automatic_enabled: true, workspace_mappings: Vec::new(),
        }
    }
    async fn fixture() -> (tempfile::TempDir, Fake) {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let flow = definition();
        let item = Uuid::from_u128(3);
        let execution_id = FlowExecutionId(Uuid::from_u128(4));
        let stage = StageDefinition {
            merge_back: None,
            commit_preparation: None,
            name: None,
            child: ChildSource::Pinned {
                definition: flow.clone(),
                provenance: Some(WorkshopProvenance {
                    adoption_id: Uuid::from_u128(5),
                    work_item_id: item,
                    revision: 1,
                }),
            },
            gate: GatePolicySelection::UserOpen,
            task: StageTaskSetup::Unconfigured,
            workbook: None,
            global_workbooks: Vec::new(),
            review_schema_id: None,
            workspace: Default::default(),
        };
        let sequence = SequenceDefinition::Stage { stage: Box::new(stage) };
        let detail = serde_json::from_value(json!({
            "view": { "ticket": {"id":"ticket", "projectId":"project", "title":"ticket", "state":"active", "currentStage":0,
                "entries":[{"stageNumber":0,"definition":sequence,"status":"running","childFlowId":flow.flow_id,"executionId":execution_id,"sessionId":null}]},
                "projectName":"Project", "gates":[], "currentFact":{"kind":"closed","text":"closed"},
                "record":{"level":"full","reason":null,"shape":null,"files":[],"commits":[],"scripts":null}},
            "stages":null,"commits":[],"current_fields":null,"current_scripts":null
        })).unwrap();
        let execution = FlowExecutionSnapshot {
            execution_id,
            flow_id: flow.flow_id,
            revision: 1,
            invocation_kind: FlowInvocationKind::Schedule,
            status: FlowExecutionStatus::Succeeded,
            started_at: serde_json::from_str::<FlowTimestamp>("\"2026-11-09T12:00:00Z\"").unwrap(),
            completed_at: None,
            error: None,
        };
        let connection = connect_database(&open_local_db(dir.path()).await.unwrap())
            .await
            .unwrap();
        connection
            .execute(
                "INSERT INTO workshop_work_items (id, room, current_revision, created_at) VALUES (?1, 'stages', 1, 1)",
                (item.to_string(),),
            )
            .await
            .unwrap();
        let payload = RoomPayload::Stages(StagePayload {
            payload_version: 1,
            name: "stage".into(),
            stages: vec![StageStep {
                name: None,
                child: flow.clone(),
                gate: GatePolicySelection::UserOpen,
                task: StageTaskSetup::Unconfigured,
                workbook: None,
                global_workbooks: Vec::new(),
                review_schema_id: None,
                workspace: Default::default(),
                merge_back: None,
                commit_preparation: None,
            }],
            publication: None,
        });
        connection.execute("INSERT INTO workshop_work_revisions (id, work_item_id, revision, payload_json, payload_version, created_at) VALUES ('revision', ?1, 1, ?2, 1, 1)", (item.to_string(), serde_json::to_string(&payload).unwrap())).await.unwrap();
        connection.execute("INSERT INTO workshop_work_items (id, room, current_revision, created_at) VALUES ('task-item', 'tasks', 1, 1)", ()).await.unwrap();
        connection.execute("INSERT INTO workshop_work_revisions (id, work_item_id, revision, payload_json, payload_version, created_at) VALUES ('task-revision', 'task-item', 1, '{}', 1, 1)", ()).await.unwrap();
        let target = json!({"task_flow_id":flow.flow_id,"flow_revision":1}).to_string();
        connection.execute("INSERT INTO workshop_launch_uses (id, adoption_id, work_item_id, revision, project_id, target_json, launch_type, owner_evidence_json, recorded_at) VALUES ('anchor','adoption','task-item',1,'project',?1,'task_firing','{}',1)", (target,)).await.unwrap();
        (
            dir,
            Fake {
                detail,
                execution,
                owner: WorkspaceOwnerKind::TicketStage,
                unlocked: AtomicBool::new(false),
                awards: AtomicUsize::new(0),
                machine: String::new(),
            },
        )
    }
    async fn verify(fake: &Fake, path: &std::path::Path, evidence: &RoomBillEvidence) -> Result<(), WorkshopError> {
        BillVerifier
            .verify(
                &VerificationContext {
                    config_dir: path,
                    reads: fake,
                },
                evidence,
            )
            .await
    }
    fn stage() -> RoomBillEvidence {
        RoomBillEvidence::Stages {
            project_id: "project".into(),
            ticket_id: TicketId("ticket".into()),
            stage: 0,
        }
    }
    fn task() -> RoomBillEvidence {
        RoomBillEvidence::Tasks {
            project_id: "project".into(),
            task_flow_id: FlowId(Uuid::from_u128(1)),
            execution_id: FlowExecutionId(Uuid::from_u128(4)),
        }
    }

    async fn seed_revision(path: &std::path::Path, room: &str, item: &str, payload: serde_json::Value) {
        let connection = connect_database(&open_local_db(path).await.unwrap())
            .await
            .unwrap();
        connection
            .execute(
                "INSERT INTO workshop_work_items (id, room, current_revision, created_at) VALUES (?1, ?2, 1, 1)",
                (item, room),
            )
            .await
            .unwrap();
        connection.execute("INSERT INTO workshop_work_revisions (id, work_item_id, revision, payload_json, payload_version, created_at) VALUES (?1, ?2, 1, ?3, 1, 1)", ([item, "-revision"].concat(), item, payload.to_string())).await.unwrap();
    }

    #[tokio::test]
    async fn terrain_requires_matching_executor() {
        let (dir, mut fake) = fixture().await;
        let machine = aves::auth::MachineIssuerId::from(iroh::SecretKey::from_bytes(&[2; 32]).public()).to_string();
        seed_revision(
            dir.path(),
            "terrain",
            "terrain-item",
            json!({"room":"terrain","payloadVersion":1,"machine":machine,"scope":"stages"}),
        )
        .await;
        let connection = connect_database(&open_local_db(dir.path()).await.unwrap())
            .await
            .unwrap();
        let target = json!({"ticket_id":"ticket","stage":0,"machine":machine}).to_string();
        connection.execute("INSERT INTO workshop_launch_uses (id, adoption_id, work_item_id, revision, project_id, target_json, launch_type, owner_evidence_json, recorded_at) VALUES ('terrain-use','adoption','terrain-item',1,'project',?1,'stage_launch',?2,1)", (target, r#"{"kind":"placement"}"#)).await.unwrap();
        let evidence = RoomBillEvidence::Terrain {
            project_id: "project".into(),
            ticket_id: TicketId("ticket".into()),
            stage: 0,
        };
        fake.machine = machine;
        verify(&fake, dir.path(), &evidence).await.unwrap();
        fake.machine = "wrong".into();
        assert!(verify(&fake, dir.path(), &evidence).await.is_err());
    }

    #[tokio::test]
    async fn stages_success_awards_once() {
        let (dir, fake) = fixture().await;
        verify(&fake, dir.path(), &stage()).await.unwrap();
        award_if_needed(&fake, WorkshopRoom::Stages, "done")
            .await
            .unwrap();
        award_if_needed(&fake, WorkshopRoom::Stages, "done")
            .await
            .unwrap();
        assert_eq!(fake.awards.load(Ordering::SeqCst), 1);
    }
    #[tokio::test]
    async fn tasks_success_awards_once() {
        let (dir, fake) = fixture().await;
        verify(&fake, dir.path(), &task()).await.unwrap();
        award_if_needed(&fake, WorkshopRoom::Tasks, "done")
            .await
            .unwrap();
        assert_eq!(fake.awards.load(Ordering::SeqCst), 1);
    }
    #[tokio::test]
    async fn already_unlocked_does_not_award() {
        let (_, fake) = fixture().await;
        fake.unlocked.store(true, Ordering::SeqCst);
        award_if_needed(&fake, WorkshopRoom::Tasks, "done")
            .await
            .unwrap();
        assert_eq!(fake.awards.load(Ordering::SeqCst), 0);
    }
    #[tokio::test]
    async fn trial_owned_stage_is_rejected() {
        let (dir, mut fake) = fixture().await;
        fake.owner = WorkspaceOwnerKind::WorkshopTrial;
        assert!(matches!(
            verify(&fake, dir.path(), &stage()).await,
            Err(WorkshopError::EvidenceUnavailable)
        ));
    }
    #[tokio::test]
    async fn manual_task_is_rejected() {
        let (dir, mut fake) = fixture().await;
        fake.execution.invocation_kind = FlowInvocationKind::Manual;
        assert!(matches!(
            verify(&fake, dir.path(), &task()).await,
            Err(WorkshopError::EvidenceUnavailable)
        ));
    }
    #[tokio::test]
    async fn mismatched_stage_definition_is_rejected() {
        let (dir, mut fake) = fixture().await;
        if let SequenceDefinition::Stage { stage } = &mut fake.detail.view.ticket.entries[0].definition {
            if let ChildSource::Pinned { definition, .. } = &mut stage.child {
                definition.name = "other".into();
            }
        }
        assert!(matches!(
            verify(&fake, dir.path(), &stage()).await,
            Err(WorkshopError::EvidenceUnavailable)
        ));
    }
    #[tokio::test]
    async fn unattributed_submission_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let actor = super::actor(dir.path());
        let request = super::WorkshopRequestPayload::SubmitRoomBillEvidence {
            room: WorkshopRoom::Stages,
            reason: "done".into(),
            evidence: stage(),
        };
        assert!(matches!(
            actor.handle_message(request).await,
            Err(WorkshopError::SubmitterMismatch)
        ));
        let award = super::WorkshopRequestPayload::AwardResearcherRoomBill {
            room: WorkshopRoom::Stages,
            reason: "done".into(),
        };
        assert!(matches!(
            actor.handle_message(award).await,
            Err(WorkshopError::SubmitterMismatch)
        ));
    }
}

// --- tasks apply (subtask 09) ---
#[tokio::test]
async fn journaled_links_keep_their_pending_revision() {
    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let connection = connect_database(&open_local_db(dir.path()).await.unwrap())
        .await
        .unwrap();
    connection.execute("INSERT INTO workshop_links (id, work_item_id, project_id, mode, pending_revision, journal_step, created_at, updated_at) VALUES ('link', 'item', 'p', 'linked', 2, 'anchor_written', 1, 1)", ()).await.unwrap();
    connection
        .execute(
            include_str!("../queries/links_mark_pending.sql"),
            ("item", 3_i64, 2_i64),
        )
        .await
        .unwrap();
    let mut rows = connection
        .query("SELECT pending_revision FROM workshop_links WHERE id = 'link'", ())
        .await
        .unwrap();
    assert_eq!(rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(), 2);
}

// --- tasks apply (subtask 09) ---
mod task_apply_tests {
    use crate::utils::{database::open_local_db, migrations::apply_all_migrations};
    use crate::workshop::{
        apply::{AppliedTarget, ApplyFailure},
        apply_tasks::{TaskError, TaskRuntime, TaskTarget, apply_with},
        types::{LinkMode, LinkRow, RoomPayload, TaskPayload, WorkRevision},
    };
    use async_trait::async_trait;
    use aves::flow::{FlowDefinition, FlowId};
    use aves::utils::database::connect_database;
    use serde_json::json;
    use std::{path::PathBuf, sync::Mutex};
    use tempfile::TempDir;
    use uuid::Uuid;

    struct Fake {
        path: PathBuf,
        result: Mutex<Option<TaskError>>,
        restore_fails: bool,
        restored: Mutex<Vec<String>>,
        flow: FlowId,
        trigger: Uuid,
        observed: Mutex<bool>,
    }

    #[async_trait]
    impl TaskRuntime for Fake {
        async fn attach(&self, _: &str, _: &TaskPayload) -> Result<(FlowId, Uuid), TaskError> {
            Ok((self.flow, self.trigger))
        }
        async fn apply(&self, _: &str, _: &TaskTarget, _: &TaskPayload) -> Result<(), TaskError> {
            let db = open_local_db(&self.path).await.unwrap();
            let connection = connect_database(&db).await.unwrap();
            let mut rows = connection
                .query(
                    "SELECT COUNT(*) FROM workshop_launch_uses WHERE anchor_key = 'link:2'",
                    (),
                )
                .await
                .unwrap();
            *self.observed.lock().unwrap() = rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap() == 1;
            match self.result.lock().unwrap().take() {
                Some(error) => Err(error),
                None => Ok(()),
            }
        }
        async fn restore(&self, _: &str, _: &TaskTarget, schedule: &str) -> Result<(), TaskError> {
            self.restored.lock().unwrap().push(schedule.to_owned());
            if self.restore_fails {
                Err(TaskError::Unavailable)
            } else {
                Ok(())
            }
        }
    }

    async fn fixture() -> (TempDir, Fake, LinkRow, WorkRevision) {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let connection = connect_database(&open_local_db(dir.path()).await.unwrap())
            .await
            .unwrap();
        let flow = FlowId(Uuid::new_v4());
        let trigger = Uuid::new_v4();
        let definition = FlowDefinition {
            flow_id: flow, name: "task".into(), revision: 1,
            graph: serde_json::from_value(json!({"version":1,"root":{"type":"Leaf","node":{"node_kind":"EchoNode","id":Uuid::from_u128(2),"label":"echo","constraints":{"runtime":{},"capabilities":[]},"data_space":{"code_paths":[],"state_paths":[]},"configuration":{},"inputs":[],"outputs":[]}}})).unwrap(),
            blackboard_defaults: json!({}), editor_metadata: json!({}), automatic_enabled: false, workspace_mappings: Vec::new(),
        };
        let payload = |schedule: &str| {
            RoomPayload::Tasks(TaskPayload {
                payload_version: 1,
                name: "task".into(),
                schedule: schedule.into(),
                definition: definition.clone(),
            })
        };
        connection.execute("INSERT INTO workshop_work_items (id, room, current_revision, created_at) VALUES ('item', 'tasks', 2, 1)", ()).await.unwrap();
        connection.execute("INSERT INTO workshop_work_revisions (id, work_item_id, revision, payload_json, payload_version, created_at) VALUES ('rev1', 'item', 1, ?1, 1, 1)", (serde_json::to_string(&payload("old schedule")).unwrap(),)).await.unwrap();
        connection.execute("INSERT INTO workshop_links (id, work_item_id, project_id, mode, pending_revision, created_at, updated_at) VALUES ('link', 'item', 'p', 'linked', 2, 1, 1)", ()).await.unwrap();
        let link = LinkRow {
            id: "link".into(),
            work_item_id: "item".into(),
            project_id: "p".into(),
            mode: LinkMode::Linked,
            detached: false,
            last_applied_revision: None,
            current_revision: 2,
            pending_revision: Some(2),
            pending_reason: None,
            pending_reason_code: None,
            journal_step: None,
            journal: None,
            target: None,
            created_at: 1,
            updated_at: 1,
        };
        let revision = WorkRevision {
            id: "rev2".into(),
            work_item_id: "item".into(),
            revision: 2,
            payload: payload("new schedule"),
            payload_version: 1,
            trial_id: None,
            created_at: 1,
        };
        let fake = Fake {
            path: dir.path().to_owned(),
            result: Mutex::new(None),
            restore_fails: false,
            restored: Mutex::new(Vec::new()),
            flow,
            trigger,
            observed: Mutex::new(false),
        };
        (dir, fake, link, revision)
    }

    #[tokio::test]
    async fn initial_and_resumed_revision_write_idempotent_anchors() {
        let (dir, fake, mut link, revision) = fixture().await;
        let target = apply_with(&fake, dir.path(), &link, &revision)
            .await
            .unwrap();
        assert!(matches!(&target, AppliedTarget::Tasks(task) if task.flow_revision == 1));
        link.target = Some(target);
        link.last_applied_revision = Some(1);
        let target = apply_with(&fake, dir.path(), &link, &revision)
            .await
            .unwrap();
        assert!(matches!(&target, AppliedTarget::Tasks(task) if task.flow_revision == 2));
        assert!(*fake.observed.lock().unwrap());
        link.journal_step = Some("anchor_written".into());
        assert!(matches!(
            apply_with(&fake, dir.path(), &link, &revision)
                .await
                .unwrap(), AppliedTarget::Tasks(task) if task.flow_revision == 2
        ));
        let connection = connect_database(&open_local_db(dir.path()).await.unwrap())
            .await
            .unwrap();
        let mut rows = connection
            .query("SELECT COUNT(*) FROM workshop_launch_uses", ())
            .await
            .unwrap();
        assert_eq!(rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(), 2);
    }

    #[tokio::test]
    async fn resumed_stale_revision_restores_without_marking_applied() {
        let (dir, fake, mut link, revision) = fixture().await;
        link.target = Some(
            apply_with(&fake, dir.path(), &link, &revision)
                .await
                .unwrap(),
        );
        link.last_applied_revision = Some(1);
        let connection = connect_database(&open_local_db(dir.path()).await.unwrap())
            .await
            .unwrap();
        connection
            .execute(
                "UPDATE workshop_links SET last_applied_revision = 1 WHERE id = 'link'",
                (),
            )
            .await
            .unwrap();
        assert!(matches!(
            apply_with(&fake, dir.path(), &link, &revision)
                .await
                .unwrap(), AppliedTarget::Tasks(task) if task.flow_revision == 2
        ));
        link.journal_step = Some("anchor_written".into());
        *fake.result.lock().unwrap() = Some(TaskError::Stale);
        assert!(matches!(
            apply_with(&fake, dir.path(), &link, &revision).await,
            Err(ApplyFailure::TaskRevisionNotApplied)
        ));
        assert!(*fake.observed.lock().unwrap());
        assert_eq!(*fake.restored.lock().unwrap(), ["old schedule"]);
        let mut rows = connection
            .query("SELECT last_applied_revision FROM workshop_links WHERE id = 'link'", ())
            .await
            .unwrap();
        assert_eq!(rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(), 1);
    }

    #[tokio::test]
    async fn failure_restores_old_schedule_but_owner_errors_do_not() {
        let (dir, mut fake, mut link, revision) = fixture().await;
        link.target = Some(
            apply_with(&fake, dir.path(), &link, &revision)
                .await
                .unwrap(),
        );
        link.last_applied_revision = Some(1);
        *fake.result.lock().unwrap() = Some(TaskError::Unavailable);
        assert!(matches!(
            apply_with(&fake, dir.path(), &link, &revision).await,
            Err(ApplyFailure::TaskRevisionNotApplied)
        ));
        assert_eq!(*fake.restored.lock().unwrap(), ["old schedule"]);
        fake.restore_fails = true;
        *fake.result.lock().unwrap() = Some(TaskError::Unavailable);
        assert!(matches!(
            apply_with(&fake, dir.path(), &link, &revision).await,
            Err(ApplyFailure::TaskUnavailable)
        ));
        fake.restored.lock().unwrap().clear();
        *fake.result.lock().unwrap() = Some(TaskError::NotOwner);
        assert!(matches!(
            apply_with(&fake, dir.path(), &link, &revision).await,
            Err(ApplyFailure::TaskNotOwnerLocal)
        ));
        assert!(fake.restored.lock().unwrap().is_empty());
        *fake.result.lock().unwrap() = Some(TaskError::Handoff);
        assert!(matches!(
            apply_with(&fake, dir.path(), &link, &revision).await,
            Err(ApplyFailure::TaskHandoffInProgress)
        ));
        assert!(fake.restored.lock().unwrap().is_empty());
    }
}

fn actor(config_dir: &Path) -> Actor {
    let (_, requests) = mpsc::channel(1);
    let (broadcasts, _) = mpsc::channel(1);
    let (_, observer_events) = mpsc::channel(1);
    Actor::new(
        ProfileRoots::new(config_dir.to_path_buf(), config_dir.join("cache")),
        BusRpcContext::unavailable(),
        requests,
        broadcasts,
        ServiceReader::from_published_test_service(crate::user::unavailable_test_service()),
        ServiceReader::from_published_test_service(crate::project::unavailable_test_service()),
        observer_events,
    )
}

mod researcher_bill_awards {
    use std::sync::{Arc, Mutex};

    use async_trait::async_trait;

    use super::super::super::bill_evidence::BillAwards;
    use super::super::super::types::{Attribution, WorkshopError};
    use super::{WorkshopRequestPayload, WorkshopResponse, actor};
    use crate::user::{BillNumber, WorkshopRoom};

    #[derive(Default)]
    struct Awards {
        calls: Mutex<Vec<(WorkshopRoom, String)>>,
        bills: Mutex<Vec<BillNumber>>,
    }

    #[async_trait]
    impl BillAwards for Awards {
        async fn unlocked(&self, room: WorkshopRoom) -> Result<bool, WorkshopError> {
            Ok(room
                .bill()
                .is_some_and(|bill| self.bills.lock().unwrap().contains(&bill)))
        }

        async fn award(&self, room: WorkshopRoom, reason: &str) -> Result<(), WorkshopError> {
            self.calls.lock().unwrap().push((room, reason.to_owned()));
            let bill = room.bill().ok_or(WorkshopError::InvalidInput)?;
            let mut bills = self.bills.lock().unwrap();
            if !bills.contains(&bill) {
                bills.push(bill);
            }
            Ok(())
        }
    }

    fn request(room: WorkshopRoom, agent_room: WorkshopRoom, reason: &str) -> WorkshopRequestPayload {
        WorkshopRequestPayload::AttributedSubmission {
            payload: Box::new(WorkshopRequestPayload::AwardResearcherRoomBill {
                room,
                reason: reason.to_owned(),
            }),
            attribution: Attribution {
                session_id: Some("session".into()),
                provider: Some("provider".into()),
                agent: Some(agent_room.researcher().agent_id().to_owned()),
            },
        }
    }

    #[tokio::test]
    async fn attributed_room_award_is_recorded_once_even_when_repeated() {
        let dir = tempfile::tempdir().unwrap();
        let awards = Arc::new(Awards::default());
        let mut actor = actor(dir.path());
        actor.bill_awards = Some(awards.clone());
        let room = WorkshopRoom::Tasks;
        assert!(matches!(
            actor
                .handle_message(request(room, room, "Useful work"))
                .await,
            Ok(WorkshopResponse::ResearcherRoomBillAwarded)
        ));
        assert_eq!(*awards.calls.lock().unwrap(), vec![(room, "Useful work".into())]);
        assert_eq!(*awards.bills.lock().unwrap(), vec![room.bill().unwrap()]);
        assert!(matches!(
            actor
                .handle_message(request(room, room, "Useful work"))
                .await,
            Ok(WorkshopResponse::ResearcherRoomBillAwarded)
        ));
        assert_eq!(*awards.bills.lock().unwrap(), vec![room.bill().unwrap()]);
        assert_eq!(*awards.calls.lock().unwrap(), vec![(room, "Useful work".into()); 2]);
    }

    #[tokio::test]
    async fn wrong_researcher_and_blank_reason_are_rejected_before_award() {
        let dir = tempfile::tempdir().unwrap();
        let awards = Arc::new(Awards::default());
        let mut actor = actor(dir.path());
        actor.bill_awards = Some(awards.clone());
        assert!(matches!(
            actor
                .handle_message(request(WorkshopRoom::Tasks, WorkshopRoom::Terrain, "Useful work"))
                .await,
            Err(WorkshopError::SubmitterMismatch)
        ));
        assert!(matches!(
            actor
                .handle_message(request(WorkshopRoom::Tasks, WorkshopRoom::Tasks, " \n "))
                .await,
            Err(WorkshopError::InvalidInput)
        ));
        assert!(awards.calls.lock().unwrap().is_empty());
    }
}

mod permission_evidence {
    use super::{WorkshopRequestPayload as Request, WorkshopResponse, actor, apply_all_migrations};
    use crate::workshop::permission_store::PermissionTarget;
    use crate::workshop::policy_port::WorkshopPolicyPort;
    use aves::bus::BusRpcContext;
    use corv::{PolicyMemberRef, PolicyResolutionErrorKind, PolicyResolutionPort, PolicyResolutionRequest};
    use serde_json::{Value, json};

    async fn create(actor: &super::Actor, name: &str, payload: Value) -> String {
        let WorkshopResponse::PermissionSetCreated { set_id } = actor
            .permission_request(Request::CreateWorkshopPermissionSet {
                name: name.into(),
                harness: "opencode".into(),
                payload,
            })
            .await
            .unwrap()
        else {
            panic!("unexpected response")
        };
        set_id
    }

    async fn attach(actor: &super::Actor, set_id: &str, target: PermissionTarget, position: i64) -> String {
        let WorkshopResponse::PermissionSetAttached { assignment } = actor
            .permission_request(Request::AttachWorkshopPermissionSet {
                target,
                harness: "opencode".into(),
                set_id: set_id.into(),
                revision: 1,
                position,
            })
            .await
            .unwrap()
        else {
            panic!("unexpected response")
        };
        assignment.id
    }

    async fn resolve(actor: &super::Actor, harness: &str) -> WorkshopResponse {
        actor
            .permission_request(Request::ResolveWorkshopPermissionTarget {
                harness: harness.into(),
                team_id: Some("team".into()),
                agent_id: Some("agent".into()),
                project_id: Some("project".into()),
            })
            .await
            .unwrap()
    }

    fn port_request() -> PolicyResolutionRequest {
        PolicyResolutionRequest {
            team_id: "team".into(),
            provider: "opencode".into(),
            members: vec![PolicyMemberRef {
                agent_id: "agent".into(),
                agent_name: "Agent".into(),
            }],
            project_id: None,
        }
    }

    #[tokio::test]
    async fn versions_are_immutable_and_assignments_stay_pinned_until_apply() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let actor = actor(dir.path());
        let id = create(&actor, "set", json!({"rule":"first"})).await;
        let assignment = attach(
            &actor,
            &id,
            PermissionTarget::AgentGlobal {
                agent_id: "agent".into(),
            },
            0,
        )
        .await;
        actor
            .permission_request(Request::SaveWorkshopPermissionSetVersion {
                set_id: id.clone(),
                payload: json!({"rule":"second"}),
                expected_revision: 1,
                harness: None,
            })
            .await
            .unwrap();
        let WorkshopResponse::PermissionSetsListed { definitions, .. } = actor
            .permission_request(Request::ListWorkshopPermissionSets {})
            .await
            .unwrap()
        else {
            panic!("unexpected response")
        };
        let definition = definitions.iter().find(|item| item.id == id).unwrap();
        assert_eq!(definition.versions.len(), 2);
        assert_eq!(
            definition
                .versions
                .iter()
                .find(|version| version.revision == 1)
                .unwrap()
                .payload,
            json!({"rule":"first"})
        );
        assert_eq!(
            definition
                .versions
                .iter()
                .find(|version| version.revision == 2)
                .unwrap()
                .payload,
            json!({"rule":"second"})
        );
        let WorkshopResponse::PermissionTargetResolved { entries, .. } = resolve(&actor, "opencode").await else {
            panic!("unexpected response")
        };
        assert_eq!(entries[0].revision, 1);
        assert_eq!(entries[0].payload, json!({"rule":"first"}));
        assert!(matches!(
            actor
                .permission_request(Request::SaveWorkshopPermissionSetVersion {
                    set_id: id,
                    payload: json!({"rule":"wrong"}),
                    expected_revision: 2,
                    harness: Some("codex".into()),
                })
                .await,
            Err(crate::workshop::types::WorkshopError::PermissionHarnessImmutable)
        ));
        let WorkshopResponse::PermissionTargetResolved { entries, .. } = resolve(&actor, "opencode").await else {
            panic!("unexpected response")
        };
        assert_eq!(entries[0].revision, 1);
        assert_eq!(entries[0].payload, json!({"rule":"first"}));
        actor
            .permission_request(Request::ApplyWorkshopPermissionVersion {
                assignment_id: assignment,
                revision: 2,
            })
            .await
            .unwrap();
        let WorkshopResponse::PermissionTargetResolved { entries, .. } = resolve(&actor, "opencode").await else {
            panic!("unexpected response")
        };
        assert_eq!(entries[0].revision, 2);
        assert_eq!(entries[0].payload, json!({"rule":"second"}));
    }

    #[tokio::test]
    async fn resolution_preserves_level_and_user_order_and_filters_harness() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let actor = actor(dir.path());
        for (name, target, position) in [
            (
                "project",
                PermissionTarget::AgentProject {
                    agent_id: "agent".into(),
                    project_id: "project".into(),
                },
                0,
            ),
            (
                "global later",
                PermissionTarget::AgentGlobal {
                    agent_id: "agent".into(),
                },
                20,
            ),
            ("team", PermissionTarget::Team { team_id: "team".into() }, 0),
            (
                "global first",
                PermissionTarget::AgentGlobal {
                    agent_id: "agent".into(),
                },
                10,
            ),
        ] {
            let id = create(&actor, name, json!({"name":name})).await;
            attach(&actor, &id, target, position).await;
        }
        let WorkshopResponse::PermissionTargetResolved {
            entries,
            workspace_entries,
            project_targets,
            report_entries,
        } = resolve(&actor, "opencode").await
        else {
            panic!("unexpected response")
        };
        assert_eq!(
            entries
                .iter()
                .map(|entry| entry.set_name.as_str())
                .collect::<Vec<_>>(),
            ["team", "global first", "global later", "project"]
        );
        assert_eq!(workspace_entries.len(), 2);
        assert_eq!(report_entries.len(), 1);
        assert_eq!(report_entries[0].level, corv::PolicyLevel::Team);
        assert_eq!(workspace_entries[0].level, corv::PolicyLevel::AgentGlobal);
        assert_eq!(project_targets.len(), 1);
        assert_eq!(project_targets[0].project_id, "project");
        assert_eq!(project_targets[0].entries[2].level, corv::PolicyLevel::AgentProject);
        assert_eq!(project_targets[0].entries[2].project_id.as_deref(), Some("project"));
        let WorkshopResponse::PermissionTargetResolved { entries, .. } = resolve(&actor, "codex").await else {
            panic!("unexpected response")
        };
        assert!(entries.is_empty());
    }

    #[test]
    fn permission_approval_operations_are_not_publicly_serializable() {
        let privileged = [
            Request::AttachWorkshopPermissionSet {
                target: PermissionTarget::Team { team_id: "team".into() },
                harness: "opencode".into(),
                set_id: "set".into(),
                revision: 1,
                position: 0,
            },
            Request::DetachWorkshopPermissionSet {
                assignment_id: "assignment".into(),
            },
            Request::ApplyWorkshopPermissionVersion {
                assignment_id: "assignment".into(),
                revision: 2,
            },
            Request::ReorderWorkshopPermissionAssignments {
                assignment_ids: vec!["assignment".into()],
            },
        ];
        for request in privileged {
            assert!(serde_json::to_string(&request).is_err());
        }
        let public = [
            Request::CreateWorkshopPermissionSet {
                name: "set".into(),
                harness: "opencode".into(),
                payload: json!({}),
            },
            Request::SaveWorkshopPermissionSetVersion {
                set_id: "set".into(),
                payload: json!({}),
                expected_revision: 1,
                harness: None,
            },
            Request::ListWorkshopPermissionSets {},
            Request::ResolveWorkshopPermissionTarget {
                harness: "opencode".into(),
                team_id: None,
                agent_id: None,
                project_id: None,
            },
        ];
        for request in public {
            assert!(serde_json::to_string(&request).is_ok());
        }
    }

    #[tokio::test]
    async fn reorder_is_complete_scoped_and_changes_resolution_order() {
        use crate::workshop::types::WorkshopError;

        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let actor = actor(dir.path());
        let first_set = create(&actor, "first", json!({})).await;
        let second_set = create(&actor, "second", json!({})).await;
        let target = PermissionTarget::AgentGlobal {
            agent_id: "agent".into(),
        };
        let first = attach(&actor, &first_set, target.clone(), 0).await;
        let second = attach(&actor, &second_set, target, 1).await;
        let other = attach(&actor, &first_set, PermissionTarget::Team { team_id: "team".into() }, 0).await;

        actor
            .permission_request(Request::ReorderWorkshopPermissionAssignments {
                assignment_ids: vec![second.clone(), first.clone()],
            })
            .await
            .unwrap();
        let WorkshopResponse::PermissionTargetResolved { workspace_entries, .. } = resolve(&actor, "opencode").await
        else {
            panic!("unexpected response")
        };
        assert_eq!(
            workspace_entries
                .iter()
                .map(|entry| entry.set_name.as_str())
                .collect::<Vec<_>>(),
            ["second", "first"]
        );

        for ids in [
            vec![first.clone()],
            vec![first.clone(), other],
            vec![first.clone(), first.clone()],
            vec![],
        ] {
            assert!(matches!(
                actor
                    .permission_request(Request::ReorderWorkshopPermissionAssignments { assignment_ids: ids })
                    .await,
                Err(WorkshopError::PermissionReorderScopeMismatch)
            ));
        }
        assert!(matches!(
            actor
                .permission_request(Request::ReorderWorkshopPermissionAssignments {
                    assignment_ids: vec![second.clone(), "missing".into()],
                })
                .await,
            Err(WorkshopError::PermissionAssignmentNotFound)
        ));
        let WorkshopResponse::PermissionTargetResolved { workspace_entries, .. } = resolve(&actor, "opencode").await
        else {
            panic!("unexpected response")
        };
        assert_eq!(
            workspace_entries
                .iter()
                .map(|entry| entry.set_name.as_str())
                .collect::<Vec<_>>(),
            ["second", "first"]
        );
    }

    #[tokio::test]
    async fn missing_approved_revision_rejects_the_entire_public_resolution() {
        use crate::utils::database::open_local_db;
        use crate::workshop::types::WorkshopError;
        use aves::utils::database::connect_database;
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let actor = actor(dir.path());
        let valid = create(&actor, "valid", json!({})).await;
        attach(&actor, &valid, PermissionTarget::Team { team_id: "team".into() }, 0).await;
        let invalid = create(&actor, "invalid", json!({})).await;
        let assignment = attach(
            &actor,
            &invalid,
            PermissionTarget::AgentGlobal {
                agent_id: "agent".into(),
            },
            0,
        )
        .await;
        let database = open_local_db(dir.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        connection
            .execute("PRAGMA foreign_keys = OFF", ())
            .await
            .unwrap();
        connection
            .execute(
                "UPDATE workshop_permission_assignments SET approved_revision = 99 WHERE id = ?1",
                (assignment,),
            )
            .await
            .unwrap();
        assert!(matches!(
            actor
                .permission_request(Request::ResolveWorkshopPermissionTarget {
                    harness: "opencode".into(),
                    team_id: Some("team".into()),
                    agent_id: Some("agent".into()),
                    project_id: None,
                })
                .await,
            Err(WorkshopError::PermissionMissingApprovedRevision)
        ));
        let port = WorkshopPolicyPort::new(dir.path().to_owned(), BusRpcContext::unavailable());
        let error = port
            .resolve(port_request())
            .await
            .err()
            .expect("resolution must fail");
        assert!(matches!(error.kind, PolicyResolutionErrorKind::MissingApprovedRevision));
    }

    #[tokio::test]
    async fn port_resolves_workspace_and_team_without_dispatch() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let actor = actor(dir.path());
        let team = create(&actor, "team policy", json!({"team":true})).await;
        attach(&actor, &team, PermissionTarget::Team { team_id: "team".into() }, 0).await;
        let global = create(&actor, "global policy", json!({"global":true})).await;
        attach(
            &actor,
            &global,
            PermissionTarget::AgentGlobal {
                agent_id: "agent".into(),
            },
            0,
        )
        .await;
        let port = WorkshopPolicyPort::new(dir.path().to_owned(), BusRpcContext::unavailable());
        let snapshot = port.resolve(port_request()).await.unwrap();
        assert_eq!(snapshot.members.len(), 1);
        let member = &snapshot.members[0];
        assert_eq!(member.agent_id, "agent");
        assert_eq!(member.workspace_entries[0].set_name, "global policy");
        assert_eq!(member.report_entries[0].set_name, "team policy");
        assert!(member.project_targets.is_empty());
    }

    #[tokio::test]
    async fn port_fails_closed_when_project_root_is_unresolvable() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let actor = actor(dir.path());
        let id = create(&actor, "project policy", json!({})).await;
        attach(
            &actor,
            &id,
            PermissionTarget::AgentProject {
                agent_id: "agent".into(),
                project_id: "project".into(),
            },
            0,
        )
        .await;
        let port = WorkshopPolicyPort::new(dir.path().to_owned(), BusRpcContext::unavailable());
        let error = port
            .resolve(port_request())
            .await
            .err()
            .expect("resolution must fail");
        assert!(matches!(error.kind, PolicyResolutionErrorKind::ProjectRootUnresolvable));
        assert!(error.message.contains("agent"));
        assert!(error.message.contains("project"));
    }

    #[tokio::test]
    async fn port_reads_authorized_project_root_without_discuss_dispatch() {
        use crate::project::{Project, ProjectMachineKind, ProjectRequest, ProjectRequestPayload, ProjectResponse};
        use aves::auth::Jwt;
        use aves::utils::test_support::MockBus;

        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let actor = actor(dir.path());
        let id = create(&actor, "project policy", json!({})).await;
        attach(
            &actor,
            &id,
            PermissionTarget::AgentProject {
                agent_id: "agent".into(),
                project_id: "project".into(),
            },
            0,
        )
        .await;
        let root = dir.path().join("authorized-root");
        let returned_root = root.clone();
        let (sender, mut bus) = MockBus::new(4);
        let server = tokio::spawn(async move {
            let envelope = bus.recv_request().await.unwrap();
            let request = envelope
                .test_downcast::<ProjectRequest>()
                .ok()
                .expect("only Project may be dispatched");
            assert!(
                matches!(request.payload, ProjectRequestPayload::GetProject { ref project_id } if project_id == "project")
            );
            request
                .reply_to
                .send(Ok(ProjectResponse::ProjectFound {
                    project: Project {
                        id: "project".into(),
                        name: "Project".into(),
                        local_binding: Some(serde_json::from_value(json!({"root": returned_root})).unwrap()),
                        created_at: 1,
                        machine_kind: ProjectMachineKind::UserRepository,
                        build_log_dir: None,
                        archived: false,
                    },
                }))
                .unwrap();
        });
        let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("test".into()));
        let port = WorkshopPolicyPort::new(dir.path().to_owned(), context);
        let snapshot = port.resolve(port_request()).await.unwrap();
        server.await.unwrap();
        assert_eq!(snapshot.members[0].project_targets.len(), 1);
        let target = &snapshot.members[0].project_targets[0];
        assert_eq!(target.project_id, "project");
        assert_eq!(target.project_root, root);
        assert_eq!(target.entries[0].set_name, "project policy");
    }
}

#[tokio::test]
async fn stage_building_blocks_show_registered_nodes_and_gate_kinds() {
    use crate::workshop::types::{StageGateKind, StageNodeKinds};

    let dir = tempdir().unwrap();
    let catalog = StageNodeKinds::default();
    catalog.set(vec!["ExampleNode".into()]).unwrap();
    let actor = actor(dir.path()).with_stage_node_kinds(catalog);
    let WorkshopResponse::StageBuildingBlocksListed {
        flow_node_kinds,
        gate_kinds,
    } = actor
        .handle_message(WorkshopRequestPayload::ListStageBuildingBlocks)
        .await
        .unwrap()
    else {
        panic!("wrong response");
    };
    assert_eq!(flow_node_kinds, ["ExampleNode"]);
    assert_eq!(gate_kinds, [StageGateKind::UserOpen, StageGateKind::Quorum]);
}

#[tokio::test]
async fn stage_building_blocks_exclude_both_debate_registrations() {
    use crate::workshop::types::StageNodeKinds;

    let dir = tempdir().unwrap();
    let catalog = StageNodeKinds::default();
    let kinds = ["AgentNode", "DebateNode", "GateDebate"]
        .into_iter()
        .filter(|kind| crate::app::test_stage_node_kind_allowed(kind))
        .map(str::to_owned)
        .collect();
    catalog.set(kinds).unwrap();
    let actor = actor(dir.path()).with_stage_node_kinds(catalog);
    let WorkshopResponse::StageBuildingBlocksListed { flow_node_kinds, .. } = actor
        .handle_message(WorkshopRequestPayload::ListStageBuildingBlocks)
        .await
        .unwrap()
    else {
        panic!("wrong response");
    };
    assert_eq!(flow_node_kinds, ["AgentNode"]);
}

#[tokio::test]
async fn stage_building_blocks_fail_until_flow_supplies_its_registry() {
    let dir = tempdir().unwrap();
    let result = actor(dir.path())
        .handle_message(WorkshopRequestPayload::ListStageBuildingBlocks)
        .await;
    assert!(matches!(result, Err(WorkshopError::StageBuildingBlocksUnavailable)));
}

// --- terrain apply (subtask 12) ---
#[tokio::test]
async fn terrain_confirmation_records_before_dispatch_and_rejects_frozen_or_wrong_scope() {
    use crate::ticket::TicketId;
    use aves::auth::MachineIssuerId;
    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let connection = connect_database(&open_local_db(dir.path()).await.unwrap())
        .await
        .unwrap();
    let machine = MachineIssuerId::from(iroh::SecretKey::generate().public());
    let target = serde_json::json!({"room": "terrain", "machine": machine, "scope": "tasks"}).to_string();
    connection
        .execute(
            "INSERT INTO workshop_work_items (id, room, current_revision, created_at) VALUES ('item', 'terrain', 1, 1)",
            (),
        )
        .await
        .unwrap();
    connection.execute("INSERT INTO workshop_links (id, work_item_id, project_id, mode, last_applied_revision, target_json, created_at, updated_at) VALUES ('link', 'item', 'p', 'linked', 1, ?1, 1, 1)", (target.as_str(),)).await.unwrap();
    connection.execute("INSERT INTO tickets (id, project_id, title, state, current_stage, shape_path) VALUES ('t', 'p', 't', '\"active\"', 1, '')", ()).await.unwrap();
    connection.execute("INSERT INTO ticket_stages (ticket_id, stage_number, definition, status) VALUES ('t', 1, 'shape', '\"upcoming\"')", ()).await.unwrap();
    let actor = actor(dir.path());
    assert!(
        actor
            .apply_linked_placement("p", TicketId("t".into()), 1)
            .await
            .is_err()
    );
    let target = serde_json::json!({"room": "terrain", "machine": machine, "scope": "stages"}).to_string();
    connection
        .execute(
            "UPDATE workshop_links SET target_json = ?1 WHERE id = 'link'",
            (target.as_str(),),
        )
        .await
        .unwrap();
    connection
        .execute(
            "UPDATE ticket_stages SET status = '\"running\"' WHERE ticket_id = 't'",
            (),
        )
        .await
        .unwrap();
    assert!(
        actor
            .apply_linked_placement("p", TicketId("t".into()), 1)
            .await
            .is_err()
    );
    let mut rows = connection
        .query("SELECT COUNT(*) FROM workshop_launch_uses", ())
        .await
        .unwrap();
    assert_eq!(rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(), 0);
    drop(rows);
    connection
        .execute(
            "UPDATE ticket_stages SET status = '\"upcoming\"' WHERE ticket_id = 't'",
            (),
        )
        .await
        .unwrap();
    assert!(
        actor
            .apply_linked_placement("p", TicketId("t".into()), 1)
            .await
            .is_err()
    );
    let mut rows = connection
        .query(
            "SELECT adoption_id, work_item_id, revision, launch_type, owner_evidence_json FROM workshop_launch_uses",
            (),
        )
        .await
        .unwrap();
    let row = rows.next().await.unwrap().unwrap();
    assert_eq!(row.get::<String>(0).unwrap(), "link");
    assert_eq!(row.get::<String>(1).unwrap(), "item");
    assert_eq!(row.get::<i64>(2).unwrap(), 1);
    assert_eq!(row.get::<String>(3).unwrap(), "stage_launch");
    assert_eq!(row.get::<String>(4).unwrap(), r#"{"kind":"placement"}"#);
    assert!(rows.next().await.unwrap().is_none());
}

#[tokio::test]
async fn copied_terrain_is_available_until_unlinked() {
    use aves::auth::MachineIssuerId;
    use uuid::Uuid;

    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let connection = connect_database(&open_local_db(dir.path()).await.unwrap())
        .await
        .unwrap();
    let machine = MachineIssuerId::from(iroh::SecretKey::generate().public());
    let target = serde_json::json!({"room": "terrain", "machine": machine, "scope": "stages"}).to_string();
    let link = Uuid::new_v4();
    connection.execute("INSERT INTO workshop_work_items (id, room, current_revision, created_at) VALUES ('terrain-item', 'terrain', 1, 1)", ()).await.unwrap();
    connection.execute("INSERT INTO workshop_links (id, work_item_id, project_id, mode, last_applied_revision, target_json, created_at, updated_at) VALUES (?1, 'terrain-item', 'p', 'copied', 1, ?2, 1, 1)", (link.to_string(), target)).await.unwrap();
    let actor = actor(dir.path());
    let placement = actor.get_linked_placement("p").await.unwrap().unwrap();
    assert_eq!(placement.link_id, link.to_string());
    assert_eq!(placement.revision, 1);
    assert_eq!(placement.machine, machine);
    actor.unlink_work(link).await.unwrap();
    assert!(actor.get_linked_placement("p").await.unwrap().is_none());
}

// --- stages apply (subtask 08) ---
#[tokio::test]
async fn linked_stage_read_pins_last_applied_and_excludes_detached() {
    use crate::gate::GatePolicySelection;
    use crate::tasks::TaskSchemaId;
    use crate::ticket::ChildSource;
    use crate::workshop::types::{StagePayload, StageStep};
    use aves::flow::{FlowDefinition, FlowId};
    use serde_json::json;
    use uuid::Uuid;

    let dir = tempfile::tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let connection = connect_database(&open_local_db(dir.path()).await.unwrap())
        .await
        .unwrap();
    let item = Uuid::new_v4();
    let link = Uuid::new_v4();
    let flow = FlowDefinition {
        flow_id: FlowId(Uuid::from_u128(1)), name: "sample".into(), revision: 1,
        graph: serde_json::from_value(json!({"version":1,"root":{"type":"Leaf","node":{"node_kind":"EchoNode","id":Uuid::from_u128(2),"label":"echo","constraints":{"runtime":{},"capabilities":[]},"data_space":{"code_paths":[],"state_paths":[]},"configuration":{},"inputs":[],"outputs":[]}}})).unwrap(),
        blackboard_defaults: json!({}), editor_metadata: json!({}), automatic_enabled: false, workspace_mappings: Vec::new(),
    };
    let task = StageTaskSetup::Dynamic {
        schema_id: TaskSchemaId(Uuid::from_u128(3)),
    };
    let payload = |name: &str| {
        serde_json::to_string(&RoomPayload::Stages(StagePayload {
            payload_version: 1,
            name: name.into(),
            stages: vec![StageStep {
                name: Some(name.into()),
                child: flow.clone(),
                gate: GatePolicySelection::UserOpen,
                task: task.clone(),
                workspace: Default::default(),
                workbook: None,
                global_workbooks: Vec::new(),
                review_schema_id: None,
                merge_back: None,
                commit_preparation: None,
            }],
            publication: None,
        }))
        .unwrap()
    };
    connection
        .execute(
            "INSERT INTO workshop_work_items (id, room, current_revision, created_at) VALUES (?1, 'stages', 2, 1)",
            (item.to_string(),),
        )
        .await
        .unwrap();
    for (revision, name) in [(1, "applied"), (2, "newer")] {
        connection.execute("INSERT INTO workshop_work_revisions (id, work_item_id, revision, payload_json, payload_version, created_at) VALUES (?1, ?2, ?3, ?4, 1, 1)", (Uuid::new_v4().to_string(), item.to_string(), revision, payload(name))).await.unwrap();
    }
    connection.execute("INSERT INTO workshop_links (id, work_item_id, project_id, mode, last_applied_revision, created_at, updated_at, detached) VALUES (?1, ?2, 'p', 'linked', 1, 1, 1, 0)", (link.to_string(), item.to_string())).await.unwrap();
    connection.execute("INSERT INTO workshop_links (id, work_item_id, project_id, mode, last_applied_revision, created_at, updated_at, detached) VALUES (?1, ?2, 'p', 'linked', 1, 1, 1, 1)", (Uuid::new_v4().to_string(), item.to_string())).await.unwrap();
    let definitions = actor(dir.path())
        .list_linked_stage_sets("p")
        .await
        .unwrap()
        .into_iter()
        .flat_map(|set| set.stages)
        .collect::<Vec<_>>();
    assert_eq!(definitions.len(), 1);
    assert_eq!(definitions[0].name.as_deref(), Some("applied"));
    assert_eq!(definitions[0].task, task);
    let ChildSource::Pinned {
        provenance: Some(provenance),
        ..
    } = &definitions[0].child
    else {
        panic!("expected pinned provenance")
    };
    assert_eq!(provenance.adoption_id, link);
    assert_eq!(provenance.work_item_id, item);
    assert_eq!(provenance.revision, 1);

    struct Reads {
        gate_ok: bool,
        issues: Vec<crate::tasks::TaskSetupIssue>,
    }
    #[async_trait::async_trait]
    impl crate::workshop::apply_stages::StageReads for Reads {
        async fn validate_gate(
            &self,
            _: &str,
            _: &GatePolicySelection,
        ) -> Result<(), crate::workshop::apply::ApplyFailure> {
            if self.gate_ok {
                Ok(())
            } else {
                Err(crate::workshop::apply::ApplyFailure::InvalidGate)
            }
        }
        async fn check_task_setup_eligibility(
            &self,
            project: &str,
            setups: Vec<StageTaskSetup>,
        ) -> Result<Vec<crate::tasks::TaskSetupIssue>, crate::workshop::apply::ApplyFailure> {
            assert!(project == "p" || project == "copy-project");
            assert_eq!(
                setups,
                vec![StageTaskSetup::Dynamic {
                    schema_id: TaskSchemaId(Uuid::from_u128(3))
                }]
            );
            Ok(self.issues.clone())
        }
    }
    use crate::workshop::apply::{AppliedTarget, ApplyFailure};
    use crate::workshop::apply_stages::apply_with;
    let actor = actor(dir.path());
    let link_row = actor
        .list_links(Some("p"), None)
        .await
        .unwrap()
        .into_iter()
        .find(|row| !row.detached)
        .unwrap();
    let mut revision = actor
        .list_work(Some(WorkshopRoom::Stages))
        .await
        .unwrap()
        .remove(0)
        .revisions
        .remove(0);
    let RoomPayload::Stages(stage) = &mut revision.payload else {
        panic!("expected stages")
    };
    stage.stages[0].gate = GatePolicySelection::Quorum {
        policy_id: "missing".into(),
        question: None,
        policy: None,
    };
    let missing = Reads {
        gate_ok: false,
        issues: vec![],
    };
    assert!(matches!(
        apply_with(&missing, &link_row, &revision).await,
        Err(ApplyFailure::InvalidGate)
    ));
    let RoomPayload::Stages(stage) = &mut revision.payload else {
        panic!("expected stages")
    };
    stage.stages[0].gate = GatePolicySelection::UserOpen;
    let reads = Reads {
        gate_ok: true,
        issues: vec![],
    };
    assert_eq!(
        apply_with(&reads, &link_row, &revision).await.unwrap(),
        AppliedTarget::Stages {
            revision: revision.revision
        }
    );
    let ineligible = Reads {
        gate_ok: true,
        issues: vec![crate::tasks::TaskSetupIssue::UnattachedSchema {
            schema_id: TaskSchemaId(Uuid::from_u128(3)),
        }],
    };
    assert!(matches!(
        apply_with(&ineligible, &link_row, &revision).await,
        Err(ApplyFailure::TaskSchemasUnattached)
    ));

    struct FakeApplier(Reads);
    #[async_trait::async_trait]
    impl crate::workshop::apply::RoomApplier for FakeApplier {
        async fn apply(
            &self,
            _: &crate::workshop::apply::ApplyContext<'_>,
            link: &crate::workshop::types::LinkRow,
            revision: &crate::workshop::types::WorkRevision,
        ) -> Result<AppliedTarget, ApplyFailure> {
            apply_with(&self.0, link, revision).await
        }
    }
    let RoomPayload::Stages(stage) = &mut revision.payload else {
        panic!("expected stages")
    };
    stage.stages[0].gate = GatePolicySelection::Quorum {
        policy_id: "missing".into(),
        question: None,
        policy: None,
    };
    connection
        .execute(
            "UPDATE workshop_work_revisions SET payload_json = ?1 WHERE work_item_id = ?2 AND revision = 2",
            (serde_json::to_string(&revision.payload).unwrap(), item.to_string()),
        )
        .await
        .unwrap();
    connection
        .execute(
            "UPDATE workshop_links SET pending_revision = 2 WHERE id = ?1",
            (link.to_string(),),
        )
        .await
        .unwrap();
    let mut actor = actor;
    actor.link_applier = Some(std::sync::Arc::new(FakeApplier(missing)));
    actor.apply_link(&link.to_string()).await.unwrap();
    let recorded = actor
        .list_links(Some("p"), None)
        .await
        .unwrap()
        .into_iter()
        .find(|row| !row.detached)
        .unwrap();
    assert_eq!(recorded.last_applied_revision, Some(1));
    assert_eq!(recorded.pending_reason_code.as_deref(), Some("invalid_gate"));

    connection
        .execute(
            "UPDATE workshop_work_revisions SET payload_json = ?1 WHERE work_item_id = ?2 AND revision = 2",
            (payload("newer"), item.to_string()),
        )
        .await
        .unwrap();
    actor.link_applier = Some(std::sync::Arc::new(FakeApplier(Reads {
        gate_ok: true,
        issues: vec![],
    })));
    let copied = actor
        .link_work(item, "copy-project".into(), 2, crate::workshop::types::LinkMode::Copied)
        .await
        .unwrap();
    assert!(!copied.detached);
    let definitions = actor
        .list_linked_stage_sets("copy-project")
        .await
        .unwrap()
        .into_iter()
        .flat_map(|set| set.stages)
        .collect::<Vec<_>>();
    assert_eq!(definitions.len(), 1);
    assert_eq!(definitions[0].name.as_deref(), Some("newer"));
    let ChildSource::Pinned {
        provenance: Some(provenance),
        ..
    } = &definitions[0].child
    else {
        panic!("expected pinned provenance")
    };
    assert_eq!(provenance.revision, 2);
    let trial = Uuid::new_v4();
    connection.execute("INSERT INTO workshop_trials (id, payload_json, payload_version, status, created_at, updated_at) VALUES (?1, ?2, 1, 'succeeded', 1, 1)", (trial.to_string(), payload("latest"))).await.unwrap();
    assert_eq!(actor.accept_trial(trial, Some(item)).await.unwrap(), (item, 3));
    let definitions = actor
        .list_linked_stage_sets("copy-project")
        .await
        .unwrap()
        .into_iter()
        .flat_map(|set| set.stages)
        .collect::<Vec<_>>();
    assert_eq!(definitions.len(), 1);
    assert_eq!(definitions[0].name.as_deref(), Some("newer"));
    let ChildSource::Pinned {
        provenance: Some(provenance),
        ..
    } = &definitions[0].child
    else {
        panic!("expected pinned provenance")
    };
    assert_eq!(provenance.revision, 2);
    assert!(matches!(
        actor.switch_work(copied.id.parse().unwrap(), item, 3).await,
        Err(crate::workshop::types::WorkshopError::InvalidTransition)
    ));
    actor.unlink_work(copied.id.parse().unwrap()).await.unwrap();
    assert!(
        actor
            .list_linked_stage_sets("copy-project")
            .await
            .unwrap()
            .is_empty()
    );
}

// --- acceptance (subtask 07) ---
mod acceptance_tests {
    use std::path::Path;

    use aves::utils::database::connect_database;
    use uuid::Uuid;

    use super::actor;
    use crate::utils::{database::open_local_db, migrations::apply_all_migrations};
    use crate::workshop::types::WorkshopError;

    async fn seed(path: &Path, status: &str, baseline: Option<&str>, comparison: Option<&str>) -> Uuid {
        let database = open_local_db(path).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let trial = Uuid::new_v4();
        connection.execute("INSERT INTO workshop_trials (id, payload_json, payload_version, baseline_json, comparison_outcome, status, created_at, updated_at) VALUES (?1, ?2, 1, ?3, ?4, ?5, 1, 1)", (trial.to_string(), r#"{"room":"build","payloadVersion":1,"name":"build","steps":[]}"#, baseline, comparison, status)).await.unwrap();
        trial
    }

    #[tokio::test]
    async fn unsuccessful_trial_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let id = seed(dir.path(), "failed", None, None).await;
        assert!(matches!(
            actor(dir.path()).accept_trial(id, None).await,
            Err(WorkshopError::TrialDoesNotSupportAcceptance)
        ));
    }

    #[tokio::test]
    async fn comparison_without_support_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let baseline = r#"{"flowId":"00000000-0000-0000-0000-000000000001","executionId":"x"}"#;
        let id = seed(dir.path(), "succeeded", Some(baseline), Some("\"inconclusive\"")).await;
        assert!(matches!(
            actor(dir.path()).accept_trial(id, None).await,
            Err(WorkshopError::TrialDoesNotSupportAcceptance)
        ));
    }

    #[tokio::test]
    async fn baseline_less_comparison_controls_acceptance() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let actor = actor(dir.path());
        for comparison in ["\"does_not_support\"", "\"inconclusive\""] {
            let trial = seed(dir.path(), "succeeded", None, Some(comparison)).await;
            assert!(matches!(
                actor.accept_trial(trial, None).await,
                Err(WorkshopError::TrialDoesNotSupportAcceptance)
            ));
        }
        let trial = seed(dir.path(), "succeeded", None, Some("\"supports\"")).await;
        assert!(actor.accept_trial(trial, None).await.is_ok());
    }

    #[tokio::test]
    async fn acceptance_without_intent_creates_and_revises_item() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let actor = actor(dir.path());
        let first = seed(dir.path(), "succeeded", None, None).await;
        let (item, revision) = actor.accept_trial(first, None).await.unwrap();
        assert_eq!(revision, 1);
        let second = seed(dir.path(), "succeeded", None, None).await;
        assert_eq!(actor.accept_trial(second, Some(item)).await.unwrap(), (item, 2));
        let work = actor.list_work(None).await.unwrap();
        assert_eq!(work[0].current_revision, 2);
        assert_eq!(work[0].revisions.len(), 2);
    }

    #[tokio::test]
    async fn existing_item_in_another_room_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let id = seed(dir.path(), "succeeded", None, None).await;
        let database = open_local_db(dir.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let item = Uuid::new_v4();
        connection
            .execute(
                "INSERT INTO workshop_work_items (id, room, current_revision, created_at) VALUES (?1, 'tasks', 1, 1)",
                (item.to_string(),),
            )
            .await
            .unwrap();
        assert!(matches!(
            actor(dir.path()).accept_trial(id, Some(item)).await,
            Err(WorkshopError::InvalidInput)
        ));
    }
}

// --- links (subtask 07) ---
mod link_tests {
    use crate::utils::{database::open_local_db, migrations::apply_all_migrations};
    use crate::workshop::apply::{AppliedTarget, ApplyContext, ApplyFailure, RoomApplier};
    use crate::workshop::types::{LinkMode, LinkRow, WorkRevision, WorkshopError};
    use async_trait::async_trait;
    use aves::utils::database::connect_database;
    use std::sync::Arc;
    use uuid::Uuid;

    struct Fake(bool);
    #[async_trait]
    impl RoomApplier for Fake {
        async fn apply(
            &self,
            _: &ApplyContext<'_>,
            _: &LinkRow,
            _: &WorkRevision,
        ) -> Result<AppliedTarget, ApplyFailure> {
            if self.0 {
                Ok(AppliedTarget::Stages { revision: 1 })
            } else {
                Err(ApplyFailure::InvalidStage)
            }
        }
    }

    async fn seed(path: &std::path::Path, id: Uuid) {
        apply_all_migrations(path).await.unwrap();
        let db = open_local_db(path).await.unwrap();
        let conn = connect_database(&db).await.unwrap();
        let item = id.to_string();
        conn.execute(
            "INSERT INTO workshop_work_items (id, room, current_revision, created_at) VALUES (?1, 'build', 1, 1)",
            (item.as_str(),),
        )
        .await
        .unwrap();
        conn.execute("INSERT INTO workshop_work_revisions (id, work_item_id, revision, payload_json, payload_version, created_at) VALUES ('r1', ?1, 1, '{\"room\":\"build\",\"payloadVersion\":1,\"name\":\"build\",\"steps\":[]}', 1, 1)", (item.as_str(),)).await.unwrap();
    }

    // --- tasks apply (subtask 09) ---
    #[tokio::test]
    async fn journaled_apply_catches_up_with_a_newer_revision() {
        use std::sync::Mutex;

        struct AdvanceDuringApply {
            applied: Mutex<Vec<i64>>,
        }

        #[async_trait]
        impl RoomApplier for AdvanceDuringApply {
            async fn apply(
                &self,
                ctx: &ApplyContext<'_>,
                link: &LinkRow,
                revision: &WorkRevision,
            ) -> Result<AppliedTarget, ApplyFailure> {
                self.applied.lock().unwrap().push(revision.revision);
                if revision.revision == 1 {
                    let db = open_local_db(ctx.config_dir).await.unwrap();
                    let conn = connect_database(&db).await.unwrap();
                    conn.execute(
                        "UPDATE workshop_work_items SET current_revision = 2 WHERE id = ?1",
                        (link.work_item_id.as_str(),),
                    )
                    .await
                    .unwrap();
                    conn.execute("INSERT INTO workshop_work_revisions (id, work_item_id, revision, payload_json, payload_version, created_at) VALUES ('r2', ?1, 2, '{\"room\":\"build\",\"payloadVersion\":1,\"name\":\"build\",\"steps\":[]}', 1, 2)", (link.work_item_id.as_str(),)).await.unwrap();
                    conn.execute(
                        include_str!("../queries/links_mark_pending.sql"),
                        (link.work_item_id.as_str(), 2_i64, 2_i64),
                    )
                    .await
                    .unwrap();
                    let mut rows = conn
                        .query(
                            "SELECT pending_revision, journal_step FROM workshop_links WHERE id = ?1",
                            (link.id.as_str(),),
                        )
                        .await
                        .unwrap();
                    let row = rows.next().await.unwrap().unwrap();
                    assert_eq!(row.get::<i64>(0).unwrap(), 1);
                    assert_eq!(row.get::<String>(1).unwrap(), "anchor_written");
                }
                Ok(AppliedTarget::Stages {
                    revision: revision.revision,
                })
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let item = Uuid::new_v4();
        seed(dir.path(), item).await;
        let db = open_local_db(dir.path()).await.unwrap();
        let conn = connect_database(&db).await.unwrap();
        let link_id = Uuid::new_v4().to_string();
        conn.execute("INSERT INTO workshop_links (id, work_item_id, project_id, mode, pending_revision, journal_step, created_at, updated_at) VALUES (?1, ?2, 'p', 'linked', 1, 'anchor_written', 1, 1)", (link_id.as_str(), item.to_string())).await.unwrap();
        let fake = Arc::new(AdvanceDuringApply {
            applied: Mutex::new(Vec::new()),
        });
        let mut actor = super::actor(dir.path());
        actor.link_applier = Some(fake.clone());
        actor.apply_link(&link_id).await.unwrap();
        assert_eq!(*fake.applied.lock().unwrap(), [1, 2]);
        let link = actor.list_links(None, None).await.unwrap().remove(0);
        assert_eq!(link.last_applied_revision, Some(2));
        assert_eq!(link.pending_revision, None);
        assert_eq!(link.journal_step, None);
        assert_eq!(link.target, Some(AppliedTarget::Stages { revision: 2 }));
    }

    #[tokio::test]
    async fn stale_duplicate_and_success() {
        let dir = tempfile::tempdir().unwrap();
        let item = Uuid::new_v4();
        seed(dir.path(), item).await;
        let mut actor = super::actor(dir.path());
        actor.link_applier = Some(Arc::new(Fake(true)));
        assert!(matches!(
            actor.link_work(item, "p".into(), 2, LinkMode::Linked).await,
            Err(WorkshopError::StaleRevision)
        ));
        let link = actor
            .link_work(item, "p".into(), 1, LinkMode::Linked)
            .await
            .unwrap();
        assert_eq!(link.last_applied_revision, Some(1));
        assert_eq!(link.pending_revision, None);
        assert!(matches!(
            actor.link_work(item, "p".into(), 1, LinkMode::Linked).await,
            Err(WorkshopError::AlreadyLinked)
        ));
    }

    #[tokio::test]
    async fn failure_preserves_applied_and_pending_blocks_unlink() {
        let dir = tempfile::tempdir().unwrap();
        let item = Uuid::new_v4();
        seed(dir.path(), item).await;
        let mut actor = super::actor(dir.path());
        actor.link_applier = Some(Arc::new(Fake(true)));
        let link = actor
            .link_work(item, "p".into(), 1, LinkMode::Linked)
            .await
            .unwrap();
        let db = open_local_db(dir.path()).await.unwrap();
        let conn = connect_database(&db).await.unwrap();
        conn.execute(
            "UPDATE workshop_links SET pending_revision = 1 WHERE id = ?1",
            (link.id.as_str(),),
        )
        .await
        .unwrap();
        actor.link_applier = Some(Arc::new(Fake(false)));
        actor.apply_link(&link.id).await.unwrap();
        let link = actor.list_links(None, None).await.unwrap().remove(0);
        assert_eq!(link.last_applied_revision, Some(1));
        assert!(link.pending_reason.is_some());
        assert!(matches!(
            actor.unlink_work(link.id.parse().unwrap()).await,
            Err(WorkshopError::ApplicationPending)
        ));
    }

    #[tokio::test]
    async fn propagation_skips_copied_and_detached_links() {
        let dir = tempfile::tempdir().unwrap();
        let item = Uuid::new_v4();
        seed(dir.path(), item).await;
        let mut actor = super::actor(dir.path());
        actor.link_applier = Some(Arc::new(Fake(true)));
        actor
            .link_work(item, "linked".into(), 1, LinkMode::Linked)
            .await
            .unwrap();
        actor
            .link_work(item, "copied".into(), 1, LinkMode::Copied)
            .await
            .unwrap();
        let detached = actor
            .link_work(item, "detached".into(), 1, LinkMode::Linked)
            .await
            .unwrap();
        actor
            .unlink_work(detached.id.parse().unwrap())
            .await
            .unwrap();
        let db = open_local_db(dir.path()).await.unwrap();
        let conn = connect_database(&db).await.unwrap();
        conn.execute(
            "UPDATE workshop_work_items SET current_revision = 2 WHERE id = ?1",
            (item.to_string(),),
        )
        .await
        .unwrap();
        conn.execute("INSERT INTO workshop_work_revisions (id, work_item_id, revision, payload_json, payload_version, created_at) VALUES ('r2', ?1, 2, '{\"room\":\"build\",\"payloadVersion\":1,\"name\":\"build\",\"steps\":[]}', 1, 2)", (item.to_string(),)).await.unwrap();
        actor.mark_links_pending(item, 2).await;
        let links = actor.list_links(None, None).await.unwrap();
        for link in links {
            assert_eq!(
                link.last_applied_revision,
                Some(if link.project_id == "linked" { 2 } else { 1 })
            );
        }
    }
}

// --- forwarder (subtask 03) ---

mod forwarder_tests {
    use std::path::Path;
    use std::sync::Arc;

    use aves::auth::{AuthProjection, MachineIssuerId};
    use aves::runtime::ServiceReader;
    use aves::utils::database::connect_database;
    use corv::{DiscussError, DiscussIdentityService, ResolveSessionIdentityInput, SessionIdentityResolvedOutput};

    use crate::user::WorkshopRoom;
    use crate::utils::{database::open_local_db, migrations::apply_all_migrations};
    use crate::workshop::forwarder::{ExpectedSubmitter, IdentityReader, verify_submitter};
    use crate::workshop::types::WorkshopError;

    const SONYA: &str = "00000000-0000-4000-8000-000000000001";
    const STAGES: &str = "00000000-0000-4000-8000-000000000002";
    const TASKS: &str = "00000000-0000-4000-8000-000000000003";
    const UNRESERVED: &str = "00000000-0000-4000-8000-000000000004";

    struct Identity {
        session: &'static str,
        agent: &'static str,
    }

    #[async_trait::async_trait]
    impl DiscussIdentityService for Identity {
        async fn resolve_session_identity(
            &self,
            _input: ResolveSessionIdentityInput,
        ) -> Result<SessionIdentityResolvedOutput, DiscussError> {
            Ok(SessionIdentityResolvedOutput {
                active_agent: None,
                discuss_session_id: self.session.parse().unwrap(),
                agent_provider: "test-provider".into(),
                agent_name: self.agent.into(),
                node_execution_id: None,
            })
        }
    }

    struct Unbound;

    impl IdentityReader for Unbound {
        fn identity_service(&self) -> Option<Arc<dyn DiscussIdentityService>> {
            None
        }
    }

    fn reader(session: &'static str, agent: &'static str) -> ServiceReader<dyn DiscussIdentityService> {
        ServiceReader::from_published_test_service(Arc::new(Identity { session, agent }))
    }

    fn projection() -> AuthProjection {
        AuthProjection::new(
            MachineIssuerId::from(iroh::SecretKey::from_bytes(&[1; 32]).public()),
            "test-subject".into(),
            Vec::new(),
        )
    }

    async fn seed(path: &Path) {
        apply_all_migrations(path).await.unwrap();
        let database = open_local_db(path).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        for project in ["sonya", "stages", "context"] {
            connection
                .execute(
                    "INSERT INTO projects (id, name, created_at) VALUES (?1, ?1, 1)",
                    (project,),
                )
                .await
                .unwrap();
        }
        for (room, project) in [("stages", "stages"), ("context", "context")] {
            connection
                .execute(
                    "INSERT INTO workshop_researchers (room, project_id) VALUES (?1, ?2)",
                    (room, project),
                )
                .await
                .unwrap();
        }
        connection.execute(
            "INSERT INTO sonya_scope_sessions (scope_kind, provider, session_id, created_at, updated_at) VALUES ('application', 'test-provider', ?1, 1, 1)",
            (SONYA,),
        ).await.unwrap();
        for (project, purpose, session) in [
            ("stages", "researcher-phases", STAGES),
            ("context", "researcher-context", TASKS),
        ] {
            connection.execute(
                "INSERT INTO project_sonya_sessions (project_id, provider, purpose, session_id) VALUES (?1, 'test-provider', ?2, ?3)",
                (project, purpose, session),
            ).await.unwrap();
        }
    }

    #[tokio::test]
    async fn matching_sonya_is_accepted() {
        let dir = tempfile::tempdir().unwrap();
        seed(dir.path()).await;
        let result = verify_submitter(
            projection(),
            &reader(SONYA, "chief-of-staff"),
            dir.path(),
            ExpectedSubmitter::Sonya,
        )
        .await;
        assert!(result.is_ok());
    }

    // --- bill evidence (subtask 14) ---
    #[tokio::test]
    async fn researcher_cannot_submit_room_bill_evidence() {
        use crate::workshop::bill_evidence::RoomBillEvidence;
        use crate::workshop::forwarder::expected_submitter;
        use crate::workshop::messages::WorkshopRequestPayload;
        let dir = tempfile::tempdir().unwrap();
        seed(dir.path()).await;
        let payload = WorkshopRequestPayload::SubmitRoomBillEvidence {
            room: WorkshopRoom::Stages,
            reason: "done".into(),
            evidence: RoomBillEvidence::Stages {
                project_id: "project".into(),
                ticket_id: crate::ticket::TicketId("ticket".into()),
                stage: 1,
            },
        };
        let expected = expected_submitter(&payload, dir.path())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(expected, ExpectedSubmitter::Sonya);
        assert!(matches!(
            verify_submitter(projection(), &reader(STAGES, "phase-researcher"), dir.path(), expected).await,
            Err(WorkshopError::SubmitterMismatch)
        ));
    }

    #[tokio::test]
    async fn room_award_requires_its_reserved_researcher() {
        use crate::workshop::forwarder::expected_submitter;
        use crate::workshop::messages::WorkshopRequestPayload;
        let dir = tempfile::tempdir().unwrap();
        seed(dir.path()).await;
        let payload = WorkshopRequestPayload::AwardResearcherRoomBill {
            room: WorkshopRoom::Stages,
            reason: "A meaningful action".into(),
        };
        let expected = expected_submitter(&payload, dir.path())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(expected, ExpectedSubmitter::Researcher(WorkshopRoom::Stages));
        assert!(
            verify_submitter(projection(), &reader(STAGES, "phase-researcher"), dir.path(), expected)
                .await
                .is_ok()
        );
        for (session, agent) in [
            (TASKS, "context-researcher"),
            (UNRESERVED, "phase-researcher"),
            (SONYA, "chief-of-staff"),
        ] {
            assert!(matches!(
                verify_submitter(projection(), &reader(session, agent), dir.path(), expected).await,
                Err(WorkshopError::SubmitterMismatch)
            ));
        }
        assert!(matches!(
            verify_submitter(projection(), &Unbound, dir.path(), expected).await,
            Err(WorkshopError::IdentityServiceUnavailable)
        ));
    }

    #[test]
    fn room_award_input_excludes_app_and_other_bills() {
        use crate::workshop::messages::WorkshopRequestPayload;
        assert!(
            serde_json::from_str::<WorkshopRequestPayload>(
                r#"{"AwardResearcherRoomBill":{"room":"app","reason":"done"}}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<WorkshopRequestPayload>(
                r#"{"AwardResearcherRoomBill":{"room":"bill01","reason":"done"}}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<WorkshopRequestPayload>(
                r#"{"AwardResearcherRoomBill":{"room":"bill02Approval","reason":"done"}}"#
            )
            .is_err()
        );
    }

    #[tokio::test]
    async fn matching_researcher_returns_attribution() {
        let dir = tempfile::tempdir().unwrap();
        seed(dir.path()).await;
        let attribution = verify_submitter(
            projection(),
            &reader(STAGES, "phase-researcher"),
            dir.path(),
            ExpectedSubmitter::Researcher(WorkshopRoom::Stages),
        )
        .await
        .unwrap();
        assert_eq!(attribution.session_id.as_deref(), Some(STAGES));
        assert_eq!(attribution.provider.as_deref(), Some("test-provider"));
        assert_eq!(attribution.agent.as_deref(), Some("phase-researcher"));
    }

    #[tokio::test]
    async fn green_rooms_share_the_phase_researcher() {
        let dir = tempfile::tempdir().unwrap();
        seed(dir.path()).await;
        for room in [WorkshopRoom::Tasks, WorkshopRoom::Build] {
            let attribution = verify_submitter(
                projection(),
                &reader(STAGES, "phase-researcher"),
                dir.path(),
                ExpectedSubmitter::Researcher(room),
            )
            .await
            .unwrap();
            assert_eq!(attribution.agent.as_deref(), Some("phase-researcher"));
        }
    }

    #[tokio::test]
    async fn other_room_researcher_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        seed(dir.path()).await;
        let result = verify_submitter(
            projection(),
            &reader(TASKS, "context-researcher"),
            dir.path(),
            ExpectedSubmitter::Researcher(WorkshopRoom::Stages),
        )
        .await;
        assert!(matches!(result, Err(WorkshopError::SubmitterMismatch)));
    }

    #[tokio::test]
    async fn unreserved_session_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        seed(dir.path()).await;
        let result = verify_submitter(
            projection(),
            &reader(UNRESERVED, "phase-researcher"),
            dir.path(),
            ExpectedSubmitter::Researcher(WorkshopRoom::Stages),
        )
        .await;
        assert!(matches!(result, Err(WorkshopError::SubmitterMismatch)));
    }

    #[tokio::test]
    async fn unbound_identity_reader_is_unavailable() {
        let dir = tempfile::tempdir().unwrap();
        let result = verify_submitter(projection(), &Unbound, dir.path(), ExpectedSubmitter::VerifiedAgent).await;
        assert!(matches!(result, Err(WorkshopError::IdentityServiceUnavailable)));
    }

    #[tokio::test]
    async fn proposals_and_suggestions_accept_an_unreserved_agent() {
        use crate::workshop::forwarder::expected_submitter;
        use crate::workshop::messages::WorkshopRequestPayload;
        use crate::workshop::types::{
            BuildPayload, EvidenceReference, ProjectPatch, RoomPayload, SuggestionKind, TrialSource,
        };
        let dir = tempfile::tempdir().unwrap();
        let payload = RoomPayload::Build(BuildPayload {
            payload_version: 1,
            name: "build".into(),
            steps: Vec::new(),
        });
        let requests = [
            WorkshopRequestPayload::SubmitWorkshopSuggestion {
                room: WorkshopRoom::Context,
                kind: SuggestionKind::Research,
                objective: "o".into(),
                evidence: vec![EvidenceReference::Session { session_id: "s".into() }],
                payload: None,
            },
            WorkshopRequestPayload::ProposeWorkshopTrial {
                payload,
                source: TrialSource::ProjectRoot { project_id: "p".into() },
                baseline: None,
            },
            WorkshopRequestPayload::ProposeProjectPatch {
                room: WorkshopRoom::Terrain,
                patch: ProjectPatch::Placement {
                    project_id: "p".into(),
                    target: crate::workshop::types::PlacementTarget::Stage {
                        ticket_id: "t".into(),
                        stage: 1,
                    },
                    expected_machine: None,
                    machine: None,
                },
                rationale: "improve guidance".into(),
            },
        ];
        for request in requests {
            let expected = expected_submitter(&request, dir.path())
                .await
                .unwrap()
                .unwrap();
            let attribution = verify_submitter(projection(), &reader(UNRESERVED, "builder"), dir.path(), expected)
                .await
                .unwrap();
            assert_eq!(attribution.session_id.as_deref(), Some(UNRESERVED));
            assert_eq!(attribution.provider.as_deref(), Some("test-provider"));
            assert_eq!(attribution.agent.as_deref(), Some("builder"));
        }
    }

    #[tokio::test]
    async fn stage_drafts_can_be_created_and_updated_from_either_chat() {
        use crate::workshop::forwarder::expected_submitter;
        use crate::workshop::messages::{WorkshopRequestPayload, WorkshopResponse};
        use crate::workshop::types::{ROOM_PAYLOAD_VERSION, SetPayload, StagePayload};

        let dir = tempfile::tempdir().unwrap();
        seed(dir.path()).await;
        let actor = super::actor(dir.path());
        for (session, agent) in [(STAGES, "phase-researcher"), (UNRESERVED, "builder")] {
            let mut draft_id = None;
            for name in ["Plan", "Plan and build"] {
                let payload = WorkshopRequestPayload::ProposeStageDraft {
                    draft_id,
                    request: "Draft my stages".into(),
                    shapes: vec![
                        StagePayload {
                            payload_version: ROOM_PAYLOAD_VERSION,
                            name: name.into(),
                            stages: vec![],
                            publication: None,
                        }
                        .into(),
                    ],
                    ready: false,
                    work_item_id: None,
                };
                let expected = expected_submitter(&payload, dir.path())
                    .await
                    .unwrap()
                    .unwrap();
                let attribution = verify_submitter(projection(), &reader(session, agent), dir.path(), expected)
                    .await
                    .unwrap();
                let WorkshopResponse::StageDraftProposed { draft } = actor
                    .handle_message(WorkshopRequestPayload::AttributedSubmission {
                        payload: Box::new(payload),
                        attribution,
                    })
                    .await
                    .unwrap()
                else {
                    panic!("wrong response");
                };
                let returned_id = draft.id.parse().unwrap();
                assert_eq!(*draft_id.get_or_insert(returned_id), returned_id);
                let SetPayload::Stages(shape) = &draft.shapes[0];
                assert_eq!(shape.name, name);
                assert_eq!(draft.attribution.session_id.as_deref(), Some(session));
                assert_eq!(draft.attribution.agent.as_deref(), Some(agent));
            }
        }
    }

    #[tokio::test]
    async fn trial_comparisons_still_require_the_reserved_room_researcher() {
        use crate::workshop::forwarder::expected_submitter;
        use crate::workshop::messages::WorkshopRequestPayload;
        use crate::workshop::types::ComparisonOutcome;
        use uuid::Uuid;

        let dir = tempfile::tempdir().unwrap();
        seed(dir.path()).await;
        let database = open_local_db(dir.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let trial_id = Uuid::new_v4();
        connection.execute("INSERT INTO workshop_trials (id,payload_json,payload_version,status,created_at,updated_at) VALUES (?1,'{\"room\":\"build\",\"payloadVersion\":1,\"name\":\"build\",\"steps\":[]}',1,'succeeded',1,1)", (trial_id.to_string(),)).await.unwrap();
        let payload = WorkshopRequestPayload::RecordWorkshopTrialComparison {
            trial_id,
            outcome: ComparisonOutcome::Supports,
            observed: serde_json::Value::Null,
            projected: None,
        };
        let expected = expected_submitter(&payload, dir.path())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(expected, ExpectedSubmitter::Researcher(WorkshopRoom::Build));
        assert!(matches!(
            verify_submitter(
                projection(),
                &reader(UNRESERVED, "context-researcher"),
                dir.path(),
                expected
            )
            .await,
            Err(WorkshopError::SubmitterMismatch)
        ));
    }
}

#[tokio::test]
async fn migration_applies_and_every_list_query_starts_empty() {
    let directory = tempdir().unwrap();
    apply_all_migrations(directory.path()).await.unwrap();
    let actor = actor(directory.path());
    let responses = [
        actor
            .handle_message(WorkshopRequestPayload::ListWorkshopSuggestions)
            .await
            .unwrap(),
        actor
            .handle_message(WorkshopRequestPayload::ListWorkshopTrials {})
            .await
            .unwrap(),
        actor
            .handle_message(WorkshopRequestPayload::ListWorkshopWork { room: None })
            .await
            .unwrap(),
        actor
            .handle_message(WorkshopRequestPayload::ListWorkshopLinks {
                project_id: None,
                room: None,
            })
            .await
            .unwrap(),
        actor
            .handle_message(WorkshopRequestPayload::ListWorkshopResearchers)
            .await
            .unwrap(),
    ];
    for response in responses {
        let is_empty = match response {
            WorkshopResponse::SuggestionsListed { suggestions } => suggestions.is_empty(),
            WorkshopResponse::TrialsListed { trials } => trials.is_empty(),
            WorkshopResponse::WorkListed { items } => items.is_empty(),
            WorkshopResponse::LinksListed { links } => links.is_empty(),
            WorkshopResponse::ResearchersListed { researchers } => researchers.is_empty(),
            _ => unreachable!("expected a requested list response"),
        };
        assert!(is_empty);
    }
}

// --- submissions (subtask 04) ---
mod submissions {
    use super::*;
    use crate::workshop::types::{
        Attribution, BuildPayload, ComparisonOutcome, EvidenceReference, SuggestionKind, SuggestionState,
        TrialBaseline, TrialSource, TrialStatus,
    };
    use aves::flow::FlowId;
    use serde_json::json;
    use uuid::Uuid;

    fn attribution() -> Attribution {
        Attribution {
            session_id: Some("session".into()),
            provider: Some("provider".into()),
            agent: Some("agent".into()),
        }
    }
    fn payload() -> RoomPayload {
        RoomPayload::Build(BuildPayload {
            payload_version: 1,
            name: "build".into(),
            steps: Vec::new(),
        })
    }
    fn suggestion() -> WorkshopRequestPayload {
        WorkshopRequestPayload::SubmitWorkshopSuggestion {
            room: WorkshopRoom::Context,
            kind: SuggestionKind::Research,
            objective: "improve".into(),
            evidence: vec![EvidenceReference::Session { session_id: "s".into() }],
            payload: None,
        }
    }
    fn proposal() -> WorkshopRequestPayload {
        WorkshopRequestPayload::ProposeWorkshopTrial {
            payload: payload(),
            source: TrialSource::ProjectRoot { project_id: "p".into() },
            baseline: Some(TrialBaseline {
                flow_id: FlowId(Uuid::new_v4()),
                execution_id: "e".into(),
            }),
        }
    }
    fn comparison(id: Uuid) -> WorkshopRequestPayload {
        WorkshopRequestPayload::RecordWorkshopTrialComparison {
            trial_id: id,
            outcome: ComparisonOutcome::Supports,
            observed: json!({"fact": true}),
            projected: Some(json!({"forecast": 123})),
        }
    }
    fn attributed(payload: WorkshopRequestPayload) -> WorkshopRequestPayload {
        WorkshopRequestPayload::AttributedSubmission {
            payload: Box::new(payload),
            attribution: attribution(),
        }
    }

    #[tokio::test]
    async fn submissions_require_attributed_route() {
        let dir = tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let actor = actor(dir.path());
        for request in [suggestion(), proposal(), comparison(Uuid::new_v4())] {
            assert!(matches!(
                actor.handle_message(request).await,
                Err(WorkshopError::SubmitterMismatch)
            ));
        }
    }

    #[tokio::test]
    async fn suggestion_trial_and_comparison_preserve_evidence() {
        let dir = tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let actor = actor(dir.path());
        let WorkshopResponse::SuggestionSubmitted { suggestion } = actor
            .handle_message(attributed(suggestion()))
            .await
            .unwrap()
        else {
            panic!("wrong response")
        };
        assert_eq!(suggestion.attribution, attribution());
        assert_eq!(suggestion.state, SuggestionState::Open);
        assert_eq!(suggestion.kind, SuggestionKind::Research);
        assert_eq!(
            suggestion.evidence,
            vec![EvidenceReference::Session { session_id: "s".into() }]
        );
        assert_eq!(suggestion.payload, None);
        let database = open_local_db(dir.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let WorkshopResponse::TrialProposed { trial } = actor.handle_message(attributed(proposal())).await.unwrap()
        else {
            panic!("wrong response")
        };
        assert_eq!(trial.status, TrialStatus::Pending);
        assert_eq!(trial.room, WorkshopRoom::Build);
        assert_eq!(trial.attribution, Some(attribution()));
        let trial_id = Uuid::parse_str(&trial.id).unwrap();
        assert!(matches!(
            actor.handle_message(attributed(comparison(trial_id))).await,
            Err(WorkshopError::InvalidTransition)
        ));
        connection
            .execute(
                "UPDATE workshop_trials SET status = 'succeeded', observed_json = '{\"original\":true}' WHERE id = ?1",
                (trial.id.as_str(),),
            )
            .await
            .unwrap();
        let WorkshopResponse::TrialComparisonRecorded { trial } = actor
            .handle_message(attributed(comparison(trial_id)))
            .await
            .unwrap()
        else {
            panic!("wrong response")
        };
        assert_eq!(
            trial.observed,
            Some(json!({"original": true, "researcher": {"fact": true}}))
        );
        assert_eq!(trial.projected, Some(json!({"forecast": 123})));
    }

    #[tokio::test]
    async fn suggestion_rejects_empty_evidence_and_objective() {
        let dir = tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let actor = actor(dir.path());
        let request = WorkshopRequestPayload::SubmitWorkshopSuggestion {
            room: WorkshopRoom::Context,
            kind: SuggestionKind::Research,
            objective: "".into(),
            evidence: vec![],
            payload: None,
        };
        assert!(matches!(
            actor.handle_message(attributed(request)).await,
            Err(WorkshopError::InvalidInput)
        ));
    }

    #[tokio::test]
    async fn research_suggestion_can_be_dismissed() {
        let dir = tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let actor = actor(dir.path());
        let WorkshopResponse::SuggestionSubmitted { suggestion } = actor
            .handle_message(attributed(suggestion()))
            .await
            .unwrap()
        else {
            panic!("wrong response")
        };
        actor.dismiss_suggestion(&suggestion.id).await.unwrap();
        let stored = actor.list_suggestions().await.unwrap().pop().unwrap();
        assert_eq!(stored.state, SuggestionState::Dismissed);
    }
}

// --- finished work (subtask 04) ---
mod finished_work {
    use async_trait::async_trait;
    use aves::auth::MachineIssuerId;
    use aves::flow::{FlowExecutionId, FlowId};
    use serde_json::json;
    use uuid::Uuid;

    use crate::project::{ProjectExecutionRecord, ProjectTaskView};
    use crate::ticket::{TicketDetail, TicketId, TicketReadView};
    use crate::workshop::records::{ExecutionRecords, FinishedWorkSource, Machines, is_own_record, list_finished_work};
    use crate::workshop::types::WorkshopError;

    fn machine(byte: u8) -> MachineIssuerId {
        MachineIssuerId::from(iroh::SecretKey::from_bytes(&[byte; 32]).public())
    }

    fn detail(id: &str, closed: bool) -> TicketDetail {
        let state = if closed {
            json!({"closed": {"reason": "completed"}})
        } else {
            json!("active")
        };
        serde_json::from_value(json!({
            "view": {
                "ticket": {"id": id, "projectId": "project", "title": id, "state": state, "currentStage": 0, "entries": []},
                "projectName": "Project", "gates": [], "currentFact": {"kind": "closed", "text": "closed"},
                "record": {"level": "full", "reason": null, "shape": null, "files": [], "commits": [], "scripts": null}
            },
            "stages": null, "commits": [], "current_fields": null, "current_scripts": null
        })).unwrap()
    }

    struct Fake;

    #[async_trait]
    impl FinishedWorkSource for Fake {
        async fn projects(&self) -> Result<Vec<String>, WorkshopError> {
            Ok(vec!["project".into()])
        }
        async fn machines(&self) -> Result<Machines, WorkshopError> {
            Ok(Machines {
                local: machine(1),
                peers: vec![machine(2).to_string()],
            })
        }
        async fn tickets(&self, _: &str) -> Result<Vec<TicketReadView>, WorkshopError> {
            Ok(vec![detail("finished", true).view, detail("active", false).view])
        }
        async fn ticket_detail(&self, id: TicketId) -> Result<TicketDetail, WorkshopError> {
            Ok(detail(&id.0, true))
        }
        async fn tasks(&self, _: &str) -> Result<Vec<ProjectTaskView>, WorkshopError> {
            Ok(vec![ProjectTaskView {
                flow_id: FlowId(Uuid::from_u128(1)),
                name: "task".into(),
                schedule: "* * * * *".into(),
                event_selector: None,
                source: None,
                activation_state: None,
                next_fire_at: None,
                is_active: false,
                last_result: None,
                owner_machine: None,
            }])
        }
        async fn executions(&self, _: &str) -> Result<ExecutionRecords, WorkshopError> {
            let record = |id, complete, executor| ProjectExecutionRecord {
                executor,
                flow_id: FlowId(Uuid::from_u128(1)),
                execution_id: FlowExecutionId(Uuid::from_u128(id)),
                complete,
                disposition: None,
                retention_deadline: None,
                landed_at: None,
                ticket_id: None,
                stage_number: None,
            };
            Ok(ExecutionRecords {
                records: vec![
                    record(1, true, None),
                    record(2, false, None),
                    record(3, true, Some(machine(3))),
                    record(4, true, Some(machine(2))),
                ],
                unavailable_peers: vec![],
                truncated: false,
            })
        }
    }

    #[tokio::test]
    async fn lists_only_finished_owned_ticket_and_task_jobs() {
        let projects = list_finished_work(&Fake, Some("project")).await.unwrap();
        assert_eq!(projects.len(), 1);
        assert_eq!(projects[0].tickets.len(), 1);
        assert_eq!(projects[0].tickets[0].view.ticket.id.0, "finished");
        let ids: Vec<_> = projects[0]
            .task_jobs
            .iter()
            .map(|record| record.execution_id.0)
            .collect();
        assert_eq!(ids, vec![Uuid::from_u128(1), Uuid::from_u128(4)]);
        assert!(
            list_finished_work(&Fake, Some("other"))
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn admission_requires_registered_project_and_owned_machine() {
        let machines = Machines {
            local: machine(1),
            peers: vec![machine(2).to_string()],
        };
        assert!(is_own_record(true, None, &machines));
        assert!(is_own_record(true, Some(&machine(1)), &machines));
        assert!(is_own_record(true, Some(&machine(2)), &machines));
        assert!(!is_own_record(true, Some(&machine(3)), &machines));
        assert!(!is_own_record(false, None, &machines));
    }
}

// --- researcher sessions (subtask 03) ---

mod researcher_session_tests {
    use std::path::PathBuf;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use async_trait::async_trait;
    use aves::bus::BusRpcContext;
    use corv::{DiscussError, DiscussSessionId, SessionLaunchConfig};

    use super::{
        WorkshopError, WorkshopRequestPayload, WorkshopResponse, WorkshopRoom, actor, apply_all_migrations,
        connect_database, open_local_db, tempdir,
    };
    use crate::ticket::ProjectId;
    use crate::utils::error::YachError;
    use crate::workshop::researchers::{ResearcherSessions, SessionSpec, session_error};

    struct Sessions {
        projects: AtomicUsize,
        starts: AtomicUsize,
        provider: bool,
        reject: bool,
        rootless: Option<PathBuf>,
        session: DiscussSessionId,
    }

    impl Sessions {
        fn new() -> Self {
            Self {
                projects: AtomicUsize::new(0),
                starts: AtomicUsize::new(0),
                provider: true,
                reject: false,
                rootless: None,
                session: DiscussSessionId::new(),
            }
        }
    }

    #[async_trait]
    impl ResearcherSessions for Sessions {
        async fn ensure_project(&self, _: WorkshopRoom) -> Result<ProjectId, WorkshopError> {
            self.projects.fetch_add(1, Ordering::SeqCst);
            Ok(ProjectId("researcher".into()))
        }

        async fn sonya_provider(&self) -> Result<Option<String>, WorkshopError> {
            Ok(self.provider.then(|| "provider".into()))
        }

        async fn start_session(
            &self,
            spec: SessionSpec<'_>,
            launch: &SessionLaunchConfig,
        ) -> Result<DiscussSessionId, WorkshopError> {
            self.starts.fetch_add(1, Ordering::SeqCst);
            if self.reject {
                return Err(session_error(YachError::Discuss(
                    DiscussError::SessionCliToolUnsupported,
                )));
            }
            if let Some(path) = &self.rootless {
                return crate::project::ensure_researcher_session(
                    path,
                    &BusRpcContext::unavailable(),
                    spec.room,
                    spec.project_id,
                    spec.provider,
                    launch,
                )
                .await
                .map_err(session_error);
            }
            Ok(self.session)
        }
    }

    #[tokio::test]
    async fn repeated_open_reuses_registered_project_and_session() {
        let dir = tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let sessions = Arc::new(Sessions::new());
        let actor = actor(dir.path()).with_researcher_sessions(sessions.clone());
        let first = actor
            .handle_message(WorkshopRequestPayload::OpenResearcherSession {
                room: WorkshopRoom::Stages,
            })
            .await
            .unwrap();
        let second = actor
            .handle_message(WorkshopRequestPayload::OpenResearcherSession {
                room: WorkshopRoom::Stages,
            })
            .await
            .unwrap();
        match (first, second) {
            (
                WorkshopResponse::ResearcherSessionOpened { session: a },
                WorkshopResponse::ResearcherSessionOpened { session: b },
            ) => {
                assert_eq!(a, b);
                assert_eq!(a.project_id, "researcher");
                assert_eq!(a.session_id, sessions.session.to_string());
            }
            _ => panic!("unexpected response"),
        }
        assert_eq!(sessions.projects.load(Ordering::SeqCst), 1);
        assert_eq!(sessions.starts.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn unsupported_launch_configuration_is_not_retried() {
        let dir = tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let sessions = Arc::new(Sessions {
            reject: true,
            ..Sessions::new()
        });
        let actor = actor(dir.path()).with_researcher_sessions(sessions.clone());
        assert!(matches!(
            actor
                .handle_message(WorkshopRequestPayload::OpenResearcherSession {
                    room: WorkshopRoom::Stages
                })
                .await,
            Err(WorkshopError::ResearcherDiscussUnavailable(
                DiscussError::SessionCliToolUnsupported
            ))
        ));
        assert_eq!(sessions.starts.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn validation_error_is_unavailable_without_interpreting_its_message() {
        let error = session_error(YachError::Discuss(DiscussError::Validation {
            message: "a different validation failure".into(),
        }));
        assert_eq!(error.rpc_code(), "researcher_unavailable");
        assert!(
            std::error::Error::source(&error)
                .unwrap()
                .is::<DiscussError>()
        );
        assert!(matches!(
            error,
            WorkshopError::ResearcherDiscussUnavailable(DiscussError::Validation { message })
                if message == "a different validation failure"
        ));
    }

    #[tokio::test]
    async fn missing_sonya_provider_is_unavailable_without_start() {
        let dir = tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let sessions = Arc::new(Sessions {
            provider: false,
            ..Sessions::new()
        });
        let actor = actor(dir.path()).with_researcher_sessions(sessions.clone());
        assert!(matches!(
            actor
                .handle_message(WorkshopRequestPayload::OpenResearcherSession {
                    room: WorkshopRoom::Stages
                })
                .await,
            Err(WorkshopError::ResearcherUnavailable)
        ));
        assert_eq!(sessions.starts.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn rootless_project_is_unavailable() {
        let dir = tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let database = open_local_db(dir.path()).await.unwrap();
        connect_database(&database)
            .await
            .unwrap()
            .execute(
                "INSERT INTO projects (id, name, created_at) VALUES ('researcher', 'Researcher', 1)",
                (),
            )
            .await
            .unwrap();
        let sessions = Arc::new(Sessions {
            rootless: Some(dir.path().to_path_buf()),
            ..Sessions::new()
        });
        let actor = actor(dir.path()).with_researcher_sessions(sessions);
        assert!(matches!(
            actor
                .handle_message(WorkshopRequestPayload::OpenResearcherSession {
                    room: WorkshopRoom::Stages
                })
                .await,
            Err(WorkshopError::ResearcherUnavailable)
        ));
    }
}

#[tokio::test]
async fn researcher_project_registration_is_idempotent() {
    let directory = tempdir().unwrap();
    apply_all_migrations(directory.path()).await.unwrap();
    super::super::researchers::persist_project(directory.path(), WorkshopRoom::Stages, "project-a")
        .await
        .unwrap();
    super::super::researchers::persist_project(directory.path(), WorkshopRoom::Stages, "project-b")
        .await
        .unwrap();
    assert_eq!(
        super::super::researchers::registered_project(directory.path(), WorkshopRoom::Stages)
            .await
            .unwrap()
            .as_deref(),
        Some("project-a")
    );
}

#[tokio::test]
async fn rootless_researcher_project_is_rejected_before_session_reservation() {
    let directory = tempdir().unwrap();
    apply_all_migrations(directory.path()).await.unwrap();
    let database = open_local_db(directory.path()).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    connection
        .execute(
            "INSERT INTO projects (id, name, created_at) VALUES ('researcher', 'Researcher', 1)",
            (),
        )
        .await
        .unwrap();
    let result = crate::project::ensure_researcher_session(
        directory.path(),
        &BusRpcContext::unavailable(),
        WorkshopRoom::Stages,
        "researcher",
        "provider",
        &corv::SessionLaunchConfig::default(),
    )
    .await;
    assert!(matches!(
        result,
        Err(crate::utils::error::YachError::Project(
            crate::project::ProjectError::InvalidRoot
        ))
    ));
    let mut rows = connection
        .query("SELECT COUNT(*) FROM project_sonya_sessions", ())
        .await
        .unwrap();
    assert_eq!(rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(), 0);
}

#[tokio::test]
async fn link_rows_round_trip_through_actor_queries() {
    let directory = tempdir().unwrap();
    apply_all_migrations(directory.path()).await.unwrap();
    let database = open_local_db(directory.path()).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    connection.execute("INSERT INTO workshop_work_items (id, room, current_revision, created_at) VALUES ('work-1', 'stages', 3, 10)", ()).await.unwrap();
    connection.execute("INSERT INTO workshop_links (id, work_item_id, project_id, mode, last_applied_revision, pending_revision, pending_reason, created_at, updated_at) VALUES ('link-1', 'work-1', 'project-1', 'linked', 2, 3, 'apply pending', 10, 11)", ()).await.unwrap();
    let actor = actor(directory.path());
    match actor
        .handle_message(WorkshopRequestPayload::ListWorkshopLinks {
            project_id: Some("project-1".into()),
            room: Some(WorkshopRoom::Stages),
        })
        .await
        .unwrap()
    {
        WorkshopResponse::LinksListed { links } => {
            assert_eq!(links.len(), 1);
            assert_eq!(links[0].last_applied_revision, Some(2));
            assert_eq!(links[0].current_revision, 3);
            assert_eq!(
                links[0].pending_reason,
                Some(super::super::types::ApplyFailureReason::Legacy("apply pending".into()))
            );
        }
        _ => panic!("unexpected response"),
    }
}

#[test]
fn applied_targets_round_trip_with_distinct_room_tags() {
    use crate::workshop::types::{AppliedTarget, TaskTarget, TerrainScope};
    use aves::auth::MachineIssuerId;
    use aves::flow::FlowId;
    use uuid::Uuid;

    let targets = [
        AppliedTarget::Stages { revision: 2 },
        AppliedTarget::Tasks(TaskTarget {
            task_flow_id: FlowId(Uuid::from_u128(1)),
            trigger_id: Uuid::from_u128(2),
            flow_revision: 3,
        }),
        AppliedTarget::Terrain {
            machine: MachineIssuerId::from(iroh::SecretKey::from_bytes(&[1; 32]).public()),
            scope: TerrainScope::Stages,
        },
    ];
    for (target, room) in targets.into_iter().zip(["stages", "tasks", "terrain"]) {
        let encoded = serde_json::to_value(&target).unwrap();
        assert_eq!(encoded["room"], room);
        assert_eq!(serde_json::from_value::<AppliedTarget>(encoded).unwrap(), target);
    }
}

#[test]
fn payload_decode_rejects_unknown_version() {
    let result = RoomPayload::decode(r#"{"room":"stages","payloadVersion":99,"name":null}"#);
    assert!(matches!(result, Err(WorkshopError::UnknownPayloadVersion)));
}

#[test]
fn room_payload_maps_each_room() {
    use crate::gate::GatePolicySelection;
    use crate::workshop::types::{BuildPayload, StagePayload, StageStep, TaskPayload, TerrainPayload, TerrainScope};
    use aves::flow::{FlowDefinition, FlowId};
    use serde_json::json;
    use uuid::Uuid;

    let flow = FlowDefinition {
        flow_id: FlowId(Uuid::from_u128(1)), name: "sample".into(), revision: 1,
        graph: serde_json::from_value(json!({"version":1,"root":{"type":"Leaf","node":{"node_kind":"EchoNode","id":Uuid::from_u128(2),"label":"echo","constraints":{"runtime":{},"capabilities":[]},"data_space":{"code_paths":[],"state_paths":[]},"configuration":{},"inputs":[],"outputs":[]}}})).unwrap(),
        blackboard_defaults: json!({}), editor_metadata: json!({}), automatic_enabled: false, workspace_mappings: Vec::new(),
    };
    let cases = [
        (
            RoomPayload::Stages(StagePayload {
                payload_version: 1,
                name: "stage".into(),
                stages: vec![StageStep {
                    name: None,
                    child: flow.clone(),
                    gate: GatePolicySelection::UserOpen,
                    task: StageTaskSetup::Unconfigured,
                    workbook: None,
                    global_workbooks: Vec::new(),
                    review_schema_id: None,
                    workspace: Default::default(),
                    merge_back: None,
                    commit_preparation: None,
                }],
                publication: None,
            }),
            WorkshopRoom::Stages,
        ),
        (
            RoomPayload::Tasks(TaskPayload {
                payload_version: 1,
                name: "task".into(),
                schedule: "daily".into(),
                definition: flow,
            }),
            WorkshopRoom::Tasks,
        ),
        (
            RoomPayload::Build(BuildPayload {
                payload_version: 1,
                name: "build".into(),
                steps: Vec::new(),
            }),
            WorkshopRoom::Build,
        ),
        (
            RoomPayload::Terrain(TerrainPayload {
                payload_version: 1,
                machine: aves::auth::MachineIssuerId::from(iroh::SecretKey::from_bytes(&[1; 32]).public()),
                scope: TerrainScope::Stages,
            }),
            WorkshopRoom::Terrain,
        ),
    ];
    for (payload, expected) in cases {
        assert_eq!(payload.room(), expected);
    }
}

// --- observer (subtask 05) ---

#[cfg(test)]
mod observer_tests {
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use aves::flow::{
        FlowExecutionId, FlowExecutionSnapshot, FlowExecutionStatus, FlowId, FlowInvocationKind, FlowTimestamp,
    };
    use aves::utils::database::connect_database;
    use uuid::Uuid;

    use crate::utils::database::open_local_db;
    use crate::workshop::observer::FlowCalls;
    use crate::workshop::types::WorkshopError;

    struct FakeFlowCalls {
        snapshot: FlowExecutionSnapshot,
    }

    #[async_trait::async_trait]
    impl FlowCalls for FakeFlowCalls {
        async fn active(&self) -> Result<Vec<FlowExecutionSnapshot>, WorkshopError> {
            Ok(Vec::new())
        }
        async fn terminal(&self) -> Result<Vec<FlowExecutionSnapshot>, WorkshopError> {
            Ok(vec![self.snapshot.clone()])
        }
        async fn detail(&self, _id: FlowExecutionId) -> Result<FlowExecutionSnapshot, WorkshopError> {
            Ok(self.snapshot.clone())
        }
    }

    fn terminal_snapshot(flow_id: FlowId) -> FlowExecutionSnapshot {
        FlowExecutionSnapshot {
            execution_id: FlowExecutionId(Uuid::new_v4()),
            flow_id,
            revision: 1,
            invocation_kind: FlowInvocationKind::Manual,
            status: FlowExecutionStatus::Succeeded,
            started_at: serde_json::from_str::<FlowTimestamp>("\"2026-11-09T12:00:00Z\"").unwrap(),
            completed_at: Some(serde_json::from_str::<FlowTimestamp>("\"2026-11-09T12:00:01Z\"").unwrap()),
            error: None,
        }
    }

    async fn seed_running_trial(directory: &Path, flow_id: FlowId) {
        let database = open_local_db(directory).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        connection
            .execute(
                "INSERT INTO workshop_trials (id, payload_json, payload_version, flow_id, status, created_at, updated_at) VALUES ('observer-trial', '{}', 1, ?1, 'running', 1, 1)",
                (flow_id.to_string(),),
            )
            .await
            .unwrap();
    }

    async fn stored_status(directory: &Path) -> String {
        let database = open_local_db(directory).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let mut rows = connection
            .query("SELECT status FROM workshop_trials WHERE id = 'observer-trial'", ())
            .await
            .unwrap();
        rows.next().await.unwrap().unwrap().get(0).unwrap()
    }

    #[tokio::test]
    async fn terminal_running_trial_records_evidence_and_discards_once() {
        let directory = tempfile::tempdir().unwrap();
        crate::utils::migrations::apply_all_migrations(directory.path())
            .await
            .unwrap();
        let flow_id = FlowId(Uuid::new_v4());
        seed_running_trial(directory.path(), flow_id).await;
        let actor = super::actor(directory.path());
        let snapshot = terminal_snapshot(flow_id);
        let calls = AtomicUsize::new(0);
        actor
            .record_terminal_with(snapshot.clone(), |_| {
                calls.fetch_add(1, Ordering::SeqCst);
                async { Ok(()) }
            })
            .await
            .unwrap();
        actor
            .record_terminal_with(snapshot, |_| {
                calls.fetch_add(1, Ordering::SeqCst);
                async { Ok(()) }
            })
            .await
            .unwrap();
        assert_eq!(stored_status(directory.path()).await, "succeeded");
        let database = open_local_db(directory.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let mut rows = connection
            .query(
                "SELECT flow_outcome, observed_json FROM workshop_trials WHERE id = 'observer-trial'",
                (),
            )
            .await
            .unwrap();
        let row = rows.next().await.unwrap().unwrap();
        assert_eq!(row.get::<String>(0).unwrap(), "succeeded");
        let observed: serde_json::Value = serde_json::from_str(&row.get::<String>(1).unwrap()).unwrap();
        assert_eq!(observed["status"], "succeeded");
        assert_eq!(observed["startedAt"], "2026-11-09T12:00:00Z");
        assert_eq!(observed["finishedAt"], "2026-11-09T12:00:01Z");
        assert_eq!(observed["durationMs"], 1000);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn unknown_flow_terminal_snapshot_is_ignored() {
        let directory = tempfile::tempdir().unwrap();
        crate::utils::migrations::apply_all_migrations(directory.path())
            .await
            .unwrap();
        let actor = super::actor(directory.path());
        actor
            .record_terminal(terminal_snapshot(FlowId(Uuid::new_v4())))
            .await
            .unwrap();
        assert!(matches!(actor.list_trials().await.unwrap().as_slice(), []));
    }

    #[tokio::test]
    async fn reconciliation_resolves_running_trial_from_terminal_list() {
        let directory = tempfile::tempdir().unwrap();
        crate::utils::migrations::apply_all_migrations(directory.path())
            .await
            .unwrap();
        let flow_id = FlowId(Uuid::new_v4());
        seed_running_trial(directory.path(), flow_id).await;
        let actor = super::actor(directory.path());
        let fake = FakeFlowCalls {
            snapshot: terminal_snapshot(flow_id),
        };
        let result = actor.reconcile_trials_with(&fake).await;
        assert!(result.is_err());
        assert_eq!(stored_status(directory.path()).await, "succeeded");
    }
}

// --- run trial (subtask 05) ---

#[cfg(test)]
mod run_trial_tests {
    use std::sync::{Arc, Mutex};

    use async_trait::async_trait;
    use aves::bus::BusRpcContext;
    use aves::flow::{FlowDefinition, FlowError, FlowExecutionId, FlowId};
    use aves::runtime::ServiceReader;
    use serde_json::{Value, json};
    use tokio::sync::mpsc;
    use uuid::Uuid;

    use super::super::{Actor, ActorServices};
    use crate::app::ProfileRoots;
    use crate::gate::GatePolicySelection;
    use crate::project::workspace::HandedOverProjectRoot;
    use crate::utils::{database::open_local_db, migrations::apply_all_migrations};
    use crate::workshop::{
        trials::{TrialIntent, TrialRuntime, TrialRuntimeError, trial_supports_acceptance},
        types::{ComparisonOutcome, TrialBaseline, TrialRow, TrialSource, TrialStatus, WorkshopError},
    };

    type ClaimedTrial = (Option<String>, String);

    #[derive(Default)]
    struct Calls {
        created: Vec<FlowDefinition>,
        pulses: Vec<Value>,
        starts: usize,
        active: Vec<FlowExecutionId>,
        terminal: Vec<FlowExecutionId>,
        create_error: bool,
        ambiguous: bool,
        config_dir: Option<std::path::PathBuf>,
        trial_id: Option<String>,
        observed_at_create: Option<ClaimedTrial>,
    }

    struct FakeRuntime(Mutex<Calls>);

    #[async_trait]
    impl TrialRuntime for FakeRuntime {
        async fn create_flow(&self, flow: FlowDefinition) -> Result<(), TrialRuntimeError> {
            let lookup = {
                let calls = self.0.lock().unwrap();
                calls.config_dir.clone().zip(calls.trial_id.clone())
            };
            let observed = if let Some((config_dir, trial_id)) = lookup {
                let database = open_local_db(&config_dir)
                    .await
                    .map_err(WorkshopError::from)?;
                let connection = aves::utils::database::connect_database(&database)
                    .await
                    .map_err(WorkshopError::from)?;
                let mut rows = connection
                    .query("SELECT flow_id, status FROM workshop_trials WHERE id = ?1", (trial_id,))
                    .await
                    .map_err(WorkshopError::from)?;
                let row = rows
                    .next()
                    .await
                    .map_err(WorkshopError::from)?
                    .ok_or(WorkshopError::NotFound)?;
                Some((
                    row.get(0).map_err(WorkshopError::from)?,
                    row.get(1).map_err(WorkshopError::from)?,
                ))
            } else {
                None
            };
            let mut calls = self.0.lock().unwrap();
            calls.observed_at_create = observed;
            calls.created.push(flow);
            if calls.create_error {
                Err(TrialRuntimeError::Flow(FlowError::ResponseUnavailable))
            } else {
                Ok(())
            }
        }
        async fn save_intent(&self, _: TrialIntent) -> Result<(), TrialRuntimeError> {
            Ok(())
        }
        async fn start(&self, _: FlowId, pulse: Value) -> Result<FlowExecutionId, TrialRuntimeError> {
            let mut calls = self.0.lock().unwrap();
            calls.starts += 1;
            calls.pulses.push(pulse);
            if calls.ambiguous {
                Err(TrialRuntimeError::StartAmbiguous(FlowError::ResponseUnavailable))
            } else {
                Ok(FlowExecutionId(Uuid::from_u128(77)))
            }
        }
        async fn list_active(&self, _: FlowId) -> Result<Vec<FlowExecutionId>, TrialRuntimeError> {
            Ok(self.0.lock().unwrap().active.clone())
        }
        async fn list_terminal(&self, _: FlowId) -> Result<Vec<FlowExecutionId>, TrialRuntimeError> {
            Ok(self.0.lock().unwrap().terminal.clone())
        }
        async fn project_root(&self, _: &str) -> Result<Option<HandedOverProjectRoot>, TrialRuntimeError> {
            Ok(None)
        }
    }

    fn flow() -> FlowDefinition {
        use aves::flow::FlowId;
        FlowDefinition {
            flow_id: FlowId(Uuid::from_u128(1)), name: "candidate".into(), revision: 9,
            graph: serde_json::from_value(json!({"version":1,"root":{"type":"Leaf","node":{"node_kind":"EchoNode","id":Uuid::from_u128(2),"label":"echo","constraints":{"runtime":{},"capabilities":[]},"data_space":{"code_paths":[],"state_paths":[]},"configuration":{},"inputs":[],"outputs":[]}}})).unwrap(),
            blackboard_defaults: json!({}), editor_metadata: json!({}), automatic_enabled: true, workspace_mappings: Vec::new(),
        }
    }

    async fn setup(
        payload: Value,
        source: Option<Value>,
        status: &str,
        fake: Arc<FakeRuntime>,
    ) -> (tempfile::TempDir, Actor, Uuid) {
        let directory = tempfile::tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let db = open_local_db(directory.path()).await.unwrap();
        let connection = aves::utils::database::connect_database(&db).await.unwrap();
        let id = Uuid::new_v4();
        {
            let mut calls = fake.0.lock().unwrap();
            calls.config_dir = Some(directory.path().to_path_buf());
            calls.trial_id = Some(id.to_string());
        }
        connection.execute("INSERT INTO workshop_trials (id, payload_json, payload_version, source_json, status, created_at, updated_at) VALUES (?1, ?2, 1, ?3, ?4, 1, 1)", (id.to_string(), payload.to_string(), source.map(|v| v.to_string()), status)).await.unwrap();
        let (_, requests) = mpsc::channel(1);
        let (broadcasts, _) = mpsc::channel(4);
        let (_, observer) = mpsc::channel(1);
        let actor = Actor::new_for_test(
            ProfileRoots::new(directory.path().to_path_buf(), directory.path().join("cache")),
            BusRpcContext::unavailable(),
            requests,
            broadcasts,
            ActorServices {
                user: ServiceReader::from_published_test_service(crate::user::unavailable_test_service()),
                project: ServiceReader::from_published_test_service(crate::project::unavailable_test_service()),
            },
            observer,
            fake,
        );
        (directory, actor, id)
    }

    fn stages_payload() -> Value {
        json!({"room":"stages","payloadVersion":1,"name":"stage","stages":[{"name":null,"child":flow(),"gate":GatePolicySelection::UserOpen}]})
    }
    fn source() -> Value {
        serde_json::to_value(TrialSource::RecordedLanding {
            project_id: "project".into(),
            flow_id: FlowId(Uuid::from_u128(8)),
            execution_id: Uuid::from_u128(9).to_string(),
        })
        .unwrap()
    }

    #[tokio::test]
    async fn stage_trial_claims_before_creating_revised_nonautomatic_flow() {
        let fake = Arc::new(FakeRuntime(Mutex::new(Calls::default())));
        let (dir, actor, id) = setup(stages_payload(), Some(source()), "pending", fake.clone()).await;
        let trial = actor.run_trial(id).await.unwrap();
        assert_eq!(trial.status, TrialStatus::Running);
        assert!(trial.flow_id.is_some());
        let calls = fake.0.lock().unwrap();
        let candidate = &calls.created[0];
        assert_eq!(candidate.revision, 1);
        assert!(!candidate.automatic_enabled);
        assert_ne!(candidate.flow_id.to_string(), flow().flow_id.to_string());
        assert_eq!(
            calls.observed_at_create,
            Some((Some(candidate.flow_id.to_string()), "running".into()))
        );
        drop(dir);
    }

    #[tokio::test]
    async fn task_trial_is_rejected_without_creating_a_flow() {
        let fake = Arc::new(FakeRuntime(Mutex::new(Calls::default())));
        let payload =
            json!({"room":"tasks","payloadVersion":1,"name":"task","schedule":"0 0 * * *","definition":flow()});
        let (_dir, actor, id) = setup(payload, Some(source()), "pending", fake.clone()).await;
        assert!(matches!(
            actor.run_trial(id).await,
            Err(WorkshopError::InvalidTransition)
        ));
        assert!(fake.0.lock().unwrap().created.is_empty());
    }

    #[tokio::test]
    async fn ambiguous_start_with_one_active_execution_persists_execution() {
        let execution = FlowExecutionId(Uuid::from_u128(100));
        let fake = Arc::new(FakeRuntime(Mutex::new(Calls {
            ambiguous: true,
            active: vec![execution],
            ..Calls::default()
        })));
        let (_dir, actor, id) = setup(stages_payload(), Some(source()), "pending", fake.clone()).await;
        let trial = actor.run_trial(id).await.unwrap();
        assert_eq!(trial.status, TrialStatus::Running);
        assert_eq!(trial.execution_id.as_deref(), Some(execution.to_string().as_str()));
        assert_eq!(fake.0.lock().unwrap().starts, 1);
    }

    #[tokio::test]
    async fn ambiguous_start_without_matches_becomes_uncertain() {
        let fake = Arc::new(FakeRuntime(Mutex::new(Calls {
            ambiguous: true,
            ..Calls::default()
        })));
        let (_dir, actor, id) = setup(stages_payload(), Some(source()), "pending", fake.clone()).await;
        let trial = actor.run_trial(id).await.unwrap();
        assert_eq!(trial.status, TrialStatus::Uncertain);
        assert_eq!(fake.0.lock().unwrap().starts, 1);
    }

    #[tokio::test]
    async fn create_flow_error_marks_trial_failed_with_reason() {
        let fake = Arc::new(FakeRuntime(Mutex::new(Calls {
            create_error: true,
            ..Calls::default()
        })));
        let (_dir, actor, id) = setup(stages_payload(), Some(source()), "pending", fake.clone()).await;
        let trial = actor.run_trial(id).await.unwrap();
        assert_eq!(trial.status, TrialStatus::Failed);
        assert_eq!(trial.result.unwrap()["reason"], "flow_creation_failed");
        assert_eq!(fake.0.lock().unwrap().starts, 0);
    }

    #[tokio::test]
    async fn non_pending_trial_is_rejected_without_runtime_calls() {
        let fake = Arc::new(FakeRuntime(Mutex::new(Calls::default())));
        let (_dir, actor, id) = setup(stages_payload(), Some(source()), "running", fake.clone()).await;
        assert!(matches!(
            actor.run_trial(id).await,
            Err(WorkshopError::InvalidTransition)
        ));
        let calls = fake.0.lock().unwrap();
        assert!(calls.created.is_empty());
        assert_eq!(calls.starts, 0);
    }

    #[tokio::test]
    async fn unknown_payload_version_returns_typed_error_without_runtime_calls() {
        let fake = Arc::new(FakeRuntime(Mutex::new(Calls::default())));
        let mut payload = stages_payload();
        payload["payloadVersion"] = json!(99);
        let (_dir, actor, id) = setup(payload, Some(source()), "pending", fake.clone()).await;
        assert!(matches!(
            actor.run_trial(id).await,
            Err(WorkshopError::UnknownPayloadVersion)
        ));
        let calls = fake.0.lock().unwrap();
        assert!(calls.created.is_empty());
        assert_eq!(calls.starts, 0);
    }

    // --- terrain trial (subtask 06) ---
    #[tokio::test]
    async fn terrain_without_baseline_fails_before_runtime_calls() {
        let fake = Arc::new(FakeRuntime(Mutex::new(Calls::default())));
        let payload = json!({"room":"terrain","payloadVersion":1,"machine":serde_json::to_value(iroh::SecretKey::from_bytes(&[1; 32]).public()).unwrap(),"scope":"stages"});
        let (_dir, actor, id) = setup(payload, Some(source()), "pending", fake.clone()).await;
        let trial = actor.run_trial(id).await.unwrap();
        assert_eq!(trial.status, TrialStatus::Failed);
        assert_eq!(trial.result.unwrap()["reason"], "missing_baseline");
        let calls = fake.0.lock().unwrap();
        assert!(calls.created.is_empty());
        assert_eq!(calls.starts, 0);
    }

    #[test]
    fn trial_acceptance_truth_table() {
        let make = |status, baseline, comparison| TrialRow {
            id: String::new(),
            room: crate::user::WorkshopRoom::Stages,
            payload: serde_json::from_value(stages_payload()).unwrap(),
            payload_version: 1,
            source: None,
            baseline,
            flow_id: None,
            execution_id: None,
            status,
            flow_outcome: None,
            comparison_outcome: comparison,
            result: None,
            observed: None,
            projected: None,
            attribution: None,
            created_at: 0,
            updated_at: 0,
        };
        let baseline = Some(TrialBaseline {
            flow_id: FlowId(Uuid::from_u128(1)),
            execution_id: "x".into(),
        });
        assert!(trial_supports_acceptance(&make(TrialStatus::Succeeded, None, None)));
        assert!(!trial_supports_acceptance(&make(
            TrialStatus::Succeeded,
            baseline.clone(),
            None
        )));
        assert!(trial_supports_acceptance(&make(
            TrialStatus::Succeeded,
            baseline.clone(),
            Some(ComparisonOutcome::Supports)
        )));
        assert!(!trial_supports_acceptance(&make(TrialStatus::Failed, None, None)));
    }
}

// --- readiness (subtask 04) ---
mod readiness_tests {
    use async_trait::async_trait;
    use aves::auth::MachineIssuerId;
    use aves::flow::{FlowDefinition, FlowId};
    use serde_json::json;
    use uuid::Uuid;

    use super::{actor, tempdir};
    use crate::utils::migrations::apply_all_migrations;
    use crate::workshop::readiness::ReadinessRuntime;
    use crate::workshop::types::{MissingInput, RoomPayload, TaskPayload, TrialBaseline};

    struct Fake;
    #[async_trait]
    impl ReadinessRuntime for Fake {
        async fn machine(&self, _: &MachineIssuerId) -> bool {
            false
        }
        async fn baseline(&self, _: &TrialBaseline) -> bool {
            false
        }
    }

    fn flow() -> FlowDefinition {
        FlowDefinition {
            flow_id: FlowId(Uuid::from_u128(1)),
            name: "test".into(),
            revision: 1,
            graph: serde_json::from_value(json!({"version":1,"root":{"type":"Sequence","children":[]}})).unwrap(),
            blackboard_defaults: json!({}),
            editor_metadata: json!({}),
            automatic_enabled: false,
            workspace_mappings: vec![],
        }
    }

    #[tokio::test]
    async fn missing_baseline_is_reported() {
        let dir = tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let actor = actor(dir.path());
        let baseline = TrialBaseline {
            flow_id: FlowId(Uuid::from_u128(1)),
            execution_id: Uuid::from_u128(2).to_string(),
        };
        let payload = RoomPayload::Tasks(TaskPayload {
            payload_version: 1,
            name: "task".into(),
            schedule: "0 * * * * *".into(),
            definition: flow(),
        });
        let report = actor
            .check_readiness_with(&Fake, payload, None, Some(baseline))
            .await
            .unwrap();
        assert!(report.missing.contains(&MissingInput::BaselineUnavailable));
    }

    #[tokio::test]
    async fn invalid_schedule_and_empty_graph_are_missing() {
        let dir = tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let actor = actor(dir.path());
        let payload = RoomPayload::Tasks(TaskPayload {
            payload_version: 1,
            name: "task".into(),
            schedule: "bad".into(),
            definition: flow(),
        });
        let report = actor
            .check_readiness_with(&Fake, payload, None, None)
            .await
            .unwrap();
        assert!(report.missing.contains(&MissingInput::Schedule));
        assert!(report.missing.contains(&MissingInput::Definition));
    }
}

mod stage_set_lifecycle {
    use super::*;
    use crate::gate::GatePolicySelection;
    use crate::workshop::types::{SetPayload, StagePayload, StageStep, WorkItemState};
    use aves::flow::{FlowDefinition, FlowId};
    use serde_json::json;
    use uuid::Uuid;

    fn payload() -> StagePayload {
        let child = FlowDefinition {
            flow_id: FlowId(Uuid::from_u128(1)), name: "sample".into(), revision: 1,
            graph: serde_json::from_value(json!({"version":1,"root":{"type":"Leaf","node":{"node_kind":"EchoNode","id":Uuid::from_u128(2),"label":"echo","constraints":{"runtime":{},"capabilities":[]},"data_space":{"code_paths":[],"state_paths":[]},"configuration":{},"inputs":[],"outputs":[]}}})).unwrap(),
            blackboard_defaults: json!({}), editor_metadata: json!({}), automatic_enabled: false, workspace_mappings: Vec::new(),
        };
        StagePayload {
            payload_version: 1,
            name: "Plan and build".into(),
            stages: vec![StageStep {
                name: None,
                child,
                gate: GatePolicySelection::UserOpen,
                task: StageTaskSetup::Unconfigured,
                workbook: None,
                global_workbooks: Vec::new(),
                review_schema_id: None,
                workspace: Default::default(),
                merge_back: None,
                commit_preparation: None,
            }],
            publication: None,
        }
    }

    #[test]
    fn legacy_stage_draft_shape_round_trips_without_a_tag() {
        let original = payload();
        let json = serde_json::to_string(&original).unwrap();
        let decoded: SetPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, SetPayload::Stages(original));
        assert_eq!(serde_json::to_string(&decoded).unwrap(), json);
    }

    async fn saved_set(actor: &Actor) -> Uuid {
        let WorkshopResponse::StageSetSaved { work_item_id, .. } = actor
            .handle_message(WorkshopRequestPayload::SaveStageSet {
                draft_id: None,
                work_item_id: None,
                payload: payload().into(),
                project_id: None,
            })
            .await
            .unwrap()
        else {
            panic!("wrong response");
        };
        work_item_id
    }

    async fn state(actor: &Actor, id: Uuid) -> Option<WorkItemState> {
        actor
            .list_work(Some(WorkshopRoom::Stages))
            .await
            .unwrap()
            .into_iter()
            .find(|item| item.id == id.to_string())
            .map(|item| item.state)
    }

    #[tokio::test]
    async fn a_set_moved_to_drafts_is_deleted_when_its_draft_is_dismissed() {
        let dir = tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let actor = super::actor(dir.path());
        let id = saved_set(&actor).await;

        let WorkshopResponse::StageSetMovedToDrafts { draft } = actor
            .handle_message(WorkshopRequestPayload::MoveStageSetToDrafts { work_item_id: id })
            .await
            .unwrap()
        else {
            panic!("wrong response");
        };
        assert_eq!(draft.shapes, vec![SetPayload::Stages(payload())]);
        assert_eq!(draft.work_item_id, Some(id.to_string()));
        assert_eq!(state(&actor, id).await, Some(WorkItemState::Drafted));

        actor
            .handle_message(WorkshopRequestPayload::DismissStageDraft {
                draft_id: draft.id.parse().unwrap(),
            })
            .await
            .unwrap();
        assert_eq!(state(&actor, id).await, None);
    }

    #[tokio::test]
    async fn an_archived_set_is_restored() {
        let dir = tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let actor = super::actor(dir.path());
        let id = saved_set(&actor).await;

        actor
            .handle_message(WorkshopRequestPayload::ArchiveStageSet { work_item_id: id })
            .await
            .unwrap();
        assert_eq!(state(&actor, id).await, Some(WorkItemState::Archived));
        assert!(matches!(
            actor
                .handle_message(WorkshopRequestPayload::ArchiveStageSet { work_item_id: id })
                .await,
            Err(WorkshopError::InvalidTransition)
        ));

        actor
            .handle_message(WorkshopRequestPayload::RestoreStageSet { work_item_id: id })
            .await
            .unwrap();
        assert_eq!(state(&actor, id).await, Some(WorkItemState::Active));
    }
}
