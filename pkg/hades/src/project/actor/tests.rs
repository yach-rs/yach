use std::any::TypeId;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use aves::auth::{AuthProjection, Jwt, MachineIssuerId, QualifiedOperation};
use aves::bus::BusRpcContext;
use aves::flow::{FlowDefinition, FlowId};
use aves::runtime::ServiceReader;
use aves::utils::database::connect_database;
use aves::utils::test_support::MockBus;
use corv::DiscussSessionId;
use jj_lib::config::{ConfigLayer, ConfigSource, StackedConfig};
use jj_lib::settings::UserSettings;
use serde_json::json;
use tempfile::TempDir;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinSet;
use tokio::time::timeout;
use uuid::Uuid;

use super::Actor;
use crate::app::ProfileRoots;
use crate::project::ProjectBroadcast;
use crate::project::handle::notify_scheduled_projects;
use crate::project::messages::PROJECT_REQUEST_PAYLOAD_OPERATIONS;
use crate::project::routines::{Adoption, adopt_project_task};
use crate::project::session_messaging::MessagingReads;
use crate::project::workspace::HandedOverProjectRoot;
use crate::project::{
    ProjectError, ProjectRequest, ProjectRequestPayload, SessionMessageDestination, SessionMessageReply, SonyaScope,
    TicketMessageOutcome,
};
use crate::ticket::{ProjectId, SessionStageResolution, Ticket, TicketError, TicketId};
use crate::utils::broadcast_selector::BroadcastSelector;
use crate::utils::session_attribution::UnresolvedSessionClass;
use crate::utils::session_enqueue::{EnqueueOutcome, EnqueueRefusal, SessionEligibility, SessionEnqueue};
use crate::utils::{database::open_local_db, migrations::apply_all_migrations};

struct EvidenceFixture {
    directory: TempDir,
    project: std::path::PathBuf,
    flow: aves::flow::FlowId,
    execution: aves::flow::FlowExecutionId,
    base: gix::ObjectId,
}

fn evidence_commit(
    repo: &gix::Repository,
    entries: &[(&str, &[u8])],
    parent: Option<gix::ObjectId>,
    message: &str,
    reference: &str,
) -> gix::ObjectId {
    use gix::object::tree::EntryKind;
    let mut tree = repo
        .edit_tree(gix::ObjectId::empty_tree(repo.object_hash()))
        .unwrap();
    for (path, content) in entries {
        let blob = repo.write_blob(content).unwrap().detach();
        tree.upsert(*path, EntryKind::Blob, blob).unwrap();
    }
    let tree = tree.write().unwrap().detach();
    let signature = gix::actor::SignatureRef {
        name: "Fixture".into(),
        email: "fixture@example.invalid".into(),
        time: "1700000000 +0000",
    };
    repo.commit_as(signature, signature, reference, message, tree, parent)
        .unwrap()
        .detach()
}

impl EvidenceFixture {
    async fn new() -> Self {
        use crate::project::workspace::{
            RootStore, WorkspaceCancelMode, WorkspaceIntent, WorkspaceIntentSource, WorkspaceOwner, WorkspaceOwnerKind,
        };
        let directory = tempfile::tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let project = directory.path().join("project");
        std::fs::create_dir(&project).unwrap();
        let repo = gix::init(&project).unwrap();
        let base = evidence_commit(
            &repo,
            &[("modified", b"old"), ("deleted", b"delete"), ("old-name", b"rename")],
            None,
            "base",
            "HEAD",
        );
        let flow = aves::flow::FlowId(Uuid::new_v4());
        let execution = aves::flow::FlowExecutionId(Uuid::new_v4());
        let db = open_local_db(directory.path()).await.unwrap();
        let conn = connect_database(&db).await.unwrap();
        conn.execute("INSERT INTO tickets (id, project_id, title, state, current_stage, shape_path) VALUES ('ticket', 'project', 'Ticket', '\"active\"', 1, '')", ()).await.unwrap();
        conn.execute("INSERT INTO ticket_stages (ticket_id, stage_number, definition, status, child_flow_id, execution_id) VALUES ('ticket', 1, '{}', '\"running\"', ?1, ?2)", (flow.to_string(), execution.to_string())).await.unwrap();
        WorkspaceIntent::save(
            directory.path(),
            WorkspaceIntent {
                flow_id: flow,
                project_id: Some(ProjectId("project".into())),
                source: WorkspaceIntentSource::Project {
                    root: HandedOverProjectRoot::new(&project).unwrap(),
                },
                scope: None,
                agent_identity: None,
                team: None,
                cancel_mode: WorkspaceCancelMode::Discard,
                owner: Some(WorkspaceOwner {
                    kind: WorkspaceOwnerKind::TicketStage,
                    reference: flow.to_string(),
                }),
                controller: None,
                review_parent: None,
                phase_branch: None,
            },
        )
        .await
        .unwrap();
        let root = RootStore::record(
            flow,
            execution,
            &project,
            directory.path(),
            None,
            base.to_string(),
            false,
        )
        .unwrap();
        RootStore::new(directory.path()).save(&root).await.unwrap();
        Self {
            directory,
            project,
            flow,
            execution,
            base,
        }
    }

    async fn checkpoint(&self, tip: gix::ObjectId) {
        let db = open_local_db(self.directory.path()).await.unwrap();
        let conn = connect_database(&db).await.unwrap();
        conn.execute("INSERT OR REPLACE INTO workspace_checkpoints (execution_id, change_id, commit_id) VALUES (?1, 'change', ?2)", (self.execution.to_string(), tip.to_string())).await.unwrap();
    }

    async fn capture(&self, task: &str, commit: gix::ObjectId, at: i64) {
        let db = open_local_db(self.directory.path()).await.unwrap();
        let conn = connect_database(&db).await.unwrap();
        conn.execute("INSERT INTO task_captures (task_id, execution_id, ticket_id, stage_number, capture_index, capture_commit_id, created_at) VALUES (?1, ?2, 'ticket', 1, (SELECT COUNT(*) FROM task_captures WHERE execution_id = ?2), ?3, ?4)", (task, self.execution.to_string(), commit.to_string(), at)).await.unwrap();
    }

    async fn indexed_landing(&self, tip: gix::ObjectId, capture: serde_json::Value) {
        use crate::project::types::{ProjectLanding, ProjectWorkIdentity};
        let digits = b"0123456789abcdef";
        let mut encoded = String::new();
        for byte in self.execution.to_string().bytes() {
            encoded.push(digits[(byte >> 4) as usize] as char);
            encoded.push(digits[(byte & 15) as usize] as char);
        }
        let location = self
            .directory
            .path()
            .join("job_records")
            .join([encoded, ".parquet".into()].concat());
        let location = location.to_string_lossy().into_owned();
        let landing = ProjectLanding {
            flow_id: self.flow,
            execution_id: self.execution,
            record_location: location.clone(),
            root_id: "root".into(),
            workspace_path: self.directory.path().to_path_buf(),
            work: Some(ProjectWorkIdentity {
                logical: "logical".into(),
                state: tip.to_string(),
                physical: "physical".into(),
                restart: None,
            }),
        };
        let db = open_local_db(self.directory.path()).await.unwrap();
        let conn = connect_database(&db).await.unwrap();
        conn.execute("INSERT INTO job_records (execution_id, flow_id, record_location, landing_marker, landed_at, landing_phase, landing_decision, landing_result_json, landing_capture_json, captured_project_id, captured_ticket_id, captured_stage_number) VALUES (?1, ?2, ?3, 1, 1700000000, 'done', 'accepted', ?4, ?5, 'project', 'ticket', 1)", (self.execution.to_string(), self.flow.to_string(), location, serde_json::to_string(&landing).unwrap(), capture.to_string())).await.unwrap();
    }

    async fn read(&self) -> crate::project::types::TicketFileEvidence {
        use crate::project::types::FileEvidenceAttempt;
        crate::project::workspace::read_ticket_file_evidence(
            &self.project,
            self.directory.path(),
            "project",
            "ticket",
            vec![FileEvidenceAttempt {
                stage_number: 1,
                flow_id: self.flow.to_string(),
                execution_id: self.execution.to_string(),
            }],
            Vec::new(),
        )
        .await
    }
}

#[tokio::test]
async fn file_evidence_rejects_non_uuid_capture_in_both_chain_paths() {
    use crate::project::types::ProjectFileNoteReason;
    for recovered in [false, true] {
        let fixture = EvidenceFixture::new().await;
        let repo = gix::open(&fixture.project).unwrap();
        let tip = evidence_commit(
            &repo,
            &[("file", b"work")],
            Some(fixture.base),
            "yach-task-capture-v1\n{\"ticket_id\":\"ticket\",\"stage_number\":1,\"task_id\":\"not-a-uuid\"}",
            "refs/heads/invalid",
        );
        fixture.checkpoint(tip).await;
        if recovered {
            let db = open_local_db(fixture.directory.path()).await.unwrap();
            let conn = connect_database(&db).await.unwrap();
            conn.execute("INSERT INTO task_capture_associations (ticket_id, stage_number, execution_id, landed_commit_id, head_commit_id, base_commit_id, updated_at) VALUES ('ticket', 1, ?1, ?2, ?2, ?3, 1)", (fixture.execution.to_string(), tip.to_string(), fixture.base.to_string())).await.unwrap();
        } else {
            fixture.capture("not-a-uuid", tip, 1).await;
        }
        let evidence = fixture.read().await;
        assert!(evidence.edges.is_empty());
        assert!(
            evidence
                .notes
                .iter()
                .any(|note| note.reason == ProjectFileNoteReason::UnboundRecord && note.stage_number == Some(1))
        );
    }
}

#[tokio::test]
async fn file_evidence_distinguishes_missing_checkpoint_from_unreadable_checkpoint() {
    use crate::project::types::ProjectFileNoteReason;
    let fixture = EvidenceFixture::new().await;
    assert!(fixture.read().await.notes.is_empty());
    let db = open_local_db(fixture.directory.path()).await.unwrap();
    let conn = connect_database(&db).await.unwrap();
    conn.execute("DROP TABLE workspace_checkpoints", ())
        .await
        .unwrap();
    let evidence = fixture.read().await;
    assert!(evidence.edges.is_empty());
    assert!(
        evidence
            .notes
            .iter()
            .any(|note| note.reason == ProjectFileNoteReason::RecordUnreadable && note.stage_number == Some(1))
    );
}

#[cfg(unix)]
#[tokio::test]
async fn file_evidence_refuses_redirected_object_store_paths() {
    use crate::project::types::ProjectFileNoteReason;
    use std::os::unix::fs::symlink;
    for path in ["objects", "objects/pack", "objects/info"] {
        let fixture = EvidenceFixture::new().await;
        let target = fixture.directory.path().join("outside");
        std::fs::create_dir(&target).unwrap();
        let redirected = fixture.project.join(".git").join(path);
        if redirected.exists() {
            std::fs::remove_dir_all(&redirected).unwrap();
        }
        symlink(&target, &redirected).unwrap();
        let evidence = fixture.read().await;
        assert!(evidence.changes.is_empty() && evidence.edges.is_empty());
        assert!(
            evidence
                .notes
                .iter()
                .any(|note| note.reason == ProjectFileNoteReason::UnsupportedRoot)
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn file_evidence_refuses_symlinked_loose_objects() {
    use std::os::unix::fs::symlink;

    use crate::project::types::ProjectFileNoteReason;

    for redirect_directory in [true, false] {
        let fixture = EvidenceFixture::new().await;
        let repo = gix::open(&fixture.project).unwrap();
        let tip = evidence_commit(
            &repo,
            &[("changed", b"work")],
            Some(fixture.base),
            "work",
            "refs/heads/work",
        );
        fixture.checkpoint(tip).await;
        assert!(
            fixture
                .read()
                .await
                .changes
                .iter()
                .any(|change| change.path == "changed")
        );
        drop(repo);

        let id = fixture.base.to_string();
        let fanout = fixture.project.join(".git/objects").join(&id[..2]);
        let object = fanout.join(&id[2..]);
        let target = fixture.directory.path().join("outside");
        if redirect_directory {
            std::fs::rename(&fanout, &target).unwrap();
            symlink(&target, &fanout).unwrap();
        } else {
            std::fs::rename(&object, &target).unwrap();
            symlink(&target, &object).unwrap();
        }
        let evidence = fixture.read().await;
        assert!(evidence.changes.is_empty() && evidence.edges.is_empty());
        assert!(
            evidence
                .notes
                .iter()
                .any(|note| note.reason == ProjectFileNoteReason::UnsupportedRoot)
        );
    }
}

#[tokio::test]
async fn file_evidence_finds_indexed_landing_without_ticket_stage_row() {
    let fixture = EvidenceFixture::new().await;
    let repo = gix::open(&fixture.project).unwrap();
    let tip = evidence_commit(
        &repo,
        &[("landed", b"work")],
        Some(fixture.base),
        "yach-task-capture-v1\n{\"ticket_id\":\"ticket\",\"stage_number\":1,\"task_id\":\"00000000-0000-0000-0000-000000000003\"}",
        "refs/heads/landed",
    );
    fixture.indexed_landing(tip, json!({"Captured": {"project_id":"project", "ticket_id":"ticket", "stage_number":1, "scripts":null, "schemas":{}, "values":{}}})).await;
    let db = open_local_db(fixture.directory.path()).await.unwrap();
    let conn = connect_database(&db).await.unwrap();
    conn.execute("INSERT INTO task_capture_associations (ticket_id, stage_number, execution_id, landed_commit_id, head_commit_id, base_commit_id, updated_at) VALUES ('ticket', 1, ?1, ?2, ?2, ?3, 1700000000)", (fixture.execution.to_string(), tip.to_string(), fixture.base.to_string())).await.unwrap();
    conn.execute("DELETE FROM ticket_stages WHERE ticket_id = 'ticket'", ())
        .await
        .unwrap();
    let evidence = crate::project::workspace::read_ticket_file_evidence(
        &fixture.project,
        fixture.directory.path(),
        "project",
        "ticket",
        vec![],
        Vec::new(),
    )
    .await;
    assert!(evidence.changes.iter().any(|change| change.path == "landed"
        && change.added
        && !change.current_attempt
        && change.state == crate::project::types::ProjectFileState::Completed));
    assert!(evidence.edges.iter().any(|edge| edge.path == "landed"
        && edge.task_id == "00000000-0000-0000-0000-000000000003"
        && edge.at_ms.is_none()));
    assert!(evidence.notes.is_empty());
}

#[tokio::test]
async fn file_evidence_refuses_missing_or_mismatched_landing_associations() {
    use crate::project::types::ProjectFileNoteReason;
    let fixture = EvidenceFixture::new().await;
    let repo = gix::open(&fixture.project).unwrap();
    let tip = evidence_commit(
        &repo,
        &[("landed", b"work")],
        Some(fixture.base),
        "landing",
        "refs/heads/landed",
    );
    fixture
        .indexed_landing(tip, json!({"Absent":{"reason":"Unavailable"}}))
        .await;
    let db = open_local_db(fixture.directory.path()).await.unwrap();
    let conn = connect_database(&db).await.unwrap();
    let absent = json!({"Captured":{"scripts":null,"schemas":{},"values":{}}}).to_string();
    conn.execute("UPDATE job_records SET landing_capture_json = ?1", (absent,))
        .await
        .unwrap();
    let evidence = fixture.read().await;
    assert!(evidence.changes.is_empty() && evidence.edges.is_empty());
    assert!(
        evidence
            .notes
            .iter()
            .any(|note| note.reason == ProjectFileNoteReason::AssociationAbsent)
    );
    for (project, ticket, stage) in [
        ("wrong", "ticket", 1),
        ("project", "wrong", 1),
        ("project", "ticket", 2),
    ] {
        let capture = json!({"Captured":{"project_id":project,"ticket_id":ticket,"stage_number":stage,"scripts":null,"schemas":{},"values":{}}}).to_string();
        conn.execute("UPDATE job_records SET landing_capture_json = ?1", (capture,))
            .await
            .unwrap();
        let evidence = fixture.read().await;
        assert!(evidence.changes.is_empty() && evidence.edges.is_empty());
        assert!(
            evidence
                .notes
                .iter()
                .any(|note| note.reason == ProjectFileNoteReason::UnboundRecord)
        );
    }
}

#[tokio::test]
async fn file_evidence_path_limit_keeps_verified_checkpoint_changes() {
    use crate::project::types::ProjectFileNoteReason;
    use gix::object::tree::EntryKind;
    let fixture = EvidenceFixture::new().await;
    let repo = gix::open(&fixture.project).unwrap();
    let blob = repo.write_blob(b"content").unwrap().detach();
    let mut tree = repo
        .edit_tree(gix::ObjectId::empty_tree(repo.object_hash()))
        .unwrap();
    for index in 0..4_010 {
        tree.upsert(index.to_string().as_str(), EntryKind::Blob, blob)
            .unwrap();
    }
    let tree = tree.write().unwrap().detach();
    let signature = gix::actor::SignatureRef {
        name: "Fixture".into(),
        email: "fixture@example.invalid".into(),
        time: "0 +0000",
    };
    let tip = repo
        .commit_as(
            signature,
            signature,
            "refs/heads/many",
            "checkpoint",
            tree,
            [fixture.base],
        )
        .unwrap()
        .detach();
    fixture.checkpoint(tip).await;
    let evidence = fixture.read().await;
    assert_eq!(evidence.changes.len(), 4_000);
    assert!(evidence.changes.iter().all(|change| !change.added));
    assert!(
        evidence
            .notes
            .iter()
            .any(|note| note.reason == ProjectFileNoteReason::PathBound)
    );
}

#[tokio::test]
async fn file_evidence_bounds_local_and_transferred_capture_walks() {
    use crate::project::types::ProjectFileNoteReason;
    for transferred in [false, true] {
        let fixture = EvidenceFixture::new().await;
        let repo = gix::open(&fixture.project).unwrap();
        let mut parent = fixture.base;
        for index in 0..513 {
            let task = Uuid::from_u128(index as u128 + 1).to_string();
            let identity = json!({"ticket_id":"ticket", "stage_number":1, "task_id":task}).to_string();
            let message = ["yach-task-capture-v1\n", &identity].concat();
            let commit = evidence_commit(
                &repo,
                &[("work", b"work")],
                Some(parent),
                &message,
                "refs/heads/captures",
            );
            if !transferred {
                fixture.capture(&task, commit, i64::from(index)).await;
            }
            parent = commit;
        }
        fixture.checkpoint(parent).await;
        if transferred {
            let db = open_local_db(fixture.directory.path()).await.unwrap();
            let conn = connect_database(&db).await.unwrap();
            conn.execute("INSERT INTO task_capture_associations (ticket_id, stage_number, execution_id, landed_commit_id, head_commit_id, base_commit_id, updated_at) VALUES ('ticket', 1, ?1, ?2, ?2, ?3, 1)", (fixture.execution.to_string(), parent.to_string(), fixture.base.to_string())).await.unwrap();
        }
        let evidence = fixture.read().await;
        assert!(evidence.changes.iter().any(|change| change.path == "work"));
        assert!(evidence.edges.is_empty());
        assert!(
            evidence
                .notes
                .iter()
                .any(|note| note.reason == ProjectFileNoteReason::CommitBound)
        );
    }
}

#[tokio::test]
async fn file_evidence_reads_checkpoint_changes_and_rename_without_timestamps() {
    let fixture = EvidenceFixture::new().await;
    let repo = gix::open(&fixture.project).unwrap();
    let tip = evidence_commit(
        &repo,
        &[
            ("modified", b"new"),
            ("new-name", b"rename"),
            ("binary", b"\0\xff"),
            ("added", b"added"),
        ],
        Some(fixture.base),
        "checkpoint",
        "refs/heads/checkpoint",
    );
    fixture.checkpoint(tip).await;
    let evidence = fixture.read().await;
    let paths: std::collections::BTreeMap<_, _> = evidence
        .changes
        .iter()
        .map(|c| (c.path.as_str(), c.added))
        .collect();
    assert_eq!(
        paths,
        [
            ("added", true),
            ("binary", true),
            ("deleted", false),
            ("modified", false),
            ("new-name", false),
            ("old-name", false)
        ]
        .into_iter()
        .collect()
    );
    assert!(evidence.edges.iter().all(|edge| edge.at_ms.is_none()));
    assert!(evidence.notes.is_empty());
}

#[tokio::test]
async fn file_evidence_reports_both_sides_of_pure_rename_as_changes() {
    let fixture = EvidenceFixture::new().await;
    let repo = gix::open(&fixture.project).unwrap();
    let tip = evidence_commit(
        &repo,
        &[("modified", b"old"), ("deleted", b"delete"), ("new-name", b"rename")],
        Some(fixture.base),
        "rename",
        "refs/heads/rename",
    );
    fixture.checkpoint(tip).await;
    let evidence = fixture.read().await;
    let paths: std::collections::BTreeMap<_, _> = evidence
        .changes
        .iter()
        .map(|change| (change.path.as_str(), change.added))
        .collect();
    assert_eq!(
        paths,
        [("new-name", false), ("old-name", false)]
            .into_iter()
            .collect()
    );
    assert!(evidence.notes.is_empty());
}

#[tokio::test]
async fn file_evidence_local_and_recovered_edges_have_no_time() {
    let fixture = EvidenceFixture::new().await;
    let repo = gix::open(&fixture.project).unwrap();
    let first = evidence_commit(
        &repo,
        &[("one", b"one")],
        Some(fixture.base),
        "yach-task-capture-v1\n{\"ticket_id\":\"ticket\",\"stage_number\":1,\"task_id\":\"00000000-0000-0000-0000-000000000001\"}",
        "refs/heads/first",
    );
    let second = evidence_commit(
        &repo,
        &[("one", b"one"), ("two", b"two")],
        Some(first),
        "yach-task-capture-v1\n{\"ticket_id\":\"ticket\",\"stage_number\":1,\"task_id\":\"00000000-0000-0000-0000-000000000002\"}",
        "refs/heads/second",
    );
    fixture.checkpoint(second).await;
    fixture
        .capture("00000000-0000-0000-0000-000000000001", first, 1_700_000_000_123)
        .await;
    let db = open_local_db(fixture.directory.path()).await.unwrap();
    let conn = connect_database(&db).await.unwrap();
    conn.execute("INSERT INTO task_capture_associations (ticket_id, stage_number, execution_id, landed_commit_id, head_commit_id, base_commit_id, updated_at) VALUES ('ticket', 1, ?1, ?2, ?2, ?3, 1700000000)", (fixture.execution.to_string(), second.to_string(), fixture.base.to_string())).await.unwrap();
    let evidence = fixture.read().await;
    assert!(
        evidence
            .edges
            .iter()
            .any(|edge| edge.task_id == "00000000-0000-0000-0000-000000000001"
                && edge.path == "one"
                && edge.at_ms.is_none())
    );
    assert!(
        evidence
            .edges
            .iter()
            .any(|edge| edge.task_id == "00000000-0000-0000-0000-000000000002"
                && edge.path == "two"
                && edge.at_ms.is_none())
    );
    assert!(evidence.notes.is_empty());
}

#[tokio::test]
async fn file_evidence_rejects_invalid_capture_identity_and_missing_or_disconnected_commits() {
    use crate::project::types::ProjectFileNoteReason;
    let fixture = EvidenceFixture::new().await;
    let repo = gix::open(&fixture.project).unwrap();
    let tip = evidence_commit(
        &repo,
        &[("file", b"work")],
        Some(fixture.base),
        "not a capture",
        "refs/heads/work",
    );
    fixture.checkpoint(tip).await;
    fixture
        .capture("00000000-0000-0000-0000-000000000001", tip, 123)
        .await;
    let evidence = fixture.read().await;
    assert!(evidence.changes.iter().any(|change| change.path == "file") && evidence.edges.is_empty());
    assert!(
        evidence
            .notes
            .iter()
            .any(|note| note.reason == ProjectFileNoteReason::UnboundRecord)
    );
    let db = open_local_db(fixture.directory.path()).await.unwrap();
    let conn = connect_database(&db).await.unwrap();
    for (ticket, stage, task, reference) in [
        (
            "other",
            1,
            "00000000-0000-0000-0000-000000000001",
            "refs/heads/mismatch-ticket",
        ),
        (
            "ticket",
            2,
            "00000000-0000-0000-0000-000000000001",
            "refs/heads/mismatch-stage",
        ),
        (
            "ticket",
            1,
            "00000000-0000-0000-0000-000000000002",
            "refs/heads/mismatch-task",
        ),
    ] {
        let identity = json!({"ticket_id": ticket, "stage_number": stage, "task_id": task}).to_string();
        let message = ["yach-task-capture-v1\n", &identity].concat();
        let mismatch = evidence_commit(&repo, &[("file", b"work")], Some(fixture.base), &message, reference);
        conn.execute(
            "UPDATE task_captures SET capture_commit_id = ?1 WHERE task_id = '00000000-0000-0000-0000-000000000001'",
            (mismatch.to_string(),),
        )
        .await
        .unwrap();
        let evidence = fixture.read().await;
        assert!(evidence.changes.iter().any(|change| change.path == "file") && evidence.edges.is_empty());
        assert!(
            evidence
                .notes
                .iter()
                .any(|note| note.reason == ProjectFileNoteReason::UnboundRecord)
        );
    }
    for (ticket, stage) in [("other", 1_i64), ("ticket", 2_i64)] {
        conn.execute(
            "UPDATE task_captures SET ticket_id = ?1, stage_number = ?2 WHERE task_id = '00000000-0000-0000-0000-000000000001'",
            (ticket, stage),
        )
        .await
        .unwrap();
        let evidence = fixture.read().await;
        assert!(evidence.changes.iter().any(|change| change.path == "file") && evidence.edges.is_empty());
        assert!(
            evidence
                .notes
                .iter()
                .any(|note| note.reason == ProjectFileNoteReason::UnboundRecord)
        );
    }
    conn.execute(
        "UPDATE task_captures SET ticket_id = 'ticket', stage_number = 1 WHERE task_id = '00000000-0000-0000-0000-000000000001'",
        (),
    )
    .await
    .unwrap();
    let disconnected = evidence_commit(&repo, &[("file", b"work")], None, "capture", "refs/heads/disconnected");
    conn.execute(
        "UPDATE task_captures SET capture_commit_id = ?1 WHERE task_id = '00000000-0000-0000-0000-000000000001'",
        (disconnected.to_string(),),
    )
    .await
    .unwrap();
    let evidence = fixture.read().await;
    assert!(evidence.changes.iter().any(|change| change.path == "file") && evidence.edges.is_empty());
    assert!(
        evidence
            .notes
            .iter()
            .any(|note| note.reason == ProjectFileNoteReason::BrokenChain)
    );
    conn.execute("UPDATE task_captures SET capture_commit_id = '1111111111111111111111111111111111111111' WHERE task_id = '00000000-0000-0000-0000-000000000001'", ()).await.unwrap();
    let evidence = fixture.read().await;
    assert!(evidence.changes.iter().any(|change| change.path == "file") && evidence.edges.is_empty());
    assert!(
        evidence
            .notes
            .iter()
            .any(|note| note.reason == ProjectFileNoteReason::MissingObject)
    );
}

#[tokio::test]
async fn file_evidence_continues_after_missing_tree_but_not_after_path_bound() {
    use crate::project::workspace::{RootStore, WorkspaceIntent};
    use crate::project::{FileEvidenceAttempt, ProjectFileNoteReason};
    use gix::object::tree::EntryKind;

    for limited in [false, true] {
        let fixture = EvidenceFixture::new().await;
        let repo = gix::open(&fixture.project).unwrap();
        let second_flow = aves::flow::FlowId(Uuid::new_v4());
        let second_execution = aves::flow::FlowExecutionId(Uuid::new_v4());
        let mut intent = WorkspaceIntent::load(fixture.directory.path(), fixture.flow)
            .await
            .unwrap()
            .unwrap();
        intent.flow_id = second_flow;
        intent.owner.as_mut().unwrap().reference = second_flow.to_string();
        WorkspaceIntent::save(fixture.directory.path(), intent)
            .await
            .unwrap();
        let root = RootStore::record(
            second_flow,
            second_execution,
            &fixture.project,
            fixture.directory.path(),
            None,
            fixture.base.to_string(),
            false,
        )
        .unwrap();
        RootStore::new(fixture.directory.path())
            .save(&root)
            .await
            .unwrap();
        let second_tip = evidence_commit(
            &repo,
            &[("later", b"work")],
            Some(fixture.base),
            "checkpoint",
            "refs/heads/later",
        );
        let db = open_local_db(fixture.directory.path()).await.unwrap();
        let conn = connect_database(&db).await.unwrap();
        conn.execute("INSERT INTO ticket_stages (ticket_id, stage_number, definition, status, child_flow_id, execution_id) VALUES ('ticket', 2, '{}', '\"running\"', ?1, ?2)", (second_flow.to_string(), second_execution.to_string())).await.unwrap();
        conn.execute(
            "INSERT INTO workspace_checkpoints (execution_id, change_id, commit_id) VALUES (?1, 'change', ?2)",
            (second_execution.to_string(), second_tip.to_string()),
        )
        .await
        .unwrap();
        if limited {
            let blob = repo.write_blob(b"work").unwrap().detach();
            let mut tree = repo
                .edit_tree(gix::ObjectId::empty_tree(repo.object_hash()))
                .unwrap();
            for index in 0..4_010 {
                tree.upsert(index.to_string().as_str(), EntryKind::Blob, blob)
                    .unwrap();
            }
            let signature = gix::actor::SignatureRef {
                name: "Fixture".into(),
                email: "fixture@example.invalid".into(),
                time: "0 +0000",
            };
            let tip = repo
                .commit_as(
                    signature,
                    signature,
                    "refs/heads/limited",
                    "checkpoint",
                    tree.write().unwrap().detach(),
                    [fixture.base],
                )
                .unwrap()
                .detach();
            fixture.checkpoint(tip).await;
        } else {
            conn.execute("INSERT INTO workspace_checkpoints (execution_id, change_id, commit_id) VALUES (?1, 'change', '1111111111111111111111111111111111111111')", (fixture.execution.to_string(),)).await.unwrap();
        }
        let attempts = vec![
            FileEvidenceAttempt {
                stage_number: 1,
                flow_id: fixture.flow.to_string(),
                execution_id: fixture.execution.to_string(),
            },
            FileEvidenceAttempt {
                stage_number: 2,
                flow_id: second_flow.to_string(),
                execution_id: second_execution.to_string(),
            },
        ];
        let evidence = crate::project::workspace::read_ticket_file_evidence(
            &fixture.project,
            fixture.directory.path(),
            "project",
            "ticket",
            attempts,
            Vec::new(),
        )
        .await;
        assert_eq!(evidence.changes.iter().any(|change| change.path == "later"), !limited);
        let reason = if limited {
            ProjectFileNoteReason::PathBound
        } else {
            ProjectFileNoteReason::MissingObject
        };
        assert!(
            evidence
                .notes
                .iter()
                .any(|note| note.reason == reason && note.stage_number == Some(1))
        );
    }
}

#[tokio::test]
async fn file_evidence_refuses_mismatched_current_stage_bindings() {
    use crate::project::types::{FileEvidenceAttempt, ProjectFileNoteReason};
    let fixture = EvidenceFixture::new().await;
    let repo = gix::open(&fixture.project).unwrap();
    let tip = evidence_commit(
        &repo,
        &[("file", b"work")],
        Some(fixture.base),
        "checkpoint",
        "refs/heads/work",
    );
    fixture.checkpoint(tip).await;
    let good = FileEvidenceAttempt {
        stage_number: 1,
        flow_id: fixture.flow.to_string(),
        execution_id: fixture.execution.to_string(),
    };
    let wrong_flow = FileEvidenceAttempt {
        flow_id: Uuid::new_v4().to_string(),
        ..good.clone()
    };
    let wrong_execution = FileEvidenceAttempt {
        execution_id: Uuid::new_v4().to_string(),
        ..good.clone()
    };
    let wrong_stage = FileEvidenceAttempt {
        stage_number: 2,
        ..good.clone()
    };
    for attempt in [wrong_flow, wrong_execution, wrong_stage] {
        let evidence = crate::project::workspace::read_ticket_file_evidence(
            &fixture.project,
            fixture.directory.path(),
            "project",
            "ticket",
            vec![attempt],
            Vec::new(),
        )
        .await;
        assert!(evidence.changes.is_empty() && evidence.edges.is_empty());
        assert!(
            evidence
                .notes
                .iter()
                .any(|note| note.reason == ProjectFileNoteReason::UnboundRecord)
        );
    }
    for (project, ticket) in [("wrong", "ticket"), ("project", "wrong")] {
        let evidence = crate::project::workspace::read_ticket_file_evidence(
            &fixture.project,
            fixture.directory.path(),
            project,
            ticket,
            vec![good.clone()],
            Vec::new(),
        )
        .await;
        assert!(evidence.changes.is_empty() && evidence.edges.is_empty());
        assert!(
            evidence
                .notes
                .iter()
                .any(|note| note.reason == ProjectFileNoteReason::UnboundRecord)
        );
    }
}

#[tokio::test]
async fn file_evidence_bounds_candidates_and_keeps_prior_notes() {
    use crate::project::types::{FileEvidenceAttempt, ProjectFileNoteReason};
    use crate::project::workspace::read_ticket_file_evidence;

    let directory = tempfile::tempdir().unwrap();
    apply_all_migrations(directory.path()).await.unwrap();
    let project = directory.path().join("project");
    std::fs::create_dir(&project).unwrap();
    gix::init(&project).unwrap();
    let attempts = (0..129)
        .map(|stage_number| FileEvidenceAttempt {
            stage_number,
            flow_id: "invalid-flow".into(),
            execution_id: "invalid-execution".into(),
        })
        .collect();

    let evidence =
        read_ticket_file_evidence(&project, directory.path(), "project", "ticket", attempts, Vec::new()).await;

    assert!(evidence.changes.is_empty());
    assert!(evidence.edges.is_empty());
    assert_eq!(
        evidence
            .notes
            .iter()
            .filter(|note| note.reason == ProjectFileNoteReason::AttemptBound)
            .count(),
        1
    );
    assert_eq!(
        evidence
            .notes
            .iter()
            .filter(|note| note.reason == ProjectFileNoteReason::UnboundRecord)
            .count(),
        128
    );
    assert!(
        evidence
            .notes
            .iter()
            .any(|note| note.reason == ProjectFileNoteReason::UnboundRecord && note.stage_number == Some(0))
    );
}

#[tokio::test]
async fn file_evidence_rejects_unsupported_project_root() {
    use crate::project::types::ProjectFileNoteReason;
    use crate::project::workspace::read_ticket_file_evidence;

    let directory = tempfile::tempdir().unwrap();
    let evidence = read_ticket_file_evidence(
        directory.path(),
        directory.path(),
        "project",
        "ticket",
        vec![],
        Vec::new(),
    )
    .await;

    assert!(evidence.changes.is_empty());
    assert!(evidence.edges.is_empty());
    assert_eq!(evidence.notes.len(), 1);
    assert_eq!(evidence.notes[0].reason, ProjectFileNoteReason::UnsupportedRoot);
    assert_eq!(evidence.notes[0].stage_number, None);
}

#[test]
fn hello_world_readiness_requires_live_session_and_no_launch_failure() {
    use crate::ticket::{
        EntryStatus, HELLO_WORLD_CREATION_KEY, InteractiveSessionState, LaunchFailure, hello_world_ready,
    };

    let mut ticket: Ticket = serde_json::from_value(json!({
        "id": "hello", "projectId": "project", "title": "Hello World",
        "creationKey": HELLO_WORLD_CREATION_KEY, "justDoIt": true,
        "state": "active", "currentStage": 1,
        "entries": [{
            "stageNumber": 1,
            "definition": {"stage": {"stage": {
                "child": {"interactive": {"config": {"provider": "test"}}},
                "gate": "userOpen"
            }}},
            "status": "running", "childFlowId": null, "executionId": null,
            "sessionId": null, "sessionState": "ready"
        }]
    }))
    .unwrap();
    assert!(hello_world_ready(&ticket));
    ticket.entries[0].session_state = Some(InteractiveSessionState::UnknownInterrupted);
    assert!(!hello_world_ready(&ticket));
    ticket.entries[0].session_state = Some(InteractiveSessionState::Ready);
    ticket.entries[0].status = EntryStatus::LaunchFailed;
    assert!(!hello_world_ready(&ticket));
    ticket.entries[0].status = EntryStatus::Running;
    ticket.entries[0].launch_failure = Some(LaunchFailure::StartRejected);
    assert!(!hello_world_ready(&ticket));
    ticket.entries[0].launch_failure = None;
    ticket.creation_key = None;
    assert!(!hello_world_ready(&ticket));
    ticket.creation_key = Some(HELLO_WORLD_CREATION_KEY.to_owned());
    ticket.just_do_it = false;
    assert!(!hello_world_ready(&ticket));
}

async fn received_change_fixture() -> (TempDir, crate::coordination::ChangeRecord, BusRpcContext, MockBus) {
    use crate::coordination::{ChangeRecord, ChangeRegistered, EnvelopeRef};
    use aves::coordination::{BlobHash, DomainId, Height, MachineId, RecordHash, UserId};
    use aves::machine::{ContentEnvelope, ContentHash};
    let dir = TempDir::new().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let machine = MachineIssuerId::from(iroh::SecretKey::from_bytes(&[19; 32]).public());
    let hash = blake3::hash(b"ciphertext");
    let envelope = ContentEnvelope {
        signer: machine.clone(),
        recipient: machine.clone(),
        ciphertext_hash: ContentHash((*hash.as_bytes()).into()),
        encapsulated_key: [0; 32],
        wrapped_key: vec![0; 48],
        signature: [0; 64],
    };
    let bytes = serde_json::to_vec(&envelope).unwrap();
    let envelope_hash = blake3::hash(&bytes);
    let domain = DomainId([1; 32]);
    let id = Uuid::new_v4();
    let publisher = MachineId(*machine.public_key().as_bytes());
    let record = ChangeRecord {
        change: ChangeRegistered {
            domain,
            owner: UserId([2; 32]),
            publisher,
            change_id: *id.as_bytes(),
            blob: BlobHash(*hash.as_bytes()),
            format_version: 1041,
            envelopes: vec![EnvelopeRef {
                target_machine: publisher,
                certificate_revision: 1,
                envelope_reference: envelope_hash.to_hex().to_string(),
                envelope_digest: RecordHash(*envelope_hash.as_bytes()),
            }],
        },
        height: Height(42),
    };
    let database = open_local_db(dir.path()).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    let domain_json = serde_json::to_string(&domain).unwrap();
    connection.execute("INSERT INTO received_changes (collective_domain_id, change_id, descriptor, envelopes, committed_height, pin_name, cache_state) VALUES (?1, ?2, ?3, ?4, 42, 'pin', 'ready')", (domain_json, id.to_string(), serde_json::to_vec(&record).unwrap(), serde_json::to_vec(&vec![envelope]).unwrap())).await.unwrap();
    let (sender, bus) = MockBus::new(8);
    let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("received-change-test".into()));
    (dir, record, context, bus)
}

#[tokio::test]
async fn received_change_rejects_tampered_ciphertext_before_decrypt() {
    use crate::coordination::{
        YachCoordinationDomain as CoordinationDomain, YachCoordinationRequest as CoordinationRequest,
        YachCoordinationResponse as CoordinationResponse,
    };
    use aves::machine::{
        MachineDomain,
        messages::{MachineRequest, MachineRequestPayload, MachineResponse},
    };
    let (dir, record, context, mut bus) = received_change_fixture().await;
    let open = crate::project::received_changes::open(
        dir.path(),
        &context,
        None,
        record.change.domain,
        Uuid::from_bytes(record.change.change_id),
    );
    let responder = async {
        let request = bus
            .expect_request::<CoordinationDomain, CoordinationRequest>(Duration::from_secs(5))
            .await;
        request
            .reply_to
            .send(Ok(CoordinationResponse::Changes {
                records: vec![record.clone()],
            }))
            .unwrap();
        let request = bus
            .expect_request::<MachineDomain, MachineRequest>(Duration::from_secs(5))
            .await;
        assert!(matches!(request.payload, MachineRequestPayload::ReadContent { .. }));
        request
            .reply_to
            .send(Ok(MachineResponse::ContentBytes {
                bytes: b"tampered".to_vec(),
            }))
            .unwrap();
    };
    let (result, ()) = tokio::join!(open, responder);
    assert!(matches!(result, Err(ProjectError::SharedRecordMismatch)));
    bus.assert_no_request(Duration::from_millis(20)).await;
}

#[tokio::test]
async fn received_change_rejects_wrong_artifact_identity_after_decrypt() {
    use crate::coordination::{
        YachCoordinationDomain as CoordinationDomain, YachCoordinationRequest as CoordinationRequest,
        YachCoordinationResponse as CoordinationResponse,
    };
    use crate::ticket::archive_artifact::collaborator::{CollaboratorArtifact, encode};
    use arrow::datatypes::Schema;
    use arrow::record_batch::RecordBatch;
    use aves::machine::{
        MachineDomain,
        messages::{MachineRequest, MachineRequestPayload, MachineResponse},
    };
    use parquet::arrow::{ArrowWriter, arrow_reader::ParquetRecordBatchReaderBuilder};
    use std::sync::Arc;

    let value = CollaboratorArtifact {
        project_id: "project".into(),
        ticket_id: "ticket".into(),
        title: "Title".into(),
        patches: Vec::new(),
        accepted_tree: None,
        tasks: Vec::new(),
        documents: Vec::new(),
    };
    let bytes = encode(&value).unwrap();
    let mut file = tempfile::tempfile().unwrap();
    std::io::Write::write_all(&mut file, &bytes).unwrap();
    let mut reader = ParquetRecordBatchReaderBuilder::try_new(file)
        .unwrap()
        .build()
        .unwrap();
    let batch = reader.next().unwrap().unwrap();
    let original = batch.schema();
    let mut metadata = original.metadata().clone();
    metadata.insert(
        "yach.collaborator_archive.ticket_id".to_owned(),
        "other-ticket".to_owned(),
    );
    let schema = Arc::new(Schema::new_with_metadata(original.fields().clone(), metadata));
    let batch = RecordBatch::try_new(schema.clone(), batch.columns().to_vec()).unwrap();
    let mut plaintext = Vec::new();
    let mut writer = ArrowWriter::try_new(&mut plaintext, schema, None).unwrap();
    writer.write(&batch).unwrap();
    writer.close().unwrap();

    let (dir, record, context, mut bus) = received_change_fixture().await;
    let open = crate::project::received_changes::open(
        dir.path(),
        &context,
        None,
        record.change.domain,
        Uuid::from_bytes(record.change.change_id),
    );
    let responder = async {
        let request = bus
            .expect_request::<CoordinationDomain, CoordinationRequest>(Duration::from_secs(5))
            .await;
        request
            .reply_to
            .send(Ok(CoordinationResponse::Changes {
                records: vec![record.clone()],
            }))
            .unwrap();
        let request = bus
            .expect_request::<MachineDomain, MachineRequest>(Duration::from_secs(5))
            .await;
        assert!(matches!(request.payload, MachineRequestPayload::ReadContent { .. }));
        request
            .reply_to
            .send(Ok(MachineResponse::ContentBytes {
                bytes: b"ciphertext".to_vec(),
            }))
            .unwrap();
        let request = bus
            .expect_request::<MachineDomain, MachineRequest>(Duration::from_secs(5))
            .await;
        assert!(matches!(request.payload, MachineRequestPayload::DecryptContent { .. }));
        request
            .reply_to
            .send(Ok(MachineResponse::ContentDecrypted { plaintext }))
            .unwrap();
    };
    let (result, ()) = tokio::join!(open, responder);
    assert!(result.is_err());
}

#[tokio::test]
async fn received_change_list_keeps_cached_rows_without_a_peer() {
    use crate::coordination::{ChangeRecord, ChangeRegistered};
    use crate::project::received_changes;
    use crate::project::shared_records::ReceivedCacheState;
    use aves::coordination::{BlobHash, DomainId, Height, MachineId, UserId};

    let dir = TempDir::new().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let database = open_local_db(dir.path()).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    let domain = DomainId([1; 32]);
    let owner = UserId([2; 32]);
    let domain_json = serde_json::to_string(&domain).unwrap();
    let owner_json = serde_json::to_string(&owner).unwrap();
    connection
        .execute(
            "INSERT INTO projects (id, name, created_at) VALUES ('p', 'Project', 1)",
            (),
        )
        .await
        .unwrap();
    connection.execute("INSERT INTO project_collective_bindings (project_id, collective_domain_id, owner_user_id, genesis_fingerprint, enabled_state) VALUES ('p', ?1, ?2, 'fixture', 'enabled')", (domain_json.as_str(), owner_json.as_str())).await.unwrap();
    let id = Uuid::new_v4();
    let record = ChangeRecord {
        change: ChangeRegistered {
            domain,
            owner,
            publisher: MachineId([3; 32]),
            change_id: *id.as_bytes(),
            blob: BlobHash([4; 32]),
            format_version: 1041,
            envelopes: Vec::new(),
        },
        height: Height(42),
    };
    let descriptor = serde_json::to_vec(&record).unwrap();
    connection.execute("INSERT INTO received_changes (collective_domain_id, change_id, descriptor, envelopes, committed_height, pin_name, cache_state) VALUES (?1, ?2, ?3, ?4, 42, 'pin', 'pending')", (domain_json.as_str(), id.to_string(), descriptor, &b"[]"[..])).await.unwrap();
    let (_sender, requests) = mpsc::channel(4);
    let (broadcasts, _receiver) = mpsc::channel(4);
    let mut actor = Actor::new(
        ProfileRoots::new(dir.path().to_path_buf(), dir.path().join("cache")),
        fixture_settings(),
        requests,
        broadcasts,
        ServiceReader::from_published_test_service(crate::ticket::unavailable_test_service()),
        BusRpcContext::unavailable(),
    );
    let (reply_to, reply) = oneshot::channel();
    let mut captures = JoinSet::new();
    let mut reads = JoinSet::new();
    let mut attaches = JoinSet::new();
    actor
        .handle_message(
            ProjectRequest {
                payload: ProjectRequestPayload::ListReceivedChanges { project_id: "p".into() },
                reply_to,
            },
            &mut captures,
            &mut reads,
            &mut attaches,
        )
        .await;
    let crate::project::ProjectResponse::ReceivedChangesListed { changes } = reply.await.unwrap().unwrap() else {
        panic!("expected changes")
    };
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].change_id, id);
    assert_eq!(changes[0].last_committed_height, 42);
    assert!(matches!(changes[0].cache_state, ReceivedCacheState::Pending));
    assert!(changes[0].unseen);
    received_changes::dismiss(dir.path(), "p", id)
        .await
        .unwrap();
    let changes = received_changes::list(dir.path(), &BusRpcContext::unavailable(), None, "p")
        .await
        .unwrap();
    assert!(!changes[0].unseen);

    let mut wrong_version = record;
    wrong_version.change.format_version = 6;
    let descriptor = serde_json::to_vec(&wrong_version).unwrap();
    connection
        .execute(
            "UPDATE received_changes SET descriptor = ?1 WHERE collective_domain_id = ?2 AND change_id = ?3",
            (descriptor, domain_json.as_str(), id.to_string()),
        )
        .await
        .unwrap();
    assert!(matches!(
        received_changes::open(dir.path(), &BusRpcContext::unavailable(), None, domain, id).await,
        Err(ProjectError::SharedRecordMismatch)
    ));
}

#[test]
fn change_recovery_marks_commit_only_after_observation() {
    use crate::project::workspace::change_registration::{ChangeAction, change_action};
    use aves::coordination::Height;
    use aves::coordination::messages::SubmissionStatus;

    assert_eq!(change_action(&SubmissionStatus::Absent), ChangeAction::Submit);
    assert_eq!(change_action(&SubmissionStatus::Pending), ChangeAction::Wait);
    assert_eq!(
        change_action(&SubmissionStatus::Committed { height: Height(1) }),
        ChangeAction::Commit
    );
}

#[tokio::test]
async fn unhosted_chain_preserves_unsigned_private_registration() {
    use crate::project::workspace::YachWorkspaceHook;
    use aves::coordination::DomainId;

    let temp = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let database = open_local_db(temp.path()).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    connection.execute("INSERT INTO tickets(id, project_id, title, state, current_stage, shape_path) VALUES ('ticket', 'project', 'fixture', 'completed', 1, 'shape')", ()).await.unwrap();
    let id = Uuid::new_v4().to_string();
    let domain = serde_json::to_string(&DomainId([1; 32])).unwrap();
    connection.execute("INSERT INTO ticket_archive_changes(change_id, ticket_id, kind, content_digest, domain, descriptor, blob_hash, format_version) VALUES (?1, 'ticket', 'private', 'digest', ?2, NULL, 'blob', 1)", (id.as_str(), domain.as_str())).await.unwrap();
    let hook = YachWorkspaceHook::new(temp.path().to_path_buf(), fixture_settings());
    hook.reconcile_change_registrations().await.unwrap();
    let mut rows = connection
        .query(
            "SELECT state, descriptor, signed_bytes, event_id FROM ticket_archive_changes WHERE change_id = ?1",
            (id.as_str(),),
        )
        .await
        .unwrap();
    let row = rows.next().await.unwrap().unwrap();
    assert_eq!(row.get::<String>(0).unwrap(), "none");
    assert!(row.get::<Option<String>>(1).unwrap().is_none());
    assert!(row.get::<Option<Vec<u8>>>(2).unwrap().is_none());
    assert!(row.get::<Option<String>>(3).unwrap().is_none());
}

struct ChangeTestSigner(std::sync::atomic::AtomicUsize);

#[async_trait::async_trait]
impl crate::coordination::YachCoordinationSudoService for ChangeTestSigner {
    async fn sign_machine_record(
        &self,
        input: crate::coordination::SignMachineRecordTypedInput,
    ) -> Result<crate::coordination::CoordinationSigned, crate::coordination::YachCoordinationError> {
        use crate::coordination::SignableMachineRecord;
        use aves::coordination::{CoordinationEventId, PublicKey, SignedBody};
        self.0.fetch_add(1, Ordering::SeqCst);
        let SignableMachineRecord::ChangeRegistered(body) = input.record else {
            panic!("unexpected record")
        };
        Ok(crate::coordination::CoordinationSigned {
            signed_bytes: serde_json::to_vec(&SignedBody {
                body,
                signer: PublicKey([7; 32]),
                sig: [8; 64],
            })
            .unwrap(),
            event_id: CoordinationEventId::from_bytes([9; 32]),
        })
    }
}

async fn exercise_change_recovery(observe_commit: bool) {
    use crate::coordination::ChangeRegistered;
    use crate::coordination::{YachCoordinationRequest, YachCoordinationRequestPayload, YachCoordinationResponse};
    use crate::project::workspace::YachWorkspaceHook;
    use aves::coordination::messages::{
        CoordinationRequest, CoordinationRequestPayload, CoordinationResponse, SubmissionStatus,
    };
    use aves::coordination::{BlobHash, CoordinationEventId, DomainId, Height, MachineId, SignedBody, UserId};

    let temp = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let db = open_local_db(temp.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    connection.execute("INSERT INTO tickets(id, project_id, title, state, current_stage, shape_path) VALUES ('change-test', 'project', 'fixture', 'completed', 1, 'shape')", ()).await.unwrap();
    let domain = DomainId([1; 32]);
    let id = Uuid::new_v4();
    let record = ChangeRegistered {
        domain,
        owner: UserId([2; 32]),
        publisher: MachineId([3; 32]),
        change_id: *id.as_bytes(),
        blob: BlobHash([4; 32]),
        format_version: 1,
        envelopes: vec![],
    };
    let (sender, mut bus) = MockBus::new(8);
    let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("change-test".into()));
    let signer = Arc::new(ChangeTestSigner(std::sync::atomic::AtomicUsize::new(0)));
    let hook = YachWorkspaceHook::new(temp.path().to_path_buf(), fixture_settings());
    hook.set_execution_chain(
        context,
        ServiceReader::from_published_test_service(signer.clone()),
        ServiceReader::from_published_test_service(crate::enclave::certificate_anchor_test_service(domain)),
    );
    hook.register_change("change-test", "collaborator", "digest", &record)
        .await
        .unwrap();
    let id_text = id.to_string();
    let server_id = id_text.clone();
    let server = tokio::spawn(async move {
        let mut previous: Option<Vec<u8>> = None;
        let rounds = if observe_commit { 3 } else { 2 };
        for round in 0..rounds {
            let envelope = bus.recv_request().await.unwrap();
            let request = envelope
                .test_downcast::<CoordinationRequest>()
                .ok()
                .unwrap();
            assert!(matches!(
                request.payload,
                CoordinationRequestPayload::GetSubmissionStatus { .. }
            ));
            let status = if observe_commit && round == 2 {
                SubmissionStatus::Committed { height: Height(1) }
            } else {
                SubmissionStatus::Absent
            };
            request
                .reply_to
                .send(Ok(CoordinationResponse::SubmissionStatus { status }))
                .unwrap();
            if observe_commit && round == 2 {
                break;
            }
            let envelope = bus.recv_request().await.unwrap();
            let request = envelope
                .test_downcast::<YachCoordinationRequest>()
                .ok()
                .unwrap();
            let YachCoordinationRequestPayload::SubmitChangeRegistered { record, .. } = request.payload else {
                panic!("expected submit")
            };
            let bytes = serde_json::to_vec(&record).unwrap();
            let mut rows = connection
                .query(
                    "SELECT signed_bytes, event_id, state FROM ticket_archive_changes WHERE change_id = ?1",
                    (server_id.as_str(),),
                )
                .await
                .unwrap();
            let row = rows.next().await.unwrap().unwrap();
            let persisted: Vec<u8> = row.get(0).unwrap();
            let event: String = row.get(1).unwrap();
            assert_eq!(persisted, bytes);
            assert_eq!(
                serde_json::from_str::<CoordinationEventId>(&event).unwrap(),
                CoordinationEventId::from_bytes([9; 32])
            );
            assert_ne!(row.get::<String>(2).unwrap(), "committed");
            if let Some(previous) = &previous {
                assert_eq!(&bytes, previous);
            }
            let decoded: SignedBody<ChangeRegistered> = serde_json::from_slice(&persisted).unwrap();
            assert_eq!(decoded, record);
            previous = Some(bytes);
            request
                .reply_to
                .send(Ok(YachCoordinationResponse::TransactionSubmitted {
                    event_id: CoordinationEventId::from_bytes([9; 32]),
                }))
                .unwrap();
        }
    });
    hook.reconcile_change_registrations().await.unwrap();
    hook.reconcile_change_registrations().await.unwrap();
    if observe_commit {
        hook.reconcile_change_registrations().await.unwrap();
    }
    server.await.unwrap();
    assert_eq!(signer.0.load(Ordering::SeqCst), 1);
    let connection = connect_database(&db).await.unwrap();
    let mut rows = connection
        .query(
            "SELECT state FROM ticket_archive_changes WHERE change_id = ?1",
            (id_text.as_str(),),
        )
        .await
        .unwrap();
    let state: String = rows.next().await.unwrap().unwrap().get(0).unwrap();
    assert_eq!(state, if observe_commit { "committed" } else { "pending-commit" });
}

#[tokio::test]
async fn change_signature_is_durable_before_submit_and_reused() {
    exercise_change_recovery(false).await;
}

#[tokio::test]
async fn change_is_committed_only_after_chain_observes_commit() {
    exercise_change_recovery(true).await;
}

struct PromotionMock {
    source_error: Option<kea::KnowledgeError>,
    target_error: Option<kea::KnowledgeError>,
    created: std::sync::Mutex<Vec<kea::VaultCreateKnowledgeRequest>>,
}

#[async_trait::async_trait]
impl crate::project::promotion::PromotionVaults for PromotionMock {
    async fn get(
        &self,
        _: &str,
        _: crate::project::ProjectVaultSelection,
        _: String,
    ) -> Result<kea::VaultKnowledge, crate::project::ProjectError> {
        if let Some(error) = &self.source_error {
            return Err(error.clone().into());
        }
        Ok(kea::VaultKnowledge {
            backend_id: "folder/note.md".into(),
            path: "folder/note.md".into(),
            title: "Note".into(),
            content: "body".into(),
            content_type: kea::KnowledgeContentType::Markdown,
            frontmatter: serde_json::from_value(json!({"key": "value"})).unwrap(),
            tags: vec!["tag".into()],
            created_at: None,
            updated_at: None,
        })
    }

    async fn create(
        &self,
        _: &str,
        _: crate::project::ProjectVaultSelection,
        request: kea::VaultCreateKnowledgeRequest,
    ) -> Result<String, crate::project::ProjectError> {
        self.created.lock().unwrap().push(request);
        if let Some(error) = &self.target_error {
            return Err(error.clone().into());
        }
        Ok("folder/note-1.md".into())
    }
}

fn promotion_mock() -> PromotionMock {
    PromotionMock {
        source_error: None,
        target_error: None,
        created: std::sync::Mutex::new(Vec::new()),
    }
}

#[test]
fn blame_reports_runs_and_unavailable_reasons() {
    use crate::project::blame::{BlameResult, BlameUnavailableReason};
    use std::path::Path;
    use std::process::Command;

    fn blame(root: &Path, path: &Path) -> Result<BlameResult, ProjectError> {
        let root = root.to_path_buf();
        let path = path.to_path_buf();
        let cache = tempfile::tempdir().unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async move {
            tokio::task::spawn_blocking(move || crate::project::blame::blame(&root, &path, cache.path()))
                .await
                .unwrap()
        })
    }

    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("file.txt");
    std::fs::write(&file, "first\nsecond\n").unwrap();
    assert_eq!(
        blame(root.path(), Path::new("file.txt")).unwrap(),
        BlameResult::Unavailable {
            reason: BlameUnavailableReason::NotGitRepository
        }
    );
    let git = |args: &[&str]| {
        let output = Command::new("git")
            .current_dir(root.path())
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "git fixture failed: {:?}", output.stderr);
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q"]);
    git(&[
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.invalid",
        "add",
        "file.txt",
    ]);
    git(&[
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.invalid",
        "commit",
        "-qm",
        "initial",
    ]);
    let id = git(&["rev-parse", "HEAD"]);
    let BlameResult::Runs { runs } = blame(root.path(), Path::new("file.txt")).unwrap() else {
        panic!("expected runs")
    };
    assert_eq!(runs.len(), 1);
    assert_eq!(
        (runs[0].first_line, runs[0].len, runs[0].commit_id.as_str()),
        (0, 2, id.as_str())
    );
    std::fs::write(&file, "first\nsecond\nnew\n").unwrap();
    let BlameResult::Runs { runs } = blame(root.path(), Path::new("file.txt")).unwrap() else {
        panic!("expected runs")
    };
    assert_eq!(runs.len(), 2);
    assert_eq!(
        (runs[0].first_line, runs[0].len, runs[0].commit_id.as_str()),
        (0, 2, id.as_str())
    );
    assert_eq!((runs[1].first_line, runs[1].len), (2, 1));
    assert!(runs[1].commit_id.chars().all(|c| c == '0'));
    std::fs::write(root.path().join("other"), "untracked").unwrap();
    assert_eq!(
        blame(root.path(), Path::new("other")).unwrap(),
        BlameResult::Unavailable {
            reason: BlameUnavailableReason::Untracked
        }
    );
    std::fs::write(&file, b"binary\0data").unwrap();
    assert_eq!(
        blame(root.path(), Path::new("file.txt")).unwrap(),
        BlameResult::Unavailable {
            reason: BlameUnavailableReason::Binary
        }
    );
    std::fs::write(&file, vec![b'x'; 1024 * 1024 + 1]).unwrap();
    assert_eq!(
        blame(root.path(), Path::new("file.txt")).unwrap(),
        BlameResult::Unavailable {
            reason: BlameUnavailableReason::Oversized
        }
    );
    assert!(matches!(
        blame(root.path(), Path::new("../outside")),
        Err(ProjectError::InvalidContextPath)
    ));
}

#[test]
fn blame_source_serialization_requires_project_identity() {
    use crate::project::BlameSource;
    let source = BlameSource::Project {
        root: "project-1".into(),
    };
    let encoded = serde_json::to_value(source).unwrap();
    assert!(
        matches!(serde_json::from_value::<BlameSource>(encoded).unwrap(), BlameSource::Project { root } if root == std::path::Path::new("project-1"))
    );
    assert!(serde_json::from_value::<BlameSource>(json!({"Project": {}})).is_err());
    assert!(matches!(
        serde_json::from_value::<BlameSource>(json!("Personal")).unwrap(),
        BlameSource::Personal
    ));
}

#[test]
fn repository_tree_excludes_vault_and_vcs_entries() {
    use crate::project::repository_tree::{RepositoryEntryKind, tree};
    let root = tempfile::tempdir().unwrap();
    for folder in ["notes", ".git", "src/.jj"] {
        std::fs::create_dir_all(root.path().join(folder)).unwrap();
        std::fs::write(root.path().join(folder).join("hidden"), "x").unwrap();
    }
    std::fs::write(root.path().join("src/main.rs"), "x").unwrap();
    let vault = std::fs::canonicalize(root.path().join("notes")).unwrap();
    let (mut entries, truncated) = tree(root.path(), Some(&vault)).unwrap();
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    assert!(!truncated);
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].path, "src");
    assert_eq!(entries[0].kind, RepositoryEntryKind::Directory);
    assert_eq!(entries[1].path, "src/main.rs");
    assert_eq!(entries[1].kind, RepositoryEntryKind::File);
    let encoded = serde_json::to_string(&entries).unwrap();
    let decoded: Vec<crate::project::RepositoryEntry> = serde_json::from_str(&encoded).unwrap();
    assert_eq!(decoded, entries);
}

#[cfg(unix)]
#[test]
fn repository_tree_skips_symlinks_to_external_and_internal_directories() {
    use crate::project::repository_tree::tree;
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("inside")).unwrap();
    std::fs::write(outside.path().join("secret"), "x").unwrap();
    std::os::unix::fs::symlink(outside.path(), root.path().join("escape")).unwrap();
    std::os::unix::fs::symlink(root.path(), root.path().join("inside/cycle")).unwrap();
    let vault = root.path().join("docs");
    let (entries, truncated) = tree(root.path(), Some(&vault)).unwrap();
    assert!(!truncated);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].path, "inside");
}

#[test]
fn repository_tree_reports_entry_limit() {
    use crate::project::repository_tree::tree;
    let root = tempfile::tempdir().unwrap();
    for index in 0..501 {
        std::fs::write(root.path().join(index.to_string()), "x").unwrap();
    }
    let (entries, truncated) = tree(root.path(), Some(&root.path().join("docs"))).unwrap();
    assert_eq!(entries.len(), 500);
    assert!(truncated);
}

#[test]
fn repository_tree_keeps_shallow_siblings_before_truncating() {
    use std::path::Path;

    use crate::project::repository_tree::tree;
    let root = tempfile::tempdir().unwrap();
    for folder in ["pkg", "target"] {
        let parent = root.path().join(folder);
        let nested = parent.join("nested");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(parent.join("visible"), "x").unwrap();
        for index in 0..500 {
            std::fs::write(nested.join(index.to_string()), "x").unwrap();
        }
    }

    let (entries, truncated) = tree(root.path(), None).unwrap();

    assert!(truncated);
    for expected in ["pkg/visible", "target/visible"] {
        assert!(
            entries
                .iter()
                .any(|entry| Path::new(&entry.path) == Path::new(expected))
        );
    }
}

#[test]
fn repository_directory_lists_immediate_children_without_the_tree_limit() {
    use std::path::Path;

    use crate::project::repository_tree::directory;

    let root = tempfile::tempdir().unwrap();
    let large = root.path().join("large");
    for folder in ["large", "src", "docs", ".git"] {
        std::fs::create_dir(root.path().join(folder)).unwrap();
    }
    for index in 0..501 {
        std::fs::write(large.join(index.to_string()), "x").unwrap();
    }
    std::fs::write(root.path().join("src/main.rs"), "x").unwrap();
    let vault = std::fs::canonicalize(root.path().join("docs")).unwrap();

    let mut entries = directory(root.path(), Path::new(""), Some(&vault)).unwrap();
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    assert_eq!(
        entries
            .iter()
            .map(|entry| entry.path.as_str())
            .collect::<Vec<_>>(),
        ["large", "src"]
    );
    assert_eq!(
        directory(root.path(), Path::new("large"), Some(&vault))
            .unwrap()
            .len(),
        501
    );
    assert_eq!(
        directory(root.path(), Path::new("src"), Some(&vault)).unwrap()[0].path,
        "src/main.rs"
    );
    assert!(
        directory(root.path(), Path::new("docs"), Some(&vault))
            .unwrap()
            .is_empty()
    );
    assert!(directory(root.path(), Path::new(".git"), Some(&vault)).is_err());
    assert!(directory(root.path(), Path::new("../"), Some(&vault)).is_err());
}

#[cfg(unix)]
#[test]
fn repository_directory_refuses_to_open_an_internal_symlink() {
    use std::path::Path;

    use crate::project::repository_tree::directory;

    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("src")).unwrap();
    std::os::unix::fs::symlink(root.path().join("src"), root.path().join("link")).unwrap();

    assert!(directory(root.path(), Path::new("link"), None).is_err());
}

#[test]
fn repository_tree_without_vault_keeps_docs() {
    use crate::project::repository_tree::tree;
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("docs")).unwrap();
    std::fs::write(root.path().join("docs/note.md"), "x").unwrap();
    let (mut entries, truncated) = tree(root.path(), None).unwrap();
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    assert!(!truncated);
    assert_eq!(
        entries
            .iter()
            .map(|entry| entry.path.as_str())
            .collect::<Vec<_>>(),
        ["docs", "docs/note.md"]
    );
}

#[test]
fn vault_selection_targets_global_or_project() {
    use crate::project::ProjectVaultSelection;
    assert_eq!(ProjectVaultSelection::Personal.id("project"), None);
    assert_eq!(ProjectVaultSelection::Project.id("project"), Some("project".to_owned()));
}

#[tokio::test]
async fn promotion_returns_collision_path_and_preserves_note() {
    use crate::project::{ProjectVaultSelection::*, promotion::promote};
    let mock = promotion_mock();
    let path = promote(&mock, "project", Personal, "folder/note.md".into(), Project)
        .await
        .unwrap();
    assert_eq!(path, "folder/note-1.md");
    let requests = mock.created.lock().unwrap();
    assert_eq!(requests[0].backend_id.as_deref(), Some("folder/note.md"));
    assert_eq!(requests[0].content.as_deref(), Some("body"));
    assert_eq!(requests[0].frontmatter["key"], "value");
    assert_eq!(requests[0].tags, ["tag"]);
}

#[tokio::test]
async fn promotion_also_copies_from_project_to_personal() {
    use crate::project::{ProjectVaultSelection::*, promotion::promote};
    let mock = promotion_mock();
    assert_eq!(
        promote(&mock, "project", Project, "folder/note.md".into(), Personal)
            .await
            .unwrap(),
        "folder/note-1.md"
    );
    assert_eq!(mock.created.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn promotion_preserves_missing_source_error() {
    use crate::project::{ProjectError, ProjectVaultSelection::*, promotion::promote};
    let mut mock = promotion_mock();
    mock.source_error = Some(kea::KnowledgeError::KnowledgeNotFound {
        backend: "vault".into(),
        identifier: "missing.md".into(),
    });
    assert!(matches!(
        promote(&mock, "project", Personal, "missing.md".into(), Project).await,
        Err(ProjectError::PromotionKnowledge(
            kea::KnowledgeError::KnowledgeNotFound { .. }
        ))
    ));
    assert!(mock.created.lock().unwrap().is_empty());
}

#[tokio::test]
async fn promotion_preserves_unavailable_target_error() {
    use crate::project::{ProjectError, ProjectVaultSelection::*, promotion::promote};
    let mut mock = promotion_mock();
    mock.target_error = Some(kea::KnowledgeError::VaultUnavailable {
        vault_id: "project".into(),
        message: "unavailable".into(),
    });
    assert!(matches!(
        promote(&mock, "project", Personal, "note.md".into(), Project).await,
        Err(ProjectError::PromotionKnowledge(
            kea::KnowledgeError::VaultUnavailable { .. }
        ))
    ));
}

#[tokio::test]
async fn promotion_rejects_identical_vaults() {
    use crate::project::{ProjectError, ProjectVaultSelection::*, promotion::promote};
    let mock = promotion_mock();
    assert!(matches!(
        promote(&mock, "project", Personal, "note.md".into(), Personal).await,
        Err(ProjectError::PromotionSameVault)
    ));
    assert!(mock.created.lock().unwrap().is_empty());
}

#[derive(Default)]
struct VaultMock {
    calls: std::sync::Mutex<Vec<(String, Option<std::path::PathBuf>)>>,
}

#[async_trait::async_trait]
impl crate::project::vaults::VaultRegistry for VaultMock {
    async fn register(&self, input: kea::RegisterVaultInput) -> Result<(), kea::KnowledgeError> {
        self.calls
            .lock()
            .unwrap()
            .push((input.vault_id, Some(input.root)));
        Ok(())
    }

    async fn unregister(&self, input: kea::UnregisterVaultInput) -> Result<(), kea::KnowledgeError> {
        self.calls.lock().unwrap().push((input.vault_id, None));
        Ok(())
    }
}

#[test]
fn vault_root_defaults_and_rejects_outside_paths() {
    let project = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(project.path()).unwrap();
    assert_eq!(
        crate::project::vaults::resolve_root(&root, None).unwrap(),
        root.join("docs")
    );
    assert!(crate::project::vaults::resolve_root(&root, Some(std::path::Path::new("../outside"))).is_err());
    let outside = tempfile::tempdir().unwrap();
    assert!(crate::project::vaults::resolve_root(&root, Some(outside.path())).is_err());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(outside.path(), root.join("escape")).unwrap();
        assert!(crate::project::vaults::resolve_root(&root, Some(std::path::Path::new("escape/missing"))).is_err());
    }
}

#[test]
fn vault_root_resolves_internal_symlinks_and_missing_descendants() {
    let project = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(project.path()).unwrap();
    std::fs::create_dir(root.join("notes")).unwrap();
    assert_eq!(
        crate::project::vaults::resolve_root(&root, Some(std::path::Path::new("notes/missing"))).unwrap(),
        root.join("notes/missing")
    );
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(root.join("notes"), root.join("alias")).unwrap();
        assert_eq!(
            crate::project::vaults::resolve_root(&root, Some(std::path::Path::new("alias/missing"))).unwrap(),
            root.join("notes/missing")
        );
    }
}

#[test]
fn instruction_inventory_follows_ancestors_and_root_rules() {
    use crate::project::instructions::inventory;
    use std::path::{Path, PathBuf};
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join("a/b")).unwrap();
    std::fs::write(root.path().join("AGENTS.md"), "root").unwrap();
    std::fs::write(root.path().join("a/AGENTS.md"), "nested").unwrap();
    std::fs::write(root.path().join("DESIGN.md"), "design").unwrap();
    let root_inventory = inventory(root.path(), Path::new("")).unwrap();
    assert_eq!(
        root_inventory
            .applicable_files
            .iter()
            .map(|x| x.path.clone())
            .collect::<Vec<_>>(),
        vec![PathBuf::from("AGENTS.md"), PathBuf::from("DESIGN.md")]
    );
    let nested = inventory(root.path(), Path::new("a/b")).unwrap();
    assert_eq!(
        nested
            .applicable_files
            .iter()
            .map(|x| x.path.clone())
            .collect::<Vec<_>>(),
        vec![
            PathBuf::from("AGENTS.md"),
            PathBuf::from("a/AGENTS.md"),
            PathBuf::from("DESIGN.md")
        ]
    );
    assert!(inventory(root.path(), Path::new("missing")).is_err());
    std::fs::write(root.path().join("PRODUCT.md"), "product").unwrap();
    assert_eq!(
        inventory(root.path(), Path::new(""))
            .unwrap()
            .applicable_files
            .len(),
        3
    );
    assert!(crate::project::instructions::read_text(root.path(), Path::new("missing.md")).is_err());
    assert!(inventory(&root.path().join("missing-root"), Path::new("")).is_err());
    assert!(inventory(root.path(), Path::new("../outside")).is_err());
    assert!(inventory(root.path(), root.path()).is_err());
    #[cfg(unix)]
    {
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), root.path().join("escape")).unwrap();
        assert!(inventory(root.path(), Path::new("escape")).is_err());
    }
}

#[test]
fn instruction_reader_flags_truncated_content() {
    use std::path::Path;
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("AGENTS.md"), vec![b'a'; 1_048_577]).unwrap();
    let text = crate::project::instructions::read_text(root.path(), Path::new("AGENTS.md")).unwrap();
    assert!(text.truncated);
    assert_eq!(text.text.len(), 1_048_576);
}

#[test]
fn inspector_reports_classification_and_confined_references() {
    use crate::project::doc_inspector::{DocClassification, ProjectVaultSelection, inspect};
    use std::path::PathBuf;
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("source.rs"), "source").unwrap();
    let frontmatter: serde_json::Value = yaml_serde::from_str("references:\n  - source.rs\n  - missing.rs\n").unwrap();
    let result = inspect(
        root.path(),
        PathBuf::from("AGENTS.md"),
        ProjectVaultSelection::Project,
        &frontmatter,
    )
    .unwrap();
    assert!(matches!(result.classification, DocClassification::Inserted));
    assert!(result.references[0].exists);
    assert!(!result.references[1].exists);
    let personal = inspect(
        root.path(),
        PathBuf::from("note.md"),
        ProjectVaultSelection::Personal,
        &frontmatter,
    )
    .unwrap();
    assert!(matches!(personal.classification, DocClassification::Pullable));
    assert!(
        inspect(
            root.path(),
            PathBuf::from("note.md"),
            ProjectVaultSelection::Project,
            &json!({"references": ["../escape"]})
        )
        .is_err()
    );
}

#[test]
fn remote_project_allowlist_preserves_previous_operations() {
    let mut actual = crate::app::REMOTE_PROJECT_NAMES.to_vec();
    let catalog = crate::project::project_operation_descriptors_with_root_error::<crate::utils::error::YachError>();
    assert!(
        catalog
            .iter()
            .any(|operation| operation.operation == "queueSessionMessage" && operation.mcp_eligible)
    );
    assert!(!actual.contains(&"queueSessionMessage"));
    for operation in [
        "announceProjectRoutineSource",
        "fireProjectRoutineSource",
        "discoverProjectRoutineSources",
        "admitRemoteBuild",
        "confirmRemoteBuildAdmission",
        "beginRemoteBuildStaging",
        "stageRemoteBuildChunk",
        "completeRemoteBuildStaging",
        "startRemoteBuild",
        "abandonRemoteBuild",
        "readRemoteBuild",
        "cancelRemoteBuild",
        "releaseRemoteBuild",
        "reportRemoteBuild",
        "runDelegatedWorkspaceBuild",
    ] {
        assert!(actual.contains(&operation), "missing remote operation: {operation}");
    }
    let mut expected: Vec<_> =
        crate::project::project_operation_descriptors_with_root_error::<crate::utils::error::YachError>()
            .into_iter()
            .map(|descriptor| descriptor.operation)
            .filter(|name| {
                !matches!(
                    *name,
                    "createProject"
                        | "prepareHelloWorld"
                        | "bindProjectRoot"
                        | "unbindProject"
                        | "listExecutionRecords"
                        | "openExecutionRecord"
                        | "getProjectVault"
                        | "listProjectInstructions"
                        | "readProjectInstruction"
                        | "listProjectPlanning"
                        | "readProjectPlanningDoc"
                        | "inspectProjectDoc"
                        | "saveWorkbook"
                        | "deleteWorkbook"
                        | "locateWorkbookFile"
                        | "resolveWorkbooks"
                        | "setDocumentWorkbooks"
                        | "setProjectTicketOrder"
                        | "getCommitInstructions"
                        | "queueSessionMessage"
                        | "listResearcherSessions"
                        | "listBuildTargets"
                )
            })
            .collect();
    actual.sort_unstable();
    expected.sort_unstable();
    assert_eq!(actual, expected);
    assert!(!actual.contains(&"setProjectVaultRoot"));
}

#[tokio::test]
async fn session_message_target_requires_ready_and_admitted_but_accepts_busy() {
    use crate::project::session_messaging::send_direct;
    use crate::project::{SessionMessageOutcome, SessionMessageRefusal, SessionMessageReply};
    use crate::utils::session_enqueue::{EnqueueOutcome, SessionEligibility, SessionEnqueue};
    use corv::DiscussSessionId;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Queue {
        eligibility: SessionEligibility,
        calls: AtomicUsize,
    }
    #[async_trait::async_trait]
    impl SessionEnqueue for Queue {
        fn eligibility(&self, _: DiscussSessionId) -> SessionEligibility {
            self.eligibility
        }
        async fn enqueue(&self, _: DiscussSessionId, _: String) -> EnqueueOutcome {
            self.calls.fetch_add(1, Ordering::SeqCst);
            EnqueueOutcome::Queued
        }
    }
    for (ready, admitted, busy, expected) in [
        (false, true, false, false),
        (true, false, false, false),
        (true, true, true, true),
    ] {
        let queue = Queue {
            eligibility: SessionEligibility { ready, admitted, busy },
            calls: AtomicUsize::new(0),
        };
        let reply = send_direct(&queue, Some(DiscussSessionId::new()), "message".into()).await;
        if expected {
            assert_eq!(
                reply,
                SessionMessageReply::Direct {
                    outcome: SessionMessageOutcome::Queued
                }
            );
        } else {
            assert_eq!(
                reply,
                SessionMessageReply::Direct {
                    outcome: SessionMessageOutcome::Refused {
                        reason: SessionMessageRefusal::TargetUnavailable
                    }
                }
            );
        }
        assert_eq!(queue.calls.load(Ordering::SeqCst), usize::from(expected));
    }
}

#[tokio::test]
async fn project_sonya_sender_requires_live_admitted_session_before_any_ticket_reads() {
    use crate::project::session_messaging::{MessagingReads, SessionMessaging};
    use crate::project::{
        ProjectError, SessionMessageDestination, SessionMessageOutcome, SessionMessageRefusal, SessionMessageReply,
        SonyaScope,
    };
    use crate::ticket::{ProjectId, SessionStageResolution, Ticket, TicketError, TicketId};
    use crate::utils::session_attribution::{StageResolver, UnresolvedSessionClass};
    use crate::utils::session_enqueue::{EnqueueOutcome, SessionEligibility, SessionEnqueue, SessionEnqueueHandle};
    use aves::auth::{AuthProjection, MachineIssuerId};
    use corv::{
        DiscussError, DiscussIdentityService, DiscussSessionId, ResolveSessionIdentityInput,
        SessionIdentityResolvedOutput,
    };
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    struct Identity {
        session: DiscussSessionId,
        calls: AtomicUsize,
    }
    #[async_trait::async_trait]
    impl DiscussIdentityService for Identity {
        async fn resolve_session_identity(
            &self,
            input: ResolveSessionIdentityInput,
        ) -> Result<SessionIdentityResolvedOutput, DiscussError> {
            assert_eq!(input.subject, "sender");
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(SessionIdentityResolvedOutput {
                active_agent: None,
                discuss_session_id: self.session,
                agent_provider: "provider".into(),
                agent_name: "agent".into(),
                node_execution_id: None,
            })
        }
    }
    struct Stages;
    #[async_trait::async_trait]
    impl StageResolver for Stages {
        async fn resolve_stage(&self, _: DiscussSessionId) -> Result<SessionStageResolution, TicketError> {
            Ok(SessionStageResolution::Absent {
                class: UnresolvedSessionClass::ProjectOrApplicationSonya,
            })
        }
    }
    struct Reads(AtomicUsize);
    #[async_trait::async_trait]
    impl MessagingReads for Reads {
        async fn ticket(
            &self,
            _: &TicketId,
            _: &MachineIssuerId,
        ) -> Result<Option<(Ticket, DiscussSessionId)>, TicketError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(None)
        }
        async fn tickets(&self, _: &ProjectId) -> Result<Vec<String>, ProjectError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(vec![])
        }
        async fn scope(&self, _: DiscussSessionId) -> Result<Option<SonyaScope>, ProjectError> {
            Ok(Some(SonyaScope::Project {
                project_id: ProjectId("project".into()),
            }))
        }
        async fn sonya(&self, _: &ProjectId) -> Result<Option<DiscussSessionId>, ProjectError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(None)
        }
    }
    struct Queue {
        eligibility: SessionEligibility,
        calls: AtomicUsize,
    }
    #[async_trait::async_trait]
    impl SessionEnqueue for Queue {
        fn eligibility(&self, _: DiscussSessionId) -> SessionEligibility {
            self.eligibility
        }
        async fn enqueue(&self, _: DiscussSessionId, _: String) -> EnqueueOutcome {
            self.calls.fetch_add(1, Ordering::SeqCst);
            EnqueueOutcome::Queued
        }
    }
    for (ready, admitted, busy, expected) in [
        (false, true, false, false),
        (true, false, false, false),
        (true, true, true, true),
    ] {
        let identity = Arc::new(Identity {
            session: DiscussSessionId::new(),
            calls: AtomicUsize::new(0),
        });
        let service = ServiceReader::from_published_test_service(identity.clone() as Arc<dyn DiscussIdentityService>);
        let messaging = SessionMessaging {
            identity: service,
            context: BusRpcContext::unavailable(),
            config_dir: Default::default(),
            enqueue: SessionEnqueueHandle::default(),
            workshop: None,
        };
        let reads = Reads(AtomicUsize::new(0));
        let queue = Queue {
            eligibility: SessionEligibility { ready, admitted, busy },
            calls: AtomicUsize::new(0),
        };
        let issuer = MachineIssuerId::from(iroh::SecretKey::from_bytes(&[1; 32]).public());
        let projection = AuthProjection::new(issuer, "sender".into(), Vec::new());
        let reply = messaging
            .handle_with(
                projection,
                "hello".into(),
                SessionMessageDestination::ProjectTicketSessions,
                &reads,
                &Stages,
                &queue,
            )
            .await;
        if expected {
            assert_eq!(reply, SessionMessageReply::Broadcast { outcomes: vec![] });
            assert_eq!(reads.0.load(Ordering::SeqCst), 1);
        } else {
            assert_eq!(
                reply,
                SessionMessageReply::Direct {
                    outcome: SessionMessageOutcome::Refused {
                        reason: SessionMessageRefusal::SenderUnresolved
                    }
                }
            );
            assert_eq!(reads.0.load(Ordering::SeqCst), 0);
        }
        assert_eq!(identity.calls.load(Ordering::SeqCst), 1);
        assert_eq!(queue.calls.load(Ordering::SeqCst), 0);
    }
}

struct MessageIdentity {
    session: corv::DiscussSessionId,
    issuer: aves::auth::MachineIssuerId,
    calls: std::sync::atomic::AtomicUsize,
    flow_node: bool,
    unbound: bool,
}

#[async_trait::async_trait]
impl corv::DiscussIdentityService for MessageIdentity {
    async fn resolve_session_identity(
        &self,
        input: corv::ResolveSessionIdentityInput,
    ) -> Result<corv::SessionIdentityResolvedOutput, corv::DiscussError> {
        use std::sync::atomic::Ordering;
        assert_eq!(input.issuer, self.issuer);
        assert_eq!(input.subject, "message-sender");
        assert!(input.allow_provider_label);
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.unbound {
            return Err(corv::DiscussError::SessionIdentityUnknown);
        }
        Ok(corv::SessionIdentityResolvedOutput {
            active_agent: None,
            discuss_session_id: self.session,
            agent_provider: "provider".into(),
            agent_name: "agent".into(),
            node_execution_id: self
                .flow_node
                .then(|| aves::flow::NodeExecutionId(Uuid::nil())),
        })
    }
}

struct MessageStages(crate::ticket::SessionStageResolution);
#[async_trait::async_trait]
impl crate::utils::session_attribution::StageResolver for MessageStages {
    async fn resolve_stage(
        &self,
        _: corv::DiscussSessionId,
    ) -> Result<crate::ticket::SessionStageResolution, crate::ticket::TicketError> {
        Ok(self.0.clone())
    }
}

struct MessageReads {
    target: corv::DiscussSessionId,
    second: corv::DiscussSessionId,
    unavailable: corv::DiscussSessionId,
    sonya: Option<corv::DiscussSessionId>,
    scope: Option<crate::project::SonyaScope>,
    sender_stage: u32,
    sender_session: Option<corv::DiscussSessionId>,
    tickets: Vec<String>,
    researcher: Option<crate::user::Researcher>,
    briefs: std::sync::Mutex<
        Vec<(
            crate::workshop::WorkshopColleague,
            crate::workshop::WorkshopColleague,
            String,
        )>,
    >,
}

#[async_trait::async_trait]
impl crate::project::session_messaging::MessagingReads for MessageReads {
    async fn ticket(
        &self,
        id: &crate::ticket::TicketId,
        _: &aves::auth::MachineIssuerId,
    ) -> Result<Option<(crate::ticket::Ticket, corv::DiscussSessionId)>, crate::ticket::TicketError> {
        use crate::ticket::{ProjectId, Ticket, TicketState};
        let session = if id.0 == "sender" {
            self.sender_session
        } else if self.tickets.contains(&id.0) {
            match id.0.as_str() {
                "target" => Some(self.target),
                "second" => Some(self.second),
                "unavailable" => Some(self.unavailable),
                _ => None,
            }
        } else {
            None
        };
        Ok(session.map(|session| {
            (
                Ticket {
                    creation_key: None,
                    just_do_it: false,
                    id: id.clone(),
                    project_id: ProjectId("project".into()),
                    title: "Sender title".into(),
                    work_instruction: None,
                    tags: vec![],
                    state: TicketState::Active,
                    current_stage: self.sender_stage,
                    entries: vec![],
                    closed_at: None,
                },
                session,
            )
        }))
    }
    async fn tickets(&self, _: &crate::ticket::ProjectId) -> Result<Vec<String>, crate::project::ProjectError> {
        Ok(self.tickets.clone())
    }
    async fn scope(
        &self,
        _: corv::DiscussSessionId,
    ) -> Result<Option<crate::project::SonyaScope>, crate::project::ProjectError> {
        Ok(self.scope.clone())
    }
    async fn sonya(
        &self,
        _: &crate::ticket::ProjectId,
    ) -> Result<Option<corv::DiscussSessionId>, crate::project::ProjectError> {
        Ok(self.sonya)
    }
    async fn researcher(
        &self,
        _: corv::DiscussSessionId,
    ) -> Result<Option<crate::user::Researcher>, crate::project::ProjectError> {
        Ok(self.researcher)
    }
    async fn store_brief(
        &self,
        sender: crate::workshop::WorkshopColleague,
        target: crate::workshop::WorkshopColleague,
        text: String,
    ) -> crate::project::SessionMessageReply {
        self.briefs.lock().unwrap().push((sender, target, text));
        crate::project::SessionMessageReply::Direct {
            outcome: crate::project::SessionMessageOutcome::Stored {
                brief_id: "brief-1".into(),
            },
        }
    }
}

struct MessageQueue {
    sender: corv::DiscussSessionId,
    sender_eligibility: crate::utils::session_enqueue::SessionEligibility,
    target_eligibility: crate::utils::session_enqueue::SessionEligibility,
    refuse: bool,
    refuse_session: Option<corv::DiscussSessionId>,
    unavailable: Option<corv::DiscussSessionId>,
    calls: std::sync::Mutex<Vec<(corv::DiscussSessionId, String)>>,
}
#[async_trait::async_trait]
impl SessionEnqueue for MessageQueue {
    fn eligibility(&self, session: corv::DiscussSessionId) -> crate::utils::session_enqueue::SessionEligibility {
        if session == self.sender {
            self.sender_eligibility
        } else if Some(session) == self.unavailable {
            crate::utils::session_enqueue::SessionEligibility {
                ready: false,
                admitted: true,
                busy: false,
            }
        } else {
            self.target_eligibility
        }
    }
    async fn enqueue(
        &self,
        session: corv::DiscussSessionId,
        text: String,
    ) -> crate::utils::session_enqueue::EnqueueOutcome {
        use crate::utils::session_enqueue::{EnqueueOutcome, EnqueueRefusal};
        self.calls.lock().unwrap().push((session, text));
        if self.refuse || Some(session) == self.refuse_session {
            EnqueueOutcome::Refused(EnqueueRefusal::NotReady)
        } else {
            EnqueueOutcome::Queued
        }
    }
}

struct MessageFixture {
    identity: std::sync::Arc<MessageIdentity>,
    messaging: crate::project::session_messaging::SessionMessaging,
    reads: MessageReads,
    queue: MessageQueue,
}
impl MessageFixture {
    fn new() -> Self {
        use crate::utils::session_enqueue::{SessionEligibility, SessionEnqueueHandle};
        use std::sync::{Arc, Mutex, atomic::AtomicUsize};
        let sender = corv::DiscussSessionId::new();
        let target = corv::DiscussSessionId::new();
        let second = corv::DiscussSessionId::new();
        let unavailable = corv::DiscussSessionId::new();
        let issuer = aves::auth::MachineIssuerId::from(iroh::SecretKey::from_bytes(&[9; 32]).public());
        let identity = Arc::new(MessageIdentity {
            session: sender,
            issuer,
            calls: AtomicUsize::new(0),
            flow_node: false,
            unbound: false,
        });
        let messaging = crate::project::session_messaging::SessionMessaging {
            identity: ServiceReader::from_published_test_service(
                identity.clone() as Arc<dyn corv::DiscussIdentityService>
            ),
            context: BusRpcContext::unavailable(),
            config_dir: Default::default(),
            enqueue: SessionEnqueueHandle::default(),
            workshop: None,
        };
        let eligible = SessionEligibility {
            ready: true,
            admitted: true,
            busy: false,
        };
        Self {
            identity,
            messaging,
            reads: MessageReads {
                target,
                second,
                unavailable,
                sonya: Some(target),
                scope: Some(crate::project::SonyaScope::Project {
                    project_id: crate::ticket::ProjectId("project".into()),
                }),
                sender_stage: 1,
                sender_session: Some(sender),
                tickets: vec!["sender".into(), "target".into()],
                researcher: None,
                briefs: Mutex::new(vec![]),
            },
            queue: MessageQueue {
                sender,
                sender_eligibility: eligible,
                target_eligibility: eligible,
                refuse: false,
                refuse_session: None,
                unavailable: None,
                calls: Mutex::new(vec![]),
            },
        }
    }
    async fn send(
        &self,
        ticket_sender: bool,
        destination: crate::project::SessionMessageDestination,
    ) -> crate::project::SessionMessageReply {
        use crate::ticket::{SessionStageResolution, TicketId};
        use crate::utils::session_attribution::UnresolvedSessionClass;
        let resolution = if ticket_sender {
            SessionStageResolution::Resolved {
                ticket_id: TicketId("sender".into()),
                stage_number: 1,
            }
        } else {
            SessionStageResolution::Absent {
                class: UnresolvedSessionClass::ProjectOrApplicationSonya,
            }
        };
        let projection = aves::auth::AuthProjection::new(self.identity.issuer.clone(), "message-sender".into(), vec![]);
        self.messaging
            .handle_with(
                projection,
                "  original\ntext  ".into(),
                destination,
                &self.reads,
                &MessageStages(resolution),
                &self.queue,
            )
            .await
    }
}

#[tokio::test]
async fn workshop_routing_is_isolated_and_attributes_the_verified_sender() {
    use crate::project::{
        SessionMessageDestination as D, SessionMessageOutcome as O, SessionMessageRefusal as R,
        SessionMessageReply as Reply, SonyaScope,
    };
    use crate::user::Researcher;
    use crate::workshop::WorkshopColleague as C;
    let mut fixture = MessageFixture::new();
    let target = C::Researcher(Researcher::Phases);
    assert_eq!(
        fixture.send(true, D::WorkshopColleague(target)).await,
        Reply::Direct {
            outcome: O::Refused {
                reason: R::ProjectToWorkshop
            }
        }
    );
    fixture.reads.scope = Some(SonyaScope::Application);
    assert_eq!(
        fixture.send(false, D::ProjectTicketSessions).await,
        Reply::Direct {
            outcome: O::Refused {
                reason: R::WorkshopToProject
            }
        }
    );
    assert_eq!(
        fixture.send(false, D::WorkshopColleague(target)).await,
        Reply::Direct {
            outcome: O::Stored {
                brief_id: "brief-1".into()
            }
        }
    );
    assert_eq!(
        *fixture.reads.briefs.lock().unwrap(),
        vec![(
            C::AppSonya,
            target,
            "[Message from agent · Workshop]\n  original\ntext  ".into()
        )]
    );
    assert!(fixture.queue.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn researcher_sender_uses_durable_association_and_preserves_attribution() {
    use crate::project::{SessionMessageDestination as D, SessionMessageOutcome as O, SessionMessageReply as Reply};
    use crate::ticket::SessionStageResolution;
    use crate::user::Researcher;
    use crate::utils::session_attribution::UnresolvedSessionClass;
    use crate::workshop::WorkshopColleague as C;
    let mut fixture = MessageFixture::new();
    fixture.reads.researcher = Some(Researcher::Context);
    let projection = aves::auth::AuthProjection::new(fixture.identity.issuer.clone(), "message-sender".into(), vec![]);
    let result = fixture
        .messaging
        .handle_with(
            projection,
            "hello".into(),
            D::WorkshopColleague(C::AppSonya),
            &fixture.reads,
            &MessageStages(SessionStageResolution::Absent {
                class: UnresolvedSessionClass::WorkshopResearcher,
            }),
            &fixture.queue,
        )
        .await;
    assert_eq!(
        result,
        Reply::Direct {
            outcome: O::Stored {
                brief_id: "brief-1".into()
            }
        }
    );
    assert_eq!(
        *fixture.reads.briefs.lock().unwrap(),
        vec![(
            C::Researcher(Researcher::Context),
            C::AppSonya,
            "[Message from agent · Workshop]\nhello".into()
        )]
    );
}

#[tokio::test]
async fn session_message_matrix_labels_isolation_and_identity() {
    use crate::project::{
        SessionMessageDestination as D, SessionMessageOutcome as O, SessionMessageRefusal as R,
        SessionMessageReply as Reply, SessionMessageSource,
    };
    use crate::ticket::TicketId;
    use std::sync::atomic::Ordering;
    let direct = |outcome| Reply::Direct { outcome };
    for (ticket, destination, expected) in [
        (true, D::ProjectSonya, Some(O::Queued)),
        (
            true,
            D::Ticket {
                ticket_id: TicketId("target".into()),
            },
            Some(O::Queued),
        ),
        (
            true,
            D::ProjectTicketSessions,
            Some(O::Refused {
                reason: R::DestinationNotAllowed,
            }),
        ),
        (
            false,
            D::Ticket {
                ticket_id: TicketId("target".into()),
            },
            Some(O::Queued),
        ),
        (false, D::ProjectTicketSessions, None),
        (
            false,
            D::ProjectSonya,
            Some(O::Refused {
                reason: R::DestinationNotAllowed,
            }),
        ),
        (
            true,
            D::Ticket {
                ticket_id: TicketId("sender".into()),
            },
            Some(O::Refused { reason: R::SelfTarget }),
        ),
        (
            false,
            D::Ticket {
                ticket_id: TicketId("other-project".into()),
            },
            Some(O::Refused {
                reason: R::WrongProject,
            }),
        ),
    ] {
        let fixture = MessageFixture::new();
        let result = fixture.send(ticket, destination).await;
        if let Some(expected) = expected {
            assert_eq!(result, direct(expected));
        } else {
            assert!(matches!(result, Reply::Broadcast { .. }));
        }
        assert_eq!(fixture.identity.calls.load(Ordering::SeqCst), 1);
        let source = if ticket {
            SessionMessageSource::Ticket {
                ticket_title: "Sender title".into(),
            }
        } else {
            SessionMessageSource::ProjectSonya
        };
        for (_, text) in fixture.queue.calls.lock().unwrap().iter() {
            assert_eq!(
                *text,
                crate::labels::project::session_message_text("agent", &source, "  original\ntext  ")
            );
        }
    }
}

#[tokio::test]
async fn session_message_sender_and_target_eligibility() {
    use crate::project::{
        SessionMessageDestination as D, SessionMessageOutcome as O, SessionMessageRefusal as R,
        SessionMessageReply as Reply,
    };
    use crate::ticket::TicketId;
    use crate::utils::session_enqueue::SessionEligibility;
    for ticket in [true, false] {
        for (ready, admitted, busy) in [(false, true, false), (true, false, false), (true, true, true)] {
            let mut fixture = MessageFixture::new();
            fixture.queue.sender_eligibility = SessionEligibility { ready, admitted, busy };
            let result = fixture
                .send(
                    ticket,
                    D::Ticket {
                        ticket_id: TicketId("target".into()),
                    },
                )
                .await;
            let expected = if ready && admitted {
                O::Queued
            } else {
                O::Refused {
                    reason: if ticket {
                        R::SenderNotCurrentStage
                    } else {
                        R::SenderUnresolved
                    },
                }
            };
            assert_eq!(result, Reply::Direct { outcome: expected });
            assert_eq!(
                fixture.queue.calls.lock().unwrap().len(),
                usize::from(ready && admitted)
            );
        }
    }
    for (ready, admitted, busy) in [(false, true, false), (true, false, false), (true, true, true)] {
        let mut fixture = MessageFixture::new();
        fixture.queue.target_eligibility = SessionEligibility { ready, admitted, busy };
        let result = fixture.send(true, D::ProjectSonya).await;
        let expected = if ready && admitted {
            O::Queued
        } else {
            O::Refused {
                reason: R::TargetUnavailable,
            }
        };
        assert_eq!(result, Reply::Direct { outcome: expected });
        assert_eq!(
            fixture.queue.calls.lock().unwrap().len(),
            usize::from(ready && admitted)
        );
    }
}

#[tokio::test]
async fn session_message_sender_association_scope_and_broadcast_fail_closed() {
    use crate::project::{
        SessionMessageDestination as D, SessionMessageOutcome as O, SessionMessageRefusal as R,
        SessionMessageReply as Reply, SonyaScope,
    };
    use crate::utils::session_enqueue::SessionEligibility;
    for old in [true, false] {
        let mut fixture = MessageFixture::new();
        if old {
            fixture.reads.sender_stage = 2;
        } else {
            fixture.reads.sender_session = Some(fixture.reads.target);
        }
        assert_eq!(
            fixture.send(true, D::ProjectSonya).await,
            Reply::Direct {
                outcome: O::Refused {
                    reason: R::SenderNotCurrentStage
                }
            }
        );
        assert!(fixture.queue.calls.lock().unwrap().is_empty());
    }
    let mut fixture = MessageFixture::new();
    fixture.reads.scope = Some(SonyaScope::Application);
    assert_eq!(
        fixture.send(false, D::ProjectTicketSessions).await,
        Reply::Direct {
            outcome: O::Refused {
                reason: R::WorkshopToProject
            }
        }
    );
    fixture.reads.scope = Some(SonyaScope::Project {
        project_id: crate::ticket::ProjectId("project".into()),
    });
    fixture.queue.refuse = true;
    fixture.queue.sender_eligibility = SessionEligibility {
        ready: true,
        admitted: true,
        busy: true,
    };
    fixture.reads.tickets.push("unavailable".into());
    fixture.queue.unavailable = Some(fixture.reads.unavailable);
    fixture.queue.target_eligibility = SessionEligibility {
        ready: true,
        admitted: true,
        busy: false,
    };
    let result = fixture.send(false, D::ProjectTicketSessions).await;
    let json = serde_json::to_string(&result).unwrap();
    assert!(!json.contains(&fixture.reads.target.to_string()));
    assert!(
        matches!(result, Reply::Broadcast { outcomes } if outcomes.len() == 1 && !outcomes[0].queued && outcomes[0].ticket_id.0 == "target")
    );
    fixture.reads.tickets.clear();
    assert_eq!(
        fixture.send(false, D::ProjectTicketSessions).await,
        Reply::Broadcast { outcomes: vec![] }
    );
}

#[tokio::test]
async fn session_message_rejects_flow_nodes_unknown_identities_and_unbound_queue() {
    use crate::project::{
        ProjectRequestPayload, SessionMessageDestination as D, SessionMessageOutcome as O, SessionMessageRefusal as R,
        SessionMessageReply as Reply,
    };
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    for (flow_node, unbound) in [(true, false), (false, true)] {
        let mut fixture = MessageFixture::new();
        let identity = Arc::new(MessageIdentity {
            session: fixture.identity.session,
            issuer: fixture.identity.issuer.clone(),
            calls: AtomicUsize::new(0),
            flow_node,
            unbound,
        });
        fixture.messaging.identity =
            ServiceReader::from_published_test_service(identity.clone() as Arc<dyn corv::DiscussIdentityService>);
        assert_eq!(
            fixture.send(true, D::ProjectSonya).await,
            Reply::Direct {
                outcome: O::Refused {
                    reason: R::SenderUnresolved
                }
            }
        );
        assert_eq!(identity.calls.load(Ordering::SeqCst), 1);
        assert!(fixture.queue.calls.lock().unwrap().is_empty());
    }
    let fixture = MessageFixture::new();
    let issuer = fixture.identity.issuer.clone();
    let projection = aves::auth::AuthProjection::new(issuer.clone(), "message-sender".into(), vec![]);
    let payload = ProjectRequestPayload::AttributedQueueSessionMessage {
        issuer,
        subject: "message-sender".into(),
        text: "hello".into(),
        destination: D::ProjectSonya,
    };
    assert_eq!(
        fixture.messaging.handle(projection, payload).await,
        Reply::Direct {
            outcome: O::Refused {
                reason: R::EnqueueUnavailable
            }
        }
    );
}

#[tokio::test]
async fn session_message_missing_current_sender_and_sonya_never_enqueue() {
    use crate::project::{
        SessionMessageDestination as D, SessionMessageOutcome as O, SessionMessageRefusal as R,
        SessionMessageReply as Reply,
    };
    let mut fixture = MessageFixture::new();
    fixture.reads.sender_session = None;
    assert_eq!(
        fixture.send(true, D::ProjectSonya).await,
        Reply::Direct {
            outcome: O::Refused {
                reason: R::SenderNotCurrentStage
            }
        }
    );
    fixture.reads.sender_session = Some(fixture.queue.sender);
    fixture.reads.sonya = None;
    assert_eq!(
        fixture.send(true, D::ProjectSonya).await,
        Reply::Direct {
            outcome: O::Refused {
                reason: R::TargetUnavailable
            }
        }
    );
    assert!(fixture.queue.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn session_message_non_interactive_current_stage_cannot_send() {
    use crate::project::{
        SessionMessageDestination as D, SessionMessageOutcome as O, SessionMessageRefusal as R,
        SessionMessageReply as Reply,
    };
    use crate::ticket::{
        ChildSource, EntryStatus, SequenceDefinition, StageDefinition, StageWorkspace, TicketEntry, TicketId,
    };
    let mut fixture = MessageFixture::new();
    let (mut ticket, session) = fixture
        .reads
        .ticket(&TicketId("sender".into()), &fixture.identity.issuer)
        .await
        .unwrap()
        .unwrap();
    let stage = StageDefinition {
        name: None,
        child: ChildSource::Referenced {
            flow_id: FlowId(Uuid::nil()),
        },
        gate: crate::gate::GatePolicySelection::UserOpen,
        task: crate::tasks::StageTaskSetup::Unconfigured,
        workspace: StageWorkspace::User,
        workbook: None,
        global_workbooks: vec![],
        review_schema_id: None,
        merge_back: None,
        commit_preparation: None,
    };
    ticket.entries.push(TicketEntry {
        stage_number: 1,
        definition: SequenceDefinition::Stage { stage: Box::new(stage) },
        status: EntryStatus::Running,
        child_flow_id: None,
        execution_id: None,
        session_id: Some(session),
        session_state: None,
        launch_failure: None,
        sequence_state: None,
        reopen_reason: None,
    });
    fixture.reads.sender_session = ticket.current_interactive_session();
    assert_eq!(
        fixture.send(true, D::ProjectSonya).await,
        Reply::Direct {
            outcome: O::Refused {
                reason: R::SenderNotCurrentStage
            }
        }
    );
    assert!(fixture.queue.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn session_message_broadcast_reports_only_eligible_tickets_with_independent_results() {
    use crate::project::{SessionMessageDestination as D, SessionMessageReply, TicketMessageOutcome};
    use crate::ticket::TicketId;
    let mut fixture = MessageFixture::new();
    fixture.reads.tickets = vec!["target".into(), "second".into(), "unavailable".into()];
    fixture.queue.refuse_session = Some(fixture.reads.second);
    fixture.queue.unavailable = Some(fixture.reads.unavailable);
    assert_eq!(
        fixture.send(false, D::ProjectTicketSessions).await,
        SessionMessageReply::Broadcast {
            outcomes: vec![
                TicketMessageOutcome {
                    ticket_id: TicketId("target".into()),
                    queued: true
                },
                TicketMessageOutcome {
                    ticket_id: TicketId("second".into()),
                    queued: false
                },
            ]
        }
    );
    let calls = fixture.queue.calls.lock().unwrap();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].0, fixture.reads.target);
    assert_eq!(calls[1].0, fixture.reads.second);
}

struct ChangingMessageReads<'a> {
    base: &'a MessageReads,
    second: Arc<Mutex<DiscussSessionId>>,
}

#[async_trait::async_trait]
impl MessagingReads for ChangingMessageReads<'_> {
    async fn ticket(
        &self,
        id: &TicketId,
        local: &MachineIssuerId,
    ) -> Result<Option<(Ticket, DiscussSessionId)>, TicketError> {
        let mut result = self.base.ticket(id, local).await?;
        if id.0 == "second"
            && let Some((_, session)) = &mut result
        {
            *session = *self.second.lock().unwrap();
        }
        Ok(result)
    }

    async fn tickets(&self, project: &ProjectId) -> Result<Vec<String>, ProjectError> {
        self.base.tickets(project).await
    }

    async fn scope(&self, session: DiscussSessionId) -> Result<Option<SonyaScope>, ProjectError> {
        self.base.scope(session).await
    }

    async fn sonya(&self, project: &ProjectId) -> Result<Option<DiscussSessionId>, ProjectError> {
        self.base.sonya(project).await
    }
}

struct ChangingMessageQueue<'a> {
    base: &'a MessageQueue,
    second: Arc<Mutex<DiscussSessionId>>,
    replacement: DiscussSessionId,
    disconnect: bool,
    changed: AtomicBool,
}

#[async_trait::async_trait]
impl SessionEnqueue for ChangingMessageQueue<'_> {
    fn eligibility(&self, session: DiscussSessionId) -> SessionEligibility {
        let mut eligibility = self.base.eligibility(session);
        if self.disconnect && self.changed.load(Ordering::SeqCst) && session == *self.second.lock().unwrap() {
            eligibility.ready = false;
        }
        eligibility
    }

    async fn enqueue(&self, session: DiscussSessionId, text: String) -> EnqueueOutcome {
        if !self.eligibility(session).eligible() {
            self.base.calls.lock().unwrap().push((session, text));
            return EnqueueOutcome::Refused(EnqueueRefusal::NotReady);
        }
        let result = self.base.enqueue(session, text).await;
        if !self.changed.swap(true, Ordering::SeqCst) && !self.disconnect {
            *self.second.lock().unwrap() = self.replacement;
        }
        result
    }
}

async fn broadcast_with_change(disconnect: bool) {
    let mut fixture = MessageFixture::new();
    fixture.reads.tickets = vec!["target".into(), "second".into()];
    let second = Arc::new(Mutex::new(fixture.reads.second));
    let reads = ChangingMessageReads {
        base: &fixture.reads,
        second: second.clone(),
    };
    let queue = ChangingMessageQueue {
        base: &fixture.queue,
        second,
        replacement: DiscussSessionId::new(),
        disconnect,
        changed: AtomicBool::new(false),
    };
    let projection = AuthProjection::new(fixture.identity.issuer.clone(), "message-sender".into(), vec![]);
    let stages = MessageStages(SessionStageResolution::Absent {
        class: UnresolvedSessionClass::ProjectOrApplicationSonya,
    });
    let result = fixture
        .messaging
        .handle_with(
            projection,
            "message".into(),
            SessionMessageDestination::ProjectTicketSessions,
            &reads,
            &stages,
            &queue,
        )
        .await;
    assert_eq!(
        result,
        SessionMessageReply::Broadcast {
            outcomes: vec![
                TicketMessageOutcome {
                    ticket_id: TicketId("target".into()),
                    queued: true
                },
                TicketMessageOutcome {
                    ticket_id: TicketId("second".into()),
                    queued: !disconnect
                },
            ],
        }
    );
    let calls = fixture.queue.calls.lock().unwrap();
    assert_eq!(
        calls
            .iter()
            .map(|(session, _)| *session)
            .collect::<Vec<_>>(),
        vec![fixture.reads.target, fixture.reads.second]
    );
}

#[tokio::test]
async fn broadcast_reports_recipient_disconnected_during_previous_enqueue() {
    broadcast_with_change(true).await;
}

#[tokio::test]
async fn broadcast_keeps_session_resolved_before_previous_enqueue() {
    broadcast_with_change(false).await;
}

#[tokio::test]
async fn vault_reconcile_root_change_and_unbind() {
    let config = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    apply_all_migrations(config.path()).await.unwrap();
    let database = open_local_db(config.path()).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    connection
        .execute(
            "INSERT INTO projects (id, name, created_at) VALUES ('vault-test', 'Test', 1)",
            (),
        )
        .await
        .unwrap();
    connection
        .execute(
            "INSERT INTO project_local_bindings (project_id, root_path) VALUES (?1, ?2)",
            ("vault-test", project.path().to_str().unwrap()),
        )
        .await
        .unwrap();
    let mock = std::sync::Arc::new(VaultMock::default());
    let mut actor = pairing_actor(&config);
    actor.vault_registry = mock.clone();
    actor.reconcile_project_vaults().await;
    let root = std::fs::canonicalize(project.path()).unwrap();
    assert_eq!(
        mock.calls.lock().unwrap()[0],
        ("vault-test".to_owned(), Some(root.join("docs")))
    );
    actor
        .set_project_vault_root("vault-test", Some("notes".into()))
        .await
        .unwrap();
    assert_eq!(
        mock.calls.lock().unwrap()[1],
        ("vault-test".to_owned(), Some(root.join("notes")))
    );
    let hash = turbovault_core::compute_hash(&root.join("notes").to_string_lossy());
    let index = config.path().join("vault-search").join(&hash[..16]);
    std::fs::create_dir_all(&index).unwrap();
    actor.unbind_project("vault-test".to_owned()).await.unwrap();
    assert_eq!(mock.calls.lock().unwrap()[2], ("vault-test".to_owned(), None));
    assert!(!index.exists());
}

#[derive(serde::Serialize)]
enum MockPendingTransaction<'a> {
    MachineUnbound(&'a aves::coordination::SignedBody<crate::coordination::MachineUnbound>),
    MemberAuthorityUpdated(&'a aves::coordination::SignedBody<crate::coordination::MemberAuthorityUpdated>),
}

fn mock_event_id(transaction: MockPendingTransaction<'_>) -> aves::coordination::CoordinationEventId {
    use sha2::Digest;
    aves::coordination::CoordinationEventId::from_bytes(
        sha2::Sha256::digest(serde_json::to_vec(&transaction).unwrap()).into(),
    )
}

#[tokio::test]
async fn authority_submission_persists_exact_signed_event_for_recovery() {
    let dir = tempfile::tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let source_domain = aves::coordination::DomainId([31; 32]);
    let target_domain = aves::coordination::DomainId([32; 32]);
    let member = aves::coordination::UserId([33; 32]);
    let source = serde_json::to_vec(&vec![crate::coordination::SourceProof::MachineUnbound(
        aves::coordination::SignedBody {
            body: crate::coordination::MachineUnbound {
                user: member,
                machine: aves::coordination::MachineId([34; 32]),
                effective_at: 10,
                compromised_from: None,
            },
            signer: aves::coordination::PublicKey([35; 32]),
            sig: [36; 64],
        },
    )])
    .unwrap();
    let source_domain = serde_json::to_string(&source_domain).unwrap();
    let target_domain = serde_json::to_string(&target_domain).unwrap();
    let member = serde_json::to_string(&member).unwrap();
    let source_id = super::authority_set_id(&source);
    let database = open_local_db(dir.path()).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    connection
        .execute(
            super::AUTHORITY_SUBMISSION_PREPARE_SQL,
            (
                "member_authority_updated",
                source_domain.as_str(),
                member.as_str(),
                source.as_slice(),
                source_id.as_str(),
                target_domain.as_str(),
            ),
        )
        .await
        .unwrap();
    let event = serde_json::to_string(&aves::coordination::CoordinationEventId::from_bytes([37; 32])).unwrap();
    let exact = b"exact signed transaction";
    connection
        .execute(
            super::AUTHORITY_SUBMISSION_SIGNED_SQL,
            (
                exact.as_slice(),
                event.as_str(),
                "member_authority_updated",
                source_domain.as_str(),
                member.as_str(),
                source_id.as_str(),
                target_domain.as_str(),
            ),
        )
        .await
        .unwrap();
    let mut rows = connection
        .query(super::AUTHORITY_SUBMISSION_RECOVERY_SQL, ())
        .await
        .unwrap();
    let row = rows.next().await.unwrap().unwrap();
    assert_eq!(row.get::<Vec<u8>>(3).unwrap(), source);
    assert_eq!(row.get::<String>(4).unwrap(), source_id);
    assert_eq!(row.get::<String>(5).unwrap(), target_domain);
    assert_eq!(row.get::<Vec<u8>>(6).unwrap(), exact);
    assert_eq!(row.get::<String>(7).unwrap(), event);
    drop(rows);
    connection
        .execute(
            super::AUTHORITY_SUBMISSION_STATUS_SQL,
            (
                "committed",
                "member_authority_updated",
                source_domain.as_str(),
                member.as_str(),
                source_id.as_str(),
                target_domain.as_str(),
            ),
        )
        .await
        .unwrap();
    let mut rows = connection
        .query(super::AUTHORITY_SUBMISSION_RECOVERY_SQL, ())
        .await
        .unwrap();
    assert!(rows.next().await.unwrap().is_none());
    drop(rows);
    connection
        .execute(
            super::AUTHORITY_SUBMISSION_STATUS_SQL,
            (
                "pending",
                "member_authority_updated",
                source_domain.as_str(),
                member.as_str(),
                source_id.as_str(),
                target_domain.as_str(),
            ),
        )
        .await
        .unwrap();
    let mut rows = connection
        .query(super::AUTHORITY_SUBMISSION_RECOVERY_SQL, ())
        .await
        .unwrap();
    assert!(rows.next().await.unwrap().is_some());
}

#[tokio::test]
async fn unbinding_persists_personal_and_each_collective_event_before_submit() {
    use crate::coordination::{
        MachineBound, MemberAuthority, SourceProof, YachCoordinationDomain, YachCoordinationRequest,
        YachCoordinationRequestPayload, YachCoordinationResponse,
    };
    use crate::user::{PersonalChainState, UserDomain, UserRequest, UserRequestPayload, UserResponse};
    use aves::auth::Jwt;
    use aves::bus::BusRpcContext;
    use aves::coordination::messages::{
        CoordinationRequest, CoordinationRequestPayload, CoordinationResponse, SubmissionStatus,
    };
    use aves::coordination::{
        CoordinationDomain, CoordinationEventId, DomainId, MachineId, PublicKey, SignedBody, UserId,
    };
    use aves::utils::test_support::MockBus;
    async fn assert_saved(
        config: &std::path::Path,
        kind: &str,
        source_domain: &str,
        user: &str,
        proof_set: &[u8],
        target_domain: &str,
        bytes: &[u8],
        event_id: CoordinationEventId,
    ) {
        let database = open_local_db(config).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let source_id = super::authority_set_id(proof_set);
        let mut rows = connection
            .query(
                super::AUTHORITY_SUBMISSION_READ_SQL,
                (kind, source_domain, user, source_id.as_str(), target_domain),
            )
            .await
            .unwrap();
        let row = rows.next().await.unwrap().unwrap();
        assert_eq!(row.get::<Vec<u8>>(0).unwrap(), proof_set);
        assert_eq!(row.get::<Option<Vec<u8>>>(1).unwrap().as_deref(), Some(bytes));
        let expected_event = super::coordination_id_hex(event_id.as_bytes());
        assert_eq!(
            row.get::<Option<String>>(2).unwrap().as_deref(),
            Some(expected_event.as_str())
        );
    }

    let directory = tempfile::tempdir().unwrap();
    apply_all_migrations(directory.path()).await.unwrap();
    let database = open_local_db(directory.path()).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    let source = DomainId([41; 32]);
    let member = UserId([42; 32]);
    let relay_key = PublicKey([43; 32]);
    let collective_domains = [DomainId([44; 32]), DomainId([45; 32])];
    for project_id in ["one", "two"] {
        connection
            .execute(
                "INSERT INTO projects (id, name, created_at) VALUES (?1, ?1, 1)",
                (project_id,),
            )
            .await
            .unwrap();
    }
    for (index, domain) in collective_domains.iter().enumerate() {
        let domain = serde_json::to_string(domain).unwrap();
        let project_id = if index == 0 { "one" } else { "two" };
        connection.execute(
            "INSERT INTO project_collective_bindings (project_id, collective_domain_id, owner_user_id, genesis_fingerprint, enabled_state) VALUES (?, ?, ?, 'fixture', 'enabled')",
            (project_id, domain.as_str(), "owner"),
        ).await.unwrap();
    }
    drop(connection);
    let unbinding = SignedBody {
        body: crate::coordination::MachineUnbound {
            user: member,
            machine: MachineId([46; 32]),
            effective_at: 100,
            compromised_from: None,
        },
        signer: PublicKey([47; 32]),
        sig: [48; 64],
    };
    let proofs = vec![SourceProof::MachineUnbound(unbinding.clone())];
    let source_set = serde_json::to_vec(&proofs).unwrap();
    let personal_bytes = serde_json::to_vec(&unbinding).unwrap();
    let source_text = serde_json::to_string(&source).unwrap();
    let user_text = serde_json::to_string(&member).unwrap();
    struct RelaySigner {
        member: UserId,
        source: DomainId,
        proofs: Vec<SourceProof>,
        collective_domains: [DomainId; 2],
        relay_key: PublicKey,
    }
    #[async_trait::async_trait]
    impl crate::coordination::YachCoordinationSudoService for RelaySigner {
        async fn sign_machine_record(
            &self,
            input: crate::coordination::SignMachineRecordTypedInput,
        ) -> Result<crate::coordination::CoordinationSigned, crate::coordination::YachCoordinationError> {
            let domain = input.domain;
            let crate::coordination::SignableMachineRecord::MemberAuthorityUpdated(body) = input.record else {
                panic!("expected authority relay")
            };
            assert!(self.collective_domains.contains(&domain));
            assert_eq!(body.member, self.member);
            assert_eq!(body.source_domain, self.source);
            assert_eq!(body.previous_revision, 8);
            assert_eq!(body.new_revision, 9);
            assert_eq!(body.proofs, self.proofs);
            let signed = SignedBody {
                body,
                signer: self.relay_key,
                sig: [49; 64],
            };
            let event_id = mock_event_id(MockPendingTransaction::MemberAuthorityUpdated(&signed));
            Ok(crate::coordination::CoordinationSigned {
                signed_bytes: serde_json::to_vec(&signed).unwrap(),
                event_id,
            })
        }
    }
    let signer: std::sync::Arc<dyn crate::coordination::YachCoordinationSudoService> =
        std::sync::Arc::new(RelaySigner {
            member,
            source,
            proofs: proofs.clone(),
            collective_domains,
            relay_key,
        });
    let (sender, mut bus) = MockBus::new(16);
    let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("test-authority".to_owned()));
    let config = directory.path().to_path_buf();
    let responder = tokio::spawn(async move {
        use std::collections::HashSet;
        let mut submitted = HashSet::new();
        let mut relayed_domains = HashSet::new();
        let mut resolved_count = 0;
        let mut personal_submissions = 0;
        let mut collective_submissions = 0;
        while resolved_count < 3 {
            let envelope = bus.recv_request().await.unwrap();
            if envelope.test_target() == TypeId::of::<UserDomain>() {
                let request = envelope.test_downcast::<UserRequest>().ok().unwrap();
                assert!(matches!(request.payload, UserRequestPayload::ReadPersonalChainState));
                request
                    .reply_to
                    .send(Ok(UserResponse::PersonalChainStateRead {
                        // Built through serde: `PersonalChainRole` is private to the user module.
                        state: serde_json::from_value::<PersonalChainState>(
                            json!({ "Hosted": { "domain": source, "role": "Creator" } }),
                        )
                        .unwrap(),
                    }))
                    .unwrap();
                continue;
            }
            if envelope.test_target() == TypeId::of::<CoordinationDomain>() {
                let request = envelope
                    .test_downcast::<CoordinationRequest>()
                    .ok()
                    .unwrap();
                let CoordinationRequestPayload::GetSubmissionStatus { domain, event_id } = request.payload else {
                    panic!("unexpected authority status request")
                };
                let is_submitted = submitted.contains(&event_id);
                let status = if is_submitted {
                    SubmissionStatus::Pending
                } else {
                    SubmissionStatus::Absent
                };
                if is_submitted {
                    resolved_count += 1;
                }
                request
                    .reply_to
                    .send(Ok(CoordinationResponse::SubmissionStatus { status }))
                    .unwrap();
                assert!(domain == source || collective_domains.contains(&domain));
                continue;
            }
            assert_eq!(envelope.test_target(), TypeId::of::<YachCoordinationDomain>());
            let request = envelope
                .test_downcast::<YachCoordinationRequest>()
                .ok()
                .unwrap();
            match request.payload {
                YachCoordinationRequestPayload::GetMemberAuthority {
                    domain,
                    member: requested,
                } => {
                    assert_eq!(requested, member);
                    request
                        .reply_to
                        .send(Ok(YachCoordinationResponse::MemberAuthority {
                            authority: Some(MemberAuthority {
                                root: unbinding.signer,
                                certified_machines: vec![MachineBound {
                                    user: member,
                                    machine: MachineId(relay_key.0),
                                    machine_key: relay_key,
                                    sonya_key: relay_key,
                                    enc_key: aves::coordination::EncKey(relay_key.0),
                                    enc_epoch: 0,
                                }],
                                proof_revision: 8,
                                history: Vec::new(),
                            }),
                        }))
                        .unwrap();
                    assert!(collective_domains.contains(&domain));
                }
                YachCoordinationRequestPayload::UnbindMachine { domain, record } => {
                    assert_eq!(domain, source);
                    assert_eq!(record, unbinding);
                    let event = mock_event_id(MockPendingTransaction::MachineUnbound(&record));
                    assert_saved(
                        &config,
                        "personal_machine_unbound",
                        &source_text,
                        &user_text,
                        &serde_json::to_vec(&vec![SourceProof::MachineUnbound(record.clone())]).unwrap(),
                        &source_text,
                        &personal_bytes,
                        event,
                    )
                    .await;
                    submitted.insert(event);
                    personal_submissions += 1;
                    request
                        .reply_to
                        .send(Ok(YachCoordinationResponse::TransactionSubmitted { event_id: event }))
                        .unwrap();
                }
                YachCoordinationRequestPayload::SubmitMemberAuthorityUpdated { domain, record } => {
                    let bytes = serde_json::to_vec(&record).unwrap();
                    let event = mock_event_id(MockPendingTransaction::MemberAuthorityUpdated(&record));
                    let target = serde_json::to_string(&domain).unwrap();
                    assert_saved(
                        &config,
                        "member_authority_updated",
                        &source_text,
                        &user_text,
                        &source_set,
                        &target,
                        &bytes,
                        event,
                    )
                    .await;
                    relayed_domains.insert(domain);
                    submitted.insert(event);
                    collective_submissions += 1;
                    request
                        .reply_to
                        .send(Ok(YachCoordinationResponse::TransactionSubmitted { event_id: event }))
                        .unwrap();
                }
                payload => panic!("unexpected authority request: {payload:?}"),
            }
        }
        assert_eq!(personal_submissions, 1);
        assert_eq!(collective_submissions, 2);
        assert_eq!(relayed_domains, collective_domains.into_iter().collect());
    });
    super::submit_member_authority_proofs(
        directory.path(),
        &context,
        Some(ServiceReader::from_published_test_service(signer)),
        source,
        member,
        proofs,
    )
    .await
    .unwrap();
    responder.await.unwrap();
}

#[tokio::test]
async fn authority_recovery_resubmits_only_absent_saved_events_without_resigning() {
    use crate::coordination::{
        MemberAuthorityUpdated, SourceProof, YachCoordinationDomain, YachCoordinationRequest,
        YachCoordinationRequestPayload, YachCoordinationResponse,
    };
    use aves::auth::Jwt;
    use aves::bus::BusRpcContext;
    use aves::coordination::messages::{
        CoordinationRequest, CoordinationRequestPayload, CoordinationResponse, SubmissionStatus,
    };
    use aves::coordination::{CoordinationDomain, DomainId, MachineId, PublicKey, SignedBody, UserId};
    use aves::utils::test_support::MockBus;
    let directory = tempfile::tempdir().unwrap();
    apply_all_migrations(directory.path()).await.unwrap();
    let source = DomainId([51; 32]);
    let member = UserId([52; 32]);
    let relay_key = PublicKey([53; 32]);
    let proof = SourceProof::MachineUnbound(SignedBody {
        body: crate::coordination::MachineUnbound {
            user: member,
            machine: MachineId([54; 32]),
            effective_at: 100,
            compromised_from: None,
        },
        signer: PublicKey([55; 32]),
        sig: [56; 64],
    });
    let source_set = serde_json::to_vec(&vec![proof]).unwrap();
    let source_id = super::authority_set_id(&source_set);
    let source_text = serde_json::to_string(&source).unwrap();
    let member_text = serde_json::to_string(&member).unwrap();
    let domains = [DomainId([57; 32]), DomainId([58; 32])];
    let mut saved = Vec::new();
    let database = open_local_db(directory.path()).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    for (index, domain) in domains.into_iter().enumerate() {
        let body = MemberAuthorityUpdated {
            domain,
            member,
            source_domain: source,
            previous_revision: 3,
            new_revision: 4,
            proofs: serde_json::from_slice(&source_set).unwrap(),
        };
        let signed = SignedBody {
            body,
            signer: relay_key,
            sig: [59; 64],
        };
        let bytes = serde_json::to_vec(&signed).unwrap();
        let event = mock_event_id(MockPendingTransaction::MemberAuthorityUpdated(&signed));
        let event_text = super::coordination_id_hex(event.as_bytes());
        let target = serde_json::to_string(&domain).unwrap();
        connection
            .execute(
                super::AUTHORITY_SUBMISSION_PREPARE_SQL,
                (
                    "member_authority_updated",
                    source_text.as_str(),
                    member_text.as_str(),
                    source_set.as_slice(),
                    source_id.as_str(),
                    target.as_str(),
                ),
            )
            .await
            .unwrap();
        connection
            .execute(
                super::AUTHORITY_SUBMISSION_SIGNED_SQL,
                (
                    bytes.as_slice(),
                    event_text.as_str(),
                    "member_authority_updated",
                    source_text.as_str(),
                    member_text.as_str(),
                    source_id.as_str(),
                    target.as_str(),
                ),
            )
            .await
            .unwrap();
        if index == 0 {
            connection
                .execute(
                    super::AUTHORITY_SUBMISSION_STATUS_SQL,
                    (
                        "pending",
                        "member_authority_updated",
                        source_text.as_str(),
                        member_text.as_str(),
                        source_id.as_str(),
                        target.as_str(),
                    ),
                )
                .await
                .unwrap();
        }
        saved.push((domain, bytes, event));
    }
    drop(connection);

    let (sender, mut bus) = MockBus::new(8);
    let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("test-recovery".to_owned()));
    let proof_source = source_text.clone();
    let proof_user = member_text.clone();
    let source_set_for_check = source_set.clone();
    let database_path = directory.path().to_path_buf();
    let saved_for_mock = saved.clone();
    let absent_event = saved[1].2;
    let responder = tokio::spawn(async move {
        use std::collections::HashSet;
        let mut submitted = HashSet::new();
        let mut final_statuses = 0;
        let mut submit_count = 0;
        while final_statuses < 1 || submit_count < 1 {
            let envelope = bus.recv_request().await.unwrap();
            if envelope.test_target() == TypeId::of::<CoordinationDomain>() {
                let request = envelope
                    .test_downcast::<CoordinationRequest>()
                    .ok()
                    .unwrap();
                let CoordinationRequestPayload::GetSubmissionStatus { domain, event_id } = request.payload else {
                    panic!("unexpected recovery status request")
                };
                let known = saved_for_mock
                    .iter()
                    .find(|(candidate, _, candidate_event)| *candidate == domain && *candidate_event == event_id)
                    .unwrap();
                let absent_row = known.2 == absent_event;
                let status = if submitted.contains(&event_id) || !absent_row {
                    SubmissionStatus::Pending
                } else {
                    SubmissionStatus::Absent
                };
                if submitted.contains(&event_id) {
                    final_statuses += 1;
                }
                request
                    .reply_to
                    .send(Ok(CoordinationResponse::SubmissionStatus { status }))
                    .unwrap();
                continue;
            }
            assert_eq!(envelope.test_target(), TypeId::of::<YachCoordinationDomain>());
            let request = envelope
                .test_downcast::<YachCoordinationRequest>()
                .ok()
                .unwrap();
            match request.payload {
                YachCoordinationRequestPayload::SubmitMemberAuthorityUpdated { domain, record } => {
                    let (_, bytes, event) = saved_for_mock
                        .iter()
                        .find(|(candidate, _, _)| *candidate == domain)
                        .unwrap();
                    assert_eq!(serde_json::to_vec(&record).unwrap(), *bytes);
                    assert_eq!(
                        mock_event_id(MockPendingTransaction::MemberAuthorityUpdated(&record)),
                        *event
                    );
                    let target = serde_json::to_string(&domain).unwrap();
                    let database = open_local_db(&database_path).await.unwrap();
                    let connection = connect_database(&database).await.unwrap();
                    let source_id = super::authority_set_id(&source_set_for_check);
                    let mut rows = connection
                        .query(
                            super::AUTHORITY_SUBMISSION_READ_SQL,
                            (
                                "member_authority_updated",
                                proof_source.as_str(),
                                proof_user.as_str(),
                                source_id.as_str(),
                                target.as_str(),
                            ),
                        )
                        .await
                        .unwrap();
                    let row = rows.next().await.unwrap().unwrap();
                    assert_eq!(
                        row.get::<Option<Vec<u8>>>(1).unwrap().as_deref(),
                        Some(bytes.as_slice())
                    );
                    assert_eq!(
                        row.get::<Option<String>>(2).unwrap().unwrap(),
                        super::coordination_id_hex(event.as_bytes())
                    );
                    submitted.insert(*event);
                    submit_count += 1;
                    request
                        .reply_to
                        .send(Ok(YachCoordinationResponse::TransactionSubmitted { event_id: *event }))
                        .unwrap();
                }
                YachCoordinationRequestPayload::SignMachineRecord { .. } => panic!("recovery must not sign again"),
                payload => panic!("unexpected recovery request: {payload:?}"),
            }
        }
    });
    let result = super::Actor::recover_authority_submissions(directory.path().to_path_buf(), context, None, None).await;
    assert!(result.is_err());
    responder.await.unwrap();
    assert_eq!(saved.len(), 2);
}

#[tokio::test]
async fn staged_rotation_proof_is_relayed_to_every_local_collective() {
    use crate::coordination::{
        MachineBound, MemberAuthority, SourceProof, UserRootRotated, YachCoordinationDomain, YachCoordinationRequest,
        YachCoordinationRequestPayload, YachCoordinationResponse,
    };
    use crate::enclave::certificates::{Anchor, RotationBundle, RotationLink};
    use crate::user::{PersonalChainState, UserDomain, UserRequest, UserRequestPayload, UserResponse};
    use aves::auth::Jwt;
    use aves::bus::BusRpcContext;
    use aves::coordination::messages::{
        CoordinationRequest, CoordinationRequestPayload, CoordinationResponse, SubmissionStatus,
    };
    use aves::coordination::{CoordinationDomain, DomainId, MachineId, PublicKey, SignedBody, UserId};
    use aves::utils::test_support::MockBus;
    let directory = tempfile::tempdir().unwrap();
    apply_all_migrations(directory.path()).await.unwrap();
    let source = DomainId([61; 32]);
    let member = UserId([62; 32]);
    let old = PublicKey([63; 32]);
    let new = PublicKey([64; 32]);
    let relay_key = PublicKey([65; 32]);
    let root_proof = SignedBody {
        body: UserRootRotated {
            user: member,
            previous_root: old,
            new_root: new,
            effective_at: 100,
        },
        signer: old,
        sig: [66; 64],
    };
    let bundle = RotationBundle {
        link: SignedBody {
            body: RotationLink {
                old_public_key: old,
                new_public_key: new,
                domain: source,
            },
            signer: old,
            sig: [67; 64],
        },
        anchor: Anchor {
            public_key: new,
            domain: source,
        },
        bindings: Vec::new(),
        unbindings: Vec::new(),
        root_rotated_proof: Some(serde_json::to_vec(&root_proof).unwrap()),
    };
    let (proof_user, proofs) = crate::project::rotation_delivery::rotation_authority_proofs_for_test(&bundle)
        .unwrap()
        .unwrap();
    assert_eq!(proof_user, member);
    assert!(matches!(proofs.as_slice(), [SourceProof::UserRootRotated(_)]));
    let source_set = serde_json::to_vec(&proofs).unwrap();
    let source_id = super::authority_set_id(&source_set);
    let source_text = serde_json::to_string(&source).unwrap();
    let member_text = serde_json::to_string(&member).unwrap();
    let domains = [DomainId([68; 32]), DomainId([69; 32])];
    let database = open_local_db(directory.path()).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    for project_id in ["rotation-one", "rotation-two"] {
        connection
            .execute(
                "INSERT INTO projects (id, name, created_at) VALUES (?1, ?1, 1)",
                (project_id,),
            )
            .await
            .unwrap();
    }
    for (index, domain) in domains.iter().enumerate() {
        connection.execute(
            "INSERT INTO project_collective_bindings (project_id, collective_domain_id, owner_user_id, genesis_fingerprint, enabled_state) VALUES (?, ?, ?, 'fixture', 'enabled')",
            (if index == 0 { "rotation-one" } else { "rotation-two" }, serde_json::to_string(domain).unwrap(), "owner"),
        ).await.unwrap();
    }
    drop(connection);
    let (sender, mut bus) = MockBus::new(16);
    let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("test-rotation".to_owned()));
    let config = directory.path().to_path_buf();
    let proofs_for_mock = proofs.clone();
    let domains_for_mock = domains;
    struct RelaySigner {
        member: UserId,
        source: DomainId,
        proofs: Vec<SourceProof>,
        relay_key: PublicKey,
    }
    #[async_trait::async_trait]
    impl crate::coordination::YachCoordinationSudoService for RelaySigner {
        async fn sign_machine_record(
            &self,
            input: crate::coordination::SignMachineRecordTypedInput,
        ) -> Result<crate::coordination::CoordinationSigned, crate::coordination::YachCoordinationError> {
            let crate::coordination::SignableMachineRecord::MemberAuthorityUpdated(body) = input.record else {
                panic!("expected root-proof relay")
            };
            assert_eq!(body.member, self.member);
            assert_eq!(body.source_domain, self.source);
            assert_eq!(body.previous_revision, 11);
            assert_eq!(body.new_revision, 12);
            assert_eq!(body.proofs, self.proofs);
            let signed = SignedBody {
                body,
                signer: self.relay_key,
                sig: [70; 64],
            };
            let event_id = mock_event_id(MockPendingTransaction::MemberAuthorityUpdated(&signed));
            Ok(crate::coordination::CoordinationSigned {
                signed_bytes: serde_json::to_vec(&signed).unwrap(),
                event_id,
            })
        }
    }
    let signer: std::sync::Arc<dyn crate::coordination::YachCoordinationSudoService> =
        std::sync::Arc::new(RelaySigner {
            member,
            source,
            proofs: proofs.clone(),
            relay_key,
        });
    let responder = tokio::spawn(async move {
        use std::collections::HashSet;
        let mut submitted = HashSet::new();
        let mut relayed = HashSet::new();
        let mut final_statuses = 0;
        while final_statuses < 2 {
            let envelope = bus.recv_request().await.unwrap();
            if envelope.test_target() == TypeId::of::<UserDomain>() {
                let request = envelope.test_downcast::<UserRequest>().ok().unwrap();
                assert!(matches!(request.payload, UserRequestPayload::ReadPersonalChainState));
                request
                    .reply_to
                    .send(Ok(UserResponse::PersonalChainStateRead {
                        state: PersonalChainState::Initializing,
                    }))
                    .unwrap();
                continue;
            }
            if envelope.test_target() == TypeId::of::<CoordinationDomain>() {
                let request = envelope
                    .test_downcast::<CoordinationRequest>()
                    .ok()
                    .unwrap();
                let CoordinationRequestPayload::GetSubmissionStatus { event_id, .. } = request.payload else {
                    panic!("unexpected rotation status request")
                };
                let status = if submitted.contains(&event_id) {
                    SubmissionStatus::Pending
                } else {
                    SubmissionStatus::Absent
                };
                if submitted.contains(&event_id) {
                    final_statuses += 1;
                }
                request
                    .reply_to
                    .send(Ok(CoordinationResponse::SubmissionStatus { status }))
                    .unwrap();
                continue;
            }
            assert_eq!(envelope.test_target(), TypeId::of::<YachCoordinationDomain>());
            let request = envelope
                .test_downcast::<YachCoordinationRequest>()
                .ok()
                .unwrap();
            match request.payload {
                YachCoordinationRequestPayload::GetMemberAuthority {
                    domain,
                    member: requested,
                } => {
                    assert_eq!(requested, member);
                    assert!(domains_for_mock.contains(&domain));
                    request
                        .reply_to
                        .send(Ok(YachCoordinationResponse::MemberAuthority {
                            authority: Some(MemberAuthority {
                                root: old,
                                certified_machines: vec![MachineBound {
                                    user: member,
                                    machine: MachineId(relay_key.0),
                                    machine_key: relay_key,
                                    sonya_key: relay_key,
                                    enc_key: aves::coordination::EncKey(relay_key.0),
                                    enc_epoch: 0,
                                }],
                                proof_revision: 11,
                                history: Vec::new(),
                            }),
                        }))
                        .unwrap();
                }
                YachCoordinationRequestPayload::SubmitMemberAuthorityUpdated { domain, record } => {
                    assert!(domains_for_mock.contains(&domain));
                    assert_eq!(record.body.proofs, proofs_for_mock);
                    let event = mock_event_id(MockPendingTransaction::MemberAuthorityUpdated(&record));
                    let target = serde_json::to_string(&domain).unwrap();
                    let database = open_local_db(&config).await.unwrap();
                    let connection = connect_database(&database).await.unwrap();
                    let mut rows = connection
                        .query(
                            super::AUTHORITY_SUBMISSION_READ_SQL,
                            (
                                "member_authority_updated",
                                source_text.as_str(),
                                member_text.as_str(),
                                source_id.as_str(),
                                target.as_str(),
                            ),
                        )
                        .await
                        .unwrap();
                    let row = rows.next().await.unwrap().unwrap();
                    assert_eq!(row.get::<Vec<u8>>(0).unwrap(), source_set);
                    let expected_bytes = serde_json::to_vec(&record).unwrap();
                    assert_eq!(
                        row.get::<Option<Vec<u8>>>(1).unwrap().as_deref(),
                        Some(expected_bytes.as_slice())
                    );
                    assert_eq!(
                        row.get::<Option<String>>(2).unwrap().unwrap(),
                        super::coordination_id_hex(event.as_bytes())
                    );
                    relayed.insert(domain);
                    submitted.insert(event);
                    request
                        .reply_to
                        .send(Ok(YachCoordinationResponse::TransactionSubmitted { event_id: event }))
                        .unwrap();
                }
                payload => panic!("unexpected rotation authority request: {payload:?}"),
            }
        }
        assert_eq!(relayed, domains_for_mock.into_iter().collect());
    });
    super::submit_member_authority_proofs(
        directory.path(),
        &context,
        Some(ServiceReader::from_published_test_service(signer)),
        source,
        member,
        proofs,
    )
    .await
    .unwrap();
    responder.await.unwrap();
}

#[test]
fn approved_sharing_operations_adds_only_shared_record_descriptors() {
    let descriptor = |name| {
        QualifiedOperation(
            PROJECT_REQUEST_PAYLOAD_OPERATIONS
                .iter()
                .find(|descriptor| descriptor.operation == name)
                .unwrap()
                .qualified_operation
                .to_owned(),
        )
    };
    let bootstrap = [
        descriptor("readSharingIdentity"),
        descriptor("createProject"),
        descriptor("respondToSharingInvitation"),
    ];
    let approved = super::approved_sharing_operations(&bootstrap);
    for name in ["listSharedStories", "openSharedStory", "readSharedRecipientEnvelope"] {
        assert!(approved.contains(&descriptor(name)));
    }
    assert_eq!(approved.len(), 4);
    assert!(!approved.contains(&descriptor("respondToSharingInvitation")));
    assert!(!approved.contains(&descriptor("createProject")));
    assert!(approved.contains(&descriptor("readSharingIdentity")));
    let bootstrap = super::sharing_bootstrap_operations().unwrap();
    assert_eq!(bootstrap.len(), 5);
    assert!(!bootstrap.contains(&descriptor("respondToSharingInvitation")));
}

#[test]
fn sharing_identity_proof_serializes_no_profile_or_bundle() {
    use crate::coordination::MachineBound;
    use aves::coordination::{EncKey, MachineId, PublicKey, SignedBody, UserId};
    let key = PublicKey([1; 32]);
    let proof = crate::project::types::SharingIdentityProof {
        source_domain: aves::coordination::DomainId([5; 32]),
        certificate: SignedBody {
            body: MachineBound {
                user: UserId([2; 32]),
                machine: MachineId([3; 32]),
                machine_key: key,
                sonya_key: key,
                enc_key: EncKey([4; 32]),
                enc_epoch: 0,
            },
            signer: key,
            sig: [0; 64],
        },
    };
    let value = serde_json::to_value(proof).unwrap();
    assert_eq!(value.as_object().unwrap().len(), 2);
    assert!(value.get("certificate").is_some());
    assert!(value.get("sourceDomain").is_some());
    assert!(value.get("profile").is_none());
    assert!(value.get("bundle").is_none());
}

#[test]
fn sharing_receipt_retries_only_absent_submissions() {
    use aves::coordination::Height;
    use aves::coordination::messages::{SubmissionRejectionReason as Rejection, SubmissionStatus};
    assert!(super::sharing_submission_is_absent(&SubmissionStatus::Absent));
    assert!(!super::sharing_submission_is_absent(&SubmissionStatus::Pending));
    assert!(!super::sharing_submission_is_absent(&SubmissionStatus::Committed {
        height: Height(1)
    }));
    assert!(!super::sharing_submission_is_absent(&SubmissionStatus::Rejected {
        reason: Rejection::InvalidPayload,
        height: Height(1),
    }));
}

#[tokio::test]
async fn owner_approval_commits_then_widens_grants_before_delivery_and_denial_skips_grants() {
    use std::sync::{Arc, Mutex};
    let events = Arc::new(Mutex::new(Vec::new()));
    let grant_events = events.clone();
    let delivery_events = events.clone();
    events.lock().unwrap().push("committed");
    let height = super::finish_committed_decision(
        aves::coordination::messages::SubmissionStatus::Committed {
            height: aves::coordination::Height(4),
        },
        true,
        || async move {
            grant_events.lock().unwrap().push("grants");
            Ok(())
        },
        || async move {
            delivery_events.lock().unwrap().push("deliver");
            Ok(())
        },
    )
    .await
    .unwrap();
    assert_eq!(height, 4);
    assert_eq!(&*events.lock().unwrap(), &["committed", "grants", "deliver"]);

    events.lock().unwrap().clear();
    let delivery_events = events.clone();
    events.lock().unwrap().push("committed");
    super::finish_committed_decision(
        aves::coordination::messages::SubmissionStatus::Committed {
            height: aves::coordination::Height(5),
        },
        false,
        || async { Err(crate::project::ProjectError::SharingPending) },
        || async move {
            delivery_events.lock().unwrap().push("deliver");
            Ok(())
        },
    )
    .await
    .unwrap();
    assert_eq!(&*events.lock().unwrap(), &["committed", "deliver"]);

    events.lock().unwrap().clear();
    let events_for_grants = events.clone();
    let events_for_delivery = events.clone();
    assert!(
        super::finish_committed_decision(
            aves::coordination::messages::SubmissionStatus::Pending,
            true,
            || async move {
                events_for_grants.lock().unwrap().push("grants");
                Ok(())
            },
            || async move {
                events_for_delivery.lock().unwrap().push("deliver");
                Ok(())
            },
        )
        .await
        .is_err()
    );
    assert!(events.lock().unwrap().is_empty());
}

#[tokio::test]
async fn owner_removal_revokes_only_after_commit_and_waits_for_auth_ack() {
    use aves::coordination::Height;
    use aves::coordination::messages::SubmissionStatus;
    use std::sync::{Arc, Mutex};
    let events = Arc::new(Mutex::new(Vec::new()));
    let pending_events = events.clone();
    assert!(
        super::finish_member_removal(SubmissionStatus::Pending, || async move {
            pending_events.lock().unwrap().push("revoke");
            Ok(())
        })
        .await
        .is_err()
    );
    assert!(events.lock().unwrap().is_empty());

    let revoke_events = events.clone();
    let height = super::finish_member_removal(SubmissionStatus::Committed { height: Height(9) }, || async move {
        revoke_events.lock().unwrap().push("auth-ack");
        Ok(())
    })
    .await
    .unwrap();
    assert_eq!(height, 9);
    assert_eq!(&*events.lock().unwrap(), &["auth-ack"]);
}

#[test]
fn sharing_acceptance_binds_the_authenticated_sender() {
    use crate::coordination::{Acceptance, MachineBound, MemberIdentityProof};
    use crate::project::domain::authorize_project_request;
    use crate::project::types::SharingAcceptanceEvidence;
    use aves::auth::{AuthProjection, MachineIssuerId};
    use aves::coordination::{DomainId, EncKey, InvitationId, MachineId, PublicKey, SignedBody, UserId};

    let owner_key = iroh::SecretKey::from_bytes(&[1; 32]).public();
    let other_key = iroh::SecretKey::from_bytes(&[2; 32]).public();
    let issuer = MachineIssuerId::from(owner_key);
    let other = MachineIssuerId::from(other_key);
    let projection = AuthProjection::new(issuer.clone(), "fixture".into(), Vec::new());
    let id = DomainId([0; 32]);
    let user = UserId([3; 32]);
    let source_certificate = SignedBody {
        body: MachineBound {
            user,
            machine: MachineId([4; 32]),
            machine_key: PublicKey(*other_key.as_bytes()),
            sonya_key: PublicKey([5; 32]),
            enc_key: EncKey([6; 32]),
            enc_epoch: 0,
        },
        signer: PublicKey([7; 32]),
        sig: [0; 64],
    };
    let acceptance = SharingAcceptanceEvidence {
        acceptance: SignedBody {
            body: Acceptance {
                domain: id,
                invitation: InvitationId([8; 32]),
                revision: 0,
                proof: MemberIdentityProof {
                    source_domain: id,
                    certificate: source_certificate,
                },
            },
            signer: PublicKey(*other_key.as_bytes()),
            sig: [0; 64],
        },
    };
    let payload = ProjectRequestPayload::SubmitSharingAcceptance {
        requester: other.clone(),
        acceptance,
    };
    assert!(matches!(
        authorize_project_request(&payload, &projection),
        Err(crate::project::ProjectError::PeerIdentityMismatch)
    ));
}

#[test]
fn sharing_response_requires_current_same_user_machine_authority() {
    use crate::coordination::{MachineBound, MachineUnbound};
    use crate::enclave::certificates::{Anchor, PairingBundle, PairingProfile};
    use aves::auth::MachineIssuerId;
    use aves::coordination::{EncKey, MachineId, PublicKey, SignedBody, UserId};

    let user = UserId([1; 32]);
    let root = PublicKey([2; 32]);
    let machine_key = iroh::SecretKey::from_bytes(&[3; 32]).public();
    let issuer = MachineIssuerId::from(machine_key);
    let local = MachineIssuerId::from(iroh::SecretKey::from_bytes(&[4; 32]).public());
    let bound = SignedBody {
        body: MachineBound {
            user,
            machine: MachineId([5; 32]),
            machine_key: PublicKey(*machine_key.as_bytes()),
            sonya_key: root,
            enc_key: EncKey([6; 32]),
            enc_epoch: 0,
        },
        signer: root,
        sig: [0; 64],
    };
    let bundle = |unbindings| PairingBundle {
        user_id: user,
        anchor: Anchor {
            public_key: root,
            domain: aves::coordination::DomainId([7; 32]),
        },
        bindings: vec![bound.clone()],
        unbindings,
        profile: PairingProfile::default(),
        creator_descriptor: None,
    };
    assert!(!super::sharing_issuer_is_authorized(
        &bundle(Vec::new()),
        user,
        root,
        &MachineIssuerId::from(iroh::SecretKey::from_bytes(&[8; 32]).public()),
        &local,
    ));
    assert!(super::sharing_issuer_is_authorized(
        &bundle(Vec::new()),
        user,
        root,
        &issuer,
        &local
    ));
    let revoked = SignedBody {
        body: MachineUnbound {
            user,
            machine: MachineId([5; 32]),
            effective_at: 1,
            compromised_from: None,
        },
        signer: root,
        sig: [0; 64],
    };
    assert!(!super::sharing_issuer_is_authorized(
        &bundle(vec![revoked]),
        user,
        root,
        &issuer,
        &local
    ));
}

#[tokio::test]
async fn shared_record_reader_rejects_non_members_from_committed_membership() {
    use crate::coordination::{
        ScopedPublicationKey, YachCoordinationDomain as CoordinationDomain,
        YachCoordinationRequest as CoordinationRequest, YachCoordinationRequestPayload as CoordinationRequestPayload,
        YachCoordinationResponse as CoordinationResponse,
    };
    use aves::coordination::{DomainId, UserId};
    let (sender, mut bus) = MockBus::new(8);
    let responder = tokio::spawn(async move {
        let envelope = bus.recv_request().await.unwrap();
        assert_eq!(envelope.test_target(), TypeId::of::<CoordinationDomain>());
        let request = envelope
            .test_downcast::<CoordinationRequest>()
            .ok()
            .unwrap();
        assert!(matches!(
            request.payload,
            CoordinationRequestPayload::ListMembers { .. }
        ));
        request
            .reply_to
            .send(Ok(CoordinationResponse::Members { records: Vec::new() }))
            .unwrap();
        let request = bus
            .recv_request()
            .await
            .unwrap()
            .test_downcast::<CoordinationRequest>()
            .ok()
            .unwrap();
        assert!(matches!(
            request.payload,
            CoordinationRequestPayload::GetPublication { .. }
        ));
        request
            .reply_to
            .send(Ok(CoordinationResponse::Publication { record: None }))
            .unwrap();
    });
    let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned()));
    let key = ScopedPublicationKey {
        domain: DomainId([1; 32]),
        origin_owner_user: UserId([2; 32]),
        source_project_id: [3; 16],
        source_ticket_id: [4; 16],
        operation_id: [5; 16],
    };
    let requester = aves::auth::MachineIssuerId::from(iroh::SecretKey::from_bytes(&[6; 32]).public());
    assert!(matches!(
        crate::project::remote_records::authorize_shared_record_reader(&context, key.domain, key, &requester).await,
        Err(crate::project::ProjectError::SharedRecordNotAuthorized),
    ));
    responder.await.unwrap();
}

#[tokio::test]
async fn project_sharing_defaults_to_disabled_without_a_binding() {
    let directory = TempDir::new().unwrap();
    apply_all_migrations(directory.path()).await.unwrap();
    let work = super::SharingWork {
        config_dir: directory.path().to_path_buf(),
        context: BusRpcContext::unavailable(),
        signer: None,
    };
    assert!(matches!(
        work.run("project", false, None, None).await.unwrap(),
        super::ProjectSharingState::Disabled
    ));
}

#[tokio::test]
async fn collective_binding_is_durable_and_retry_cannot_replace_domain() {
    use aves::coordination::{DomainId, GenesisFingerprint, UserId};
    let directory = TempDir::new().unwrap();
    apply_all_migrations(directory.path()).await.unwrap();
    let database = open_local_db(directory.path()).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    connection
        .execute(super::CREATE_PROJECT_SQL, ("project", "Project", 1_i64))
        .await
        .unwrap();
    let domain = serde_json::to_string(&DomainId([1; 32])).unwrap();
    let owner = serde_json::to_string(&UserId([2; 32])).unwrap();
    let fingerprint = serde_json::to_string(&GenesisFingerprint([3; 32])).unwrap();
    connection
        .execute(
            super::INSERT_COLLECTIVE_BINDING_SQL,
            ("project", domain, owner.clone(), fingerprint.clone()),
        )
        .await
        .unwrap();
    let work = super::SharingWork {
        config_dir: directory.path().to_path_buf(),
        context: BusRpcContext::unavailable(),
        signer: None,
    };
    let stored = work.binding("project").await.unwrap().unwrap();
    assert_eq!(stored.domain, DomainId([1; 32]));
    assert_eq!(stored.state, "enabling");
    let replacement = serde_json::to_string(&DomainId([9; 32])).unwrap();
    connection
        .execute(
            super::INSERT_COLLECTIVE_BINDING_SQL,
            ("project", replacement, owner, fingerprint),
        )
        .await
        .unwrap();
    assert_eq!(
        work.binding("project").await.unwrap().unwrap().domain,
        DomainId([1; 32])
    );
}

struct SharingSigner;

#[async_trait::async_trait]
impl crate::enclave::EnclaveRootSigningService for SharingSigner {
    async fn sign_root_record(
        &self,
        input: crate::enclave::SignRootRecordInput,
    ) -> Result<crate::enclave::RootRecordSignedOutput, crate::enclave::EnclaveError> {
        use crate::enclave::RootRecord;
        use aves::coordination::SignedBody;
        let signed_bytes = match input.record {
            RootRecord::CollectiveGenesis(body) => {
                let signer = body.owner_root;
                serde_json::to_vec(&SignedBody {
                    body,
                    signer,
                    sig: [42; 64],
                })
                .unwrap()
            }
            RootRecord::OwnerRegistration(body) => {
                let signer = body.root;
                serde_json::to_vec(&SignedBody {
                    body,
                    signer,
                    sig: [42; 64],
                })
                .unwrap()
            }
            RootRecord::CollectiveUserRegistered(body) => {
                let signer = body.root_key;
                serde_json::to_vec(&SignedBody {
                    body,
                    signer,
                    sig: [42; 64],
                })
                .unwrap()
            }
            RootRecord::CollectiveMachineBound(body) => serde_json::to_vec(&SignedBody {
                body,
                signer: aves::coordination::PublicKey([7; 32]),
                sig: [42; 64],
            })
            .unwrap(),
            _ => panic!("unexpected signing request"),
        };
        Ok(crate::enclave::RootRecordSignedOutput { signed_bytes })
    }
}

struct SharingMachineSigner;

#[async_trait::async_trait]
impl crate::coordination::YachCoordinationSudoService for SharingMachineSigner {
    async fn sign_machine_record(
        &self,
        input: crate::coordination::SignMachineRecordTypedInput,
    ) -> Result<crate::coordination::CoordinationSigned, crate::coordination::YachCoordinationError> {
        let crate::coordination::SignableMachineRecord::MachineRegistered(body) = input.record else {
            panic!("unexpected record")
        };
        let signer = body.machine_key;
        Ok(crate::coordination::CoordinationSigned {
            signed_bytes: serde_json::to_vec(&aves::coordination::SignedBody {
                body,
                signer,
                sig: [2; 64],
            })
            .unwrap(),
            event_id: aves::coordination::CoordinationEventId::from_bytes([9; 32]),
        })
    }
}

/// Drives the actual Project sharing worker against typed bus and signer mocks.
#[tokio::test]
async fn sharing_persists_before_genesis_reuses_domain_and_waits_for_commit() {
    use crate::coordination::{
        YachCoordinationDomain, YachCoordinationRequest, YachCoordinationRequestPayload, YachCoordinationResponse,
    };
    use crate::user::{UserDomain, UserPublicIdentity, UserRequest, UserRequestPayload, UserResponse};
    use aves::coordination::messages::{
        CoordinationRequest, CoordinationRequestPayload, CoordinationResponse, SubmissionStatus,
    };
    use aves::coordination::{ChainRecord, CoordinationDomain, DomainId, Height, UserId};
    use aves::machine::{MachineInventory, MachineRecord, MachineStatus, OnlineState, PeerAvailability};
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicU8, Ordering},
    };

    let directory = TempDir::new().unwrap();
    apply_all_migrations(directory.path()).await.unwrap();
    let database = open_local_db(directory.path()).await.unwrap();
    connect_database(&database)
        .await
        .unwrap()
        .execute(super::CREATE_PROJECT_SQL, ("project", "Project", 1_i64))
        .await
        .unwrap();
    let (sender, mut bus) = MockBus::new(16);
    let status = Arc::new(AtomicU8::new(0));
    let root = Arc::new(AtomicU8::new(7));
    let domains = Arc::new(Mutex::new(Vec::<DomainId>::new()));
    let committed = Arc::new(Mutex::new(Vec::new()));
    let submissions = Arc::new(Mutex::new(Vec::new()));
    let config = directory.path().to_path_buf();
    let bus_status = status.clone();
    let bus_root = root.clone();
    let observed = domains.clone();
    let bus_committed = committed.clone();
    let bus_submissions = submissions.clone();
    let responder = tokio::spawn(async move {
        while let Some(envelope) = bus.recv_request().await {
            if envelope.test_target() == TypeId::of::<UserDomain>() {
                let request = envelope.test_downcast::<UserRequest>().ok().unwrap();
                assert!(matches!(request.payload, UserRequestPayload::GetUserPublicIdentity));
                let machine = aves::auth::MachineIssuerId::from(iroh::SecretKey::from_bytes(&[3; 32]).public());
                let identity = UserPublicIdentity {
                    user_id: Some(UserId([1; 32])),
                    sonya_project_id: None,
                    display_name: None,
                    avatar_letter: None,
                    earned_bills: Vec::new(),
                    local_root_public_key: Some([bus_root.load(Ordering::SeqCst); 32]),
                    machine: MachineStatus {
                        inventory: MachineInventory {
                            local: MachineRecord {
                                machine_key: machine.to_string(),
                                name: "test".into(),
                            },
                        },
                        transport_identity: machine,
                        peers: PeerAvailability {
                            admitted_remote_machines: Vec::new(),
                            online: OnlineState::Unavailable,
                        },
                    },
                };
                request
                    .reply_to
                    .send(Ok(UserResponse::UserPublicIdentityRead { identity }))
                    .unwrap();
            } else if envelope.test_target() == TypeId::of::<CoordinationDomain>() {
                assert_eq!(envelope.test_target(), TypeId::of::<CoordinationDomain>());
                let request = envelope
                    .test_downcast::<CoordinationRequest>()
                    .ok()
                    .unwrap();
                let response = match request.payload {
                    CoordinationRequestPayload::Genesis { domain, genesis } => {
                        let db = open_local_db(&config).await.unwrap();
                        let connection = connect_database(&db).await.unwrap();
                        let mut rows = connection
                            .query(super::READ_COLLECTIVE_BINDING_SQL, ("project",))
                            .await
                            .unwrap();
                        let row = rows
                            .next()
                            .await
                            .unwrap()
                            .expect("binding must precede genesis");
                        assert_eq!(
                            serde_json::from_str::<DomainId>(&row.get::<String>(0).unwrap()).unwrap(),
                            domain
                        );
                        assert_eq!(row.get::<String>(3).unwrap(), "enabling");
                        assert_eq!(genesis.body.domain, domain);
                        observed.lock().unwrap().push(domain);
                        CoordinationResponse::Chain {
                            record: ChainRecord {
                                domain,
                                height: Height(0),
                            },
                        }
                    }
                    CoordinationRequestPayload::StartServer { .. } => CoordinationResponse::ServerStarted,
                    CoordinationRequestPayload::GetSubmissionStatus { event_id, .. } => {
                        let status = match bus_status.load(Ordering::SeqCst) {
                            0 => SubmissionStatus::Absent,
                            1 => SubmissionStatus::Pending,
                            _ if bus_committed.lock().unwrap().contains(&event_id) => {
                                SubmissionStatus::Committed { height: Height(1) }
                            }
                            _ => SubmissionStatus::Absent,
                        };
                        CoordinationResponse::SubmissionStatus { status }
                    }
                    _ => panic!("unexpected coordination request"),
                };
                request.reply_to.send(Ok(response)).unwrap();
            } else {
                assert_eq!(envelope.test_target(), TypeId::of::<YachCoordinationDomain>());
                let request = envelope
                    .test_downcast::<YachCoordinationRequest>()
                    .ok()
                    .unwrap();
                let response = match request.payload {
                    YachCoordinationRequestPayload::RegisterCollectiveOwner { record, .. } => {
                        let bytes =
                            serde_json::to_vec(&super::SharingRegistrationEvent::OwnerRegistration(&record)).unwrap();
                        let event_id = aves::coordination::CoordinationEventId::from_bytes(
                            super::SharingWork::digest(&bytes).unwrap(),
                        );
                        bus_committed.lock().unwrap().push(event_id);
                        YachCoordinationResponse::TransactionSubmitted { event_id }
                    }
                    YachCoordinationRequestPayload::RegisterUser { domain, record } => {
                        assert_eq!(domain, observed.lock().unwrap()[0]);
                        let bytes =
                            serde_json::to_vec(&super::SharingRegistrationEvent::UserRegistered(&record)).unwrap();
                        let event_id = aves::coordination::CoordinationEventId::from_bytes(
                            super::SharingWork::digest(&bytes).unwrap(),
                        );
                        bus_submissions.lock().unwrap().push("user");
                        bus_committed.lock().unwrap().push(event_id);
                        YachCoordinationResponse::TransactionSubmitted { event_id }
                    }
                    YachCoordinationRequestPayload::RegisterMachine { domain, .. } => {
                        assert_eq!(domain, observed.lock().unwrap()[0]);
                        let event_id = aves::coordination::CoordinationEventId::from_bytes([9; 32]);
                        bus_submissions.lock().unwrap().push("machine");
                        bus_committed.lock().unwrap().push(event_id);
                        YachCoordinationResponse::TransactionSubmitted { event_id }
                    }
                    YachCoordinationRequestPayload::BindMachine { domain, record } => {
                        assert_eq!(domain, observed.lock().unwrap()[0]);
                        let bytes =
                            serde_json::to_vec(&super::SharingRegistrationEvent::MachineBound(&record)).unwrap();
                        let event_id = aves::coordination::CoordinationEventId::from_bytes(
                            super::SharingWork::digest(&bytes).unwrap(),
                        );
                        bus_submissions.lock().unwrap().push("binding");
                        bus_committed.lock().unwrap().push(event_id);
                        YachCoordinationResponse::TransactionSubmitted { event_id }
                    }
                    YachCoordinationRequestPayload::ListMembers { .. } => {
                        YachCoordinationResponse::Members { records: Vec::new() }
                    }
                    _ => panic!("unexpected coordination request"),
                };
                request.reply_to.send(Ok(response)).unwrap();
            }
        }
    });
    let work = super::SharingWork {
        config_dir: directory.path().to_path_buf(),
        context: BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned())),
        signer: Some(Arc::new(SharingSigner)),
    };

    assert!(matches!(
        work.run("project", true, None, None).await.unwrap(),
        super::ProjectSharingState::Enabling
    ));
    let first = work.binding("project").await.unwrap().unwrap().domain;
    status.store(1, Ordering::SeqCst);
    assert!(matches!(
        work.run("project", true, None, None).await.unwrap(),
        super::ProjectSharingState::Enabling
    ));
    assert_eq!(work.binding("project").await.unwrap().unwrap().state, "enabling");
    assert_eq!(&*domains.lock().unwrap(), &[first, first]);

    root.store(8, Ordering::SeqCst);
    assert!(matches!(
        work.run("project", true, None, None).await,
        Err(super::ProjectError::SharingGenesisInputsChanged)
    ));
    assert_eq!(&*domains.lock().unwrap(), &[first, first]);
    assert_eq!(work.binding("project").await.unwrap().unwrap().domain, first);

    root.store(7, Ordering::SeqCst);
    status.store(2, Ordering::SeqCst);
    let enclave = crate::enclave::personal_chain_test_service(
        crate::enclave::RootStatus::Locked { public_key: [7; 32] },
        crate::enclave::certificates::CreatorDescriptorState::None,
        crate::enclave::certificates::PairingBundle {
            user_id: UserId([1; 32]),
            anchor: crate::enclave::certificates::Anchor {
                public_key: aves::coordination::PublicKey([7; 32]),
                domain: DomainId([4; 32]),
            },
            bindings: vec![],
            unbindings: vec![],
            profile: Default::default(),
            creator_descriptor: None,
        },
        aves::coordination::PublicKey([6; 32]),
    );
    let machine_signer = Arc::new(SharingMachineSigner);
    for _ in 0..3 {
        assert!(matches!(
            work.run("project", false, Some(machine_signer.clone()), Some(enclave.clone()))
                .await
                .unwrap(),
            super::ProjectSharingState::Enabling
        ));
    }
    assert!(
        matches!(work.run("project", false, Some(machine_signer.clone()), Some(enclave.clone())).await.unwrap(), super::ProjectSharingState::Enabled { domain, .. } if domain == first)
    );
    assert!(
        matches!(work.run("project", true, Some(machine_signer), Some(enclave)).await.unwrap(), super::ProjectSharingState::Enabled { domain, .. } if domain == first)
    );
    assert_eq!(&*submissions.lock().unwrap(), &["user", "machine", "binding"]);
    assert_eq!(work.binding("project").await.unwrap().unwrap().state, "enabled");
    assert_eq!(&*domains.lock().unwrap(), &[first, first, first, first, first, first]);
    responder.abort();
}

struct PairingAuth {
    config_dir: std::path::PathBuf,
    sharing_grants: Option<
        std::sync::Arc<
            std::sync::Mutex<
                Vec<(
                    aves::auth::MachineIssuerId,
                    aves::auth::RelationshipKey,
                    Option<aves::auth::PeerGrants>,
                )>,
            >,
        >,
    >,
}

#[async_trait::async_trait]
impl aves::auth::AuthSudoService for PairingAuth {
    async fn read_peer_grants(
        &self,
        _: aves::auth::messages::ReadPeerGrantsInput,
    ) -> Result<aves::auth::messages::PeerGrantsOutput, aves::auth::AvesAuthError> {
        Ok(aves::auth::messages::PeerGrantsOutput {
            effective: aves::auth::PeerGrants::default(),
            relationships: Default::default(),
        })
    }
    async fn set_peer_relationship(
        &self,
        input: aves::auth::messages::SetPeerRelationshipInput,
    ) -> Result<aves::auth::messages::SuccessOutput, aves::auth::AvesAuthError> {
        if let Some(grants) = &self.sharing_grants {
            grants
                .lock()
                .unwrap()
                .push((input.peer, input.relationship, input.grants));
            return Ok(aves::auth::messages::SuccessOutput {});
        }
        let db = open_local_db(&self.config_dir).await.unwrap();
        let connection = connect_database(&db).await.unwrap();
        let mut rows = connection
            .query(
                super::super::machine_ops::READ_PAIRING_INTENT_SQL,
                (input.peer.to_string(),),
            )
            .await
            .unwrap();
        let row = rows.next().await.unwrap().unwrap();
        if input.relationship.0 == "sharing_bootstrap" {
            // Sharing confirmations must stay non-candidate; assert the stored state.
            assert_eq!(row.get::<String>(0).unwrap(), "sharing");
            assert_eq!(row.get::<i64>(1).unwrap(), 0);
            return Ok(aves::auth::messages::SuccessOutput {});
        }
        assert_eq!(row.get::<i64>(1).unwrap(), 1);
        assert_eq!(row.get::<String>(2).unwrap(), "candidate");
        assert_eq!(input.relationship.0, "same_user");
        assert_eq!(input.grants, Some(aves::auth::PeerGrants::full()));
        Ok(aves::auth::messages::SuccessOutput {})
    }
    async fn pair_peer(
        &self,
        _: aves::auth::messages::PairPeerInput,
    ) -> Result<aves::auth::messages::SuccessOutput, aves::auth::AvesAuthError> {
        panic!("confirmed peer must not be reconfirmed")
    }
    async fn issue_jwt(
        &self,
        _: aves::auth::messages::IssueJwtInput,
    ) -> Result<aves::auth::messages::DelegatedJwtIssuedOutput, aves::auth::AvesAuthError> {
        unreachable!()
    }
    async fn issue_root_jwt(
        &self,
        _: aves::auth::messages::IssueRootJwtInput,
    ) -> Result<aves::auth::messages::JwtIssuedOutput, aves::auth::AvesAuthError> {
        unreachable!()
    }
    async fn issue_peer_jwt(
        &self,
        _: aves::auth::messages::IssuePeerJwtInput,
    ) -> Result<aves::auth::messages::PeerJwtIssuedOutput, aves::auth::AvesAuthError> {
        unreachable!()
    }
    async fn verify_jwt(
        &self,
        _: aves::auth::messages::VerifyJwtInput,
    ) -> Result<aves::auth::messages::VerifiedOutput, aves::auth::AvesAuthError> {
        unreachable!()
    }
    async fn revoke_jti(
        &self,
        _: aves::auth::messages::RevokeJtiInput,
    ) -> Result<aves::auth::messages::SuccessOutput, aves::auth::AvesAuthError> {
        unreachable!()
    }
    async fn revoke_peer(
        &self,
        _: aves::auth::messages::RevokePeerInput,
    ) -> Result<aves::auth::messages::SuccessOutput, aves::auth::AvesAuthError> {
        unreachable!()
    }
    async fn list_peers(
        &self,
        _: aves::auth::messages::ListPeersInput,
    ) -> Result<aves::auth::messages::PeersOutput, aves::auth::AvesAuthError> {
        unreachable!()
    }
    async fn list_pairing_candidates(
        &self,
        _: aves::auth::messages::ListPairingCandidatesInput,
    ) -> Result<aves::auth::messages::PairingCandidatesOutput, aves::auth::AvesAuthError> {
        unreachable!()
    }
    async fn create_invitation(
        &self,
        _: aves::auth::messages::CreateInvitationInput,
    ) -> Result<aves::auth::messages::InvitationOutput, aves::auth::AvesAuthError> {
        unreachable!()
    }
    async fn first_contact(
        &self,
        _: aves::auth::messages::FirstContactInput,
    ) -> Result<aves::auth::messages::FirstContactedOutput, aves::auth::AvesAuthError> {
        unreachable!()
    }
}

fn pairing_actor(temp: &TempDir) -> Actor {
    let (sender, _bus) = MockBus::new(4);
    let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned()));
    let (_, requests) = mpsc::channel(4);
    let (broadcasts, _) = mpsc::channel(4);
    let auth: std::sync::Arc<dyn aves::auth::AuthSudoService> = std::sync::Arc::new(PairingAuth {
        config_dir: temp.path().to_path_buf(),
        sharing_grants: None,
    });
    Actor::new(
        ProfileRoots::new(temp.path().to_path_buf(), temp.path().join("cache")),
        fixture_settings(),
        requests,
        broadcasts,
        ServiceReader::from_published_test_service(crate::ticket::unavailable_test_service()),
        context,
    )
    .with_auth(ServiceReader::from_published_test_service(auth))
}

#[tokio::test]
async fn pending_peer_list_does_not_block_reads_and_rejects_another_import() {
    use crate::project::messages::ProjectResponse;
    use crate::project::profile_history_transfer::ProjectImportOutcome;
    use crate::project::types::KnownTransferProject;

    let temp = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let mut actor = pairing_actor(&temp);
    let (started_tx, started_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    *actor.profile_list_gate.lock().unwrap() = Some((started_tx, release_rx));
    let peer: MachineIssuerId = iroh::SecretKey::generate().public().into();
    let mut captures = JoinSet::new();
    let mut reads = JoinSet::new();
    let mut attaches = JoinSet::new();
    let (first_tx, first_rx) = oneshot::channel();
    timeout(
        Duration::from_secs(5),
        actor.handle_message(
            ProjectRequest {
                payload: ProjectRequestPayload::ImportPairedProfile {
                    peer: peer.clone(),
                    mappings: vec![],
                },
                reply_to: first_tx,
            },
            &mut captures,
            &mut reads,
            &mut attaches,
        ),
    )
    .await
    .unwrap();
    timeout(Duration::from_secs(5), started_rx)
        .await
        .unwrap()
        .unwrap();

    let (read_tx, read_rx) = oneshot::channel();
    timeout(
        Duration::from_secs(5),
        actor.handle_message(
            ProjectRequest {
                payload: ProjectRequestPayload::ListProjects,
                reply_to: read_tx,
            },
            &mut captures,
            &mut reads,
            &mut attaches,
        ),
    )
    .await
    .unwrap();
    assert!(matches!(
        timeout(Duration::from_secs(5), read_rx)
            .await
            .unwrap()
            .unwrap(),
        Ok(ProjectResponse::ProjectsListed { .. })
    ));

    let (second_tx, second_rx) = oneshot::channel();
    actor
        .handle_message(
            ProjectRequest {
                payload: ProjectRequestPayload::ImportPairedProfile { peer, mappings: vec![] },
                reply_to: second_tx,
            },
            &mut captures,
            &mut reads,
            &mut attaches,
        )
        .await;
    assert!(matches!(second_rx.await.unwrap(), Err(ProjectError::ProfileImportBusy)));

    release_tx
        .send(vec![KnownTransferProject {
            id: "remote-project".into(),
            name: "Remote".into(),
            ticket_count: 0,
        }])
        .unwrap();
    let response = timeout(Duration::from_secs(5), first_rx)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let ProjectResponse::ProfileImported { summary } = response else {
        panic!("unexpected import response")
    };
    assert_eq!(summary.projects.len(), 1);
    assert_eq!(summary.projects[0].project_id, "remote-project");
    assert_eq!(summary.projects[0].outcome, ProjectImportOutcome::Declined);
    assert!(summary.projects_error.is_none());
}

#[tokio::test]
async fn paired_profile_import_refuses_a_concurrent_run() {
    let temp = TempDir::new().unwrap();
    let mut actor = pairing_actor(&temp);
    let lock = actor.profile_import_lock.clone();
    let _in_flight = lock.lock().await;
    let (reply_to, reply) = oneshot::channel();
    let request = ProjectRequest {
        payload: ProjectRequestPayload::ImportPairedProfile {
            peer: iroh::SecretKey::generate().public().into(),
            mappings: Vec::new(),
        },
        reply_to,
    };
    actor
        .handle_message(request, &mut JoinSet::new(), &mut JoinSet::new(), &mut JoinSet::new())
        .await;
    assert!(matches!(reply.await.unwrap(), Err(ProjectError::ProfileImportBusy)));
}

#[tokio::test]
async fn staging_purge_operation_refuses_unindexed_ticket() {
    let temp = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let mut actor = pairing_actor(&temp);
    let result = actor
        .handle_payload(ProjectRequestPayload::PurgePreservedSource {
            ticket_id: TicketId("unindexed".into()),
        })
        .await;
    assert!(result.is_err());
}

#[tokio::test]
async fn landed_reads_are_dispatched_to_background_reads() {
    let temp = tempfile::tempdir().unwrap();
    let mut actor = pairing_actor(&temp);
    let mut captures = JoinSet::new();
    let mut reads = JoinSet::new();
    let mut attaches = JoinSet::new();
    let ticket_id = TicketId(Uuid::new_v4().to_string());
    let requests = [
        ProjectRequestPayload::ReadLandedFile {
            ticket_id: ticket_id.clone(),
            stage_number: 1,
            path: "file".into(),
        },
        ProjectRequestPayload::ReadLandedAttribution {
            ticket_id,
            stage_number: 1,
            path: "file".into(),
            snapshot: "content\n".into(),
            binding: None,
        },
    ];
    for (index, payload) in requests.into_iter().enumerate() {
        let (reply_to, _reply) = oneshot::channel();
        timeout(
            Duration::from_secs(5),
            actor.handle_message(
                ProjectRequest { payload, reply_to },
                &mut captures,
                &mut reads,
                &mut attaches,
            ),
        )
        .await
        .expect("landed reads must return control to the mailbox");
        assert_eq!(reads.len(), index + 1);
    }
    while reads.join_next().await.is_some() {}
}

async fn seed_sharing_decision(
    temp: &TempDir,
    approved: bool,
) -> (
    crate::coordination::SharingNoticeKey,
    aves::auth::MachineIssuerId,
    aves::coordination::PublicKey,
) {
    use crate::coordination::{Invitation, MachineBound, MemberIdentityProof, MembershipDecision};
    use aves::coordination::{
        AUTHORITY_RULES_VERSION, ChainKind, DomainId, EncKey, GenesisDescriptor, InvitationId, MachineId, PublicKey,
        RecordHash, SignedBody, UserId,
    };

    let domain = DomainId([31; 32]);
    let invitation_id = InvitationId([32; 32]);
    let owner_user = UserId([33; 32]);
    let target_user = UserId([34; 32]);
    let owner_root = PublicKey([35; 32]);
    let owner_secret = iroh::SecretKey::from_bytes(&[36; 32]);
    let owner_machine = PublicKey(*owner_secret.public().as_bytes());
    let target_root = PublicKey([37; 32]);
    let proof = MemberIdentityProof {
        source_domain: DomainId([38; 32]),
        certificate: SignedBody {
            body: MachineBound {
                user: target_user,
                machine: MachineId([39; 32]),
                machine_key: PublicKey([40; 32]),
                sonya_key: target_root,
                enc_key: EncKey([41; 32]),
                enc_epoch: 0,
            },
            signer: target_root,
            sig: [42; 64],
        },
    };
    let descriptor = SignedBody {
        body: GenesisDescriptor {
            domain,
            kind: ChainKind::Collective,
            owner_user,
            owner_root,
            creator_machine: owner_machine,
            initial_roster: vec![(owner_machine, 1)],
            rules_version: AUTHORITY_RULES_VERSION,
        },
        signer: owner_root,
        sig: [43; 64],
    };
    let fingerprint = aves::coordination::GenesisFingerprint(
        super::SharingWork::digest(&serde_json::to_vec(&descriptor).unwrap()).unwrap(),
    );
    let invitation = SignedBody {
        body: Invitation {
            domain,
            invitation: invitation_id,
            revision: 1,
            target_user,
            target_root,
            proof: proof.clone(),
        },
        signer: owner_root,
        sig: [44; 64],
    };
    let decision = SignedBody {
        body: MembershipDecision {
            domain,
            invitation: invitation_id,
            revision: 1,
            approved,
            member: target_user,
            root: target_root,
            proof: proof.clone(),
        },
        signer: owner_root,
        sig: [45; 64],
    };
    let peer = aves::auth::MachineIssuerId::from(owner_secret.public());
    let db = open_local_db(temp.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    connection
        .execute(
            super::INSERT_SHARING_INVITATION_SQL,
            (
                serde_json::to_string(&domain).unwrap(),
                serde_json::to_string(&invitation_id).unwrap(),
                serde_json::to_string(&target_user).unwrap(),
                peer.to_string(),
                serde_json::to_vec(&proof).unwrap(),
                serde_json::to_vec(&invitation).unwrap(),
                serde_json::to_vec(&descriptor).unwrap(),
                serde_json::to_string(&fingerprint).unwrap(),
                serde_json::to_string(&RecordHash([46; 32])).unwrap(),
            ),
        )
        .await
        .unwrap();
    connection
        .execute(
            super::SET_SHARING_DECISION_SQL,
            (
                serde_json::to_vec(&decision).unwrap(),
                serde_json::to_string(&domain).unwrap(),
                serde_json::to_string(&invitation_id).unwrap(),
                serde_json::to_string(&target_user).unwrap(),
                serde_json::to_vec(&decision).unwrap(),
            ),
        )
        .await
        .unwrap();
    (
        crate::coordination::SharingNoticeKey {
            collective_domain: domain,
            invitation: invitation_id,
            target_user,
        },
        peer,
        owner_machine,
    )
}

fn join_responder(
    mut bus: MockBus,
    count: usize,
    expected_owner: aves::coordination::PublicKey,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        use aves::coordination::messages::{CoordinationRequest, CoordinationRequestPayload, CoordinationResponse};
        use aves::coordination::{CoordinationDomain, Height};
        for _ in 0..count {
            let envelope = bus.recv_request().await.unwrap();
            assert_eq!(envelope.test_target(), TypeId::of::<CoordinationDomain>());
            let request = envelope
                .test_downcast::<CoordinationRequest>()
                .ok()
                .unwrap();
            let domain = match request.payload {
                CoordinationRequestPayload::JoinChain {
                    descriptor,
                    expected_snapshot_hash,
                    participants,
                } => {
                    assert_eq!(descriptor.body.creator_machine, expected_owner);
                    assert_eq!(expected_snapshot_hash, Some(aves::coordination::RecordHash([46; 32])));
                    assert_eq!(participants, vec![expected_owner]);
                    descriptor.body.domain
                }
                payload => panic!("unexpected coordination request: {payload:?}"),
            };
            request
                .reply_to
                .send(Ok(CoordinationResponse::Chain {
                    record: aves::coordination::ChainRecord {
                        domain,
                        height: Height(0),
                    },
                }))
                .unwrap();
        }
    })
}

#[tokio::test]
async fn recipient_approval_persists_binding_grants_peer_and_joins() {
    let temp = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let (key, peer, owner_machine) = seed_sharing_decision(&temp, true).await;
    let (sender, bus) = MockBus::new(4);
    let join = join_responder(bus, 1, owner_machine);
    let grants = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let auth: std::sync::Arc<dyn aves::auth::AuthSudoService> = std::sync::Arc::new(PairingAuth {
        config_dir: temp.path().to_path_buf(),
        sharing_grants: Some(grants.clone()),
    });
    let (broadcasts, _) = mpsc::channel(4);
    Actor::apply_recipient_approval(
        temp.path().to_path_buf(),
        BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned())),
        Some(auth),
        super::sharing_bootstrap_operations(),
        broadcasts,
        peer,
        key,
    )
    .await
    .unwrap();
    join.await.unwrap();
    let connection = connect_database(&open_local_db(temp.path()).await.unwrap())
        .await
        .unwrap();
    let mut rows = connection
        .query("SELECT count(*) FROM project_collective_bindings", ())
        .await
        .unwrap();
    assert_eq!(rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(), 1);
    let grant_rows = grants.lock().unwrap();
    assert_eq!(grant_rows.len(), 1);
    assert_eq!(
        grant_rows[0].1.0,
        "sharing:".to_owned() + super::coordination_id_hex(&key.collective_domain.0).as_str()
    );
    let granted = grant_rows[0].2.as_ref().unwrap();
    assert_eq!(granted.protocols.len(), 3);
    let aves::auth::OperationGrants::Only(operations) = &granted.operations else {
        panic!("sharing grants must be narrow")
    };
    let response_operation = PROJECT_REQUEST_PAYLOAD_OPERATIONS
        .iter()
        .find(|operation| operation.operation == "respondToSharingInvitation")
        .unwrap();
    assert!(!operations.contains(&QualifiedOperation(response_operation.qualified_operation.to_owned())));
}

#[tokio::test]
async fn repeating_recipient_approval_does_not_create_another_binding_or_project() {
    let temp = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let (key, peer, owner_machine) = seed_sharing_decision(&temp, true).await;
    let (sender, bus) = MockBus::new(4);
    let join = join_responder(bus, 2, owner_machine);
    let grants = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let auth: std::sync::Arc<dyn aves::auth::AuthSudoService> = std::sync::Arc::new(PairingAuth {
        config_dir: temp.path().to_path_buf(),
        sharing_grants: Some(grants.clone()),
    });
    let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned()));
    let (broadcasts, _) = mpsc::channel(4);
    for _ in 0..2 {
        Actor::apply_recipient_approval(
            temp.path().to_path_buf(),
            context.clone(),
            Some(auth.clone()),
            super::sharing_bootstrap_operations(),
            broadcasts.clone(),
            peer.clone(),
            key,
        )
        .await
        .unwrap();
    }
    join.await.unwrap();
    let connection = connect_database(&open_local_db(temp.path()).await.unwrap())
        .await
        .unwrap();
    let mut rows = connection
        .query("SELECT count(*) FROM project_collective_bindings", ())
        .await
        .unwrap();
    assert_eq!(rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(), 1);
    let mut rows = connection
        .query("SELECT count(*) FROM projects", ())
        .await
        .unwrap();
    assert_eq!(rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(), 1);
    assert_eq!(grants.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn tampered_recipient_bootstrap_fingerprint_is_refused_without_binding() {
    let temp = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let (key, peer, _) = seed_sharing_decision(&temp, true).await;
    let connection = connect_database(&open_local_db(temp.path()).await.unwrap())
        .await
        .unwrap();
    connection.execute(
        "UPDATE project_sharing_invitations SET genesis_fingerprint = ? WHERE collective_domain_id = ? AND invitation_id = ? AND target_user_id = ?",
        (
            serde_json::to_string(&aves::coordination::GenesisFingerprint([99; 32])).unwrap(),
            serde_json::to_string(&key.collective_domain).unwrap(),
            serde_json::to_string(&key.invitation).unwrap(),
            serde_json::to_string(&key.target_user).unwrap(),
        ),
    ).await.unwrap();
    let (sender, _) = MockBus::new(2);
    let (broadcasts, _) = mpsc::channel(2);
    let result = Actor::apply_recipient_approval(
        temp.path().to_path_buf(),
        BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned())),
        None,
        super::sharing_bootstrap_operations(),
        broadcasts,
        peer,
        key,
    )
    .await;
    assert!(matches!(
        result,
        Err(crate::project::ProjectError::SharingHandshakeUnauthorized)
    ));
    let mut rows = connection
        .query("SELECT count(*) FROM project_collective_bindings", ())
        .await
        .unwrap();
    assert_eq!(rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(), 0);
}

#[tokio::test]
async fn denied_recipient_decision_never_widens_grants_or_binds_project() {
    let temp = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let (key, peer, _) = seed_sharing_decision(&temp, false).await;
    let grants = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let auth: std::sync::Arc<dyn aves::auth::AuthSudoService> = std::sync::Arc::new(PairingAuth {
        config_dir: temp.path().to_path_buf(),
        sharing_grants: Some(grants.clone()),
    });
    let (sender, _) = MockBus::new(2);
    let (broadcasts, _) = mpsc::channel(2);
    let result = Actor::apply_recipient_approval(
        temp.path().to_path_buf(),
        BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned())),
        Some(auth),
        super::sharing_bootstrap_operations(),
        broadcasts,
        peer,
        key,
    )
    .await;
    assert!(matches!(
        result,
        Err(crate::project::ProjectError::SharingHandshakeUnauthorized)
    ));
    assert!(grants.lock().unwrap().is_empty());
    let connection = connect_database(&open_local_db(temp.path()).await.unwrap())
        .await
        .unwrap();
    let mut rows = connection
        .query("SELECT count(*) FROM project_collective_bindings", ())
        .await
        .unwrap();
    assert_eq!(rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(), 0);
}

#[tokio::test]
async fn sharing_confirmation_never_creates_adoption_candidate() {
    let temp = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let actor = pairing_actor(&temp);
    let peer = aves::auth::MachineIssuerId::from(iroh::SecretKey::from_bytes(&[3; 32]).public());
    actor
        .confirm_connection(peer.clone(), crate::project::ConnectionIntent::Sharing)
        .await
        .unwrap();
    let db = open_local_db(temp.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    let mut rows = connection
        .query(super::super::machine_ops::READ_PAIRING_INTENT_SQL, (peer.to_string(),))
        .await
        .unwrap();
    let row = rows.next().await.unwrap().unwrap();
    assert_eq!(row.get::<String>(0).unwrap(), "sharing");
    assert_eq!(row.get::<i64>(1).unwrap(), 0);
}

#[tokio::test]
async fn pairing_bundle_rejects_non_candidate_before_certification() {
    let temp = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let actor = pairing_actor(&temp);
    let key = iroh::SecretKey::from_bytes(&[4; 32]).public();
    let peer = aves::auth::MachineIssuerId::from(key);
    actor
        .confirm_connection(peer.clone(), crate::project::ConnectionIntent::Sharing)
        .await
        .unwrap();
    let public = aves::coordination::PublicKey(*key.as_bytes());
    assert!(matches!(
        actor
            .read_pairing_bundle(peer, public, public, public)
            .await,
        Err(crate::project::ProjectError::PeerIdentityMismatch)
    ));
}

#[tokio::test]
async fn same_user_promotion_records_candidate_before_success() {
    let temp = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let actor = pairing_actor(&temp);
    let peer = aves::auth::MachineIssuerId::from(iroh::SecretKey::from_bytes(&[5; 32]).public());
    actor
        .confirm_connection(peer.clone(), crate::project::ConnectionIntent::SameUser)
        .await
        .unwrap();
    let db = open_local_db(temp.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    let mut rows = connection
        .query(super::super::machine_ops::READ_PAIRING_INTENT_SQL, (peer.to_string(),))
        .await
        .unwrap();
    let row = rows.next().await.unwrap().unwrap();
    assert_eq!(row.get::<i64>(1).unwrap(), 1);
    assert_eq!(row.get::<String>(2).unwrap(), "complete");
}

#[test]
fn publication_context_request_is_privileged() {
    let request = ProjectRequestPayload::ReadPublicationContext {
        flow_id: FlowId(Uuid::nil()),
        execution_id: aves::flow::FlowExecutionId(Uuid::nil()),
        execution_root: "/execution".into(),
        project_id: crate::ticket::ProjectId("project-1".into()),
    };
    assert!(serde_json::to_string(&request).is_err());
}

#[test]
fn publication_records_request_is_privileged() {
    let request = ProjectRequestPayload::ReadPublicationRecords {
        flow_id: FlowId(Uuid::nil()),
        execution_id: aves::flow::FlowExecutionId(Uuid::nil()),
        execution_root: "/execution".into(),
        project_id: crate::ticket::ProjectId("project-1".into()),
    };
    assert!(serde_json::to_string(&request).is_err());
}

#[test]
fn publication_snapshot_absent_evidence_is_unattested_and_empty_is_not_ready() {
    use crate::project::records::{PublicationAttestation, publication_attestation, require_publication_records};
    assert!(matches!(
        publication_attestation(None, None, None),
        PublicationAttestation::Unattested
    ));
    assert!(matches!(
        require_publication_records(&[], &Default::default()),
        Err(crate::project::ProjectError::PublicationSnapshotNotReady)
    ));
}

#[tokio::test]
async fn publication_record_candidates_are_ordered_and_scoped() {
    let temp = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let db = open_local_db(temp.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    for (execution, flow, stage, ticket) in [
        ("b", "b", 2_i64, "ticket"),
        ("c", "a", 1, "ticket"),
        ("a", "a", 1, "ticket"),
        ("d", "a", 1, "other"),
    ] {
        connection.execute("INSERT INTO job_records (execution_id, flow_id, record_location, landing_marker, landing_phase, captured_project_id, captured_ticket_id, captured_stage_number) VALUES (?1, ?2, '', 1, 'done', 'project', ?3, ?4)", (execution, flow, ticket, stage)).await.unwrap();
    }
    let mut rows = connection
        .query(
            super::super::records::PUBLICATION_SNAPSHOT_RECORDS,
            ("project", "ticket", 3_i64),
        )
        .await
        .unwrap();
    let mut executions = Vec::new();
    while let Some(row) = rows.next().await.unwrap() {
        executions.push(row.get::<String>(1).unwrap());
    }
    assert_eq!(executions, ["a", "c", "b"]);
}

#[tokio::test]
async fn publication_report_lookup_uses_raw_root_hex() {
    use crate::project::records::{
        PUBLICATION_SNAPSHOT_ATTESTATION, PublicationAttestation, publication_attestation, publication_record_root_key,
    };
    let temp = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let db = open_local_db(temp.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    let descriptor_root = aves::machine::ContentRoot::Raw(blake3::hash(b"").into());
    let root = publication_record_root_key(descriptor_root).unwrap();
    connection.execute("INSERT INTO job_record_verification_reports (execution_id, record_root, source_domain_id, signed_bytes, event_id, report_reference, source_proof_reference) VALUES (?1, ?2, 'source', ?3, 'event', ?4, ?5)", ("execution", "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262", vec![1_u8], vec![2_u8], vec![3_u8])).await.unwrap();
    let mut rows = connection
        .query(PUBLICATION_SNAPSHOT_ATTESTATION, ("execution", root))
        .await
        .unwrap();
    let row = rows.next().await.unwrap().unwrap();
    assert!(
        matches!(publication_attestation(row.get(0).unwrap(), row.get(1).unwrap(), row.get(2).unwrap()),
        PublicationAttestation::Attested { report_reference: Some(report), source_proof_reference: Some(proof), signed_bytes: Some(signed) }
            if report == [2] && proof == [3] && signed == [1])
    );
}

#[tokio::test]
async fn publication_records_read_returns_unattested_then_attested() {
    use crate::enclave::certificates::{CreatorDescriptor, CreatorDescriptorState};
    use crate::project::records::PublicationAttestation;
    use crate::project::workspace::{
        HandedOverProjectRoot, PublishedRecord, RootStore, WorkspaceCancelMode, WorkspaceIntent, WorkspaceIntentSource,
        WorkspaceOwner, WorkspaceOwnerKind,
    };
    use crate::ticket::{
        ProjectId, Ticket, TicketDomain, TicketId, TicketRequest, TicketRequestPayload, TicketResponse, TicketState,
    };
    use arrow::array::{ArrayRef, StringArray};
    use arrow::datatypes::{DataType, Field, Metadata, Schema};
    use arrow::record_batch::RecordBatch;
    use aves::coordination::{
        ChainKind, DomainId, GenesisDescriptor, GenesisFingerprint, PublicKey, SignedBody, UserId,
    };
    use aves::flow::FlowExecutionId;
    use aves::machine::messages::{MachineRequest, MachineRequestPayload, MachineResponse};
    use aves::machine::{ContentEnvelope, ContentHash, ContentRoot, MachineDomain};
    use parquet::arrow::ArrowWriter;
    use std::sync::Arc;

    let temp = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let root = temp.path().join("repository");
    let mount = temp.path().join("execution");
    std::fs::create_dir(&root).unwrap();
    std::fs::create_dir(&mount).unwrap();
    gix::init(&root).unwrap();
    let root = std::fs::canonicalize(root).unwrap();
    let mount = std::fs::canonicalize(mount).unwrap();
    let project_id = ProjectId("project-1".into());
    let ticket_id = TicketId("ticket-1".into());
    let publication_flow = FlowId(Uuid::new_v4());
    let publication_execution = FlowExecutionId(Uuid::new_v4());
    let flow = FlowId(Uuid::new_v4());
    let execution = FlowExecutionId(Uuid::new_v4());
    let db = open_local_db(temp.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    connection
        .execute(
            "INSERT INTO projects (id, name, created_at) VALUES ('project-1', 'Project', 1)",
            (),
        )
        .await
        .unwrap();
    connection
        .execute(
            "INSERT INTO project_local_bindings (project_id, root_path) VALUES ('project-1', ?1)",
            (root.to_str().unwrap(),),
        )
        .await
        .unwrap();
    WorkspaceIntent::save(
        temp.path(),
        WorkspaceIntent {
            flow_id: publication_flow,
            project_id: Some(project_id.clone()),
            source: WorkspaceIntentSource::Project {
                root: HandedOverProjectRoot::new(&root).unwrap(),
            },
            scope: None,
            agent_identity: None,
            team: None,
            cancel_mode: WorkspaceCancelMode::Discard,
            owner: Some(WorkspaceOwner {
                kind: WorkspaceOwnerKind::Publication,
                reference: publication_flow.to_string(),
            }),
            controller: None,
            review_parent: None,
            phase_branch: None,
        },
    )
    .await
    .unwrap();
    let root_record = RootStore::record(
        publication_flow,
        publication_execution,
        &root,
        &mount,
        None,
        "commit".into(),
        false,
    )
    .unwrap();
    RootStore::new(temp.path())
        .save(&root_record)
        .await
        .unwrap();

    let ciphertext = b"fixture ciphertext".to_vec();
    let hash = blake3::hash(&ciphertext);
    let machine = aves::auth::MachineIssuerId::from(iroh::SecretKey::from_bytes(&[7; 32]).public());
    let descriptor = PublishedRecord {
        root: ContentRoot::Raw(hash.into()),
        execution_id: execution,
        format_version: 6,
        envelopes: vec![ContentEnvelope {
            signer: machine.clone(),
            recipient: machine,
            ciphertext_hash: ContentHash(hash.into()),
            encapsulated_key: [1; 32],
            wrapped_key: vec![2],
            signature: [3; 64],
        }],
    };
    connection.execute("INSERT INTO job_records (execution_id, flow_id, record_location, landing_marker, landing_phase, landing_decision, discard_retention_deadline, publication_descriptor_json, captured_project_id, captured_ticket_id, captured_stage_number) VALUES (?1, ?2, '', 1, 'done', 'discarded', ?3, ?4, 'project-1', 'ticket-1', 1)", (execution.to_string(), flow.to_string(), i64::MAX, serde_json::to_string(&descriptor).unwrap())).await.unwrap();

    let values = [
        ("schema_version", "6".to_owned()),
        ("flow_id", flow.to_string()),
        ("execution_id", execution.to_string()),
        ("project_id", "project-1".into()),
        ("ticket_id", "ticket-1".into()),
        ("stage_number", "1".into()),
        ("outcome", "Aborted".into()),
    ];
    let schema = Arc::new(Schema::new_with_metadata(
        values
            .iter()
            .map(|(name, _)| Field::new(*name, DataType::Utf8, false))
            .collect::<Vec<_>>(),
        Metadata::from([("yach.job_record.schema_version".to_string(), "6".to_string())]),
    ));
    let columns: Vec<ArrayRef> = values
        .iter()
        .map(|(_, value)| Arc::new(StringArray::from(vec![value.as_str()])) as ArrayRef)
        .collect();
    let batch = RecordBatch::try_new(schema.clone(), columns).unwrap();
    let parquet_path = temp.path().join("fixture.parquet");
    let mut writer = ArrowWriter::try_new(std::fs::File::create(&parquet_path).unwrap(), schema, None).unwrap();
    writer.write(&batch).unwrap();
    writer.close().unwrap();
    let plaintext = std::fs::read(parquet_path).unwrap();

    let owner = UserId([5; 32]);
    let key = PublicKey([6; 32]);
    let signed = SignedBody {
        body: GenesisDescriptor {
            domain: DomainId([4; 32]),
            kind: ChainKind::Personal,
            owner_user: owner,
            owner_root: key,
            creator_machine: key,
            initial_roster: vec![(key, 1)],
            rules_version: 1,
        },
        signer: key,
        sig: [0; 64],
    };
    let enclave = crate::enclave::descriptor_test_service(CreatorDescriptorState::Created {
        descriptor: CreatorDescriptor {
            signed_bytes: serde_json::to_vec(&signed).unwrap(),
            fingerprint: GenesisFingerprint([0; 32]),
        },
    });
    let (tickets, mut ticket_requests) = crate::ticket::test_service_channel();
    let ticket_context = json!({ "ticket_id": ticket_id.clone(), "project_id": project_id.clone() });
    tokio::spawn(async move {
        while let Some(request) = ticket_requests.recv().await {
            assert!(matches!(
                request.payload,
                TicketRequestPayload::ReadPublicationContext { .. }
            ));
            let _ = request
                .reply_to
                .send(Ok(TicketResponse::PublicationContextRead {
                    context: serde_json::from_value(ticket_context.clone()).unwrap(),
                }));
        }
    });
    let ticket = Ticket {
        creation_key: None,
        just_do_it: false,
        id: ticket_id,
        project_id: project_id.clone(),
        title: "Ticket".into(),
        work_instruction: None,
        tags: Vec::new(),
        state: TicketState::Active,
        current_stage: 2,
        entries: Vec::new(),
        closed_at: None,
    };
    let (sender, mut bus) = MockBus::new(8);
    let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("test".into()));
    let (_, requests) = mpsc::channel(4);
    let (broadcasts, _) = mpsc::channel(4);
    let mut actor = Actor::new(
        ProfileRoots::new(temp.path().to_path_buf(), temp.path().join("cache")),
        fixture_settings(),
        requests,
        broadcasts,
        ServiceReader::from_published_test_service(tickets),
        context,
    )
    .with_enclave(ServiceReader::from_published_test_service(enclave));

    for with_report in [false, true] {
        if with_report {
            connection.execute("INSERT INTO job_record_verification_reports (execution_id, record_root, source_domain_id, signed_bytes, event_id, report_reference, source_proof_reference) VALUES (?1, ?2, 'source', ?3, 'event', ?4, ?5)", (execution.to_string(), hash.to_hex().to_string(), vec![1_u8], vec![2_u8], vec![3_u8])).await.unwrap();
        }
        let (reply, result) = oneshot::channel();
        let mut captures = JoinSet::new();
        let mut reads = JoinSet::new();
        let mut attaches = JoinSet::new();
        actor
            .handle_message(
                ProjectRequest {
                    payload: ProjectRequestPayload::ReadPublicationRecords {
                        flow_id: publication_flow,
                        execution_id: publication_execution,
                        execution_root: mount.clone(),
                        project_id: project_id.clone(),
                    },
                    reply_to: reply,
                },
                &mut captures,
                &mut reads,
                &mut attaches,
            )
            .await;
        let request = bus
            .expect_request::<TicketDomain, TicketRequest>(Duration::from_secs(5))
            .await;
        assert!(matches!(request.payload, TicketRequestPayload::GetTicket { .. }));
        request
            .reply_to
            .send(Ok(TicketResponse::TicketFound { ticket: ticket.clone() }))
            .unwrap();
        let request = bus
            .expect_request::<MachineDomain, MachineRequest>(Duration::from_secs(5))
            .await;
        assert!(matches!(request.payload, MachineRequestPayload::ReadContent { .. }));
        request
            .reply_to
            .send(Ok(MachineResponse::ContentBytes {
                bytes: ciphertext.clone(),
            }))
            .unwrap();
        let request = bus
            .expect_request::<MachineDomain, MachineRequest>(Duration::from_secs(5))
            .await;
        assert!(matches!(request.payload, MachineRequestPayload::DecryptContent { .. }));
        request
            .reply_to
            .send(Ok(MachineResponse::ContentDecrypted {
                plaintext: plaintext.clone(),
            }))
            .unwrap();
        let response = result.await.unwrap().unwrap();
        let crate::project::ProjectResponse::PublicationRecordsRead { snapshot } = response else {
            panic!("unexpected response")
        };
        assert_eq!(snapshot.origin_owner_user, owner);
        assert_eq!(snapshot.records.len(), 1);
        if with_report {
            assert!(
                matches!(&snapshot.records[0].attestation, PublicationAttestation::Attested {
                report_reference: Some(report), source_proof_reference: Some(proof), signed_bytes: Some(signed)
            } if report == &[2] && proof == &[3] && signed == &[1])
            );
        } else {
            assert!(matches!(
                &snapshot.records[0].attestation,
                PublicationAttestation::Unattested
            ));
        }
    }
}

#[tokio::test]
async fn publication_context_checks_owner_project_binding_and_mount() {
    use crate::project::ProjectError;
    use crate::project::workspace::{
        HandedOverProjectRoot, RootStore, WorkspaceCancelMode, WorkspaceIntent, WorkspaceIntentSource, WorkspaceOwner,
        WorkspaceOwnerKind,
    };
    use crate::ticket::ProjectId;
    use aves::flow::FlowExecutionId;

    let temp = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let root = temp.path().join("repository");
    let mount = temp.path().join("execution");
    std::fs::create_dir(&root).unwrap();
    std::fs::create_dir(&mount).unwrap();
    gix::init(&root).unwrap();
    let root = std::fs::canonicalize(root).unwrap();
    let mount = std::fs::canonicalize(mount).unwrap();
    let db = open_local_db(temp.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    connection
        .execute(
            "INSERT INTO projects (id, name, created_at) VALUES ('project-1', 'Project', 1)",
            (),
        )
        .await
        .unwrap();
    connection
        .execute(
            "INSERT INTO project_local_bindings (project_id, root_path) VALUES ('project-1', ?1)",
            (root.to_str().unwrap(),),
        )
        .await
        .unwrap();
    let flow_id = FlowId(Uuid::new_v4());
    let execution_id = FlowExecutionId(Uuid::new_v4());
    let mut intent = WorkspaceIntent {
        flow_id,
        project_id: Some(ProjectId("project-1".into())),
        source: WorkspaceIntentSource::Project {
            root: HandedOverProjectRoot::new(&root).unwrap(),
        },
        scope: None,
        agent_identity: None,
        team: None,
        cancel_mode: WorkspaceCancelMode::Discard,
        owner: Some(WorkspaceOwner {
            kind: WorkspaceOwnerKind::Publication,
            reference: flow_id.to_string(),
        }),
        controller: None,
        review_parent: None,
        phase_branch: None,
    };
    WorkspaceIntent::save(temp.path(), intent.clone())
        .await
        .unwrap();
    let record = RootStore::record(flow_id, execution_id, &root, &mount, None, "commit".into(), false).unwrap();
    RootStore::new(temp.path()).save(&record).await.unwrap();
    let (sender, _bus) = MockBus::new(4);
    let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned()));
    let (_request_sender, requests) = mpsc::channel(4);
    let (broadcasts, _events) = mpsc::channel(4);
    let actor = Actor::new(
        ProfileRoots::new(temp.path().to_path_buf(), temp.path().join("cache")),
        fixture_settings(),
        requests,
        broadcasts,
        ServiceReader::from_published_test_service(crate::ticket::unavailable_test_service()),
        context,
    );
    let project = ProjectId("project-1".into());
    let result = actor
        .read_publication_context(flow_id, execution_id, mount.clone(), project.clone())
        .await
        .unwrap();
    assert_eq!(result.repository_path, root);
    assert_eq!(result.project_id, project);
    assert!(matches!(
        actor
            .read_publication_context(flow_id, execution_id, root.clone(), project.clone())
            .await,
        Err(ProjectError::PublicationMountMismatch)
    ));
    assert!(matches!(
        actor
            .read_publication_context(flow_id, execution_id, mount.clone(), ProjectId("other".into()))
            .await,
        Err(ProjectError::PublicationProjectMismatch)
    ));
    intent.owner.as_mut().unwrap().kind = WorkspaceOwnerKind::TicketStage;
    WorkspaceIntent::save(temp.path(), intent).await.unwrap();
    assert!(matches!(
        actor
            .read_publication_context(flow_id, execution_id, mount.clone(), project.clone())
            .await,
        Err(ProjectError::PublicationOwnerMismatch)
    ));
    connection
        .execute("DELETE FROM project_local_bindings WHERE project_id = 'project-1'", ())
        .await
        .unwrap();
    let mut intent = WorkspaceIntent::load(temp.path(), flow_id)
        .await
        .unwrap()
        .unwrap();
    intent.owner.as_mut().unwrap().kind = WorkspaceOwnerKind::Publication;
    WorkspaceIntent::save(temp.path(), intent).await.unwrap();
    assert!(matches!(
        actor
            .read_publication_context(flow_id, execution_id, mount, project)
            .await,
        Err(ProjectError::PublicationBindingMissing)
    ));
}

type RoutineTestFuture<'a, T, E> = std::pin::Pin<Box<dyn std::future::Future<Output = Result<T, E>> + Send + 'a>>;

macro_rules! unavailable_routine_method {
    ($method:ident, $input:ty, $output:ty, $error:expr, $error_type:ty) => {
        fn $method<'a, 'b>(&'a self, _: $input) -> RoutineTestFuture<'b, $output, $error_type>
        where
            'a: 'b,
            Self: 'b,
        {
            Box::pin(async { Err($error) })
        }
    };
}

struct UnavailableRoutineHooks;
impl tyto::HooksManagementService for UnavailableRoutineHooks {
    unavailable_routine_method!(
        list_sources,
        tyto::HooksListSourcesInput,
        tyto::HooksSourcesOutput,
        tyto::HooksError::ServerStopped,
        tyto::HooksError
    );
    unavailable_routine_method!(
        create_source,
        tyto::HooksCreateSourceInput,
        tyto::HooksSourceOutput,
        tyto::HooksError::ServerStopped,
        tyto::HooksError
    );
    unavailable_routine_method!(
        edit_source,
        tyto::HooksEditSourceInput,
        tyto::HooksSourceOutput,
        tyto::HooksError::ServerStopped,
        tyto::HooksError
    );
    unavailable_routine_method!(
        enable_source,
        tyto::HooksEnableSourceInput,
        tyto::HooksSuccessOutput,
        tyto::HooksError::ServerStopped,
        tyto::HooksError
    );
    unavailable_routine_method!(
        disable_source,
        tyto::HooksDisableSourceInput,
        tyto::HooksSuccessOutput,
        tyto::HooksError::ServerStopped,
        tyto::HooksError
    );
    unavailable_routine_method!(
        delete_source,
        tyto::HooksDeleteSourceInput,
        tyto::HooksSuccessOutput,
        tyto::HooksError::ServerStopped,
        tyto::HooksError
    );
    unavailable_routine_method!(
        read_endpoint,
        tyto::HooksReadEndpointInput,
        tyto::HooksEndpointOutput,
        tyto::HooksError::ServerStopped,
        tyto::HooksError
    );
    unavailable_routine_method!(
        set_endpoint,
        tyto::HooksSetEndpointInput,
        tyto::HooksSuccessOutput,
        tyto::HooksError::ServerStopped,
        tyto::HooksError
    );
    unavailable_routine_method!(
        clear_endpoint,
        tyto::HooksClearEndpointInput,
        tyto::HooksSuccessOutput,
        tyto::HooksError::ServerStopped,
        tyto::HooksError
    );
    unavailable_routine_method!(
        discover_sources,
        tyto::HooksDiscoverSourcesInput,
        tyto::HooksDiscoveryOutput,
        tyto::HooksError::ServerStopped,
        tyto::HooksError
    );
    unavailable_routine_method!(
        lookup_source,
        tyto::HooksLookupSourceInput,
        tyto::HooksLookupOutput,
        tyto::HooksError::ServerStopped,
        tyto::HooksError
    );
    unavailable_routine_method!(
        take_receipts,
        tyto::HooksTakeReceiptsInput,
        tyto::HooksReceiptsOutput,
        tyto::HooksError::ServerStopped,
        tyto::HooksError
    );
}

struct UnavailableRoutineMessaging;
impl tyto::MessagingRoutineService for UnavailableRoutineMessaging {
    unavailable_routine_method!(
        add_routine_registration,
        tyto::AddRoutineRegistrationInput,
        tyto::RoutineRegistrationAddedOutput,
        tyto::MessagingError::BusDispatch {
            message: "unavailable".into()
        },
        tyto::MessagingError
    );
    unavailable_routine_method!(
        update_routine_registration,
        tyto::UpdateRoutineRegistrationInput,
        tyto::RoutineRegistrationUpdatedOutput,
        tyto::MessagingError::BusDispatch {
            message: "unavailable".into()
        },
        tyto::MessagingError
    );
    unavailable_routine_method!(
        remove_routine_registration,
        tyto::RemoveRoutineRegistrationInput,
        tyto::RoutineRegistrationRemovedOutput,
        tyto::MessagingError::BusDispatch {
            message: "unavailable".into()
        },
        tyto::MessagingError
    );
    unavailable_routine_method!(
        refresh_routine_registrations,
        tyto::RefreshRoutineRegistrationsInput,
        tyto::RoutineRegistrationsRefreshedOutput,
        tyto::MessagingError::BusDispatch {
            message: "unavailable".into()
        },
        tyto::MessagingError
    );
    unavailable_routine_method!(
        take_routine_receipts,
        tyto::TakeRoutineReceiptsInput,
        tyto::RoutineReceiptsTakenOutput,
        tyto::MessagingError::BusDispatch {
            message: "unavailable".into()
        },
        tyto::MessagingError
    );
}

struct UnavailableRoutineFlow;
#[async_trait::async_trait]
impl aves::flow::FlowTriggerSourceService for UnavailableRoutineFlow {
    async fn list_source_triggers(
        &self,
        _: aves::flow::ListSourceTriggersInput,
    ) -> Result<aves::flow::SourceTriggersListedOutput, aves::flow::FlowError> {
        Err(aves::flow::FlowError::TriggerNotFound)
    }
    async fn fire_source_trigger(
        &self,
        _: aves::flow::FireSourceTriggerInput,
    ) -> Result<aves::flow::StartedOutput, aves::flow::FlowError> {
        Err(aves::flow::FlowError::TriggerNotFound)
    }
}

fn routine_source_services(
    config_dir: &std::path::Path,
    context: BusRpcContext,
) -> crate::project::routine_source_announce::RoutineSourceServices {
    crate::project::routine_source_announce::RoutineSourceServices {
        config_dir: config_dir.to_path_buf(),
        context,
        peer: None,
        hooks: ServiceReader::from_published_test_service(
            Arc::new(UnavailableRoutineHooks) as Arc<dyn tyto::HooksManagementService>
        ),
        messaging: ServiceReader::from_published_test_service(
            Arc::new(UnavailableRoutineMessaging) as Arc<dyn tyto::MessagingRoutineService>
        ),
        flow_triggers: ServiceReader::from_published_test_service(
            Arc::new(UnavailableRoutineFlow) as Arc<dyn aves::flow::FlowTriggerSourceService>
        ),
    }
}

fn adoption_definition(flow_id: FlowId) -> FlowDefinition {
    FlowDefinition {
        flow_id,
        name: "task".into(),
        revision: 1,
        graph: serde_json::from_value(json!({"version": 1, "root": {"type": "Leaf", "node": {
            "node_kind": "EchoNode", "id": Uuid::from_u128(4), "label": "echo",
            "constraints": {"runtime": {}, "capabilities": []},
            "data_space": {"code_paths": [], "state_paths": []},
            "configuration": {}, "inputs": [], "outputs": []
        }}}))
        .unwrap(),
        blackboard_defaults: json!({}),
        editor_metadata: json!({}),
        automatic_enabled: false,
        workspace_mappings: Vec::new(),
    }
}

#[test]
fn routine_request_selector_round_trips_and_defaults_for_legacy_payloads() {
    use crate::project::routine_sources::RoutineSourceSelector;
    use crate::utils::broadcast_selector::BroadcastSelector;

    let task_id = FlowId(Uuid::from_u128(1));
    let selector = BroadcastSelector {
        domain: "Ticket".into(),
        variant: "TicketChanged".into(),
    };
    let request = ProjectRequestPayload::AttachProjectTask {
        project_id: "project-1".into(),
        name: "routine".into(),
        schedule: String::new(),
        event_selector: Some(selector.clone()),
        source: None,
        definition: adoption_definition(task_id),
    };
    let mut wire = serde_json::to_value(request).unwrap();
    assert_eq!(wire["AttachProjectTask"]["eventSelector"]["domain"], "Ticket");
    let decoded: ProjectRequestPayload = serde_json::from_value(wire.clone()).unwrap();
    assert!(
        matches!(decoded, ProjectRequestPayload::AttachProjectTask { event_selector: Some(value), .. } if value == selector)
    );
    wire["AttachProjectTask"]
        .as_object_mut()
        .unwrap()
        .remove("eventSelector");
    let legacy: ProjectRequestPayload = serde_json::from_value(wire).unwrap();
    assert!(matches!(
        legacy,
        ProjectRequestPayload::AttachProjectTask {
            event_selector: None,
            ..
        }
    ));

    let source = RoutineSourceSelector::Webhook {
        receiving_machine: "machine".into(),
        source_id: Uuid::from_u128(2).to_string(),
    };
    assert_eq!(
        RoutineSourceSelector::from_config(&source.to_config()),
        Some(source.clone())
    );
    let request = ProjectRequestPayload::AttachProjectTask {
        project_id: "project-1".into(),
        name: "routine".into(),
        schedule: String::new(),
        event_selector: None,
        source: Some(source.clone()),
        definition: adoption_definition(task_id),
    };
    let mut wire = serde_json::to_value(request).unwrap();
    let decoded: ProjectRequestPayload = serde_json::from_value(wire.clone()).unwrap();
    assert!(matches!(decoded, ProjectRequestPayload::AttachProjectTask { source: Some(value), .. } if value == source));
    let mut legacy = wire.clone();
    legacy["AttachProjectTask"]
        .as_object_mut()
        .unwrap()
        .remove("source");
    let decoded: ProjectRequestPayload = serde_json::from_value(legacy).unwrap();
    assert!(matches!(
        decoded,
        ProjectRequestPayload::AttachProjectTask { source: None, .. }
    ));
    wire["AttachProjectTask"]["source"]["kind"] = json!("unknown");
    assert!(serde_json::from_value::<ProjectRequestPayload>(wire).is_err());

    let source = RoutineSourceSelector::TytoMessage {
        receiving_machine: "machine".into(),
        connection_id: Uuid::from_u128(3).to_string(),
        allowed_senders: vec!["sender".into()],
        channels: Some(vec!["channel".into()]),
    };
    let request = ProjectRequestPayload::AdoptProjectTask {
        controller: MachineIssuerId::from(iroh::SecretKey::from_bytes(&[1; 32]).public()),
        project_id: "project-1".into(),
        task_id,
        definition: adoption_definition(task_id),
        schedule: String::new(),
        event_selector: None,
        source: Some(source.clone()),
        next_fire_at: None,
        last_fired_at: None,
        fence_generation: 1,
    };
    let mut wire = serde_json::to_value(request).unwrap();
    let decoded: ProjectRequestPayload = serde_json::from_value(wire.clone()).unwrap();
    assert!(matches!(decoded, ProjectRequestPayload::AdoptProjectTask { source: Some(value), .. } if value == source));
    wire["AdoptProjectTask"]
        .as_object_mut()
        .unwrap()
        .remove("source");
    let decoded: ProjectRequestPayload = serde_json::from_value(wire).unwrap();
    assert!(matches!(
        decoded,
        ProjectRequestPayload::AdoptProjectTask { source: None, .. }
    ));

    let apply = ProjectRequestPayload::ApplyTaskRevision {
        project_id: "project-1".into(),
        task_flow_id: task_id,
        expected_revision: 1,
        definition: adoption_definition(task_id),
        schedule: String::new(),
        event_selector: None,
        source: Some(source.clone()),
    };
    let restore = ProjectRequestPayload::RestoreTaskRevision {
        project_id: "project-1".into(),
        task_flow_id: task_id,
        revision: 1,
        schedule: String::new(),
        event_selector: None,
        source: Some(source.clone()),
    };
    assert!(matches!(&apply, ProjectRequestPayload::ApplyTaskRevision { source: Some(value), .. } if value == &source));
    assert!(
        matches!(&restore, ProjectRequestPayload::RestoreTaskRevision { source: Some(value), .. } if value == &source)
    );
    assert!(serde_json::to_value(apply).is_err());
    assert!(serde_json::to_value(restore).is_err());
}

#[tokio::test]
async fn routine_source_migration_preserves_legacy_and_broadcast_rows() {
    let temp = TempDir::new().unwrap();
    crate::utils::migrations::apply_migrations_before_routine_sources(temp.path())
        .await
        .unwrap();
    let db = open_local_db(temp.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    connection
        .execute(
            "INSERT INTO projects (id, name, created_at) VALUES ('p', 'project', 0)",
            (),
        )
        .await
        .unwrap();
    let schedule = "0 9 * * 1";
    let selector = r#"{ "domain": "Ticket", "variant": "TicketChanged" }"#;
    connection
        .execute(
            "INSERT INTO project_tasks (flow_id, project_id, name, schedule, trigger_id, event_selector) VALUES ('cron', 'p', 'cron', ?1, 'cron-trigger', NULL)",
            (schedule,),
        )
        .await
        .unwrap();
    connection
        .execute(
            "INSERT INTO project_tasks (flow_id, project_id, name, schedule, trigger_id, event_selector) VALUES ('event', 'p', 'event', '', 'event-trigger', ?1)",
            (selector,),
        )
        .await
        .unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let mut rows = connection
        .query(
            "SELECT schedule, event_selector, source_binding, source_activation FROM project_tasks ORDER BY rowid",
            (),
        )
        .await
        .unwrap();
    let cron = rows.next().await.unwrap().unwrap();
    assert_eq!(cron.get::<String>(0).unwrap(), schedule);
    assert_eq!(cron.get::<Option<String>>(1).unwrap(), None);
    assert_eq!(cron.get::<Option<String>>(2).unwrap(), None);
    assert_eq!(cron.get::<Option<String>>(3).unwrap(), None);
    let event = rows.next().await.unwrap().unwrap();
    assert_eq!(event.get::<String>(0).unwrap(), "");
    assert_eq!(event.get::<Option<String>>(1).unwrap().as_deref(), Some(selector));
    assert_eq!(event.get::<Option<String>>(2).unwrap(), None);
    assert_eq!(event.get::<Option<String>>(3).unwrap(), None);
    assert!(rows.next().await.unwrap().is_none());
}

#[test]
fn task_adoption_rejects_a_different_authenticated_controller() {
    use crate::project::domain::authorize_project_request;
    use aves::auth::{AuthProjection, MachineIssuerId};
    let controller = MachineIssuerId::from(iroh::SecretKey::from_bytes(&[1; 32]).public());
    let issuer = MachineIssuerId::from(iroh::SecretKey::from_bytes(&[2; 32]).public());
    let task_id = FlowId(Uuid::from_u128(1));
    let request = ProjectRequestPayload::AdoptProjectTask {
        controller,
        project_id: "project-1".into(),
        task_id,
        definition: adoption_definition(task_id),
        schedule: "* * * * *".into(),
        event_selector: None,
        source: None,
        next_fire_at: None,
        last_fired_at: None,
        fence_generation: 1,
    };
    assert!(matches!(
        authorize_project_request(&request, &AuthProjection::new(issuer, "fixture".into(), Vec::new())),
        Err(crate::project::ProjectError::PeerIdentityMismatch)
    ));
}

#[tokio::test]
async fn task_trigger_selection_rejects_invalid_attach_and_adoption() {
    use crate::project::routine_sources::RoutineSourceSelector;
    use crate::project::routines::source_trigger;

    let machine = MachineIssuerId::from(iroh::SecretKey::from_bytes(&[1; 32]).public()).to_string();
    let connection_id = Uuid::from_u128(1).to_string();
    let invalid = [
        RoutineSourceSelector::TytoMessage {
            receiving_machine: machine.clone(),
            connection_id: connection_id.clone(),
            allowed_senders: vec![],
            channels: None,
        },
        RoutineSourceSelector::TytoMessage {
            receiving_machine: machine.clone(),
            connection_id,
            allowed_senders: vec!["sender".into()],
            channels: Some(vec![]),
        },
        RoutineSourceSelector::Webhook {
            receiving_machine: String::new(),
            source_id: Uuid::from_u128(2).to_string(),
        },
        RoutineSourceSelector::Webhook {
            receiving_machine: machine,
            source_id: String::new(),
        },
    ];
    for source in &invalid {
        assert!(matches!(source_trigger(source), Err(ProjectError::InvalidTaskTrigger)));
    }
    let temp = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let db = open_local_db(temp.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    connection
        .execute(
            "INSERT INTO projects (id, name, created_at) VALUES ('project-1', 'Project', 1)",
            (),
        )
        .await
        .unwrap();
    let actor = pairing_actor(&temp);
    let (sender, _bus) = MockBus::new(4);
    let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned()));
    let services = routine_source_services(temp.path(), context);
    let root = HandedOverProjectRoot::new(temp.path()).unwrap();
    let valid = RoutineSourceSelector::Webhook {
        receiving_machine: MachineIssuerId::from(iroh::SecretKey::from_bytes(&[1; 32]).public()).to_string(),
        source_id: Uuid::from_u128(2).to_string(),
    };
    let mut source_cases: Vec<_> = invalid
        .into_iter()
        .map(|source| ("", None, source))
        .collect();
    source_cases.push(("* * * * *", None, valid.clone()));
    source_cases.push((
        "",
        Some(BroadcastSelector {
            domain: "Ticket".into(),
            variant: "TicketChanged".into(),
        }),
        valid,
    ));
    for (schedule, selector, source) in source_cases {
        let task_id = FlowId(Uuid::new_v4());
        let planned = actor
            .plan_project_task(
                "project-1".into(),
                "task".into(),
                schedule.into(),
                selector.clone(),
                Some(source.clone()),
                adoption_definition(task_id),
            )
            .await;
        assert!(matches!(planned, Err(ProjectError::InvalidTaskTrigger)));
        let adopted = adopt_project_task(
            &services,
            "project-1",
            Adoption {
                task_id,
                definition: adoption_definition(task_id),
                schedule: schedule.into(),
                event_selector: selector,
                source: Some(source),
                next_fire_at: None,
                last_fired_at: None,
                fence_generation: 1,
                root: root.clone(),
            },
        )
        .await;
        assert!(matches!(adopted, Err(ProjectError::InvalidTaskTrigger)));
        let mut rows = connection
            .query(
                "SELECT flow_id FROM project_tasks WHERE flow_id = ?1",
                (task_id.to_string(),),
            )
            .await
            .unwrap();
        assert!(rows.next().await.unwrap().is_none());
    }
    let cases = [
        (
            "",
            Some(BroadcastSelector {
                domain: "Ticket".into(),
                variant: "Unknown".into(),
            }),
            false,
        ),
        (
            "* * * * *",
            Some(BroadcastSelector {
                domain: "Ticket".into(),
                variant: "TicketChanged".into(),
            }),
            false,
        ),
        ("", None, false),
        ("not a cron", None, true),
    ];
    for (schedule, selector, invalid_cron) in cases {
        let task_id = FlowId(Uuid::new_v4());
        let planned = actor
            .plan_project_task(
                "project-1".into(),
                "task".into(),
                schedule.into(),
                selector.clone(),
                None,
                adoption_definition(task_id),
            )
            .await;
        if invalid_cron {
            assert!(matches!(planned, Err(ProjectError::InvalidTaskCron(_))));
        } else {
            assert!(matches!(planned, Err(ProjectError::InvalidTaskTrigger)));
        }
        let adopted = adopt_project_task(
            &services,
            "project-1",
            Adoption {
                task_id,
                definition: adoption_definition(task_id),
                schedule: schedule.into(),
                event_selector: selector,
                source: None,
                next_fire_at: None,
                last_fired_at: None,
                fence_generation: 1,
                root: root.clone(),
            },
        )
        .await;
        if invalid_cron {
            assert!(matches!(adopted, Err(ProjectError::InvalidTaskCron(_))));
        } else {
            assert!(matches!(adopted, Err(ProjectError::InvalidTaskTrigger)));
        }
        let mut rows = connection
            .query(
                "SELECT flow_id FROM project_tasks WHERE flow_id = ?1",
                (task_id.to_string(),),
            )
            .await
            .unwrap();
        assert!(rows.next().await.unwrap().is_none());
    }
}

#[tokio::test]
async fn task_adoption_rejects_stale_and_replays_completed_generation() {
    use crate::project::ProjectError;
    use crate::project::messages::ProjectResponse;
    use crate::project::workspace::HandedOverProjectRoot;
    let temp = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let db = open_local_db(temp.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    connection
        .execute(
            "INSERT INTO projects (id, name, created_at) VALUES ('project-1', 'Project', 1)",
            (),
        )
        .await
        .unwrap();
    let task_id = FlowId(Uuid::from_u128(1));
    connection.execute("INSERT INTO project_tasks (flow_id, project_id, name, schedule, trigger_id, fence_generation, adopt_state) VALUES (?1, 'project-1', 'task', '* * * * *', ?2, 3, 'done')",
        (task_id.to_string(), Uuid::new_v4().to_string())).await.unwrap();
    let (sender, _bus) = MockBus::new(4);
    let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned()));
    let services = routine_source_services(temp.path(), context);
    let root = HandedOverProjectRoot::new(temp.path()).unwrap();
    let stale = super::super::routines::adopt_project_task(
        &services,
        "project-1",
        super::super::routines::Adoption {
            task_id,
            definition: adoption_definition(task_id),
            schedule: "* * * * *".into(),
            event_selector: None,
            source: None,
            next_fire_at: None,
            last_fired_at: None,
            fence_generation: 2,
            root: root.clone(),
        },
    )
    .await;
    assert!(matches!(stale, Err(ProjectError::StaleTaskGeneration)));
    let replay = super::super::routines::adopt_project_task(
        &services,
        "project-1",
        super::super::routines::Adoption {
            task_id,
            definition: adoption_definition(task_id),
            schedule: "* * * * *".into(),
            event_selector: None,
            source: None,
            next_fire_at: None,
            last_fired_at: None,
            fence_generation: 3,
            root,
        },
    )
    .await;
    assert!(matches!(replay, Ok(ProjectResponse::TaskAdopted { prepared: None })));
}

#[cfg(unix)]
#[test]
fn handed_over_root_rejects_a_symlink_to_a_repository() {
    let directory = TempDir::new().unwrap();
    let repository = directory.path().join("repository");
    std::fs::create_dir(&repository).unwrap();
    gix::init(&repository).unwrap();
    let link = directory.path().join("link");
    std::os::unix::fs::symlink(&repository, &link).unwrap();
    assert!(matches!(
        crate::project::types::HandedOverProjectRoot::validate(&link),
        Err(crate::project::ProjectError::InvalidRoot)
    ));
}

#[test]
fn delegated_control_rejects_a_different_authenticated_controller() {
    use crate::project::domain::authorize_project_request;
    use crate::project::messages::LandingOutcome;
    use aves::auth::{AuthProjection, MachineIssuerId};
    let controller = MachineIssuerId::from(iroh::SecretKey::from_bytes(&[1; 32]).public());
    let issuer = MachineIssuerId::from(iroh::SecretKey::from_bytes(&[2; 32]).public());
    let projection = AuthProjection::new(issuer, "fixture".into(), Vec::new());
    let id = Uuid::from_u128(1);
    for request in [
        ProjectRequestPayload::ReadDelegation {
            controller: controller.clone(),
            delegation_id: id,
        },
        ProjectRequestPayload::InterruptDelegation {
            controller: controller.clone(),
            delegation_id: id,
        },
        ProjectRequestPayload::LandDelegation {
            controller: controller.clone(),
            delegation_id: id,
            decision: LandingOutcome::Accepted,
            disposition: crate::project::messages::DelegatedDisposition::Accepted {
                blob_uri: ["iroh-blob://", &"00".repeat(32)].concat(),
                blob_hash: aves::coordination::BlobHash([0; 32]),
                schema_version: 1,
            },
        },
    ] {
        assert!(matches!(
            authorize_project_request(&request, &projection),
            Err(crate::project::ProjectError::PeerIdentityMismatch)
        ));
    }
}

#[test]
fn pairing_bundle_accepts_the_authenticated_key_and_rejects_mismatches() {
    use crate::project::domain::authorize_project_request;
    use aves::auth::{AuthProjection, MachineIssuerId};
    use aves::coordination::PublicKey;
    let issuer_key = iroh::SecretKey::from_bytes(&[1; 32]).public();
    let other_key = iroh::SecretKey::from_bytes(&[2; 32]).public();
    let issuer = MachineIssuerId::from(issuer_key);
    let other = MachineIssuerId::from(other_key);
    let projection = AuthProjection::new(issuer.clone(), "fixture".into(), Vec::new());
    let key = PublicKey(*issuer_key.as_bytes());
    let other_public = PublicKey(*other_key.as_bytes());
    let matching = ProjectRequestPayload::ReadPairingBundle {
        requester: issuer.clone(),
        machine_key: key,
        encryption_key: key,
        sonya_key: key,
    };
    assert!(authorize_project_request(&matching, &projection).is_ok());
    let mismatch = ProjectRequestPayload::ReadPairingBundle {
        requester: other,
        machine_key: key,
        encryption_key: key,
        sonya_key: key,
    };
    assert!(matches!(
        authorize_project_request(&mismatch, &projection),
        Err(crate::project::ProjectError::PeerIdentityMismatch)
    ));
    let mismatch = ProjectRequestPayload::ReadPairingBundle {
        requester: issuer,
        machine_key: other_public,
        encryption_key: other_public,
        sonya_key: key,
    };
    assert!(matches!(
        authorize_project_request(&mismatch, &projection),
        Err(crate::project::ProjectError::PeerIdentityMismatch)
    ));
}

#[test]
fn shared_project_serialization_omits_machine_local_binding() {
    let project = crate::project::Project {
        id: "project-1".into(),
        name: "Project".into(),
        local_binding: Some(crate::project::types::ProjectLocalBinding {
            root: Some("/private/root".into()),
            logo: None,
        }),
        created_at: 1,
        machine_kind: crate::project::ProjectMachineKind::UserRepository,
        build_log_dir: None,
        archived: false,
    };
    let value = serde_json::to_value(&project).unwrap();
    assert!(value.get("localBinding").is_none());
    assert!(!value.to_string().contains("/private/root"));
    let decoded: crate::project::Project = serde_json::from_value(value).unwrap();
    assert!(decoded.local_binding.is_none());
    assert!(matches!(
        decoded.local_root(),
        Err(crate::project::ProjectError::LocalRootMissing)
    ));
}

#[tokio::test]
async fn archive_refuses_an_in_flight_ticket_and_restore_keeps_history() {
    let temp = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let database = open_local_db(temp.path()).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    connection
        .execute(
            "INSERT INTO projects (id, name, created_at) VALUES ('p', 'Project', 1)",
            (),
        )
        .await
        .unwrap();
    connection.execute(
        "INSERT INTO tickets (id, project_id, title, state, current_stage, shape_path) VALUES ('t', 'p', 'Ticket', ?1, 1, 'shape')",
        ("\"active\"",),
    ).await.unwrap();
    connection.execute(
        "INSERT INTO ticket_stages (ticket_id, stage_number, definition, status, child_flow_id) VALUES ('t', 1, '{}', ?1, 'flow')",
        ("\"running\"",),
    ).await.unwrap();
    let actor = pairing_actor(&temp);
    assert!(matches!(
        actor.set_project_archived("p".into(), true).await,
        Err(ProjectError::ArchiveUnavailable)
    ));
    assert!(!actor.load_project("p").await.unwrap().unwrap().archived);
    connection
        .execute("UPDATE tickets SET state = ?1 WHERE id = 't'", ("{\"closed\":{}}",))
        .await
        .unwrap();
    actor.set_project_archived("p".into(), true).await.unwrap();
    assert!(actor.load_project("p").await.unwrap().unwrap().archived);
    actor.set_project_archived("p".into(), false).await.unwrap();
    assert!(!actor.load_project("p").await.unwrap().unwrap().archived);
    assert!(
        connection
            .query("SELECT id FROM tickets WHERE id = 't'", ())
            .await
            .unwrap()
            .next()
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn scheduled_projects_are_notified_once_per_project_with_tasks() {
    let temp = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let database = open_local_db(temp.path()).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    connection
        .execute(
            "INSERT INTO projects (id, name, created_at) VALUES (?1, ?2, ?3)",
            ("project-1", "Project", 1_i64),
        )
        .await
        .unwrap();
    connection
        .execute(
            "INSERT INTO project_local_bindings (project_id, root_path) VALUES (?1, ?2)",
            ("project-1", "/tmp/yach-project-1"),
        )
        .await
        .unwrap();
    connection
        .execute(
            "INSERT INTO project_tasks (flow_id, project_id, name, schedule, trigger_id) VALUES (?1, ?2, ?3, ?4, ?5)",
            (
                Uuid::new_v4().to_string(),
                "project-1",
                "nightly",
                "0 0 * * *",
                Uuid::new_v4().to_string(),
            ),
        )
        .await
        .unwrap();
    let (sender, mut receiver) = mpsc::channel(4);
    assert!(notify_scheduled_projects(temp.path(), &sender).await);
    assert!(
        matches!(receiver.try_recv(), Ok(ProjectBroadcast::ProjectChanged { project_id }) if project_id == "project-1")
    );
    assert!(receiver.try_recv().is_err());
}

fn fixture_settings() -> UserSettings {
    let mut user = ConfigLayer::empty(ConfigSource::User);
    user.set_value("user.name", "Fixture").unwrap();
    user.set_value("user.email", "fixture@example.invalid")
        .unwrap();
    let mut config = StackedConfig::with_defaults();
    config.add_layer(user);
    UserSettings::from_config_and_home_dir(config, None).unwrap()
}

struct MemberMachineSigner(std::sync::Arc<std::sync::atomic::AtomicUsize>);

#[async_trait::async_trait]
impl crate::coordination::YachCoordinationSudoService for MemberMachineSigner {
    async fn sign_machine_record(
        &self,
        input: crate::coordination::SignMachineRecordTypedInput,
    ) -> Result<crate::coordination::CoordinationSigned, crate::coordination::YachCoordinationError> {
        use crate::coordination::SignableMachineRecord;
        use aves::coordination::{CoordinationEventId, SignedBody};
        let SignableMachineRecord::MachineSelfRegistration(body) = input.record else {
            panic!("unexpected machine record")
        };
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let signer = body.machine_key;
        Ok(crate::coordination::CoordinationSigned {
            signed_bytes: serde_json::to_vec(&SignedBody {
                body,
                signer,
                sig: [4; 64],
            })
            .unwrap(),
            event_id: CoordinationEventId::from_bytes([5; 32]),
        })
    }
}

#[tokio::test]
async fn rootless_member_machine_registration_uses_machine_signing_only() {
    use crate::coordination::MemberMachineSelfRegistration;
    use aves::coordination::{DomainId, MachineId, PublicKey, UserId};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let calls = Arc::new(AtomicUsize::new(0));
    let signer: Arc<dyn crate::coordination::YachCoordinationSudoService> =
        Arc::new(MemberMachineSigner(calls.clone()));
    let work = super::MemberWork {
        config_dir: std::path::PathBuf::new(),
        context: BusRpcContext::unavailable(),
        machine_signer: Some(ServiceReader::from_published_test_service(signer)),
        root_signer: None,
        enclave: None,
        auth: None,
        sharing_bootstrap_descriptors: None,
    };
    let key = PublicKey([6; 32]);
    let registration = MemberMachineSelfRegistration {
        domain: DomainId([1; 32]),
        member: UserId([2; 32]),
        machine: MachineId(key.0),
        machine_key: key,
        revision: 1,
    };
    let signed = work
        .sign_machine_registration(registration.domain, registration)
        .await
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(work.root_signer.is_none());
    assert_eq!(signed.signer, key);
}

#[test]
fn rejected_split_keeps_the_previous_committed_roster_values() {
    use crate::coordination::{MemberPowerRecord, MemberValidatorSplitRecord, ValidatorSplitPart};
    use aves::coordination::messages::{SubmissionRejectionReason, SubmissionStatus};
    use aves::coordination::{EffectiveValidator, Height, MachineId, PublicKey, UserId};
    let member = UserId([8; 32]);
    let machine = MachineId(PublicKey([7; 32]).0);
    let other_machine = PublicKey([9; 32]);
    let status = super::MemberWork::split_submission_status(SubmissionStatus::Rejected {
        reason: SubmissionRejectionReason::InvalidPayload,
        height: Height(5),
    });
    let participation = super::MemberWork::participation_from_committed(
        Some(MemberPowerRecord {
            member,
            revision: 3,
            total: 12,
        }),
        Some(MemberValidatorSplitRecord {
            member,
            revision: 2,
            splits: vec![ValidatorSplitPart { machine, parts: 4 }],
        }),
        status,
        member,
        vec![
            EffectiveValidator {
                machine_key: PublicKey(machine.0),
                voting_power: 12,
                member,
            },
            EffectiveValidator {
                machine_key: other_machine,
                voting_power: 7,
                member: UserId([3; 32]),
            },
        ],
        None,
    );
    assert_eq!(
        participation.status,
        crate::project::types::MemberParticipationStatus::Rejected
    );
    assert_eq!(participation.total_power, 12);
    assert_eq!(participation.my_split, vec![(machine, 4)]);
    assert_eq!(participation.effective_weights, vec![(machine, 12)]);
    assert_eq!(participation.halted, None);
}

#[test]
fn halted_roster_is_reported_separately_from_effective_weights() {
    use aves::coordination::{ChainHalted, UserId};
    let participation = super::MemberWork::participation_from_committed(
        None,
        None,
        crate::project::types::MemberParticipationStatus::Committed,
        UserId([8; 32]),
        Vec::new(),
        Some(ChainHalted::NoEligibleValidators),
    );
    assert!(participation.effective_weights.is_empty());
    assert_eq!(participation.halted, Some(ChainHalted::NoEligibleValidators));
    assert!(participation.halted_message.is_some());
}

#[tokio::test]
async fn binding_checks_recorded_commit_ancestry_and_preserves_the_candidate() {
    use crate::project::ProjectError;
    let temp = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let root = temp.path().join("candidate");
    std::fs::create_dir(&root).unwrap();
    let repo = gix::init(&root).unwrap();
    let tree = gix::ObjectId::empty_tree(repo.object_hash());
    let signature = gix::actor::SignatureRef {
        name: "Fixture".into(),
        email: "fixture@example.invalid".into(),
        time: "0 +0000",
    };
    let base = repo
        .commit_as(
            signature,
            signature,
            "HEAD",
            "base",
            tree,
            std::iter::empty::<gix::ObjectId>(),
        )
        .unwrap()
        .detach();
    let unrelated = repo
        .commit_as(
            signature,
            signature,
            "refs/heads/unrelated",
            "unrelated",
            tree,
            std::iter::empty::<gix::ObjectId>(),
        )
        .unwrap()
        .detach();
    let head = repo
        .commit_as(signature, signature, "HEAD", "child", tree, std::iter::once(base))
        .unwrap()
        .detach();
    let before_head = std::fs::read(root.join(".git/HEAD")).unwrap();
    let db = open_local_db(temp.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    for id in ["ancestor", "divergent", "null"] {
        connection
            .execute("INSERT INTO projects (id, name, created_at) VALUES (?1, ?1, 1)", (id,))
            .await
            .unwrap();
    }
    for (id, commit) in [("ancestor", base), ("divergent", unrelated)] {
        connection
            .execute(
                "INSERT INTO project_local_bindings (project_id, known_base_commit) VALUES (?1, ?2)",
                (id, commit.to_string()),
            )
            .await
            .unwrap();
    }
    let (sender, _bus) = MockBus::new(4);
    let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned()));
    let (_request_sender, requests) = mpsc::channel(4);
    let (broadcasts, _events) = mpsc::channel(4);
    let vault_mock = std::sync::Arc::new(VaultMock::default());
    let mut actor = Actor::new(
        ProfileRoots::new(temp.path().to_path_buf(), temp.path().join("cache")),
        fixture_settings(),
        requests,
        broadcasts,
        ServiceReader::from_published_test_service(crate::ticket::unavailable_test_service()),
        context,
    );
    actor.vault_registry = vault_mock.clone();
    assert!(
        actor
            .bind_project_root("ancestor".into(), Some(&root))
            .await
            .is_ok()
    );
    assert_eq!(
        vault_mock.calls.lock().unwrap()[0],
        (
            "ancestor".to_owned(),
            Some(std::fs::canonicalize(&root).unwrap().join("docs"))
        )
    );
    assert!(matches!(
        actor
            .bind_project_root("divergent".into(), Some(&root))
            .await,
        Err(ProjectError::RootDivergent)
    ));
    assert!(
        actor
            .bind_project_root("null".into(), Some(&root))
            .await
            .is_ok()
    );
    assert_eq!(std::fs::read(root.join(".git/HEAD")).unwrap(), before_head);
    assert_eq!(gix::open(&root).unwrap().head_id().unwrap().detach(), head);
    assert!(!root.join(".git/index").exists());
}

#[tokio::test]
async fn empty_folder_checkout_uses_latest_landed_stage() {
    use gix::object::tree::EntryKind;
    let temp = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let store = crate::project::transfer::store_path(temp.path());
    std::fs::create_dir_all(&store).unwrap();
    let repo = gix::init_bare(&store).unwrap();
    let blob = repo.write_blob(b"landed work\n").unwrap().detach();
    let mut tree = repo
        .edit_tree(gix::ObjectId::empty_tree(repo.object_hash()))
        .unwrap();
    tree.upsert("result.txt", EntryKind::Blob, blob).unwrap();
    let tree = tree.write().unwrap().detach();
    let signature = gix::actor::SignatureRef {
        name: "Fixture".into(),
        email: "fixture@example.invalid".into(),
        time: "0 +0000",
    };
    let commit = repo
        .commit_as(
            signature,
            signature,
            "refs/heads/yach/ticket-1/1",
            "landed",
            tree,
            std::iter::empty::<gix::ObjectId>(),
        )
        .unwrap()
        .detach();
    drop(repo);
    let db = open_local_db(temp.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    connection
        .execute(
            "INSERT INTO projects (id, name, created_at) VALUES ('project-1', 'Project', 1)",
            (),
        )
        .await
        .unwrap();
    let record =
        json!({"capture": {"Captured": {"stage_ref": "yach/ticket-1/1"}}, "work": {"state": commit.to_string()}})
            .to_string();
    connection.execute("INSERT INTO job_records (execution_id, flow_id, record_location, landing_marker, landed_at, landing_decision, landing_phase, captured_project_id, captured_stage_number, landing_record_json) VALUES ('execution', 'flow', '', 1, 1, 'accepted', 'done', 'project-1', 1, ?1)", (record,)).await.unwrap();
    let destination = temp.path().join("destination");
    std::fs::create_dir(&destination).unwrap();
    let (sender, _bus) = MockBus::new(4);
    let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned()));
    let (_request_sender, requests) = mpsc::channel(4);
    let (broadcasts, _events) = mpsc::channel(4);
    let mut actor = Actor::new(
        ProfileRoots::new(temp.path().to_path_buf(), temp.path().join("cache")),
        fixture_settings(),
        requests,
        broadcasts,
        ServiceReader::from_published_test_service(crate::ticket::unavailable_test_service()),
        context,
    );
    actor.vault_registry = std::sync::Arc::new(VaultMock::default());
    actor
        .bind_project_root("project-1".into(), Some(&destination))
        .await
        .unwrap();
    assert_eq!(std::fs::read(destination.join("result.txt")).unwrap(), b"landed work\n");
    assert_eq!(gix::open(&destination).unwrap().head_id().unwrap().detach(), commit);
    assert_eq!(
        actor
            .load_project("project-1")
            .await
            .unwrap()
            .unwrap()
            .local_root()
            .unwrap(),
        destination.canonicalize().unwrap()
    );
}

#[tokio::test]
async fn empty_folder_without_landed_stage_is_not_modified() {
    use crate::project::ProjectError;
    let temp = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let db = open_local_db(temp.path()).await.unwrap();
    connect_database(&db)
        .await
        .unwrap()
        .execute(
            "INSERT INTO projects (id, name, created_at) VALUES ('project-1', 'Project', 1)",
            (),
        )
        .await
        .unwrap();
    let destination = temp.path().join("destination");
    std::fs::create_dir(&destination).unwrap();
    let (sender, _bus) = MockBus::new(4);
    let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned()));
    let (_request_sender, requests) = mpsc::channel(4);
    let (broadcasts, _events) = mpsc::channel(4);
    let mut actor = Actor::new(
        ProfileRoots::new(temp.path().to_path_buf(), temp.path().join("cache")),
        fixture_settings(),
        requests,
        broadcasts,
        ServiceReader::from_published_test_service(crate::ticket::unavailable_test_service()),
        context,
    );
    actor.vault_registry = std::sync::Arc::new(VaultMock::default());
    assert!(matches!(
        actor
            .bind_project_root("project-1".into(), Some(&destination))
            .await,
        Err(ProjectError::NothingToCheckOut)
    ));
    assert!(std::fs::read_dir(&destination).unwrap().next().is_none());
}

#[tokio::test]
async fn pack_request_checks_grant_and_wants_before_project_binding() {
    use crate::project::ProjectError;
    use crate::project::delegation::{DelegationManifest, TransferGrant, create};
    use aves::auth::MachineIssuerId;

    let temp = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let recipient = MachineIssuerId::from(iroh::SecretKey::from_bytes(&[3; 32]).public());
    let other = MachineIssuerId::from(iroh::SecretKey::from_bytes(&[4; 32]).public());
    let flow_id = FlowId(Uuid::from_u128(1));
    let delegation_id = Uuid::from_u128(2);
    let transfer_id = Uuid::from_u128(3);
    let definition = FlowDefinition {
        flow_id,
        name: "child".into(),
        revision: 1,
        graph: serde_json::from_value(json!({"version": 1, "root": {"type": "Leaf", "node": {
            "node_kind": "EchoNode", "id": Uuid::from_u128(4), "label": "echo",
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
        project_id: "missing-project".into(),
        controller: other.clone(),
        executor: recipient.clone(),
        flow_id,
        base_commit: "a".repeat(40),
        definition,
        interactive_launch: None,
        interactive_subject: None,
        interactive_initial_prompt: None,
        session_name: None,
        transfer_grants: vec![TransferGrant {
            transfer_id,
            requester: recipient.clone(),
            authorized_wants: vec!["b".repeat(40)],
        }],
    };
    create(temp.path(), delegation_id, &manifest).await.unwrap();
    let (sender, _bus) = MockBus::new(4);
    let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned()));
    let (_request_sender, requests) = mpsc::channel(4);
    let (broadcasts, _events) = mpsc::channel(4);
    let actor = Actor::new(
        ProfileRoots::new(temp.path().to_path_buf(), temp.path().join("cache")),
        fixture_settings(),
        requests,
        broadcasts,
        ServiceReader::from_published_test_service(crate::ticket::unavailable_test_service()),
        context,
    );

    assert!(matches!(
        actor
            .fetch_repository_pack(delegation_id, transfer_id, other, vec!["b".repeat(40)], vec![])
            .await,
        Err(ProjectError::TaskDataInvalid)
    ));
    assert!(matches!(
        actor
            .fetch_repository_pack(
                delegation_id,
                transfer_id,
                recipient.clone(),
                vec!["c".repeat(40)],
                vec![]
            )
            .await,
        Err(ProjectError::TaskDataInvalid)
    ));
    assert!(matches!(
        actor
            .fetch_repository_pack(delegation_id, transfer_id, recipient, vec!["b".repeat(40)], vec![])
            .await,
        Err(ProjectError::NotFound)
    ));
}

#[tokio::test]
async fn execution_listing_keeps_discarded_incomplete_and_expired_rows_scoped_to_project() {
    let temp = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let database = open_local_db(temp.path()).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    for (id, root) in [("project-1", "/fixture/project-1"), ("project-2", "/fixture/project-2")] {
        connection
            .execute("INSERT INTO projects (id, name, created_at) VALUES (?1, ?1, 1)", (id,))
            .await
            .unwrap();
        connection
            .execute(
                "INSERT INTO project_local_bindings (project_id, root_path) VALUES (?1, ?2)",
                (id, root),
            )
            .await
            .unwrap();
    }
    let flow = Uuid::new_v4().to_string();
    let other_flow = Uuid::new_v4().to_string();
    for (id, project) in [(&flow, "project-1"), (&other_flow, "project-2")] {
        connection
            .execute(
                "INSERT INTO workspace_intents (flow_id, project_root, project_id) VALUES (?1, '/fixture', ?2)",
                (id.as_str(), project),
            )
            .await
            .unwrap();
    }
    let discarded = Uuid::new_v4().to_string();
    let incomplete = Uuid::new_v4().to_string();
    let other = Uuid::new_v4().to_string();
    connection.execute(
        "INSERT INTO job_records (execution_id, flow_id, record_location, landing_marker, landing_decision, discard_retention_deadline, captured_project_id, captured_ticket_id, captured_stage_number) VALUES (?1, ?2, '', 1, 'discarded', 1, 'project-1', 'ticket-1', 1)",
        (discarded.as_str(), flow.as_str()),
    ).await.unwrap();
    connection
        .execute(
            "INSERT INTO job_records (execution_id, flow_id, record_location, landing_marker) VALUES (?1, ?2, '', 0)",
            (incomplete.as_str(), flow.as_str()),
        )
        .await
        .unwrap();
    connection
        .execute(
            "INSERT INTO job_records (execution_id, flow_id, record_location, landing_marker) VALUES (?1, ?2, '', 1)",
            (other.as_str(), other_flow.as_str()),
        )
        .await
        .unwrap();
    connection
        .execute("DELETE FROM project_local_bindings WHERE project_id = 'project-1'", ())
        .await
        .unwrap();
    let (sender, mut bus) = MockBus::new(4);
    let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned()));
    let (_request_sender, requests) = mpsc::channel(4);
    let (broadcasts, _broadcast_events) = mpsc::channel(4);
    let actor = Actor::new(
        ProfileRoots::new(temp.path().to_path_buf(), temp.path().join("cache")),
        fixture_settings(),
        requests,
        broadcasts,
        ServiceReader::from_published_test_service(crate::ticket::unavailable_test_service()),
        context,
    );
    let (listed, ()) = tokio::join!(
        actor.list_execution_records("project-1".into()),
        respond_record_machine_status(&mut bus)
    );
    let super::ProjectResponse::ExecutionRecordsListed { records, .. } = listed.unwrap() else {
        panic!("wrong response");
    };
    assert_eq!(records.len(), 2);
    let discarded = records
        .iter()
        .find(|record| record.execution_id.to_string() == discarded)
        .unwrap();
    assert!(discarded.complete);
    assert!(matches!(
        discarded.disposition,
        Some(crate::project::ExecutionDisposition::Discarded)
    ));
    assert_eq!(discarded.retention_deadline, Some(1));
    assert!(
        records
            .iter()
            .any(|record| record.execution_id.to_string() == incomplete && !record.complete)
    );
    let flow_id = discarded.flow_id;
    let execution_id = discarded.execution_id;
    assert!(matches!(
        actor.open_execution_record("project-1".into(), flow_id, execution_id).await,
        Err(crate::project::ProjectError::Workspace(error))
            if matches!(*error, crate::project::workspace::WorkspaceError::RecordExpired)
    ));
    assert!(matches!(
        actor.open_execution_record("project-2".into(), flow_id, execution_id).await,
        Err(crate::project::ProjectError::Workspace(error))
            if matches!(*error, crate::project::workspace::WorkspaceError::RecordUnavailable(_))
    ));
    connection
        .execute("DELETE FROM workspace_intents WHERE flow_id = ?1", (flow.as_str(),))
        .await
        .unwrap();
    let (listed, ()) = tokio::join!(
        actor.list_execution_records("project-1".into()),
        respond_record_machine_status(&mut bus)
    );
    let super::ProjectResponse::ExecutionRecordsListed { records, .. } = listed.unwrap() else {
        panic!("wrong response");
    };
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].execution_id, execution_id);
    assert!(matches!(
        actor.list_execution_records("missing".into()).await,
        Err(crate::project::ProjectError::NotFound)
    ));
}

async fn respond_record_machine_status(bus: &mut MockBus) {
    use aves::auth::MachineIssuerId;
    use aves::machine::messages::{MachineRequest, MachineRequestPayload, MachineResponse};
    use aves::machine::{MachineDomain, MachineInventory, MachineRecord, MachineStatus, OnlineState, PeerAvailability};
    let machine = MachineIssuerId::from(iroh::SecretKey::from_bytes(&[7; 32]).public());
    let request = bus
        .expect_request::<MachineDomain, MachineRequest>(std::time::Duration::from_secs(5))
        .await;
    assert!(matches!(request.payload, MachineRequestPayload::ReadMachineStatus {}));
    request
        .reply_to
        .send(Ok(MachineResponse::MachineStatus {
            status: MachineStatus {
                inventory: MachineInventory {
                    local: MachineRecord {
                        machine_key: machine.to_string(),
                        name: "fixture".into(),
                    },
                },
                transport_identity: machine,
                peers: PeerAvailability {
                    admitted_remote_machines: Vec::new(),
                    online: OnlineState::Unavailable,
                },
            },
        }))
        .unwrap();
}
#[test]
fn first_touch_import_hook_is_scoped_to_app_sonya() {
    use super::super::handle::import_failure_update;
    assert_eq!(
        import_failure_update(true, false, Some("failed".into())),
        Some(Some("failed".into()))
    );
    assert_eq!(import_failure_update(false, false, Some("failed".into())), None);
    assert_eq!(import_failure_update(true, true, Some("failed".into())), None);
    assert_eq!(import_failure_update(true, false, None), Some(None));
}
