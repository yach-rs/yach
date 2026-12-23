use super::TicketRequestPayload;

mod debate_terminal {
    use crate::gate::{DebateBindingState, DebateBindingView, DebateOutcomeKind, FrozenRoster, GateError};
    use crate::ticket::debate_outcome::{DebateGate, route};
    use aves::flow::{
        FlowExecutionId, FlowExecutionSnapshot, FlowExecutionStatus, FlowId, FlowInvocationKind, FlowTimestamp,
    };
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};
    use uuid::Uuid;

    struct Stub {
        binding: Option<DebateBindingView>,
        fail_read: bool,
        fail_verify_once: AtomicBool,
        calls: Mutex<Vec<(&'static str, String, u32, FlowExecutionId)>>,
    }

    #[async_trait::async_trait]
    impl DebateGate for Stub {
        async fn binding(&self, flow_id: FlowId) -> Result<Option<DebateBindingView>, GateError> {
            if self.fail_read {
                return Err(GateError::ChannelReceive);
            }
            Ok(self
                .binding
                .clone()
                .filter(|binding| binding.flow_id == flow_id))
        }
        async fn verify(&self, binding: &DebateBindingView) -> Result<(), GateError> {
            if self.fail_verify_once.swap(false, Ordering::SeqCst) {
                return Err(GateError::ChannelReceive);
            }
            self.calls.lock().unwrap().push((
                "verify",
                binding.ticket_id.clone(),
                binding.stage_number,
                binding.execution_id,
            ));
            Ok(())
        }
        async fn block(&self, binding: &DebateBindingView) -> Result<(), GateError> {
            self.calls.lock().unwrap().push((
                "block",
                binding.ticket_id.clone(),
                binding.stage_number,
                binding.execution_id,
            ));
            Ok(())
        }
    }

    fn fixture(
        state: DebateBindingState,
        evidence: bool,
        status: FlowExecutionStatus,
    ) -> (Stub, FlowExecutionSnapshot) {
        let flow_id = FlowId(Uuid::new_v4());
        let binding = DebateBindingView {
            ticket_id: "ticket".into(),
            stage_number: 7,
            execution_id: FlowExecutionId(Uuid::new_v4()),
            state,
            block_reason: None,
            flow_id,
            node_id: "node".into(),
            room_id: None,
            participants: vec![],
            outcome_kind: None,
            evidence_stored: evidence,
            roster: FrozenRoster {
                roles: vec![],
                members: vec![],
            },
        };
        let snapshot = FlowExecutionSnapshot {
            execution_id: FlowExecutionId(Uuid::new_v4()),
            flow_id,
            revision: 1,
            invocation_kind: FlowInvocationKind::Manual,
            status,
            started_at: serde_json::from_str::<FlowTimestamp>("\"2026-11-09T12:00:00Z\"").unwrap(),
            completed_at: None,
            error: None,
        };
        (
            Stub {
                binding: Some(binding),
                fail_read: false,
                fail_verify_once: AtomicBool::new(false),
                calls: Mutex::new(vec![]),
            },
            snapshot,
        )
    }

    #[tokio::test]
    async fn stored_evidence_verifies_once_using_parent_correlation() {
        let (stub, snapshot) = fixture(DebateBindingState::Terminal, true, FlowExecutionStatus::Succeeded);
        let parent = stub.binding.as_ref().unwrap().execution_id;
        assert!(route(&stub, &snapshot).await.unwrap());
        assert_eq!(
            *stub.calls.lock().unwrap(),
            vec![("verify", "ticket".into(), 7, parent)]
        );
    }

    #[tokio::test]
    async fn terminal_verification_can_be_redriven_after_transient_failure() {
        let (stub, snapshot) = fixture(DebateBindingState::Terminal, true, FlowExecutionStatus::Succeeded);
        stub.fail_verify_once.store(true, Ordering::SeqCst);
        assert!(route(&stub, &snapshot).await.is_err());
        assert!(stub.calls.lock().unwrap().is_empty());
        assert!(route(&stub, &snapshot).await.unwrap());
        assert_eq!(stub.calls.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn no_consensus_terminal_is_verified_not_interpreted_by_ticket() {
        let (mut stub, snapshot) = fixture(DebateBindingState::Terminal, true, FlowExecutionStatus::Succeeded);
        stub.binding.as_mut().unwrap().outcome_kind = Some(DebateOutcomeKind::NoConsensus);
        let parent = stub.binding.as_ref().unwrap().execution_id;
        assert!(route(&stub, &snapshot).await.unwrap());
        assert_eq!(
            *stub.calls.lock().unwrap(),
            vec![("verify", "ticket".into(), 7, parent)]
        );
    }

    #[tokio::test]
    async fn unbound_flow_falls_through_without_effects() {
        let (mut stub, snapshot) = fixture(DebateBindingState::Terminal, true, FlowExecutionStatus::Succeeded);
        stub.binding = None;
        assert!(!route(&stub, &snapshot).await.unwrap());
        assert!(stub.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn failed_or_aborted_bound_flow_records_only_a_hold() {
        for status in [FlowExecutionStatus::Failed, FlowExecutionStatus::Aborted] {
            let (stub, snapshot) = fixture(DebateBindingState::Bound, false, status);
            let parent = stub.binding.as_ref().unwrap().execution_id;
            assert!(route(&stub, &snapshot).await.unwrap());
            assert_eq!(*stub.calls.lock().unwrap(), vec![("block", "ticket".into(), 7, parent)]);
        }
    }

    #[tokio::test]
    async fn uncertain_states_and_read_errors_cause_no_writes() {
        for state in [DebateBindingState::Reserved, DebateBindingState::LaunchUnknown] {
            let (stub, snapshot) = fixture(state, false, FlowExecutionStatus::Failed);
            assert!(route(&stub, &snapshot).await.unwrap());
            assert!(stub.calls.lock().unwrap().is_empty());
        }
        let (mut stub, snapshot) = fixture(DebateBindingState::Bound, false, FlowExecutionStatus::Failed);
        stub.fail_read = true;
        assert!(route(&stub, &snapshot).await.is_err());
        assert!(stub.calls.lock().unwrap().is_empty());
    }
}

#[test]
fn debate_terminal_requires_evidence_or_definitive_failure() {
    use crate::gate::DebateBindingState::{Blocked, Bound, LaunchUnknown, Reserved, Started, Terminal};
    use crate::ticket::debate_outcome::{Action, action};
    use aves::flow::FlowExecutionStatus::{Aborted, Active, Failed, Succeeded};

    assert_eq!(action(Terminal, true, &Succeeded), Action::Verify);
    assert_eq!(action(Terminal, true, &Failed), Action::Verify);
    assert_eq!(action(Bound, false, &Failed), Action::Block);
    assert_eq!(action(Started, false, &Aborted), Action::Block);
    assert_eq!(action(Reserved, false, &Failed), Action::Wait);
    assert_eq!(action(LaunchUnknown, false, &Aborted), Action::Wait);
    assert_eq!(action(Bound, false, &Succeeded), Action::Wait);
    assert_eq!(action(Bound, false, &Active), Action::Wait);
    assert_eq!(action(Terminal, true, &Active), Action::Wait);
    assert_eq!(action(Blocked, false, &Failed), Action::Wait);
}

#[tokio::test]
async fn export_history_paginates_closed_records_without_execution_identities() {
    use crate::ticket::{
        CloseReason, ProjectId, TicketHistoryDefinitionKind, TicketHistoryOutcome, TicketHistoryRecord,
        TicketHistoryStage, TicketId, TicketState,
    };
    use crate::utils::{database::open_local_db, migrations::apply_all_migrations};
    use aves::utils::database::connect_database;

    let dir = tempfile::tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let db = open_local_db(dir.path()).await.unwrap();
    let conn = connect_database(&db).await.unwrap();
    conn.execute(
        "INSERT INTO projects (id, name, created_at) VALUES ('p', 'Project', 1)",
        (),
    )
    .await
    .unwrap();
    let state = serde_json::to_string(&TicketState::Closed {
        reason: CloseReason::Completed,
    })
    .unwrap();
    conn.execute("INSERT INTO tickets (id, project_id, title, state, current_stage, shape_path, work_instruction) VALUES ('a', 'p', 'Native', '\"active\"', 1, '', 'work')", ()).await.unwrap();
    let definition = serde_json::to_string(&task_stage("Build")).unwrap();
    let flow = uuid::Uuid::new_v4().to_string();
    let execution = uuid::Uuid::new_v4().to_string();
    conn.execute("INSERT INTO ticket_stages (ticket_id, stage_number, definition, status, child_flow_id, execution_id) VALUES ('a', 1, ?1, '\"running\"', ?2, ?3)", (definition, flow.as_str(), execution.as_str())).await.unwrap();
    conn.execute(
        "INSERT INTO flow_completions (flow_id, execution_id, status, completed_at) VALUES (?1, ?2, 'Succeeded', 19)",
        (flow.as_str(), execution.as_str()),
    )
    .await
    .unwrap();
    conn.execute("INSERT INTO gate_decisions (id, ticket_id, stage_number, kind, signer, basis_ticket_id, basis_stage_number, basis_execution_id, recorded_at) VALUES ('d', 'a', 1, 'approval', 'user', 'a', 1, ?1, 20)", (execution.as_str(),)).await.unwrap();
    conn.execute("UPDATE tickets SET state = ?1 WHERE id = 'a'", (state,))
        .await
        .unwrap();
    conn.execute("INSERT INTO tickets (id, project_id, title, state, current_stage, shape_path) VALUES ('open', 'p', 'Open', '\"active\"', 1, '')", ()).await.unwrap();
    let imported = TicketHistoryRecord {
        id: TicketId("b".into()),
        project_id: ProjectId("p".into()),
        title: "Imported".into(),
        work_instruction: None,
        created_at: Some(1),
        closed_at: Some(2),
        close_reason: CloseReason::Completed,
        stages: vec![TicketHistoryStage {
            number: 1,
            step_name: "Done".into(),
            definition_kind: TicketHistoryDefinitionKind::Stage,
            outcome: TicketHistoryOutcome::Succeeded,
            decision: None,
        }],
    };
    super::super::history_import::import(dir.path(), vec![imported])
        .await
        .unwrap();
    let (first, next) = super::super::history_export::export(dir.path(), &ProjectId("p".into()), None, 1)
        .await
        .unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].id.0, "a");
    assert_eq!(first[0].created_at, None);
    assert!(first[0].closed_at.is_some());
    assert_eq!(first[0].stages[0].outcome, TicketHistoryOutcome::Succeeded);
    assert_eq!(first[0].stages[0].decision, Some(crate::gate::DecisionKind::Approval));
    let encoded = serde_json::to_string(&first[0]).unwrap();
    assert!(!encoded.contains(&flow));
    assert!(!encoded.contains(&execution));
    assert!(!encoded.contains("sessionId"));
    let (second, next) = super::super::history_export::export(dir.path(), &ProjectId("p".into()), next, 1000)
        .await
        .unwrap();
    assert_eq!(second.len(), 1);
    assert_eq!(second[0].id.0, "b");
    assert_eq!(second[0].created_at, Some(1));
    assert!(next.is_none());
}

#[tokio::test]
async fn history_import_is_idempotent_and_rejects_invalid_records() {
    use crate::ticket::{
        CloseReason, ProjectId, TicketHistoryDefinitionKind, TicketHistoryImportOutcome, TicketHistoryOutcome,
        TicketHistoryRecord, TicketHistoryRejection, TicketHistoryStage, TicketId,
    };
    use crate::utils::{database::open_local_db, migrations::apply_all_migrations};
    use aves::utils::database::connect_database;
    let directory = tempfile::tempdir().unwrap();
    apply_all_migrations(directory.path()).await.unwrap();
    let database = open_local_db(directory.path()).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    connection
        .execute(
            "INSERT INTO projects (id, name, created_at) VALUES ('project-1', 'Project', 1)",
            (),
        )
        .await
        .unwrap();
    let record = TicketHistoryRecord {
        id: TicketId("history-1".into()),
        project_id: ProjectId("project-1".into()),
        title: "Original".into(),
        work_instruction: None,
        created_at: Some(1),
        closed_at: Some(2),
        close_reason: CloseReason::Completed,
        stages: vec![TicketHistoryStage {
            number: 1,
            step_name: "Build".into(),
            definition_kind: TicketHistoryDefinitionKind::Stage,
            outcome: TicketHistoryOutcome::Succeeded,
            decision: None,
        }],
    };
    let first = super::super::history_import::import(directory.path(), vec![record.clone()])
        .await
        .unwrap();
    assert_eq!(first[0].outcome, TicketHistoryImportOutcome::Imported);
    let mut changed = record.clone();
    changed.title = "Replacement".into();
    let second = super::super::history_import::import(directory.path(), vec![changed])
        .await
        .unwrap();
    assert_eq!(second[0].outcome, TicketHistoryImportOutcome::AlreadyPresent);
    let stored = super::super::history_import::read(directory.path(), &record.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.title, "Original");
    assert_eq!(stored.stages[0].outcome, TicketHistoryOutcome::Succeeded);
    let mut without_creation = stored.clone();
    without_creation.id = TicketId("unknown-creation".into());
    without_creation.created_at = None;
    let accepted = super::super::history_import::import(directory.path(), vec![without_creation])
        .await
        .unwrap();
    assert_eq!(accepted[0].outcome, TicketHistoryImportOutcome::Imported);
    let mut without_close = stored.clone();
    without_close.id = TicketId("unknown-close".into());
    without_close.closed_at = None;
    let accepted = super::super::history_import::import(directory.path(), vec![without_close])
        .await
        .unwrap();
    assert_eq!(accepted[0].outcome, TicketHistoryImportOutcome::Imported);
    assert_eq!(
        super::super::history_import::read(directory.path(), &TicketId("unknown-close".into()))
            .await
            .unwrap()
            .unwrap()
            .closed_at,
        None
    );
    let mut backwards = stored.clone();
    backwards.id = TicketId("backwards".into());
    backwards.created_at = Some(3);
    let rejected = super::super::history_import::import(directory.path(), vec![backwards])
        .await
        .unwrap();
    assert_eq!(
        rejected[0].outcome,
        TicketHistoryImportOutcome::Rejected(TicketHistoryRejection::InvalidRecord)
    );
    let mut rows = connection.query("SELECT history_only, state, (SELECT count(*) FROM ticket_stages WHERE ticket_id = 'history-1') FROM tickets WHERE id = 'history-1'", ()).await.unwrap();
    let row = rows.next().await.unwrap().unwrap();
    assert_eq!(row.get::<i64>(0).unwrap(), 1);
    assert!(row.get::<String>(1).unwrap().contains("closed"));
    assert_eq!(row.get::<i64>(2).unwrap(), 0);
    drop(rows);
    let mut invalid = record;
    invalid.id = TicketId("invalid".into());
    invalid.stages.clear();
    let rejected = super::super::history_import::import(directory.path(), vec![invalid])
        .await
        .unwrap();
    assert_eq!(
        rejected[0].outcome,
        TicketHistoryImportOutcome::Rejected(TicketHistoryRejection::InvalidRecord)
    );
    let mut unknown = stored;
    unknown.id = TicketId("unknown-project".into());
    unknown.project_id = ProjectId("missing".into());
    let rejected = super::super::history_import::import(directory.path(), vec![unknown])
        .await
        .unwrap();
    assert_eq!(
        rejected[0].outcome,
        TicketHistoryImportOutcome::Rejected(TicketHistoryRejection::ProjectNotFound)
    );
}

#[test]
fn ticket_history_record_round_trips_without_execution_identities() {
    use crate::gate::DecisionKind;
    use crate::ticket::{
        CloseReason, ProjectId, TicketHistoryDefinitionKind, TicketHistoryOutcome, TicketHistoryRecord,
        TicketHistoryStage, TicketId,
    };

    let record = TicketHistoryRecord {
        id: TicketId("ticket-1".into()),
        project_id: ProjectId("project-1".into()),
        title: "Finished work".into(),
        work_instruction: Some("Do the work".into()),
        created_at: Some(10),
        closed_at: Some(20),
        close_reason: CloseReason::Completed,
        stages: vec![TicketHistoryStage {
            number: 1,
            step_name: "Build".into(),
            definition_kind: TicketHistoryDefinitionKind::Stage,
            outcome: TicketHistoryOutcome::Succeeded,
            decision: Some(DecisionKind::Approval),
        }],
    };
    let json = serde_json::to_value(&record).unwrap();
    assert_eq!(json["stages"][0]["outcome"], "succeeded");
    assert_eq!(json["stages"][0]["decision"], "approval");
    assert!(json["stages"][0].get("executionId").is_none());
    let decoded: TicketHistoryRecord = serde_json::from_value(json).unwrap();
    assert_eq!(decoded.id.0, "ticket-1");
    assert_eq!(decoded.stages[0].outcome, TicketHistoryOutcome::Succeeded);
}

#[test]
fn release_refusals_keep_distinct_attempt_evidence_and_errors() {
    use crate::project::LandedReleaseRefusal;
    use crate::ticket::merge_back_compose::release_refusal;
    use crate::ticket::types::MergeBackRefusal;

    for (reason, key) in [
        (LandedReleaseRefusal::IdentityMismatch, "release_identity_mismatch"),
        (LandedReleaseRefusal::IntentMissing, "release_intent_missing"),
        (LandedReleaseRefusal::PhaseTipMoved, "release_phase_tip_moved"),
    ] {
        let (refusal, error) = release_refusal(reason);
        assert_eq!(refusal.key(), key);
        assert_eq!(MergeBackRefusal::from_db_str(key).key(), key);
        match reason {
            LandedReleaseRefusal::PhaseTipMoved => {
                assert!(matches!(error, crate::ticket::TicketError::PhaseRefOidMismatch))
            }
            LandedReleaseRefusal::IntentMissing => {
                assert!(matches!(error, crate::ticket::TicketError::ProjectValidation(source)
                if matches!(source.as_ref(), crate::project::ProjectError::Workspace(inner)
                    if matches!(inner.as_ref(), crate::project::WorkspaceError::IntentNotFound))))
            }
            LandedReleaseRefusal::IdentityMismatch => {
                assert!(matches!(error, crate::ticket::TicketError::ProjectValidation(source)
                if matches!(source.as_ref(), crate::project::ProjectError::Workspace(inner)
                    if matches!(inner.as_ref(), crate::project::WorkspaceError::CommitBackIdentityMismatch))))
            }
        }
    }
}

#[test]
fn ambiguous_build_names_include_every_candidate_in_client_errors() {
    use crate::project::ProjectError;
    use crate::ticket::{BuildNameMatch, TicketError};
    use crate::utils::error::{YachError, client_error_details};
    use uuid::Uuid;

    let matches = [1, 2].map(|id| BuildNameMatch {
        build_id: Uuid::from_u128(id),
        name: "Quick dev build".to_owned(),
    });
    let candidates = serde_json::json!([
        {"name": "Quick dev build", "buildId": "00000000-0000-0000-0000-000000000001"},
        {"name": "Quick dev build", "buildId": "00000000-0000-0000-0000-000000000002"}
    ]);
    for error in [
        YachError::from(TicketError::BuildNameAmbiguous(matches.to_vec())),
        YachError::from(ProjectError::from(TicketError::BuildNameAmbiguous(matches.to_vec()))),
    ] {
        let details = client_error_details(&error);
        assert_eq!(details["code"], "build_name_ambiguous");
        assert_eq!(details["matches"], candidates);
    }
}
use crate::app::ProfileRoots;
use crate::tasks::StageTaskSetup;
use crate::ticket::TicketId;
use crate::ticket::settle::record_cancel_request;
use crate::ticket::types::{CloseReason, TicketState};
use crate::utils::database::open_local_db;
use crate::utils::migrations::apply_all_migrations;
use aves::utils::database::connect_database;
use corv::DiscussSessionId;
use corv::{
    AnswerElicitationInput, AnswerPermissionInput, AssignMcpInput, AttachedSessionEnsuredOutput,
    CancelElicitationInput, CancelSessionInput, CancelTurnInput, ChangeSessionWorkingDirInput, CreateCustomMcpInput,
    DeleteCustomMcpInput, DiscussError, DiscussStreamingService, DisposeInspectorInput, EnsureAttachedSessionInput,
    GetCustomAgentOutput, GetCustomSkillOutput, GetSessionConnectionInput, ImportCustomAgentFromUrlInput,
    ImportCustomSkillFromUrlInput, ReserveInspectorInput, ReserveInspectorOutput, SendUserTurnInput,
    SessionConnectionOutput, StartInspectorInput, SuccessOutput, UnassignMcpInput, UpdateCustomMcpInput,
};
use std::path::Path;
use tempfile::tempdir;
use uuid::Uuid;

const SEED_ACTIVE_TICKET: &str = "INSERT INTO tickets (id, project_id, title, state, current_stage, shape_path) VALUES ('ticket-1', 'project-1', 'ticket', '\"active\"', 1, '')";

async fn archive_purge_fixture(root: &Path) -> turso::Connection {
    apply_all_migrations(root).await.unwrap();
    let database = open_local_db(root).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    for id in ["ticket-1", "ticket-2"] {
        connection.execute("INSERT INTO tickets (id, project_id, title, state, current_stage, shape_path) VALUES (?1, 'project-1', 'ticket', '\"active\"', 1, '')", (id,)).await.unwrap();
        connection.execute("INSERT INTO ticket_stages (ticket_id, stage_number, definition, status) VALUES (?1, 1, '{}', '\"upcoming\"')", (id,)).await.unwrap();
        connection.execute("INSERT INTO ticket_stage_sequence_state (ticket_id, stage_number, flow_id, execution_id, landing, gate_state) VALUES (?1, 1, ?1, ?1, 'pending', 'pending')", (id,)).await.unwrap();
        connection
            .execute(
                "INSERT INTO ticket_values (ticket_id, name, value) VALUES (?1, 'field', '\"value\"')",
                (id,),
            )
            .await
            .unwrap();
        connection.execute("INSERT INTO ticket_commit_messages (ticket_id, stage_number, execution_id, state, fenced) VALUES (?1, 1, ?1, 'ready', 1)", (id,)).await.unwrap();
        connection.execute("INSERT INTO gate_decisions (id, ticket_id, stage_number, kind, signer, recorded_at) VALUES (?1, ?1, 1, 'override', 'user', 1)", (id,)).await.unwrap();
    }
    connection
        .execute("INSERT INTO ticket_archives (ticket_id) VALUES ('ticket-1')", ())
        .await
        .unwrap();
    connection
}

async fn archive_purge_index(root: &Path, connection: &turso::Connection) {
    let (locator, digest) = super::super::archive_artifact::write_test_artifact(root);
    connection.execute("INSERT INTO ticket_archive_index (ticket_id, artifact_locator, artifact_digest, change_id) VALUES ('ticket-1', ?1, ?2, 'archive-change')", (locator, digest)).await.unwrap();
}

async fn pipeline_fixture(root: &Path) -> turso::Connection {
    apply_all_migrations(root).await.unwrap();
    let database = open_local_db(root).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    let state = serde_json::to_string(&TicketState::Closed {
        reason: CloseReason::Completed,
    })
    .unwrap();
    connection.execute(
        "INSERT INTO tickets (id, project_id, title, state, current_stage, shape_path) VALUES ('ticket-1', 'project-1', 'ticket', ?1, 1, '')",
        (state,),
    ).await.unwrap();
    connection
        .execute(
            "INSERT INTO ticket_values (ticket_id, name, value) VALUES ('ticket-1', 'field', '\"value\"')",
            (),
        )
        .await
        .unwrap();
    assert!(
        super::super::archive::request(root, &TicketId("ticket-1".into()))
            .await
            .unwrap()
    );
    connection
}

fn pipeline_project(
    root: &Path,
    fail_registration: bool,
) -> (
    std::sync::Arc<dyn crate::project::ProjectSudoService>,
    tokio::task::JoinHandle<Vec<String>>,
) {
    use crate::project::{ProjectError, ProjectRequestPayload, ProjectResponse};
    let (service, mut requests) = crate::project::recording_test_service();
    let root = root.to_path_buf();
    let task = tokio::spawn(async move {
        let mut calls = Vec::new();
        while let Some(request) = requests.recv().await {
            match request.payload {
                ProjectRequestPayload::RegisterPrivateArchive {
                    ticket_id,
                    content_digest,
                    change_id,
                    format_version,
                } => {
                    calls.push("register".to_owned());
                    if !fail_registration {
                        let database = open_local_db(&root).await.unwrap();
                        let connection = connect_database(&database).await.unwrap();
                        connection.execute("INSERT INTO ticket_archive_changes(change_id,ticket_id,kind,content_digest,domain,format_version) VALUES (?1,?2,'private',?3,'personal',?4)", (change_id.to_string(), ticket_id.0, content_digest, i64::from(format_version))).await.unwrap();
                    }
                    let result = if fail_registration {
                        Err(ProjectError::NotFound)
                    } else {
                        Ok(ProjectResponse::PrivateArchiveRegistered {})
                    };
                    request.reply_to.send(result).unwrap();
                }
                ProjectRequestPayload::PurgePreservedSource { .. } => {
                    calls.push("purge".to_owned());
                    request
                        .reply_to
                        .send(Ok(ProjectResponse::PreservedSourcePurged {}))
                        .unwrap();
                    break;
                }
                _ => panic!("unexpected project operation"),
            }
        }
        calls
    });
    (service, task)
}

async fn pipeline_run(
    root: &Path,
    project: Option<std::sync::Arc<dyn crate::project::ProjectSudoService>>,
) -> Result<bool, crate::ticket::TicketError> {
    super::super::archive_artifact::pipeline::run(
        root,
        &aves::bus::BusRpcContext::unavailable(),
        project,
        None,
        None,
        &TicketId("ticket-1".into()),
    )
    .await
}

#[tokio::test]
async fn pipeline_writes_registers_purges_and_finalizes_with_unavailable_collectors() {
    let dir = tempdir().unwrap();
    let connection = pipeline_fixture(dir.path()).await;
    let (project, task) = pipeline_project(dir.path(), false);
    assert!(pipeline_run(dir.path(), Some(project)).await.unwrap());
    assert_eq!(task.await.unwrap(), ["register", "purge"]);
    let mut registration = connection
        .query(
            "SELECT state FROM ticket_archive_changes WHERE ticket_id = 'ticket-1' AND kind = 'private'",
            (),
        )
        .await
        .unwrap();
    assert_eq!(
        registration
            .next()
            .await
            .unwrap()
            .unwrap()
            .get::<String>(0)
            .unwrap(),
        "none"
    );
    let mut rows = connection.query("SELECT artifact_locator, source_unreadable, sessions_done, ticket_data_done, documents_done, tasks_done, reviews_done, builds_done, staging_done FROM ticket_archive_index WHERE ticket_id = 'ticket-1'", ()).await.unwrap();
    let row = rows.next().await.unwrap().unwrap();
    let locator: String = row.get(0).unwrap();
    assert!(dir.path().join("ticket_archives").join(locator).is_file());
    for column in 1..9 {
        assert_eq!(row.get::<i64>(column).unwrap(), 1);
    }
    drop(rows);
    let mut rows = connection
        .query("SELECT finalized FROM ticket_archives WHERE ticket_id = 'ticket-1'", ())
        .await
        .unwrap();
    assert_eq!(rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(), 1);
    let mut values = connection
        .query("SELECT 1 FROM ticket_values WHERE ticket_id = 'ticket-1'", ())
        .await
        .unwrap();
    assert!(values.next().await.unwrap().is_none());
}

#[tokio::test]
async fn pipeline_reuses_index_after_missing_project_without_recollecting() {
    let dir = tempdir().unwrap();
    let connection = pipeline_fixture(dir.path()).await;
    assert!(!pipeline_run(dir.path(), None).await.unwrap());
    let mut rows = connection
        .query(
            "SELECT artifact_locator, artifact_digest FROM ticket_archive_index WHERE ticket_id = 'ticket-1'",
            (),
        )
        .await
        .unwrap();
    let row = rows.next().await.unwrap().unwrap();
    let original: (String, String) = (row.get(0).unwrap(), row.get(1).unwrap());
    drop(rows);
    let mut rows = connection
        .query("SELECT finalized FROM ticket_archives WHERE ticket_id = 'ticket-1'", ())
        .await
        .unwrap();
    assert_eq!(rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(), 0);
    drop(rows);
    connection.execute("INSERT INTO preserved_source_staging(ticket_id,item_id,item_kind,state) VALUES ('ticket-1','pending','logs','pending')", ()).await.unwrap();
    let (project, task) = pipeline_project(dir.path(), false);
    assert!(pipeline_run(dir.path(), Some(project)).await.unwrap());
    assert_eq!(task.await.unwrap(), ["register", "purge"]);
    let mut rows = connection
        .query(
            "SELECT artifact_locator, artifact_digest FROM ticket_archive_index WHERE ticket_id = 'ticket-1'",
            (),
        )
        .await
        .unwrap();
    let row = rows.next().await.unwrap().unwrap();
    assert_eq!((row.get::<String>(0).unwrap(), row.get::<String>(1).unwrap()), original);
}

#[tokio::test]
async fn pipeline_tolerates_registration_failure_without_a_second_artifact() {
    let dir = tempdir().unwrap();
    let connection = pipeline_fixture(dir.path()).await;
    assert!(!pipeline_run(dir.path(), None).await.unwrap());
    let mut rows = connection
        .query(
            "SELECT artifact_locator, change_id FROM ticket_archive_index WHERE ticket_id = 'ticket-1'",
            (),
        )
        .await
        .unwrap();
    let row = rows.next().await.unwrap().unwrap();
    let original: (String, String) = (row.get(0).unwrap(), row.get(1).unwrap());
    drop(rows);
    let (project, task) = pipeline_project(dir.path(), true);
    assert!(pipeline_run(dir.path(), Some(project)).await.unwrap());
    assert_eq!(task.await.unwrap(), ["register", "purge"]);
    let mut rows = connection
        .query(
            "SELECT artifact_locator, change_id FROM ticket_archive_index WHERE ticket_id = 'ticket-1'",
            (),
        )
        .await
        .unwrap();
    let row = rows.next().await.unwrap().unwrap();
    assert_eq!((row.get::<String>(0).unwrap(), row.get::<String>(1).unwrap()), original);
    assert_eq!(
        std::fs::read_dir(dir.path().join("ticket_archives"))
            .unwrap()
            .count(),
        1
    );
}

#[tokio::test]
async fn pipeline_corrupt_existing_artifact_authorizes_no_purge() {
    let dir = tempdir().unwrap();
    let connection = pipeline_fixture(dir.path()).await;
    let (locator, digest) = super::super::archive_artifact::write_test_artifact(dir.path());
    connection.execute("INSERT INTO ticket_archive_index(ticket_id,artifact_locator,artifact_digest,change_id) VALUES ('ticket-1',?1,?2,'change')", (locator.as_str(), digest.as_str())).await.unwrap();
    std::fs::write(dir.path().join("ticket_archives").join(locator), b"corrupt").unwrap();
    assert!(pipeline_run(dir.path(), None).await.is_err());
    let mut rows = connection.query("SELECT sessions_done,ticket_data_done,documents_done,tasks_done,reviews_done,builds_done,staging_done FROM ticket_archive_index WHERE ticket_id='ticket-1'", ()).await.unwrap();
    let row = rows.next().await.unwrap().unwrap();
    for column in 0..7 {
        assert_eq!(row.get::<i64>(column).unwrap(), 0);
    }
    let mut rows = connection
        .query("SELECT 1 FROM ticket_values WHERE ticket_id='ticket-1'", ())
        .await
        .unwrap();
    assert!(rows.next().await.unwrap().is_some());
}

#[tokio::test]
async fn pipeline_removes_original_build_logs_after_folder_change() {
    pipeline_relative_build_logs(false).await;
}

#[tokio::test]
async fn pipeline_tolerates_missing_recorded_build_log() {
    pipeline_relative_build_logs(true).await;
}

async fn pipeline_relative_build_logs(missing: bool) {
    let dir = tempdir().unwrap();
    let connection = pipeline_fixture(dir.path()).await;
    let workspace = dir.path().join("workspace");
    let original = dir.path().join("build-logs");
    let changed = dir.path().join("logs-b");
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::create_dir_all(&original).unwrap();
    std::fs::create_dir_all(&changed).unwrap();
    connection
        .execute(
            "INSERT INTO projects (id, name, created_at, build_log_dir) VALUES ('project-1', 'Project', 1, ?1)",
            ("../build-logs",),
        )
        .await
        .unwrap();
    let run = Uuid::new_v4();
    let (stdout, stderr) = crate::ticket::build_log_paths(&workspace, Some("../build-logs"), run);
    let (new_stdout, new_stderr) = crate::ticket::build_log_paths(&workspace, changed.to_str(), run);
    for path in [&stdout, &stderr, &new_stdout, &new_stderr] {
        std::fs::write(path, b"log").unwrap();
    }
    connection.execute("INSERT INTO ticket_build_runs (run_id, ticket_id, stage_number, machine_id, workspace_identity, build_work_item_id, build_name, state, started_at, finished_at) VALUES (?1, 'ticket-1', 1, 'machine', ?2, ?1, 'build', 'succeeded', 1, 2)", (run.to_string(), workspace.to_string_lossy().into_owned())).await.unwrap();
    crate::project::workspace::prepare_build_logs(dir.path(), "ticket-1", run, Some(1), &stdout, &stderr)
        .await
        .unwrap();
    crate::project::workspace::stage_build_logs(dir.path(), "ticket-1", run, Some(1), &stdout, &stderr)
        .await
        .unwrap();
    if missing {
        std::fs::remove_file(&stdout).unwrap();
    }
    connection
        .execute(
            "UPDATE projects SET build_log_dir = ?1 WHERE id = 'project-1'",
            (changed.to_string_lossy().into_owned(),),
        )
        .await
        .unwrap();
    let (project, task) = pipeline_project(dir.path(), false);
    assert!(pipeline_run(dir.path(), Some(project)).await.unwrap());
    assert_eq!(task.await.unwrap(), ["register", "purge"]);
    assert!(!stdout.exists() && !stderr.exists());
    assert!(new_stdout.exists() && new_stderr.exists());
    let mut rows = connection
        .query(
            "SELECT builds_done FROM ticket_archive_index WHERE ticket_id='ticket-1'",
            (),
        )
        .await
        .unwrap();
    assert_eq!(rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(), 1);
    let mut finalized = connection
        .query("SELECT finalized FROM ticket_archives WHERE ticket_id='ticket-1'", ())
        .await
        .unwrap();
    assert_eq!(
        finalized
            .next()
            .await
            .unwrap()
            .unwrap()
            .get::<i64>(0)
            .unwrap(),
        1
    );
    let mut rows = connection
        .query("SELECT 1 FROM ticket_build_runs WHERE ticket_id='ticket-1'", ())
        .await
        .unwrap();
    assert!(rows.next().await.unwrap().is_none());
}

#[tokio::test]
async fn archive_purge_requires_verified_index_for_every_step() {
    use crate::ticket::archive_artifact::PurgeTest;
    use aves::bus::BusRpcContext;
    let dir = tempdir().unwrap();
    let connection = archive_purge_fixture(dir.path()).await;
    let _actor = task_test_actor(dir.path());
    let ticket = TicketId("ticket-1".into());
    let context = BusRpcContext::unavailable();
    let project = crate::project::unavailable_test_service();
    for invalid_index in [false, true] {
        if invalid_index {
            connection.execute("INSERT INTO ticket_archive_index (ticket_id, artifact_locator, artifact_digest, change_id) VALUES ('ticket-1', 'absent', 'bad', 'bad-change')", ()).await.unwrap();
        }
        assert!(PurgeTest::sessions(dir.path(), &ticket).await.is_err());
        assert!(PurgeTest::data(dir.path(), &ticket).await.is_err());
        for step in 0..3 {
            assert!(PurgeTest::store(dir.path(), &ticket, step).await.is_err());
        }
        assert!(
            PurgeTest::builds(dir.path(), &context, &ticket)
                .await
                .is_err()
        );
        assert!(
            PurgeTest::staging(dir.path(), project.as_ref(), &ticket)
                .await
                .is_err()
        );
        let mut rows = connection
            .query("SELECT value FROM ticket_values WHERE ticket_id = 'ticket-1'", ())
            .await
            .unwrap();
        assert!(rows.next().await.unwrap().is_some());
    }
}

#[tokio::test]
async fn archive_purge_failure_is_durable_and_retryable() {
    use crate::ticket::archive_artifact::PurgeTest;
    let dir = tempdir().unwrap();
    let connection = archive_purge_fixture(dir.path()).await;
    let _actor = task_test_actor(dir.path());
    archive_purge_index(dir.path(), &connection).await;
    let ticket = TicketId("ticket-1".into());
    assert!(PurgeTest::sessions(dir.path(), &ticket).await.unwrap());
    connection.execute("CREATE TRIGGER test_purge_failure BEFORE DELETE ON ticket_values BEGIN SELECT RAISE(ABORT, 'failure'); END", ()).await.unwrap();
    assert!(PurgeTest::data(dir.path(), &ticket).await.is_err());
    let mut rows = connection
        .query(
            "SELECT destructive_failed, ticket_data_done FROM ticket_archive_index WHERE ticket_id = 'ticket-1'",
            (),
        )
        .await
        .unwrap();
    let row = rows.next().await.unwrap().unwrap();
    assert_eq!((row.get::<i64>(0).unwrap(), row.get::<i64>(1).unwrap()), (1, 0));
    drop(rows);
    connection
        .execute("DROP TRIGGER test_purge_failure", ())
        .await
        .unwrap();
    PurgeTest::data(dir.path(), &ticket).await.unwrap();
}

#[tokio::test]
async fn archive_purge_is_idempotent_and_preserves_other_and_fenced_rows() {
    use crate::project::{
        Project, ProjectDomain, ProjectMachineKind, ProjectRequest, ProjectRequestPayload, ProjectResponse,
    };
    use crate::ticket::archive_artifact::PurgeTest;
    use aves::{auth::Jwt, bus::BusRpcContext, utils::test_support::MockBus};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    let dir = tempdir().unwrap();
    let connection = archive_purge_fixture(dir.path()).await;
    let _actor = task_test_actor(dir.path());
    let workspace = dir.path().join("workspace");
    let original_log_dir = dir.path().join("logs-a");
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::create_dir_all(&original_log_dir).unwrap();
    let run = Uuid::from_u128(1);
    let other_run = Uuid::from_u128(2);
    let (stdout, stderr) = crate::ticket::build_log_paths(&workspace, original_log_dir.to_str(), run);
    std::fs::write(&stdout, b"stdout").unwrap();
    std::fs::write(&stderr, b"stderr").unwrap();
    for (owner, id) in [("ticket-1", run), ("ticket-2", other_run)] {
        connection.execute("INSERT INTO ticket_build_runs (run_id, ticket_id, stage_number, machine_id, workspace_identity, build_work_item_id, build_name, state, started_at, finished_at) VALUES (?1, ?2, 1, 'machine', ?3, ?1, 'build', 'succeeded', 1, 2)", (id.to_string(), owner, workspace.to_string_lossy().into_owned())).await.unwrap();
    }
    crate::project::workspace::prepare_build_logs(dir.path(), "ticket-1", run, Some(1), &stdout, &stderr)
        .await
        .unwrap();
    crate::project::workspace::stage_build_logs(dir.path(), "ticket-1", run, Some(1), &stdout, &stderr)
        .await
        .unwrap();
    archive_purge_index(dir.path(), &connection).await;

    let (sender, mut bus) = MockBus::new(4);
    let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("test".into()));
    let bus_task = tokio::spawn(async move {
        while let Some(envelope) = bus.recv_request().await {
            assert_eq!(envelope.test_target(), std::any::TypeId::of::<ProjectDomain>());
            let request = envelope.test_downcast::<ProjectRequest>().ok().unwrap();
            let ProjectRequestPayload::GetProject { project_id } = request.payload else {
                panic!("unexpected request")
            };
            request
                .reply_to
                .send(Ok(ProjectResponse::ProjectFound {
                    project: Project {
                        id: project_id,
                        name: "Project".into(),
                        local_binding: None,
                        created_at: 0,
                        machine_kind: ProjectMachineKind::UserRepository,
                        build_log_dir: Some("logs-b".into()),
                        archived: false,
                    },
                }))
                .unwrap();
        }
    });
    let (service, mut requests) = crate::project::recording_test_service();
    let calls = Arc::new(AtomicUsize::new(0));
    let recorded = calls.clone();
    let service_task = tokio::spawn(async move {
        while let Some(request) = requests.recv().await {
            assert!(matches!(
                request.payload,
                ProjectRequestPayload::PurgePreservedSource { .. }
            ));
            recorded.fetch_add(1, Ordering::SeqCst);
            request
                .reply_to
                .send(Ok(ProjectResponse::PreservedSourcePurged {}))
                .unwrap();
        }
    });
    let ticket = TicketId("ticket-1".into());
    for _ in 0..2 {
        assert!(PurgeTest::sessions(dir.path(), &ticket).await.unwrap());
        PurgeTest::data(dir.path(), &ticket).await.unwrap();
        PurgeTest::stores(dir.path(), &ticket).await.unwrap();
        PurgeTest::builds(dir.path(), &context, &ticket)
            .await
            .unwrap();
        PurgeTest::staging(dir.path(), service.as_ref(), &ticket)
            .await
            .unwrap();
        PurgeTest::clear(dir.path(), &ticket).await.unwrap();
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(!stdout.exists() && !stderr.exists());
    for sql in [
        "SELECT id FROM tickets WHERE id = 'ticket-1'",
        "SELECT ticket_id FROM ticket_stages WHERE ticket_id = 'ticket-1'",
        "SELECT ticket_id FROM ticket_stage_sequence_state WHERE ticket_id = 'ticket-1'",
        "SELECT ticket_id FROM ticket_commit_messages WHERE ticket_id = 'ticket-1' AND fenced = 1",
        "SELECT ticket_id FROM gate_decisions WHERE ticket_id = 'ticket-1'",
        "SELECT ticket_id FROM ticket_archives WHERE ticket_id = 'ticket-1'",
        "SELECT ticket_id FROM ticket_values WHERE ticket_id = 'ticket-2'",
        "SELECT ticket_id FROM ticket_build_runs WHERE ticket_id = 'ticket-2'",
    ] {
        let mut rows = connection.query(sql, ()).await.unwrap();
        assert!(rows.next().await.unwrap().is_some(), "{sql}");
    }
    for sql in [
        "SELECT ticket_id FROM ticket_values WHERE ticket_id = 'ticket-1'",
        "SELECT ticket_id FROM ticket_build_runs WHERE ticket_id = 'ticket-1'",
    ] {
        let mut rows = connection.query(sql, ()).await.unwrap();
        assert!(rows.next().await.unwrap().is_none(), "{sql}");
    }
    let mut rows = connection.query("SELECT sessions_done, ticket_data_done, documents_done, tasks_done, reviews_done, builds_done, staging_done, destructive_failed FROM ticket_archive_index WHERE ticket_id = 'ticket-1'", ()).await.unwrap();
    let row = rows.next().await.unwrap().unwrap();
    for index in 0..7 {
        assert_eq!(row.get::<i64>(index).unwrap(), 1);
    }
    assert_eq!(row.get::<i64>(7).unwrap(), 0);
    bus_task.abort();
    service_task.abort();
}

#[tokio::test]
async fn list_archived_tickets_is_project_scoped_and_indexed_only() {
    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let db = open_local_db(dir.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    connection.execute(SEED_ACTIVE_TICKET, ()).await.unwrap();
    connection
        .execute("INSERT INTO ticket_archives (ticket_id) VALUES ('ticket-1')", ())
        .await
        .unwrap();
    let mut actor = task_test_actor(dir.path());
    let request = |project_id: &str| TicketRequestPayload::ListArchivedTickets {
        project_id: project_id.into(),
    };
    let super::TicketResponse::ArchivedTicketsListed { tickets } =
        actor.answer_message(request("project-1")).await.unwrap()
    else {
        panic!("expected list")
    };
    assert!(tickets.is_empty());
    connection.execute("INSERT INTO ticket_archive_index (ticket_id, artifact_locator, artifact_digest, change_id) VALUES ('ticket-1', 'file', 'digest', 'change')", ()).await.unwrap();
    let super::TicketResponse::ArchivedTicketsListed { tickets } =
        actor.answer_message(request("project-1")).await.unwrap()
    else {
        panic!("expected list")
    };
    assert_eq!(tickets.len(), 1);
    assert_eq!(tickets[0].ticket_id.0, "ticket-1");
    let super::TicketResponse::ArchivedTicketsListed { tickets } =
        actor.answer_message(request("other")).await.unwrap()
    else {
        panic!("expected list")
    };
    assert!(tickets.is_empty());
}

#[tokio::test]
async fn archived_read_uses_index_and_never_falls_back_when_artifact_is_missing() {
    use crate::ticket::{ArchivedTicketRead, TicketError};
    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let db = open_local_db(dir.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    connection
        .execute(
            "INSERT INTO projects (id, name, created_at) VALUES ('project-1', 'Project', 1)",
            (),
        )
        .await
        .unwrap();
    connection.execute(SEED_ACTIVE_TICKET, ()).await.unwrap();
    let mut actor = task_test_actor(dir.path());
    let request = || TicketRequestPayload::ReadArchivedTicket {
        ticket_id: TicketId("ticket-1".into()),
    };
    assert!(matches!(
        actor.answer_message(request()).await.unwrap(),
        super::TicketResponse::ArchivedTicketRead {
            archive: ArchivedTicketRead::Legacy
        }
    ));
    let (locator, digest) = super::super::archive_artifact::write_test_artifact(dir.path());
    connection
        .execute("INSERT INTO ticket_archives (ticket_id) VALUES ('ticket-1')", ())
        .await
        .unwrap();
    connection.execute("INSERT INTO ticket_archive_index (ticket_id, artifact_locator, artifact_digest, change_id) VALUES ('ticket-1', ?1, ?2, 'change-1')", (locator.as_str(), digest.as_str())).await.unwrap();
    let super::TicketResponse::ArchivedTicketRead {
        archive: ArchivedTicketRead::Artifact(archive),
    } = actor.answer_message(request()).await.unwrap()
    else {
        panic!("expected artifact")
    };
    assert_eq!(archive.detail.view.ticket.title, "Frozen");
    assert_eq!(archive.fields[0].value, "archived");
    std::fs::remove_file(dir.path().join("ticket_archives").join(locator)).unwrap();
    assert!(matches!(
        actor.answer_message(request()).await,
        Err(TicketError::ArchiveSource(_))
    ));
}

#[tokio::test]
async fn archived_files_read_keeps_accepted_paths_when_indexed_artifact_is_missing() {
    use crate::project::TicketFileEvidence;
    use crate::project::{ProjectRequestPayload, ProjectResponse};
    use crate::ticket::files::TicketFileNoteKind;
    use aves::runtime::ServiceReader;
    use tokio::sync::oneshot;

    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let db = open_local_db(dir.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    connection
        .execute(
            "INSERT INTO projects (id, name, created_at) VALUES ('project-1', 'Project', 1)",
            (),
        )
        .await
        .unwrap();
    connection.execute(SEED_ACTIVE_TICKET, ()).await.unwrap();
    connection
        .execute("INSERT INTO ticket_archives (ticket_id) VALUES ('ticket-1')", ())
        .await
        .unwrap();
    let (locator, digest) = super::super::archive_artifact::write_test_artifact(dir.path());
    connection.execute("INSERT INTO ticket_archive_index (ticket_id, artifact_locator, artifact_digest, change_id) VALUES ('ticket-1', ?1, ?2, 'change-1')", (locator.as_str(), digest.as_str())).await.unwrap();
    std::fs::remove_file(dir.path().join("ticket_archives").join(locator)).unwrap();

    let (project, mut requests) = crate::project::recording_test_service();
    let project_reply = tokio::spawn(async move {
        let request = requests.recv().await.unwrap();
        let ProjectRequestPayload::ReadTicketFileEvidence {
            project_id,
            ticket_id,
            attempts,
            ..
        } = request.payload
        else {
            panic!("expected ticket file evidence request");
        };
        assert_eq!(project_id, "project-1");
        assert_eq!(ticket_id, "ticket-1");
        assert!(attempts.is_empty());
        let evidence: TicketFileEvidence = serde_json::from_value(serde_json::json!({
            "changes": [{"path": "src/accepted.rs", "state": "Completed", "stage_number": 1,
                "execution_id": "accepted", "current_attempt": false, "added": false}],
            "edges": [], "notes": []
        }))
        .unwrap();
        request
            .reply_to
            .send(Ok(ProjectResponse::TicketFileEvidenceRead { evidence }))
            .unwrap();
    });
    let mut actor = task_test_actor(dir.path());
    actor.project = ServiceReader::from_published_test_service(project);
    let (reply_to, reply) = oneshot::channel();
    let mut work = super::ExecutionWork::new();
    actor
        .handle_message(
            super::TicketRequest {
                payload: TicketRequestPayload::ReadTicketFiles {
                    ticket_id: TicketId("ticket-1".into()),
                },
                reply_to,
            },
            &mut work,
            false,
        )
        .await;
    let super::TicketResponse::TicketFilesRead { files } = reply.await.unwrap().unwrap() else {
        panic!("expected ticket files response");
    };
    project_reply.await.unwrap();
    assert_eq!(files.files.len(), 1);
    assert_eq!(files.files[0].path, "src/accepted.rs");
    assert!(files.files[0].completed);
    assert!(
        files
            .notes
            .iter()
            .any(|note| note.kind == TicketFileNoteKind::DeclarationsUnavailable)
    );
}

#[tokio::test]
async fn collaborator_share_requires_finalized_verified_archive_and_passes_only_reduced_value() {
    use crate::project::{ProjectRequestPayload, ProjectResponse};
    use crate::ticket::TicketError;
    use aves::runtime::ServiceReader;

    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let db = open_local_db(dir.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    connection.execute(SEED_ACTIVE_TICKET, ()).await.unwrap();
    let (service, mut requests) = crate::project::recording_test_service();
    let mut actor = task_test_actor(dir.path());
    actor.project = ServiceReader::from_published_test_service(service);
    let request = || TicketRequestPayload::ShareArchivedTicket {
        ticket_id: TicketId("ticket-1".into()),
    };
    assert!(matches!(
        actor.answer_message(request()).await,
        Err(TicketError::ArchiveArtifactUnavailable)
    ));
    connection
        .execute("INSERT INTO ticket_archives (ticket_id) VALUES ('ticket-1')", ())
        .await
        .unwrap();
    assert!(matches!(
        actor.answer_message(request()).await,
        Err(TicketError::ArchiveArtifactUnavailable)
    ));
    let (locator, digest) = super::super::archive_artifact::write_test_artifact(dir.path());
    connection.execute("INSERT INTO ticket_archive_index (ticket_id, artifact_locator, artifact_digest, change_id) VALUES ('ticket-1', ?1, ?2, 'archive-change')", (locator.as_str(), digest.as_str())).await.unwrap();
    connection.execute("UPDATE ticket_archive_index SET sessions_done = 1, ticket_data_done = 1, documents_done = 1, tasks_done = 1, reviews_done = 1, builds_done = 1, staging_done = 1 WHERE ticket_id = 'ticket-1'", ()).await.unwrap();
    connection
        .execute(
            "UPDATE ticket_archives SET sessions_stopped = 1, finalized = 1 WHERE ticket_id = 'ticket-1'",
            (),
        )
        .await
        .unwrap();
    let change_id = Uuid::new_v4();
    let receiver = tokio::spawn(async move {
        for _ in 0..2 {
            let request = requests.recv().await.unwrap();
            let ProjectRequestPayload::PublishCollaboratorChange { artifact } = request.payload else {
                panic!("unexpected project request")
            };
            assert_eq!(artifact.ticket_id, "ticket-1");
            assert_eq!(artifact.project_id, "project-1");
            assert_eq!(artifact.title, "Frozen");
            let value = serde_json::to_value(artifact).unwrap();
            assert!(value.get("fields").is_none());
            assert!(value.get("chats").is_none());
            request
                .reply_to
                .send(Ok(ProjectResponse::CollaboratorChangePublished {
                    change_id,
                    state: "pending-signing".into(),
                }))
                .unwrap();
        }
    });
    for _ in 0..2 {
        assert!(
            matches!(actor.answer_message(request()).await.unwrap(), super::TicketResponse::ArchivedTicketShared { change_id: id, .. } if id == change_id)
        );
    }
    receiver.await.unwrap();
    std::fs::remove_file(dir.path().join("ticket_archives").join(locator)).unwrap();
    assert!(matches!(
        actor.answer_message(request()).await,
        Err(TicketError::ArchiveSource(_))
    ));
}

#[test]
fn collaborator_share_is_not_a_public_request() {
    let request = TicketRequestPayload::ShareArchivedTicket {
        ticket_id: TicketId("ticket-1".into()),
    };
    assert!(serde_json::to_string(&request).is_err());
}

#[test]
fn workbook_read_error_preserves_documents_source() {
    use std::error::Error;

    use crate::documents::DocumentsError;

    let error = super::Actor::documents_read_error(DocumentsError::DocumentNotFound);
    let source = error
        .source()
        .and_then(|source| source.downcast_ref::<Box<DocumentsError>>());
    assert!(matches!(
        source,
        Some(boxed) if matches!(**boxed, DocumentsError::DocumentNotFound)
    ));
    assert_eq!(error.rpc_code(), "infrastructure");
}

#[test]
fn marked_workbook_selects_latest_document_deterministically() {
    use crate::documents::TicketBundle;
    let mut bundle: TicketBundle = serde_json::from_value(serde_json::json!({
        "workbookId": null, "pinState": "pinned", "estimatedTotal": 0,
        "slots": [{"slot": {"kind": "message", "enabled": true, "description": "", "repeats": true, "marked": true},
            "documents": [
                {"documentId": "00000000-0000-0000-0000-000000000003", "title": "old", "currentVersion": 4, "excerpt": "", "filerAgent": "a", "filerProvider": "p", "stageNumber": 1, "updatedAt": 9, "sizeEstimate": 0},
                {"documentId": "00000000-0000-0000-0000-000000000002", "title": "chosen", "currentVersion": 7, "excerpt": "", "filerAgent": "a", "filerProvider": "p", "stageNumber": 1, "updatedAt": 10, "sizeEstimate": 0},
                {"documentId": "00000000-0000-0000-0000-000000000001", "title": "tie", "currentVersion": 8, "excerpt": "", "filerAgent": "a", "filerProvider": "p", "stageNumber": 1, "updatedAt": 10, "sizeEstimate": 0}
            ]}], "other": []
    })).unwrap();
    let chosen = super::Actor::latest_workbook_document(&bundle).unwrap();
    assert_eq!(chosen.title, "chosen");
    assert_eq!(chosen.current_version, 7);
    bundle.slots[0].documents.reverse();
    assert_eq!(
        super::Actor::latest_workbook_document(&bundle)
            .unwrap()
            .title,
        "chosen"
    );
    bundle.slots[0].slot.marked = false;
    assert!(super::Actor::latest_workbook_document(&bundle).is_none());
    bundle.slots[0].slot.marked = true;
    bundle.slots[0].documents.clear();
    assert!(super::Actor::latest_workbook_document(&bundle).is_none());
}

#[test]
fn workbook_message_expands_context_and_preserves_nonblank_text() {
    use crate::project::{Project, ProjectMachineKind};
    use crate::ticket::{ProjectId, Ticket};
    let ticket = Ticket {
        creation_key: None,
        just_do_it: false,
        id: TicketId("t".into()),
        project_id: ProjectId("p".into()),
        title: "Title".into(),
        work_instruction: None,
        tags: vec![],
        state: TicketState::Active,
        current_stage: 1,
        entries: vec![],
        closed_at: None,
    };
    let project = Project {
        id: "p".into(),
        name: "Project".into(),
        local_binding: None,
        created_at: 0,
        machine_kind: ProjectMachineKind::UserRepository,
        build_log_dir: None,
        archived: false,
    };
    assert_eq!(
        super::Actor::render_workbook_message(" {{ticket.name}} / {{project.name}} / {{unknown}} ", &ticket, &project),
        Some(" Title / Project / {{unknown}} ".into())
    );
    assert_eq!(super::Actor::render_workbook_message(" \n\t", &ticket, &project), None);
    assert_eq!(
        super::Actor::render_workbook_message("{{ticket.tags}}", &ticket, &project),
        None
    );
}

async fn send_tag(actor: &super::Actor, ticket_id: &TicketId, tag: &str) {
    let (reply_to, reply) = tokio::sync::oneshot::channel();
    let mut operations = tokio::task::JoinSet::new();
    actor.start_tag_write(
        super::TicketRequest {
            payload: TicketRequestPayload::AddTicketTag {
                ticket_id: ticket_id.clone(),
                tag: tag.to_owned(),
            },
            reply_to,
        },
        &mut operations,
    );
    assert!(matches!(
        reply.await.unwrap(),
        Ok(super::TicketResponse::TicketTagAdded)
    ));
    operations.join_next().await.unwrap().unwrap();
}

#[tokio::test]
async fn adding_tag_broadcasts_one_ticket_change() {
    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let db = open_local_db(dir.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    connection.execute(SEED_ACTIVE_TICKET, ()).await.unwrap();
    let mut actor = task_test_actor(dir.path());
    let (sender, mut events) = tokio::sync::mpsc::channel(4);
    actor.broadcasts = sender;
    let id = TicketId("ticket-1".into());
    send_tag(&actor, &id, "Pub").await;
    assert!(matches!(events.try_recv(), Ok(super::TicketBroadcast::TicketChanged { ticket_id }) if ticket_id == id));
    assert!(
        matches!(events.try_recv(), Ok(super::TicketBroadcast::TicketTagsChanged { ticket_id, tag, added: true }) if ticket_id == id && tag == "Pub")
    );
    assert!(matches!(
        events.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ));
}

#[tokio::test]
async fn removing_tag_persists_and_broadcasts_only_on_change() {
    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let db = open_local_db(dir.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    connection.execute(SEED_ACTIVE_TICKET, ()).await.unwrap();
    let mut actor = task_test_actor(dir.path());
    let (sender, mut events) = tokio::sync::mpsc::channel(4);
    actor.broadcasts = sender;
    let id = TicketId("ticket-1".into());
    send_tag(&actor, &id, "Pub").await;
    send_tag(&actor, &id, "pub").await;
    events.try_recv().unwrap();
    events.try_recv().unwrap();
    events.try_recv().unwrap();
    events.try_recv().unwrap();
    for (tag, changed) in [(" Pub ", true), ("Pub", false)] {
        let (reply_to, reply) = tokio::sync::oneshot::channel();
        let mut operations = tokio::task::JoinSet::new();
        actor.start_tag_write(
            super::TicketRequest {
                payload: TicketRequestPayload::RemoveTicketTag {
                    ticket_id: id.clone(),
                    tag: tag.into(),
                },
                reply_to,
            },
            &mut operations,
        );
        assert!(matches!(
            reply.await.unwrap(),
            Ok(super::TicketResponse::TicketTagRemoved)
        ));
        operations.join_next().await.unwrap().unwrap();
        if changed {
            assert!(
                matches!(events.try_recv(), Ok(super::TicketBroadcast::TicketChanged { ticket_id }) if ticket_id == id)
            );
            assert!(
                matches!(events.try_recv(), Ok(super::TicketBroadcast::TicketTagsChanged { ticket_id, tag, added: false }) if ticket_id == id && tag == "Pub")
            );
        } else {
            assert!(matches!(
                events.try_recv(),
                Err(tokio::sync::mpsc::error::TryRecvError::Empty)
            ));
        }
    }
    let mut rows = connection
        .query("SELECT tags_json FROM tickets WHERE id = ?1", (id.0.as_str(),))
        .await
        .unwrap();
    assert_eq!(
        rows.next()
            .await
            .unwrap()
            .unwrap()
            .get::<String>(0)
            .unwrap(),
        r#"["pub"]"#
    );
}

#[tokio::test]
async fn removing_tag_rejects_invalid_missing_and_archived_tickets() {
    use crate::ticket::{tags, types::TicketError};

    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let db = open_local_db(dir.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    connection.execute(SEED_ACTIVE_TICKET, ()).await.unwrap();
    let id = TicketId("ticket-1".into());
    for invalid in [" ", "a\nb", &"x".repeat(65)] {
        assert!(matches!(
            tags::remove(dir.path(), &id, invalid).await,
            Err(TicketError::InvalidTag)
        ));
    }
    assert!(matches!(
        tags::remove(dir.path(), &TicketId("missing".into()), "tag").await,
        Err(TicketError::NotFound)
    ));
    connection
        .execute("INSERT INTO ticket_archives (ticket_id) VALUES ('ticket-1')", ())
        .await
        .unwrap();
    assert!(matches!(
        tags::remove(dir.path(), &id, "tag").await,
        Err(TicketError::NotFound)
    ));
}

#[test]
fn remove_tag_request_round_trips() {
    let payload = TicketRequestPayload::RemoveTicketTag {
        ticket_id: TicketId("ticket-1".into()),
        tag: "Pub".into(),
    };
    let json = serde_json::to_string(&payload).unwrap();
    let decoded: TicketRequestPayload = serde_json::from_str(&json).unwrap();
    assert!(
        matches!(decoded, TicketRequestPayload::RemoveTicketTag { ticket_id, tag } if ticket_id.0 == "ticket-1" && tag == "Pub")
    );
}

#[tokio::test]
async fn duplicate_tag_does_not_write_or_broadcast() {
    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let db = open_local_db(dir.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    connection.execute(SEED_ACTIVE_TICKET, ()).await.unwrap();
    let mut actor = task_test_actor(dir.path());
    let (sender, mut events) = tokio::sync::mpsc::channel(4);
    actor.broadcasts = sender;
    let id = TicketId("ticket-1".into());
    send_tag(&actor, &id, "Pub").await;
    events.try_recv().unwrap();
    events.try_recv().unwrap();
    connection
        .execute("CREATE TABLE tag_write_audit (n INTEGER NOT NULL)", ())
        .await
        .unwrap();
    connection.execute("CREATE TRIGGER tag_write_audit_trigger AFTER UPDATE ON tickets BEGIN INSERT INTO tag_write_audit VALUES (1); END", ()).await.unwrap();
    send_tag(&actor, &id, " Pub ").await;
    assert!(matches!(
        events.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ));
    let mut rows = connection
        .query("SELECT COUNT(*) FROM tag_write_audit", ())
        .await
        .unwrap();
    assert_eq!(rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(), 0);
}

#[tokio::test]
async fn failed_tag_write_does_not_broadcast() {
    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let mut actor = task_test_actor(dir.path());
    let (sender, mut events) = tokio::sync::mpsc::channel(4);
    actor.broadcasts = sender;
    let (reply_to, reply) = tokio::sync::oneshot::channel();
    let mut operations = tokio::task::JoinSet::new();
    actor.start_tag_write(
        super::TicketRequest {
            payload: TicketRequestPayload::AddTicketTag {
                ticket_id: TicketId("missing".into()),
                tag: "Pub".into(),
            },
            reply_to,
        },
        &mut operations,
    );
    assert!(reply.await.unwrap().is_err());
    operations.join_next().await.unwrap().unwrap();
    assert!(matches!(
        events.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ));
}

#[test]
fn ticket_tag_broadcast_round_trips_with_root_wire_shape() {
    use crate::utils::events::YachBroadcast;

    let event = YachBroadcast::Ticket(super::TicketBroadcast::TicketTagsChanged {
        ticket_id: TicketId("ticket-1".into()),
        tag: "Pub".into(),
        added: true,
    });
    let value = serde_json::to_value(&event).unwrap();
    assert_eq!(
        value,
        serde_json::json!({"Ticket": {"TicketTagsChanged": {
            "ticket_id": "ticket-1", "tag": "Pub", "added": true
        }}})
    );
    let decoded: YachBroadcast = serde_json::from_value(value).unwrap();
    assert!(
        matches!(decoded, YachBroadcast::Ticket(super::TicketBroadcast::TicketTagsChanged { ticket_id, tag, added: true }) if ticket_id.0 == "ticket-1" && tag == "Pub")
    );
}

#[test]
fn ticket_tags_round_trip_and_default_for_older_payloads() {
    use crate::ticket::Ticket;

    let old = serde_json::json!({
        "id": "ticket-1", "projectId": "project-1", "title": "Ticket",
        "state": "active", "currentStage": 1, "entries": []
    });
    let ticket: Ticket = serde_json::from_value(old).unwrap();
    assert!(ticket.tags.is_empty());
    let mut tagged = ticket;
    tagged.tags.push("Pub".into());
    let value = serde_json::to_value(&tagged).unwrap();
    assert_eq!(value["tags"], serde_json::json!(["Pub"]));
    let decoded: Ticket = serde_json::from_value(value).unwrap();
    assert_eq!(decoded.tags, ["Pub"]);
}

#[tokio::test]
async fn tags_are_persisted_validated_and_idempotent() {
    use crate::ticket::tags;
    use crate::ticket::types::TicketError;

    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let db = open_local_db(dir.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    connection.execute(SEED_ACTIVE_TICKET, ()).await.unwrap();
    let id = TicketId("ticket-1".into());
    assert!(tags::add(dir.path(), &id, " Pub ").await.unwrap());
    assert!(!tags::add(dir.path(), &id, "Pub").await.unwrap());
    assert!(tags::add(dir.path(), &id, "pub").await.unwrap());
    let mut rows = connection
        .query("SELECT tags_json FROM tickets WHERE id = ?1", (id.0.as_str(),))
        .await
        .unwrap();
    let row = rows.next().await.unwrap().unwrap();
    assert_eq!(row.get::<String>(0).unwrap(), r#"["Pub","pub"]"#);
    drop(rows);
    for invalid in [" ", "a\nb", &"x".repeat(65)] {
        assert!(matches!(
            tags::add(dir.path(), &id, invalid).await,
            Err(TicketError::InvalidTag)
        ));
    }
    for number in 0..30 {
        assert!(
            tags::add(dir.path(), &id, &number.to_string())
                .await
                .unwrap()
        );
    }
    assert!(matches!(
        tags::add(dir.path(), &id, "overflow").await,
        Err(TicketError::TooManyTags)
    ));
    assert!(!tags::add(dir.path(), &id, "pub").await.unwrap());
    assert!(matches!(
        tags::add(dir.path(), &TicketId("missing".into()), "tag").await,
        Err(TicketError::NotFound)
    ));
    connection
        .execute("INSERT INTO ticket_archives (ticket_id) VALUES ('ticket-1')", ())
        .await
        .unwrap();
    assert!(matches!(
        tags::add(dir.path(), &id, "tag").await,
        Err(TicketError::NotFound)
    ));
}

#[test]
fn legacy_upcoming_stage_decodes_without_origin_or_task_setup() {
    use crate::ticket::messages::UpcomingStageEntry;
    use crate::ticket::types::SequenceDefinition;

    let entry: UpcomingStageEntry = serde_json::from_str(
        r#"{"stage":{"stage":{"child":{"referenced":{"flow_id":"00000000-0000-0000-0000-000000000000"}},"gate":"userOpen","permissionSetIds":[]}}}"#,
    )
    .unwrap();
    assert!(entry.origin.is_none());
    let SequenceDefinition::Stage { stage } = entry.definition else {
        panic!("expected a stage");
    };
    assert!(matches!(stage.task, StageTaskSetup::Unconfigured));
}

#[tokio::test]
async fn session_stage_resolution_uses_the_session_stage() {
    use crate::ticket::session::{SessionStageResolution, SessionStore};

    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let db = open_local_db(dir.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    connection.execute(SEED_ACTIVE_TICKET, ()).await.unwrap();
    let definition = task_stage("plan");
    let json = serde_json::to_string(&definition).unwrap();
    connection.execute("INSERT INTO ticket_stages (ticket_id, stage_number, definition, status) VALUES ('ticket-1', 1, ?1, '\"running\"')", (json,)).await.unwrap();
    let id = DiscussSessionId::new();
    connection.execute("INSERT INTO ticket_interactive_sessions (ticket_id, stage_number, session_id, execution_id, execution_root) VALUES ('ticket-1', 1, ?1, 'execution', '')", (id.to_string(),)).await.unwrap();
    let store = SessionStore {
        config_dir: dir.path().to_path_buf(),
    };
    assert!(
        matches!(store.resolve_stage(id).await.unwrap(), SessionStageResolution::Resolved { ticket_id, stage_number: 1 } if ticket_id.0 == "ticket-1")
    );
    assert!(matches!(
        store.resolve_stage(DiscussSessionId::new()).await.unwrap(),
        SessionStageResolution::Absent {
            class: crate::documents::UnresolvedSessionClass::Unrecorded
        }
    ));

    let delegated = DiscussSessionId::new();
    connection
        .execute(
            "UPDATE ticket_stages SET delegation_id = 'delegation' WHERE ticket_id = 'ticket-1' AND stage_number = 1",
            (),
        )
        .await
        .unwrap();
    connection.execute("INSERT INTO delegated_sessions (delegation_id, flow_id, execution_id, discuss_session_id, execution_root) VALUES ('delegation', 'flow', 'execution', ?1, '')", (delegated.to_string(),)).await.unwrap();
    assert!(
        matches!(store.resolve_stage(delegated).await.unwrap(), SessionStageResolution::Resolved { ticket_id, stage_number: 1 } if ticket_id.0 == "ticket-1")
    );

    let sonya = DiscussSessionId::new();
    connection.execute("INSERT INTO sonya_scope_sessions (scope_kind, ticket_id, provider, session_id, created_at, updated_at) VALUES ('ticket', 'ticket-1', 'provider', ?1, 0, 0)", (sonya.to_string(),)).await.unwrap();
    assert!(matches!(
        store.resolve_stage(sonya).await.unwrap(),
        SessionStageResolution::Absent {
            class: crate::documents::UnresolvedSessionClass::TicketSonyaOutsideConversation
        }
    ));

    connection
        .execute(
            "INSERT INTO projects (id, name, created_at) VALUES ('project-1', 'project', 0)",
            (),
        )
        .await
        .unwrap();
    let project_sonya = DiscussSessionId::new();
    connection.execute("INSERT INTO sonya_scope_sessions (scope_kind, project_id, provider, session_id, created_at, updated_at) VALUES ('project', 'project-1', 'provider', ?1, 0, 0)", (project_sonya.to_string(),)).await.unwrap();
    assert!(matches!(
        store.resolve_stage(project_sonya).await.unwrap(),
        SessionStageResolution::Absent {
            class: crate::documents::UnresolvedSessionClass::ProjectOrApplicationSonya
        }
    ));
    let application_sonya = DiscussSessionId::new();
    connection.execute("INSERT INTO sonya_scope_sessions (scope_kind, provider, session_id, created_at, updated_at) VALUES ('application', 'provider', ?1, 0, 0)", (application_sonya.to_string(),)).await.unwrap();
    assert!(matches!(
        store.resolve_stage(application_sonya).await.unwrap(),
        SessionStageResolution::Absent {
            class: crate::documents::UnresolvedSessionClass::ProjectOrApplicationSonya
        }
    ));
    let researcher = DiscussSessionId::new();
    connection.execute("INSERT INTO project_sonya_sessions (project_id, provider, purpose, session_id) VALUES ('project-1', 'provider', 'researcher-context', ?1)", (researcher.to_string(),)).await.unwrap();
    assert!(matches!(
        store.resolve_stage(researcher).await.unwrap(),
        SessionStageResolution::Absent {
            class: crate::documents::UnresolvedSessionClass::WorkshopResearcher
        }
    ));
    let reviewer = DiscussSessionId::new();
    connection.execute("INSERT INTO gate_votes (vote_id, ticket_id, stage_number, execution_id, identity_kind, agent_provider, agent_name, decision, discuss_session_id, recorded_at) VALUES ('vote', 'ticket-1', 1, 'execution', 'agent', 'provider', 'reviewer', 'yes', ?1, 0)", (reviewer.to_string(),)).await.unwrap();
    assert!(matches!(
        store.resolve_stage(reviewer).await.unwrap(),
        SessionStageResolution::Absent {
            class: crate::documents::UnresolvedSessionClass::ReviewerFlowAgent
        }
    ));
}

struct MyWorkIdentity {
    session: Option<DiscussSessionId>,
}

#[async_trait::async_trait]
impl corv::DiscussIdentityService for MyWorkIdentity {
    async fn resolve_session_identity(
        &self,
        input: corv::ResolveSessionIdentityInput,
    ) -> Result<corv::SessionIdentityResolvedOutput, DiscussError> {
        let session = self.session.ok_or(DiscussError::SessionIdentityUnknown)?;
        if !input.allow_provider_label {
            return Err(DiscussError::SessionIdentityUnassigned);
        }
        Ok(corv::SessionIdentityResolvedOutput {
            active_agent: None,
            discuss_session_id: session,
            agent_provider: "provider".into(),
            agent_name: "provider".into(),
            node_execution_id: None,
        })
    }
}

fn my_work_projection() -> aves::auth::AuthProjection {
    aves::auth::AuthProjection::new(
        aves::auth::MachineIssuerId::from(iroh::SecretKey::from_bytes(&[1; 32]).public()),
        "verified-subject".into(),
        Vec::new(),
    )
}

#[tokio::test]
async fn my_work_resolves_the_verified_session_never_caller_ids() {
    use crate::documents::UnresolvedSessionClass;
    use crate::ticket::my_work::{MyWorkCaller, attribute};
    use crate::ticket::types::TicketError;
    use aves::runtime::ServiceReader;
    use std::sync::Arc;

    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let db = open_local_db(dir.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    connection.execute(SEED_ACTIVE_TICKET, ()).await.unwrap();
    let json = serde_json::to_string(&task_stage("plan")).unwrap();
    connection.execute("INSERT INTO ticket_stages (ticket_id, stage_number, definition, status) VALUES ('ticket-1', 1, ?1, '\"running\"')", (json,)).await.unwrap();
    let session = DiscussSessionId::new();
    connection.execute("INSERT INTO ticket_interactive_sessions (ticket_id, stage_number, session_id, execution_id, execution_root) VALUES ('ticket-1', 1, ?1, 'execution', '')", (session.to_string(),)).await.unwrap();

    let identity = |session| {
        ServiceReader::from_published_test_service(
            Arc::new(MyWorkIdentity { session }) as Arc<dyn corv::DiscussIdentityService>
        )
    };
    let caller = attribute(my_work_projection(), &identity(Some(session)), dir.path().to_path_buf())
        .await
        .unwrap();
    assert!(
        matches!(caller, MyWorkCaller::Phase { ticket_id, stage_number: 1, session_id } if ticket_id.0 == "ticket-1" && session_id == session)
    );
    let caller = attribute(
        my_work_projection(),
        &identity(Some(DiscussSessionId::new())),
        dir.path().to_path_buf(),
    )
    .await
    .unwrap();
    assert!(matches!(
        caller,
        MyWorkCaller::Unassigned(UnresolvedSessionClass::Unrecorded)
    ));
    assert!(matches!(
        attribute(my_work_projection(), &identity(None), dir.path().to_path_buf()).await,
        Err(TicketError::CallerUnverified)
    ));
}

#[tokio::test]
async fn my_work_reports_why_a_session_has_no_phase() {
    use crate::documents::UnresolvedSessionClass;
    use crate::ticket::messages::{TicketRequest, TicketResponse};
    use crate::ticket::my_work::MyWorkCaller;
    use crate::ticket::types::MyWork;
    use tokio::sync::oneshot;
    use tokio::task::JoinSet;

    let dir = tempdir().unwrap();
    let actor = task_test_actor(dir.path());
    let (reply_to, reply) = oneshot::channel();
    let mut operations = JoinSet::new();
    actor.start_my_work(
        TicketRequest {
            payload: TicketRequestPayload::AttributedMyWork {
                caller: MyWorkCaller::Unassigned(UnresolvedSessionClass::WorkshopResearcher),
            },
            reply_to,
        },
        &mut operations,
    );
    operations.join_next().await.unwrap().unwrap();
    assert!(matches!(
        reply.await.unwrap().unwrap(),
        TicketResponse::MyWorkFound {
            work: MyWork::Unassigned {
                class: UnresolvedSessionClass::WorkshopResearcher
            }
        }
    ));
}

#[tokio::test]
async fn await_build_result_never_reveals_another_phase_run() {
    use crate::ticket::build_store;
    use crate::ticket::messages::TicketRequest;
    use crate::ticket::types::{BuildRun, BuildRunState, TicketError};
    use tokio::sync::oneshot;
    use tokio::task::JoinSet;

    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let db = open_local_db(dir.path()).await.unwrap();
    connect_database(&db)
        .await
        .unwrap()
        .execute(SEED_ACTIVE_TICKET, ())
        .await
        .unwrap();
    let run = BuildRun {
        run_id: Uuid::new_v4(),
        ticket_id: Some(TicketId("ticket-1".into())),
        stage_number: Some(1),
        machine_id: "machine".into(),
        workspace_identity: "/workspace".into(),
        build_work_item_id: Uuid::new_v4(),
        build_name: "check".into(),
        state: BuildRunState::Running,
        exit_code: None,
        failure_category: None,
        started_at: 0,
        finished_at: None,
        source_machine_id: None,
        dispatch_role: None,
        remote_phase: None,
        log_destination: None,
        output_complete: None,
        omissions: Vec::new(),
    };
    assert!(build_store::claim(dir.path(), &run, None).await.unwrap());
    let actor = task_test_actor(dir.path());
    for (ticket, stage) in [("ticket-2", 1), ("ticket-1", 2)] {
        let (reply_to, reply) = oneshot::channel();
        let mut operations = JoinSet::new();
        actor.await_build_result(
            TicketRequest {
                payload: TicketRequestPayload::AttributedAwaitBuildResult {
                    run_id: run.run_id,
                    ticket_id: Some(TicketId(ticket.into())),
                    stage_number: Some(stage),
                    claiming_session: None,
                },
                reply_to,
            },
            &mut operations,
        );
        operations.join_next().await.unwrap().unwrap();
        assert!(matches!(reply.await.unwrap(), Err(TicketError::NotFound)));
    }
}

#[tokio::test]
async fn running_builds_retain_requester_until_finish() {
    use super::super::build_store;
    use super::super::types::{BuildRun, BuildRunState};

    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let run = BuildRun {
        run_id: Uuid::new_v4(),
        ticket_id: None,
        stage_number: None,
        machine_id: "machine".into(),
        workspace_identity: "/workspace".into(),
        build_work_item_id: Uuid::new_v4(),
        build_name: "check".into(),
        state: BuildRunState::Running,
        exit_code: None,
        failure_category: None,
        started_at: 0,
        finished_at: None,
        source_machine_id: None,
        dispatch_role: None,
        remote_phase: None,
        log_destination: None,
        output_complete: None,
        omissions: Vec::new(),
    };
    let session = DiscussSessionId::new();
    assert!(
        build_store::claim(dir.path(), &run, Some(session))
            .await
            .unwrap()
    );
    assert_eq!(build_store::running(dir.path()).await.unwrap(), vec![Some(session)]);
    build_store::finish(dir.path(), run.run_id, BuildRunState::Succeeded, None, Some(0), 1)
        .await
        .unwrap();
    assert!(build_store::running(dir.path()).await.unwrap().is_empty());
}

fn task_test_actor(directory: &Path) -> super::Actor {
    use aves::bus::BusRpcContext;
    use aves::runtime::ServiceReader;
    use std::sync::Arc;
    use tokio::sync::mpsc;

    let (_requests, receiver) = mpsc::channel(1);
    let (broadcasts, _events) = mpsc::channel(8);
    let readers = crate::ticket::handle::ServiceReaders {
        documents: None,
        tasks: None,
        gate: ServiceReader::from_published_test_service(crate::gate::unavailable_test_service()),
        discuss: ServiceReader::from_published_test_service(Arc::new(UnusedDiscuss)),
        project: ServiceReader::from_published_test_service(crate::project::unavailable_test_service()),
    };
    super::Actor::new(
        ProfileRoots::new(directory.to_path_buf(), directory.join("cache")),
        BusRpcContext::unavailable(),
        receiver,
        broadcasts,
        readers,
        crate::ticket::unavailable_test_service(),
        mpsc::channel(1),
    )
}

fn remote_test_run() -> crate::ticket::types::BuildRun {
    use crate::ticket::build_targeting::{BuildDispatchRole, RemoteBuildPhase};
    use crate::ticket::types::{BuildRun, BuildRunState};
    BuildRun {
        run_id: Uuid::new_v4(),
        ticket_id: None,
        stage_number: None,
        machine_id: "target".into(),
        workspace_identity: "/workspace".into(),
        build_work_item_id: Uuid::new_v4(),
        build_name: "check".into(),
        state: BuildRunState::Running,
        exit_code: None,
        failure_category: None,
        started_at: 0,
        finished_at: None,
        source_machine_id: Some("source".into()),
        dispatch_role: Some(BuildDispatchRole::Owner),
        remote_phase: Some(RemoteBuildPhase::Staging),
        log_destination: None,
        output_complete: None,
        omissions: Vec::new(),
    }
}

#[test]
fn build_target_policy_orders_defaults_and_refuses_unauthorized_choices() {
    use crate::ticket::build_targeting::{
        BuildChoice, BuildTarget, authorize_build_target, gate_workspace, resolve_build_target,
    };
    use crate::ticket::types::TicketError;
    let machine = |id: &str| BuildTarget::Machine { machine_id: id.into() };
    let explicit = BuildChoice::Machine {
        machine_id: "explicit".into(),
    };
    assert_eq!(
        resolve_build_target(
            explicit.clone(),
            Some(machine("project")),
            Some(machine("global")),
            "source"
        )
        .unwrap(),
        machine("explicit")
    );
    assert_eq!(
        resolve_build_target(
            BuildChoice::Default,
            Some(machine("project")),
            Some(machine("global")),
            "source"
        )
        .unwrap(),
        machine("project")
    );
    assert_eq!(
        resolve_build_target(BuildChoice::Default, None, Some(machine("global")), "source").unwrap(),
        machine("global")
    );
    assert_eq!(
        resolve_build_target(BuildChoice::Default, None, None, "source").unwrap(),
        BuildTarget::Local
    );
    assert_eq!(
        resolve_build_target(
            BuildChoice::Default,
            Some(BuildTarget::Local),
            Some(machine("global")),
            "source"
        )
        .unwrap(),
        BuildTarget::Local
    );
    assert_eq!(
        resolve_build_target(BuildChoice::Legacy, Some(machine("source")), None, "source").unwrap(),
        BuildTarget::Local
    );
    assert!(matches!(
        resolve_build_target(BuildChoice::Legacy, None, Some(machine("global")), "source"),
        Err(TicketError::BuildClientUnsupported)
    ));
    assert!(matches!(
        gate_workspace(true, &explicit),
        Err(TicketError::BuildRemoteUserWorkspace)
    ));
    assert_eq!(gate_workspace(true, &BuildChoice::Default).unwrap(), BuildChoice::Local);
    assert!(matches!(
        authorize_build_target(&machine("other"), false, &["allowed".into()], &[]),
        Err(TicketError::BuildTargetNotAuthorized)
    ));
    assert!(matches!(
        authorize_build_target(&machine("allowed"), true, &["allowed".into()], &[]),
        Err(TicketError::BuildTargetNotAuthorized)
    ));
    assert!(authorize_build_target(&machine("allowed"), false, &["allowed".into()], &[]).is_ok());
}

#[tokio::test]
async fn restart_reconciles_local_but_retains_remote_claims() {
    use crate::ticket::{
        build_store,
        types::{BuildFailure, BuildRunState},
    };
    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let _actor = task_test_actor(dir.path());
    let remote = remote_test_run();
    let mut local = remote_test_run();
    local.source_machine_id = None;
    local.dispatch_role = None;
    local.remote_phase = None;
    assert!(build_store::claim(dir.path(), &local, None).await.unwrap());
    assert!(
        build_store::claim_remote(dir.path(), &remote, None, &Default::default())
            .await
            .unwrap()
    );
    assert_eq!(
        build_store::reconcile_orphans(dir.path(), 42)
            .await
            .unwrap(),
        1
    );
    let local = build_store::get(dir.path(), local.run_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(local.state, BuildRunState::Failed);
    assert_eq!(local.failure_category, Some(BuildFailure::InterruptedAtRestart));
    assert_eq!(
        build_store::get(dir.path(), remote.run_id)
            .await
            .unwrap()
            .unwrap()
            .state,
        BuildRunState::Running
    );
}

#[tokio::test]
async fn remote_unknown_holds_claim_until_real_terminal_result() {
    use crate::ticket::{
        build_store,
        build_targeting::RemoteBuildFinish,
        types::{BuildFailure, BuildRunState},
    };
    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let _actor = task_test_actor(dir.path());
    let run = remote_test_run();
    assert!(
        build_store::claim_remote(dir.path(), &run, None, &Default::default())
            .await
            .unwrap()
    );
    let unknown = build_store::mark_unknown(dir.path(), run.run_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(unknown.failure_category, Some(BuildFailure::OutcomeUnknown));
    let mut next = run.clone();
    next.run_id = Uuid::new_v4();
    assert!(
        !build_store::claim_remote(dir.path(), &next, None, &Default::default())
            .await
            .unwrap()
    );
    let finish = RemoteBuildFinish {
        state: BuildRunState::Succeeded,
        exit_code: Some(0),
        failure: None,
        output_complete: true,
        log_destination: None,
    };
    let resolved = build_store::finish_remote(dir.path(), run.run_id, &finish)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(resolved.state, BuildRunState::Succeeded);
    assert_eq!(resolved.failure_category, None);
    assert_eq!(resolved.output_complete, Some(true));
    assert!(
        build_store::finish_remote(dir.path(), run.run_id, &finish)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        build_store::claim_remote(dir.path(), &next, None, &Default::default())
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn remote_claim_is_idempotent_and_output_replay_does_not_fill_gaps() {
    use crate::ticket::build_targeting::{BuildOutputChannel, BuildOutputFrame};
    use crate::ticket::messages::{TicketRequest, TicketResponse};
    use tokio::{sync::oneshot, task::JoinSet};
    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let actor = task_test_actor(dir.path());
    let run = remote_test_run();
    let answers = std::collections::BTreeMap::from([("question".into(), "answer".into())]);
    let mut operations = JoinSet::new();
    for existing in [false, true] {
        let mut candidate = run.clone();
        if existing {
            candidate.run_id = Uuid::new_v4();
        }
        let (reply_to, reply) = oneshot::channel();
        actor.claim_remote_build_run(
            TicketRequest {
                payload: TicketRequestPayload::ClaimRemoteBuildRun {
                    run: candidate,
                    answers: answers.clone(),
                    session: None,
                },
                reply_to,
            },
            &mut operations,
        );
        operations.join_next().await.unwrap().unwrap();
        let TicketResponse::RemoteBuildRunClaimed {
            run: claimed,
            existing: found,
        } = reply.await.unwrap().unwrap()
        else {
            panic!("expected claim")
        };
        assert_eq!(found, existing);
        assert_eq!(claimed.run_id, run.run_id);
    }
    assert_eq!(
        crate::ticket::build_store::read_answers(dir.path(), run.run_id)
            .await
            .unwrap(),
        Some(answers)
    );
    let db = open_local_db(dir.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    let mut rows = connection
        .query(
            "SELECT COUNT(*) FROM ticket_build_runs WHERE dispatch_role = 'owner'",
            (),
        )
        .await
        .unwrap();
    assert_eq!(rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(), 1);
    let frame = BuildOutputFrame {
        channel: BuildOutputChannel::Stdout,
        offset: 0,
        bytes: b"hello".to_vec(),
    };
    for (frames, expected) in [
        (vec![frame.clone()], 5),
        (vec![frame], 5),
        (
            vec![BuildOutputFrame {
                channel: BuildOutputChannel::Stdout,
                offset: 6,
                bytes: b"x".to_vec(),
            }],
            5,
        ),
    ] {
        let (reply_to, reply) = oneshot::channel();
        actor.append_remote_build_output(
            TicketRequest {
                payload: TicketRequestPayload::AppendRemoteBuildOutput {
                    run_id: run.run_id,
                    frames,
                },
                reply_to,
            },
            &mut operations,
        );
        operations.join_next().await.unwrap().unwrap();
        let TicketResponse::RemoteBuildOutputAppended { lengths } = reply.await.unwrap().unwrap() else {
            panic!("expected lengths")
        };
        assert_eq!((lengths.stdout, lengths.stderr), (expected, 0));
    }
    let path = dir
        .path()
        .join("remote-build-output")
        .join(run.run_id.to_string())
        .join([run.run_id.to_string(), ".stdout".into()].concat());
    assert_eq!(std::fs::read(path).unwrap(), b"hello");
}

#[tokio::test]
async fn fallback_rejects_non_transport_failures_and_running_origins() {
    use crate::ticket::{
        build_store,
        build_targeting::RemoteBuildFinish,
        messages::TicketRequest,
        types::{BuildFailure, BuildRunState, TicketError},
    };
    use tokio::{sync::oneshot, task::JoinSet};
    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let actor = task_test_actor(dir.path());
    for failure in [
        None,
        Some(BuildFailure::NonZeroExit),
        Some(BuildFailure::Cancelled),
        Some(BuildFailure::TargetNotAuthorized),
        Some(BuildFailure::OutcomeUnknown),
    ] {
        let run = remote_test_run();
        assert!(
            build_store::claim_remote(dir.path(), &run, None, &Default::default())
                .await
                .unwrap()
        );
        if let Some(failure) = failure {
            let finish = RemoteBuildFinish {
                state: BuildRunState::Failed,
                exit_code: None,
                failure: Some(failure),
                output_complete: false,
                log_destination: None,
            };
            assert!(
                build_store::finish_remote(dir.path(), run.run_id, &finish)
                    .await
                    .unwrap()
                    .is_some()
            );
        }
        let (reply_to, _reply) = oneshot::channel();
        let mut operations = JoinSet::new();
        actor.fallback_build_as_user(
            TicketRequest {
                payload: TicketRequestPayload::FallbackBuildAsUser { run_id: run.run_id },
                reply_to,
            },
            &mut operations,
        );
        let super::OperationCompletion::Build(_, result) = operations.join_next().await.unwrap().unwrap() else {
            panic!("expected build completion")
        };
        assert!(matches!(*result, Err(TicketError::BuildNoRunContext)));
    }
}

#[tokio::test]
async fn local_claim_can_start_after_known_terminal_but_not_unknown_remote() {
    use crate::ticket::{
        build_store,
        build_targeting::RemoteBuildFinish,
        types::{BuildFailure, BuildRunState},
    };
    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let _actor = task_test_actor(dir.path());
    let remote = remote_test_run();
    let mut local = remote.clone();
    local.run_id = Uuid::new_v4();
    local.machine_id = "source".into();
    local.source_machine_id = None;
    local.dispatch_role = None;
    local.remote_phase = None;
    assert!(build_store::claim(dir.path(), &local, None).await.unwrap());
    assert!(
        build_store::finish(dir.path(), local.run_id, BuildRunState::Succeeded, None, Some(0), 1)
            .await
            .unwrap()
    );
    assert!(
        build_store::claim_remote(dir.path(), &remote, None, &Default::default())
            .await
            .unwrap()
    );
    assert!(
        build_store::mark_unknown(dir.path(), remote.run_id)
            .await
            .unwrap()
            .is_some()
    );
    local.run_id = Uuid::new_v4();
    assert!(!build_store::claim(dir.path(), &local, None).await.unwrap());
    let finish = RemoteBuildFinish {
        state: BuildRunState::Failed,
        exit_code: None,
        failure: Some(BuildFailure::TransferFailed),
        output_complete: false,
        log_destination: None,
    };
    assert!(
        build_store::finish_remote(dir.path(), remote.run_id, &finish)
            .await
            .unwrap()
            .is_some()
    );
    assert!(build_store::claim(dir.path(), &local, None).await.unwrap());
}

#[tokio::test]
async fn actor_refuses_a_new_remote_claim_after_an_unknown_outcome() {
    use crate::ticket::{build_store, messages::TicketRequest, types::TicketError};
    use tokio::{sync::oneshot, task::JoinSet};
    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let actor = task_test_actor(dir.path());
    let run = remote_test_run();
    assert!(
        build_store::claim_remote(dir.path(), &run, None, &Default::default())
            .await
            .unwrap()
    );
    assert!(
        build_store::mark_unknown(dir.path(), run.run_id)
            .await
            .unwrap()
            .is_some()
    );
    let mut next = run.clone();
    next.run_id = Uuid::new_v4();
    let (reply_to, reply) = oneshot::channel();
    let mut operations = JoinSet::new();
    actor.claim_remote_build_run(
        TicketRequest {
            payload: TicketRequestPayload::ClaimRemoteBuildRun {
                run: next,
                answers: Default::default(),
                session: None,
            },
            reply_to,
        },
        &mut operations,
    );
    operations.join_next().await.unwrap().unwrap();
    assert!(matches!(reply.await.unwrap(), Err(TicketError::BuildRunUnresolved)));
}

#[test]
fn user_folder_target_policy_suppresses_defaults_for_user_and_agent() {
    use crate::ticket::build_targeting::{
        BuildChoice, BuildTarget, authorize_build_target, gate_workspace, resolve_build_target,
    };
    use crate::ticket::types::TicketError;
    for agent in [false, true] {
        let choice = gate_workspace(true, &BuildChoice::Default).unwrap();
        let target = resolve_build_target(
            choice,
            Some(BuildTarget::Machine {
                machine_id: "remote".into(),
            }),
            None,
            "source",
        )
        .unwrap();
        assert_eq!(target, BuildTarget::Local);
        assert!(authorize_build_target(&target, agent, &[], &[]).is_ok());
        assert!(matches!(
            gate_workspace(
                true,
                &BuildChoice::Machine {
                    machine_id: "remote".into()
                }
            ),
            Err(TicketError::BuildRemoteUserWorkspace)
        ));
    }
}

#[tokio::test]
async fn build_default_is_unique_and_readable_without_a_project_link() {
    use crate::ticket::{
        build_targeting::BuildTarget,
        messages::{TicketRequest, TicketResponse},
    };
    use tokio::{sync::oneshot, task::JoinSet};
    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let db = open_local_db(dir.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    let build = Uuid::new_v4();
    let set = include_str!("../queries/build_default_set.sql");
    connection
        .execute(
            set,
            turso::params![build.to_string(), None::<String>, "machine", Some("remote")],
        )
        .await
        .unwrap();
    connection
        .execute(
            set,
            turso::params![build.to_string(), None::<String>, "local", None::<String>],
        )
        .await
        .unwrap();
    let mut rows = connection
        .query(
            "SELECT count(*) FROM ticket_build_defaults WHERE build_work_item_id = ?1 AND project_id IS NULL",
            (build.to_string(),),
        )
        .await
        .unwrap();
    assert_eq!(rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(), 1);
    drop(rows);
    let actor = task_test_actor(dir.path());
    let (reply_to, reply) = oneshot::channel();
    let mut operations = JoinSet::new();
    actor.read_build_default(
        TicketRequest {
            payload: TicketRequestPayload::ReadBuildDefault { build_id: build },
            reply_to,
        },
        &mut operations,
    );
    operations.join_next().await.unwrap().unwrap();
    assert!(matches!(
        reply.await.unwrap().unwrap(),
        TicketResponse::BuildDefaultRead {
            target: Some(BuildTarget::Local)
        }
    ));
}

#[tokio::test]
async fn unknown_source_claim_is_visible_to_local_admission() {
    use crate::ticket::{
        build_store,
        types::{BuildFailure, BuildRunState},
    };
    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let _actor = task_test_actor(dir.path());
    let run = remote_test_run();
    assert!(
        build_store::claim_remote(dir.path(), &run, None, &Default::default())
            .await
            .unwrap()
    );
    build_store::mark_unknown(dir.path(), run.run_id)
        .await
        .unwrap()
        .unwrap();
    let held = build_store::active_by_source(dir.path(), "source", &run.workspace_identity, run.build_work_item_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(held.run_id, run.run_id);
    assert_eq!(held.state, BuildRunState::Failed);
    assert_eq!(held.failure_category, Some(BuildFailure::OutcomeUnknown));
}

#[tokio::test]
async fn admission_confirmation_distinguishes_refusal_and_unavailable_facts() {
    use crate::project::{AdmissionRecord, BuildRequester};
    use crate::ticket::{
        build_store,
        build_targeting::AdmissionVerdict,
        messages::{TicketRequest, TicketResponse},
    };
    use tokio::{sync::oneshot, task::JoinSet};
    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let db = open_local_db(dir.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    connection.execute(SEED_ACTIVE_TICKET, ()).await.unwrap();
    let definition = serde_json::to_string(&task_stage("build")).unwrap();
    connection.execute("INSERT INTO ticket_stages (ticket_id, stage_number, definition, status) VALUES ('ticket-1', 1, ?1, '\"running\"')", (definition,)).await.unwrap();
    let actor = task_test_actor(dir.path());
    let mut run = remote_test_run();
    run.ticket_id = Some(TicketId("ticket-1".into()));
    run.stage_number = Some(1);
    assert!(
        build_store::claim_remote(dir.path(), &run, None, &Default::default())
            .await
            .unwrap()
    );
    let mut record = AdmissionRecord {
        run_id: run.run_id,
        ticket_id: run.ticket_id.clone(),
        stage_number: run.stage_number,
        build_id: run.build_work_item_id,
        build_name: run.build_name.clone(),
        steps: vec![],
        answers: Default::default(),
        requester: BuildRequester::User,
        authority: "source".into(),
        source_machine: "source".into(),
        workspace_identity: run.workspace_identity.clone(),
        target_machine: run.machine_id.clone(),
        delegation: None,
    };
    let mut operations = JoinSet::new();
    for expected in [AdmissionVerdict::Unavailable, AdmissionVerdict::Refused] {
        if expected == AdmissionVerdict::Refused {
            record.workspace_identity = "/changed".into();
        }
        let (reply_to, reply) = oneshot::channel();
        actor.confirm_build_admission(
            TicketRequest {
                payload: TicketRequestPayload::ConfirmBuildAdmission { record: record.clone() },
                reply_to,
            },
            &mut operations,
        );
        operations.join_next().await.unwrap().unwrap();
        let TicketResponse::BuildAdmissionConfirmed { verdict } = reply.await.unwrap().unwrap() else {
            panic!("expected verdict")
        };
        assert_eq!(verdict, expected);
    }
}

#[tokio::test]
async fn remote_cancel_does_not_block_another_ticket_operation_and_failure_is_unconfirmed() {
    use crate::project::{ProjectError, ProjectRequestPayload};
    use crate::ticket::{
        build_store,
        messages::{TicketRequest, TicketResponse},
        types::TicketError,
    };
    use aves::{bus::BusRpcContext, runtime::ServiceReader};
    use std::sync::Arc;
    use tokio::{
        sync::{mpsc, oneshot},
        task::JoinSet,
    };
    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let (project, mut project_requests) = crate::project::recording_test_service();
    let readers = crate::ticket::handle::ServiceReaders {
        documents: None,
        tasks: None,
        gate: ServiceReader::from_published_test_service(crate::gate::unavailable_test_service()),
        discuss: ServiceReader::from_published_test_service(Arc::new(UnusedDiscuss)),
        project: ServiceReader::from_published_test_service(project),
    };
    let (_sender, receiver) = mpsc::channel(1);
    let (broadcasts, _events) = mpsc::channel(8);
    let actor = super::Actor::new(
        ProfileRoots::new(dir.path().to_path_buf(), dir.path().join("cache")),
        BusRpcContext::unavailable(),
        receiver,
        broadcasts,
        readers,
        crate::ticket::unavailable_test_service(),
        mpsc::channel(1),
    );
    let run = remote_test_run();
    assert!(
        build_store::claim_remote(dir.path(), &run, None, &Default::default())
            .await
            .unwrap()
    );
    let (reply_to, cancel_reply) = oneshot::channel();
    let mut operations = JoinSet::new();
    actor.cancel_remote_build_run(
        TicketRequest {
            payload: TicketRequestPayload::CancelBuildRun { run_id: run.run_id },
            reply_to,
        },
        &mut operations,
    );
    let request = tokio::time::timeout(std::time::Duration::from_secs(2), project_requests.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        request.payload,
        ProjectRequestPayload::RequestRemoteBuildCancel { .. }
    ));
    let (reply_to, claim_reply) = oneshot::channel();
    actor.claim_remote_build_run(
        TicketRequest {
            payload: TicketRequestPayload::ClaimRemoteBuildRun {
                run: run.clone(),
                answers: Default::default(),
                session: None,
            },
            reply_to,
        },
        &mut operations,
    );
    let response = tokio::time::timeout(std::time::Duration::from_secs(2), claim_reply)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(matches!(
        response,
        TicketResponse::RemoteBuildRunClaimed { existing: true, .. }
    ));
    request.reply_to.send(Err(ProjectError::NotFound)).unwrap();
    assert!(matches!(
        cancel_reply.await.unwrap(),
        Err(TicketError::BuildCancelUnconfirmed)
    ));
    while operations.join_next().await.is_some() {}
}

#[tokio::test]
async fn delegated_mirror_is_durable_before_project_records_admission() {
    use crate::project::{
        AdmissionHandoff, AdmissionRecord, BuildRequester, ProjectRequestPayload, ProjectResponse, RemoteDelegation,
    };
    use crate::ticket::{
        build_remote::{MirrorClaim, claim_delegated_mirror},
        build_store,
        build_targeting::BuildDispatchRole,
    };
    use aves::flow::FlowExecutionId;
    use tokio::task::JoinSet;
    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let actor = task_test_actor(dir.path());
    let (service, mut ticket_requests) = crate::ticket::test_service_channel();
    let (project, mut project_requests) = crate::project::recording_test_service();
    let execution_id = FlowExecutionId(Uuid::new_v4());
    let record = AdmissionRecord {
        run_id: Uuid::new_v4(),
        ticket_id: None,
        stage_number: None,
        build_id: Uuid::new_v4(),
        build_name: "check".into(),
        steps: vec![],
        answers: Default::default(),
        requester: BuildRequester::User,
        authority: "authority".into(),
        source_machine: "source".into(),
        workspace_identity: ["delegated:", &execution_id.to_string()].concat(),
        target_machine: "target".into(),
        delegation: Some(RemoteDelegation {
            delegation_id: Uuid::new_v4(),
            execution_id,
        }),
    };
    let perform = claim_delegated_mirror(project.as_ref(), service.as_ref(), record.clone());
    let answer = async {
        let request = ticket_requests.recv().await.unwrap();
        let mut operations = JoinSet::new();
        actor.claim_remote_build_run(request, &mut operations);
        operations.join_next().await.unwrap().unwrap();
        let request = project_requests.recv().await.unwrap();
        assert!(
            matches!(&request.payload, ProjectRequestPayload::RecordBuildAdmission { record: admitted } if admitted.run_id == record.run_id)
        );
        let held = build_store::get(dir.path(), record.run_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(held.dispatch_role, Some(BuildDispatchRole::Mirror));
        assert_eq!(held.workspace_identity, record.workspace_identity);
        request
            .reply_to
            .send(Ok(ProjectResponse::BuildAdmissionRecorded {
                handoff: AdmissionHandoff::Delivered,
            }))
            .unwrap();
    };
    let (result, ()) = tokio::join!(perform, answer);
    assert!(matches!(result.unwrap(), MirrorClaim::Admitted(_)));
}

#[tokio::test]
async fn fallback_transport_failures_retain_answers_and_pass_eligibility() {
    use crate::ticket::{
        build_store,
        build_targeting::RemoteBuildFinish,
        messages::TicketRequest,
        types::{BuildFailure, BuildRunState, TicketError},
    };
    use tokio::{sync::oneshot, task::JoinSet};
    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let db = open_local_db(dir.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    connection.execute(SEED_ACTIVE_TICKET, ()).await.unwrap();
    // The malformed stage stops preparation after the fallback eligibility check.
    connection.execute("INSERT INTO ticket_stages (ticket_id, stage_number, definition, status) VALUES ('ticket-1', 1, '{}', '\"running\"')", ()).await.unwrap();
    let actor = task_test_actor(dir.path());
    let answers = std::collections::BTreeMap::from([("version".into(), "1.2".into())]);
    for failure in [
        BuildFailure::TargetUnavailable,
        BuildFailure::TransferFailed,
        BuildFailure::PreparationFailed,
    ] {
        let mut run = remote_test_run();
        run.ticket_id = Some(TicketId("ticket-1".into()));
        run.stage_number = Some(1);
        assert!(
            build_store::claim_remote(dir.path(), &run, None, &answers)
                .await
                .unwrap()
        );
        let finish = RemoteBuildFinish {
            state: BuildRunState::Failed,
            exit_code: None,
            failure: Some(failure),
            output_complete: false,
            log_destination: None,
        };
        build_store::finish_remote(dir.path(), run.run_id, &finish)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            build_store::read_answers(dir.path(), run.run_id)
                .await
                .unwrap(),
            Some(answers.clone())
        );
        let (reply_to, _reply) = oneshot::channel();
        let mut operations = JoinSet::new();
        actor.fallback_build_as_user(
            TicketRequest {
                payload: TicketRequestPayload::FallbackBuildAsUser { run_id: run.run_id },
                reply_to,
            },
            &mut operations,
        );
        let super::OperationCompletion::Build(_, result) = operations.join_next().await.unwrap().unwrap() else {
            panic!("expected build completion")
        };
        assert!(matches!(*result, Err(error) if !matches!(error, TicketError::BuildNoRunContext)));
    }
}

#[tokio::test]
async fn attributed_build_refuses_an_unrecorded_session() {
    use crate::ticket::{build_attribution::BuildAttribution, messages::TicketRequest, types::TicketError};
    use tokio::{sync::oneshot, task::JoinSet};
    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let actor = task_test_actor(dir.path());
    let (reply_to, reply) = oneshot::channel();
    let mut operations = JoinSet::new();
    actor
        .start_attributed_build(
            TicketRequest {
                payload: TicketRequestPayload::AttributedRunBuild {
                    build_id: Some(Uuid::new_v4()),
                    build_name: None,
                    answers: Default::default(),
                    target: None,
                    attribution: BuildAttribution {
                        discuss_session_id: DiscussSessionId::new(),
                        node_execution_id: None,
                        correlated: None,
                    },
                },
                reply_to,
            },
            &mut operations,
        )
        .await;
    assert!(matches!(reply.await.unwrap(), Err(TicketError::BuildAttributionDenied)));
    assert!(operations.is_empty());
}

#[test]
fn unapproved_build_answers_are_rejected_before_execution() {
    use crate::ticket::{build_runs::resolve_build_steps, types::TicketError};
    use crate::workshop::BuildStep;
    let step = BuildStep {
        interpreter: "sh".into(),
        command: "echo {{version}}".into(),
        cwd: None,
        timeout_secs: None,
    };
    assert!(matches!(
        resolve_build_steps(
            vec![step],
            &std::collections::BTreeMap::from([("other".into(), "value".into())])
        ),
        Err(TicketError::BuildAnswersMissing(_))
    ));
}

async fn seed_task_catalog(connection: &turso::Connection, attached: bool) {
    connection
        .execute(
            "INSERT INTO todo_schemas VALUES ('00000000-0000-0000-0000-000000000001', 'schema', 1, 0, 0)",
            (),
        )
        .await
        .unwrap();
    connection.execute("INSERT INTO todo_schema_revisions VALUES ('00000000-0000-0000-0000-000000000001', 1, '[]', '{\"type\":\"object\"}', 0)", ()).await.unwrap();
    connection.execute("INSERT INTO todo_lists VALUES ('00000000-0000-0000-0000-000000000002', 'list', '00000000-0000-0000-0000-000000000001', 1, 0, 0)", ()).await.unwrap();
    connection.execute("INSERT INTO todo_list_revisions VALUES ('00000000-0000-0000-0000-000000000002', 1, 1, ?1, ?2, 0)", (
        r#"[{"id":"00000000-0000-0000-0000-000000000003","title":"first","payload":{}},{"id":"00000000-0000-0000-0000-000000000004","title":"second","payload":{}}]"#,
        r#"[{"entryId":"00000000-0000-0000-0000-000000000004","dependsOn":"00000000-0000-0000-0000-000000000003"}]"#,
    )).await.unwrap();
    if attached {
        connection
            .execute(
                "INSERT INTO todo_schema_projects VALUES ('00000000-0000-0000-0000-000000000001', 'project-1')",
                (),
            )
            .await
            .unwrap();
    }
}

fn task_stage(name: &str) -> crate::ticket::types::SequenceDefinition {
    use crate::tasks::TaskListId;
    use crate::ticket::types::{ChildSource, SequenceDefinition, StageDefinition};
    SequenceDefinition::Stage {
        stage: Box::new(StageDefinition {
            merge_back: None,
            commit_preparation: None,
            name: Some(name.to_owned()),
            child: ChildSource::Referenced {
                flow_id: aves::flow::FlowId(Uuid::nil()),
            },
            gate: crate::gate::GatePolicySelection::UserOpen,
            task: StageTaskSetup::Affixed {
                list_id: TaskListId(Uuid::from_u128(2)),
            },
            workbook: None,
            global_workbooks: Vec::new(),
            review_schema_id: None,
            workspace: Default::default(),
        }),
    }
}

#[test]
fn reopen_accepts_pinned_just_do_it_stage() {
    use crate::ticket::compose::{interactive_child, is_reopen_stage};
    use crate::ticket::types::{ChildSource, InteractiveConfig, SequenceDefinition, StageWorkspace};

    let mut entry = task_stage("Just do it");
    assert!(!is_reopen_stage(&entry));
    let SequenceDefinition::Stage { stage } = &mut entry else {
        panic!("expected a stage");
    };
    stage.workspace = StageWorkspace::User;
    stage.task = StageTaskSetup::Unconfigured;
    stage.child = ChildSource::Pinned {
        definition: interactive_child(
            "Just do it",
            &InteractiveConfig {
                provider: "provider".into(),
                new_chat: None,
                subject: None,
                tooling: Default::default(),
                response_id: None,
            },
        )
        .unwrap(),
        provenance: None,
    };
    assert!(is_reopen_stage(&entry));
}

#[tokio::test]
async fn legacy_stage_definitions_match_launch_placement_and_shape_guards() {
    let directory = tempdir().unwrap();
    apply_all_migrations(directory.path()).await.unwrap();
    let db = open_local_db(directory.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    let definition = serde_json::to_string(&task_stage("plan")).unwrap();
    let legacy = definition.replacen("\"name\":", "\"permissionSetIds\":[\"old\"],\"name\":", 1);
    assert_ne!(legacy, definition);
    let status = "\"upcoming\"";

    for (id, stored) in [("legacy", legacy.as_str()), ("current", definition.as_str())] {
        connection.execute("INSERT INTO tickets (id, project_id, title, state, current_stage, shape_path) VALUES (?1, 'p', 't', '\"active\"', 1, '')", (id,)).await.unwrap();
        for number in 1_i64..=5 {
            connection.execute("INSERT INTO ticket_stages (ticket_id, stage_number, definition, status) VALUES (?1, ?2, ?3, '\"upcoming\"')", (id, number, stored)).await.unwrap();
        }
        let placement = include_str!("../queries/set_stage_placement.sql");
        assert_eq!(
            connection
                .execute(
                    placement,
                    (
                        None::<&str>,
                        None::<&str>,
                        id,
                        1_i64,
                        definition.as_str(),
                        0_i64,
                        None::<&str>
                    )
                )
                .await
                .unwrap(),
            1
        );
        let mut rows = connection
            .query(
                "SELECT definition FROM ticket_stages WHERE ticket_id = ?1 AND stage_number = 1",
                (id,),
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
            stored
        );
        drop(rows);
        let claim = include_str!("../queries/claim_stage_launch.sql");
        let changed = serde_json::to_string(&task_stage("different")).unwrap();
        assert_eq!(
            connection
                .execute(claim, (id, 1_i64, "flow", changed.as_str()))
                .await
                .unwrap(),
            0
        );
        assert_eq!(
            connection
                .execute(claim, (id, 1_i64, "flow", definition.as_str()))
                .await
                .unwrap(),
            1
        );

        connection
            .execute(
                "UPDATE ticket_stages SET placement_machine = 'remote' WHERE ticket_id = ?1 AND stage_number = 2",
                (id,),
            )
            .await
            .unwrap();
        connection
            .execute("UPDATE tickets SET current_stage = 2 WHERE id = ?1", (id,))
            .await
            .unwrap();
        let remote = include_str!("../queries/claim_remote_stage_launch.sql");
        assert_eq!(
            connection
                .execute(remote, (id, 2_i64, "flow", definition.as_str(), "remote", "base"))
                .await
                .unwrap(),
            1
        );

        let check = include_str!("../queries/check_unstarted_shape_stage.sql");
        for expected in [stored, definition.as_str()] {
            let mut rows = connection
                .query(check, (id, 3_i64, status, expected))
                .await
                .unwrap();
            assert!(rows.next().await.unwrap().is_some());
        }
        let reopen = include_str!("../queries/replace_reopen_stage.sql");
        assert_eq!(
            connection
                .execute(reopen, (id, 4_i64, status, stored, definition.as_str(), None::<&str>))
                .await
                .unwrap(),
            1
        );
        let delete = include_str!("../queries/delete_unstarted_shape_stage.sql");
        assert_eq!(
            connection
                .execute(delete, (id, 5_i64, status, stored, None::<&str>))
                .await
                .unwrap(),
            1
        );
        let mut rows = connection
            .query(
                "SELECT definition FROM ticket_stages WHERE ticket_id = ?1 AND stage_number = 4",
                (id,),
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
            definition
        );
    }
}

async fn task_rows(connection: &turso::Connection, sql: &str) -> Vec<Vec<String>> {
    let mut rows = connection.query(sql, ()).await.unwrap();
    let mut result = Vec::new();
    while let Some(row) = rows.next().await.unwrap() {
        result.push(vec![row.get::<String>(0).unwrap()]);
    }
    result
}

async fn replace_task_shape(
    actor: &super::Actor,
    id: &TicketId,
    origins: Vec<(Option<u32>, crate::ticket::types::SequenceDefinition)>,
    revision: Option<i64>,
) -> Result<(), crate::ticket::types::TicketError> {
    use std::collections::HashSet;
    let ticket = actor.get_ticket(id).await?;
    let entries = origins
        .into_iter()
        .map(|(origin, definition)| crate::ticket::messages::UpcomingStageEntry { origin, definition })
        .collect();
    crate::ticket::shape::replace(
        &actor.config_dir,
        &aves::bus::BusRpcContext::unavailable(),
        ticket,
        1,
        crate::ticket::shape::ReplacementEntries {
            entries,
            expected_revision: revision,
        },
        None,
        &HashSet::new(),
    )
    .await
}

#[tokio::test]
async fn reopened_legacy_stage_can_be_edited_through_shape_replacement() {
    use crate::ticket::types::{ChildSource, InteractiveConfig, SequenceDefinition};

    let directory = tempdir().unwrap();
    apply_all_migrations(directory.path()).await.unwrap();
    let db = open_local_db(directory.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    let actor = task_test_actor(directory.path());
    let mut definition = task_stage("reopened");
    if let SequenceDefinition::Stage { stage } = &mut definition {
        stage.child = ChildSource::Interactive {
            config: InteractiveConfig {
                new_chat: None,
                provider: "provider".into(),
                subject: None,
                tooling: Default::default(),
                response_id: None,
            },
        };
        stage.task = StageTaskSetup::Unconfigured;
    }
    let ticket = actor
        .create_ticket("project-1".into(), "ticket".into(), vec![definition], None, None)
        .await
        .unwrap();
    let serialized = serde_json::to_string(&ticket.entries[0].definition).unwrap();
    let legacy = serialized.replacen("\"name\":", "\"permissionSetIds\":[\"old\"],\"name\":", 1);
    assert_ne!(legacy, serialized);
    connection
        .execute(
            "UPDATE ticket_stages SET definition = ?1 WHERE ticket_id = ?2 AND stage_number = 1",
            (legacy.as_str(), ticket.id.0.as_str()),
        )
        .await
        .unwrap();
    connection.execute("INSERT INTO ticket_reopen_sources (ticket_id, stage_number, project_root, commit_id, reason) VALUES (?1, 1, '/project', 'commit', '\"legacy\"')", (ticket.id.0.as_str(),)).await.unwrap();

    replace_task_shape(
        &actor,
        &ticket.id,
        vec![(None, ticket.entries[0].definition.clone())],
        None,
    )
    .await
    .unwrap();
    let mut rows = connection
        .query(
            "SELECT definition FROM ticket_stages WHERE ticket_id = ?1 AND stage_number = 1",
            (ticket.id.0.as_str(),),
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
        serialized
    );
}

#[tokio::test]
async fn ticket_creation_records_unattached_bundle_pin() {
    let directory = tempdir().unwrap();
    apply_all_migrations(directory.path()).await.unwrap();
    let actor = task_test_actor(directory.path());
    let mut stage = task_stage("one");
    if let crate::ticket::SequenceDefinition::Stage { stage } = &mut stage {
        stage.task = StageTaskSetup::Unconfigured;
    }
    let ticket = actor
        .create_ticket("project-1".into(), "ticket".into(), vec![stage], None, None)
        .await
        .unwrap();
    let db = open_local_db(directory.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    let mut rows = connection
        .query(
            "SELECT pin_state FROM ticket_bundle_pins WHERE ticket_id = ?1",
            (ticket.id.0,),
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
        "unattached"
    );
}

#[tokio::test]
async fn affixed_creation_copies_entries_and_rejects_unattached_schema_atomically() {
    use crate::tasks::TaskError;
    use crate::ticket::types::TicketError;
    let directory = tempdir().unwrap();
    apply_all_migrations(directory.path()).await.unwrap();
    let db = open_local_db(directory.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    seed_task_catalog(&connection, false).await;
    let actor = task_test_actor(directory.path());
    let result = actor
        .create_ticket("project-1".into(), "ticket".into(), vec![task_stage("one")], None, None)
        .await;
    assert!(matches!(
        result,
        Err(TicketError::Task(TaskError::SetupRejected { .. }))
    ));
    for sql in [
        "SELECT id FROM tickets",
        "SELECT plan_id FROM todo_stage_plans",
        "SELECT id FROM todo_todos",
        "SELECT todo_id FROM todo_dependencies",
    ] {
        assert!(task_rows(&connection, sql).await.is_empty());
    }
    connection
        .execute(
            "INSERT INTO todo_schema_projects VALUES ('00000000-0000-0000-0000-000000000001', 'project-1')",
            (),
        )
        .await
        .unwrap();
    actor
        .create_ticket("project-1".into(), "ticket".into(), vec![task_stage("one")], None, None)
        .await
        .unwrap();
    assert_eq!(
        task_rows(
            &connection,
            "SELECT plan_id FROM todo_stage_plans WHERE mode = 'affixed' AND affixed IS NOT NULL"
        )
        .await
        .len(),
        1
    );
    assert_eq!(
        task_rows(
            &connection,
            "SELECT id FROM todo_todos WHERE kind = 'affixed' AND progress = 'pending'"
        )
        .await
        .len(),
        2
    );
    assert_eq!(
        task_rows(&connection, "SELECT todo_id FROM todo_dependencies")
            .await
            .len(),
        1
    );
}

#[tokio::test]
async fn origin_edits_preserve_move_reauthor_and_remove_tasks() {
    let directory = tempdir().unwrap();
    apply_all_migrations(directory.path()).await.unwrap();
    let db = open_local_db(directory.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    seed_task_catalog(&connection, true).await;
    let actor = task_test_actor(directory.path());
    let ticket = actor
        .create_ticket(
            "project-1".into(),
            "ticket".into(),
            vec![task_stage("one"), task_stage("two")],
            None,
            None,
        )
        .await
        .unwrap();
    connection
        .execute(
            "UPDATE todo_todos SET progress = 'completed' WHERE stage_number = 1 AND title = 'first'",
            (),
        )
        .await
        .unwrap();
    connection
        .execute(
            "INSERT INTO todo_todos (id, ticket_id, stage_number, kind, title, payload, progress, created_at, updated_at) VALUES ('dynamic', ?1, 1, 'dynamic', 'dynamic', '{}', 'claimed', 1, 1)",
            (ticket.id.0.as_str(),),
        )
        .await
        .unwrap();
    let first = task_rows(
        &connection,
        "SELECT plan_id FROM todo_stage_plans WHERE stage_number = 1",
    )
    .await;
    let ids = task_rows(
        &connection,
        "SELECT id FROM todo_todos WHERE stage_number = 1 ORDER BY id",
    )
    .await;
    let stage = task_rows(
        &connection,
        "SELECT definition FROM ticket_stages WHERE stage_number = 1",
    )
    .await;
    replace_task_shape(
        &actor,
        &ticket.id,
        vec![
            (Some(1), ticket.entries[0].definition.clone()),
            (Some(2), ticket.entries[1].definition.clone()),
        ],
        Some(1),
    )
    .await
    .unwrap();
    assert_eq!(
        stage,
        task_rows(
            &connection,
            "SELECT definition FROM ticket_stages WHERE stage_number = 1"
        )
        .await
    );
    assert_eq!(
        ids,
        task_rows(
            &connection,
            "SELECT id FROM todo_todos WHERE stage_number = 1 ORDER BY id"
        )
        .await
    );
    assert_eq!(
        first,
        task_rows(
            &connection,
            "SELECT plan_id FROM todo_stage_plans WHERE stage_number = 1"
        )
        .await
    );
    replace_task_shape(
        &actor,
        &ticket.id,
        vec![
            (Some(2), ticket.entries[1].definition.clone()),
            (Some(1), ticket.entries[0].definition.clone()),
        ],
        Some(2),
    )
    .await
    .unwrap();
    assert_eq!(
        first,
        task_rows(
            &connection,
            "SELECT plan_id FROM todo_stage_plans WHERE stage_number = 2"
        )
        .await
    );
    assert_eq!(
        ids,
        task_rows(
            &connection,
            "SELECT id FROM todo_todos WHERE stage_number = 2 ORDER BY id"
        )
        .await
    );
    assert_eq!(
        task_rows(
            &connection,
            "SELECT id FROM todo_todos WHERE stage_number = 2 AND progress = 'completed'"
        )
        .await
        .len(),
        1
    );
    replace_task_shape(&actor, &ticket.id, vec![(Some(2), task_stage("changed"))], Some(3))
        .await
        .unwrap();
    assert_ne!(
        first,
        task_rows(
            &connection,
            "SELECT plan_id FROM todo_stage_plans WHERE stage_number = 1"
        )
        .await
    );
    assert_eq!(
        task_rows(&connection, "SELECT plan_id FROM todo_stage_plans")
            .await
            .len(),
        1
    );
    assert_eq!(
        task_rows(&connection, "SELECT id FROM todo_todos")
            .await
            .len(),
        2
    );
    assert_eq!(
        task_rows(&connection, "SELECT todo_id FROM todo_dependencies")
            .await
            .len(),
        1
    );
}

#[tokio::test]
async fn invalid_origins_and_stale_revisions_leave_tasks_unchanged() {
    use crate::ticket::types::TicketError;
    let directory = tempdir().unwrap();
    apply_all_migrations(directory.path()).await.unwrap();
    let db = open_local_db(directory.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    seed_task_catalog(&connection, true).await;
    let actor = task_test_actor(directory.path());
    let ticket = actor
        .create_ticket("project-1".into(), "ticket".into(), vec![task_stage("one")], None, None)
        .await
        .unwrap();
    let definition = ticket.entries[0].definition.clone();
    let plans = task_rows(&connection, "SELECT plan_id FROM todo_stage_plans ORDER BY plan_id").await;
    let tasks = task_rows(&connection, "SELECT id FROM todo_todos ORDER BY id").await;
    let duplicate = vec![(Some(1), definition.clone()), (Some(1), definition.clone())];
    assert!(matches!(
        replace_task_shape(&actor, &ticket.id, duplicate, Some(1)).await,
        Err(TicketError::DuplicateStageOrigin)
    ));
    assert!(matches!(
        replace_task_shape(&actor, &ticket.id, vec![(Some(9), definition.clone())], Some(1)).await,
        Err(TicketError::UnknownStageOrigin)
    ));
    assert!(matches!(
        replace_task_shape(&actor, &ticket.id, vec![(Some(1), definition.clone())], None).await,
        Err(TicketError::StageOriginRevisionRequired)
    ));
    assert!(matches!(
        replace_task_shape(&actor, &ticket.id, vec![(Some(1), definition.clone())], Some(0)).await,
        Err(TicketError::StaleStageShape)
    ));
    connection
        .execute(
            "UPDATE ticket_stages SET status = '\"running\"' WHERE ticket_id = ?1",
            (ticket.id.0.as_str(),),
        )
        .await
        .unwrap();
    assert!(matches!(
        replace_task_shape(&actor, &ticket.id, vec![(Some(1), definition.clone())], Some(1)).await,
        Err(TicketError::FrozenStageOrigin)
    ));
    assert_eq!(
        plans,
        task_rows(&connection, "SELECT plan_id FROM todo_stage_plans ORDER BY plan_id").await
    );
    assert_eq!(
        tasks,
        task_rows(&connection, "SELECT id FROM todo_todos ORDER BY id").await
    );
    connection
        .execute(
            "UPDATE ticket_stages SET status = '\"upcoming\"' WHERE ticket_id = ?1",
            (ticket.id.0.as_str(),),
        )
        .await
        .unwrap();
    replace_task_shape(&actor, &ticket.id, vec![(None, definition)], None)
        .await
        .unwrap();
    assert_ne!(
        plans,
        task_rows(&connection, "SELECT plan_id FROM todo_stage_plans ORDER BY plan_id").await
    );
}

#[tokio::test]
async fn launch_failed_retry_retains_task_identities() {
    let directory = tempdir().unwrap();
    apply_all_migrations(directory.path()).await.unwrap();
    let db = open_local_db(directory.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    seed_task_catalog(&connection, true).await;
    let actor = task_test_actor(directory.path());
    let ticket = actor
        .create_ticket("project-1".into(), "ticket".into(), vec![task_stage("one")], None, None)
        .await
        .unwrap();
    let plans = task_rows(&connection, "SELECT plan_id FROM todo_stage_plans").await;
    let tasks = task_rows(&connection, "SELECT id FROM todo_todos ORDER BY id").await;
    connection
        .execute(
            "UPDATE ticket_stages SET status = '\"launchFailed\"' WHERE ticket_id = ?1",
            (ticket.id.0.as_str(),),
        )
        .await
        .unwrap();
    replace_task_shape(
        &actor,
        &ticket.id,
        vec![(Some(1), ticket.entries[0].definition.clone())],
        Some(1),
    )
    .await
    .unwrap();
    assert_eq!(
        plans,
        task_rows(&connection, "SELECT plan_id FROM todo_stage_plans").await
    );
    assert_eq!(
        tasks,
        task_rows(&connection, "SELECT id FROM todo_todos ORDER BY id").await
    );
    assert_eq!(
        task_rows(&connection, "SELECT status FROM ticket_stages").await,
        vec![vec!["\"upcoming\"".to_owned()]]
    );
}

#[tokio::test]
async fn origin_existing_only_on_another_ticket_is_rejected_atomically() {
    use crate::ticket::types::TicketError;

    let directory = tempdir().unwrap();
    apply_all_migrations(directory.path()).await.unwrap();
    let db = open_local_db(directory.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    seed_task_catalog(&connection, true).await;
    let actor = task_test_actor(directory.path());
    let a = actor
        .create_ticket("project-1".into(), "A".into(), vec![task_stage("one")], None, None)
        .await
        .unwrap();
    let b = actor
        .create_ticket(
            "project-1".into(),
            "B".into(),
            vec![task_stage("one"), task_stage("two")],
            None,
            None,
        )
        .await
        .unwrap();
    assert_eq!(b.entries[1].stage_number, 2);
    let stages = task_rows(&connection, "SELECT ticket_id || ':' || stage_number || ':' || definition || ':' || status FROM ticket_stages ORDER BY ticket_id, stage_number").await;
    let plans = task_rows(&connection, "SELECT ticket_id || ':' || stage_number || ':' || plan_id FROM todo_stage_plans ORDER BY ticket_id, stage_number").await;
    let tasks = task_rows(
        &connection,
        "SELECT id || ':' || ticket_id || ':' || stage_number || ':' || progress FROM todo_todos ORDER BY id",
    )
    .await;
    let dependencies = task_rows(
        &connection,
        "SELECT todo_id || ':' || depends_on FROM todo_dependencies ORDER BY todo_id, depends_on",
    )
    .await;
    assert!(matches!(
        replace_task_shape(&actor, &a.id, vec![(Some(2), b.entries[1].definition.clone())], Some(1)).await,
        Err(TicketError::UnknownStageOrigin)
    ));
    assert_eq!(stages, task_rows(&connection, "SELECT ticket_id || ':' || stage_number || ':' || definition || ':' || status FROM ticket_stages ORDER BY ticket_id, stage_number").await);
    assert_eq!(plans, task_rows(&connection, "SELECT ticket_id || ':' || stage_number || ':' || plan_id FROM todo_stage_plans ORDER BY ticket_id, stage_number").await);
    assert_eq!(
        tasks,
        task_rows(
            &connection,
            "SELECT id || ':' || ticket_id || ':' || stage_number || ':' || progress FROM todo_todos ORDER BY id"
        )
        .await
    );
    assert_eq!(
        dependencies,
        task_rows(
            &connection,
            "SELECT todo_id || ':' || depends_on FROM todo_dependencies ORDER BY todo_id, depends_on"
        )
        .await
    );
}

#[tokio::test]
async fn adoption_reset_clears_ticket_tasks_but_preserves_catalog_and_attachments() {
    let directory = tempdir().unwrap();
    apply_all_migrations(directory.path()).await.unwrap();
    let db = open_local_db(directory.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    seed_task_catalog(&connection, true).await;
    let actor = task_test_actor(directory.path());
    actor
        .create_ticket("project-1".into(), "ticket".into(), vec![task_stage("one")], None, None)
        .await
        .unwrap();
    connection.execute_batch("\
        INSERT INTO ticket_file_review_draft_notes (id, ticket_id, path, anchor_kind, body, author, created_at)
            SELECT 'draft', id, 'file', 'file', 'note', 'reviewer', 1 FROM tickets;
        INSERT INTO ticket_file_review_draft_acceptances (ticket_id, path, accepted_commit, reviewer, accepted_at)
            SELECT id, 'file', 'commit', 'reviewer', 1 FROM tickets;
        INSERT INTO ticket_file_reviews (id, ticket_id, reviewer, submitted_at, verdict, summary, revision, changed_count, accepted_count, remaining_count)
            SELECT 'review', id, 'reviewer', 1, 'approve', 'summary', 'commit', 1, 1, 0 FROM tickets;
        INSERT INTO ticket_file_review_submitted_notes (review_id, id, path, anchor_kind, body, author, created_at)
            VALUES ('review', 'note', 'file', 'file', 'note', 'reviewer', 1);
        INSERT INTO ticket_file_review_submitted_acceptances (review_id, path, accepted_commit, reviewer, accepted_at)
            VALUES ('review', 'file', 'commit', 'reviewer', 1);
        INSERT INTO ticket_file_review_submitted_reasons (review_id, reason_key) VALUES ('review', 'reason');
    ").await.unwrap();
    connection
        .execute_batch(include_str!("../../user/queries/adoption_reset.sql"))
        .await
        .unwrap();
    for sql in [
        "SELECT plan_id FROM todo_stage_plans",
        "SELECT id FROM todo_todos",
        "SELECT todo_id FROM todo_dependencies",
        "SELECT id FROM ticket_file_review_draft_notes",
        "SELECT ticket_id FROM ticket_file_review_draft_acceptances",
        "SELECT id FROM ticket_file_reviews",
        "SELECT id FROM ticket_file_review_submitted_notes",
        "SELECT review_id FROM ticket_file_review_submitted_acceptances",
        "SELECT review_id FROM ticket_file_review_submitted_reasons",
    ] {
        assert!(task_rows(&connection, sql).await.is_empty());
    }
    assert_eq!(
        task_rows(&connection, "SELECT id FROM todo_schemas")
            .await
            .len(),
        1
    );
    assert_eq!(
        task_rows(&connection, "SELECT schema_id FROM todo_schema_projects")
            .await
            .len(),
        1
    );
    assert_eq!(task_rows(&connection, "SELECT name FROM sqlite_master WHERE type = 'trigger' AND name IN ('ticket_file_review_no_update', 'ticket_file_review_no_delete', 'ticket_file_review_submitted_notes_no_update', 'ticket_file_review_submitted_notes_no_delete', 'ticket_file_review_submitted_acceptances_no_update', 'ticket_file_review_submitted_acceptances_no_delete', 'ticket_file_review_submitted_reasons_no_update', 'ticket_file_review_submitted_reasons_no_delete')").await.len(), 8);

    actor
        .create_ticket(
            "project-1".into(),
            "new ticket".into(),
            vec![task_stage("one")],
            None,
            None,
        )
        .await
        .unwrap();
    connection.execute_batch("\
        INSERT INTO ticket_file_reviews (id, ticket_id, reviewer, submitted_at, verdict, summary, revision, changed_count, accepted_count, remaining_count)
            SELECT 'new-review', id, 'reviewer', 1, 'approve', 'summary', 'commit', 1, 1, 0 FROM tickets;
        INSERT INTO ticket_file_review_submitted_notes (review_id, id, path, anchor_kind, body, author, created_at)
            VALUES ('new-review', 'note', 'file', 'file', 'note', 'reviewer', 1);
        INSERT INTO ticket_file_review_submitted_acceptances (review_id, path, accepted_commit, reviewer, accepted_at)
            VALUES ('new-review', 'file', 'commit', 'reviewer', 1);
        INSERT INTO ticket_file_review_submitted_reasons (review_id, reason_key) VALUES ('new-review', 'reason');
    ").await.unwrap();
    for sql in [
        "UPDATE ticket_file_reviews SET summary = 'changed'",
        "DELETE FROM ticket_file_reviews",
        "UPDATE ticket_file_review_submitted_notes SET body = 'changed'",
        "DELETE FROM ticket_file_review_submitted_notes",
        "UPDATE ticket_file_review_submitted_acceptances SET reviewer = 'changed'",
        "DELETE FROM ticket_file_review_submitted_acceptances",
        "UPDATE ticket_file_review_submitted_reasons SET reason_key = 'changed'",
        "DELETE FROM ticket_file_review_submitted_reasons",
    ] {
        assert!(connection.execute(sql, ()).await.is_err(), "{sql}");
    }
}

#[tokio::test]
async fn renaming_a_running_stage_preserves_its_execution_definition() {
    use std::sync::Arc;

    use aves::auth::Jwt;
    use aves::bus::BusRpcContext;
    use aves::flow::FlowId;
    use aves::runtime::ServiceReader;
    use aves::utils::test_support::MockBus;
    use tokio::sync::mpsc;

    use crate::gate::GatePolicySelection;
    use crate::ticket::arrangement::apply_stage_display_names;
    use crate::ticket::handle::ServiceReaders;
    use crate::ticket::types::{ChildSource, EntryStatus, SequenceDefinition, StageDefinition};

    let directory = tempdir().unwrap();
    apply_all_migrations(directory.path()).await.unwrap();
    let database = open_local_db(directory.path()).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    connection.execute(SEED_ACTIVE_TICKET, ()).await.unwrap();
    let definition = serde_json::to_string(&SequenceDefinition::Stage {
        stage: Box::new(StageDefinition {
            merge_back: None,
            commit_preparation: None,
            name: Some("stage-1".into()),
            child: ChildSource::Referenced {
                flow_id: FlowId(Uuid::from_u128(1)),
            },
            gate: GatePolicySelection::UserOpen,
            task: StageTaskSetup::Unconfigured,
            workbook: None,
            global_workbooks: Vec::new(),
            review_schema_id: None,
            workspace: Default::default(),
        }),
    })
    .unwrap();
    connection.execute(
        "INSERT INTO ticket_stages (ticket_id, stage_number, definition, status) VALUES ('ticket-1', 1, ?1, '\"running\"')",
        (definition.as_str(),),
    ).await.unwrap();
    let (sender, _bus) = MockBus::new(1);
    let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("test".into()));
    let (_requests, receiver) = mpsc::channel(1);
    let (broadcasts, _events) = mpsc::channel(1);
    let readers = ServiceReaders {
        documents: None,
        tasks: None,
        gate: ServiceReader::from_published_test_service(crate::gate::unavailable_test_service()),
        discuss: ServiceReader::from_published_test_service(Arc::new(UnusedDiscuss)),
        project: ServiceReader::from_published_test_service(crate::project::unavailable_test_service()),
    };
    let actor = super::Actor::new(
        ProfileRoots::new(directory.path().to_path_buf(), directory.path().join("cache")),
        context,
        receiver,
        broadcasts,
        readers,
        crate::ticket::unavailable_test_service(),
        mpsc::channel(1),
    );
    let ticket_id = TicketId("ticket-1".into());
    actor
        .rename_stage(&ticket_id, 1, "  Review  ")
        .await
        .unwrap();

    let mut ticket = actor.get_ticket(&ticket_id).await.unwrap();
    assert_eq!(
        serde_json::to_string(&ticket.entries[0].definition).unwrap(),
        definition
    );
    assert!(matches!(ticket.entries[0].status, EntryStatus::Running));
    apply_stage_display_names(directory.path(), &mut ticket)
        .await
        .unwrap();
    assert_eq!(ticket.step_name(1), "Review");
}

// Pinned Workshop child coverage.
#[tokio::test]
async fn pinned_child_composes_a_fresh_run_without_mutating_the_source() {
    use aves::auth::Jwt;
    use aves::bus::BusRpcContext;
    use aves::flow::{FlowId, RuntimeConstraints};
    use aves::utils::test_support::MockBus;

    use crate::ticket::compose::{ChildNames, compose_child, single_node};
    use crate::ticket::types::{ChildSource, StageIdentity};

    let (sender, _bus) = MockBus::new(8);
    let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned()));
    let mut definition = single_node(
        FlowId(Uuid::new_v4()),
        "YachInteractiveSession",
        serde_json::json!({}),
        RuntimeConstraints::default(),
        true,
    );
    definition.revision = 7;
    definition.automatic_enabled = true;
    let original = serde_json::to_value(&definition).unwrap();
    let source = ChildSource::Pinned {
        definition,
        provenance: None,
    };
    let flow_id = FlowId(Uuid::new_v4());
    let stage = StageIdentity {
        ticket_id: TicketId("ticket".to_owned()),
        stage_number: 1,
    };
    let result = compose_child(
        &context,
        &source,
        ChildNames {
            step: "perform",
            session: "session",
        },
        flow_id,
        &stage,
    )
    .await
    .unwrap();
    assert_eq!(result.flow_id, flow_id);
    assert_eq!(result.revision, 1);
    assert!(!result.automatic_enabled);
    let ChildSource::Pinned { definition, .. } = source else {
        unreachable!()
    };
    assert_eq!(serde_json::to_value(definition).unwrap(), original);
}

#[test]
fn running_pinned_stage_uses_its_recorded_interactive_session() {
    use aves::flow::{FlowId, RuntimeConstraints};
    use serde_json::json;

    use crate::ticket::compose::single_node;
    use crate::ticket::types::{EntryStatus, Ticket};

    let flow_id = FlowId(Uuid::new_v4());
    let definition = single_node(
        flow_id,
        "YachInteractiveSession",
        json!({"provider": "test"}),
        RuntimeConstraints::default(),
        true,
    );
    let session = DiscussSessionId::new();
    let mut ticket: Ticket = serde_json::from_value(json!({
        "id": "ticket-1", "projectId": "project-1", "title": "Land",
        "state": "active", "currentStage": 1,
        "entries": [{
            "stageNumber": 1,
            "definition": {"stage": {"stage": {
                "child": {"pinned": {"definition": definition}}, "gate": "userOpen"
            }}},
            "status": "running", "childFlowId": flow_id, "executionId": Uuid::new_v4(),
            "sessionId": session
        }]
    }))
    .unwrap();

    assert_eq!(ticket.current_interactive_session(), Some(session));
    ticket.entries[0].status = EntryStatus::Upcoming;
    assert_eq!(ticket.current_interactive_session(), None);
}

#[test]
fn pinned_stage_round_trips_with_and_without_provenance() {
    use aves::flow::{FlowId, RuntimeConstraints};

    use crate::gate::GatePolicySelection;
    use crate::ticket::compose::single_node;
    use crate::ticket::types::{ChildSource, SequenceDefinition, StageDefinition, WorkshopProvenance};

    let definition = single_node(
        FlowId(Uuid::new_v4()),
        "YachInteractiveSession",
        serde_json::json!({}),
        RuntimeConstraints::default(),
        true,
    );
    for provenance in [
        None,
        Some(WorkshopProvenance {
            adoption_id: Uuid::new_v4(),
            work_item_id: Uuid::new_v4(),
            revision: 3,
        }),
    ] {
        let stage = SequenceDefinition::Stage {
            stage: Box::new(StageDefinition {
                merge_back: None,
                commit_preparation: None,
                name: None,
                child: ChildSource::Pinned {
                    definition: definition.clone(),
                    provenance,
                },
                gate: GatePolicySelection::UserOpen,
                task: StageTaskSetup::Unconfigured,
                workbook: None,
                global_workbooks: Vec::new(),
                review_schema_id: None,
                workspace: Default::default(),
            }),
        };
        let encoded = serde_json::to_value(&stage).unwrap();
        let decoded: SequenceDefinition = serde_json::from_value(encoded.clone()).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), encoded);
    }
}
// End pinned Workshop child coverage.

async fn stored_ticket_state(directory: &Path) -> String {
    let database = open_local_db(directory).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    let mut rows = connection
        .query("SELECT state FROM tickets WHERE id = 'ticket-1'", ())
        .await
        .unwrap();
    rows.next().await.unwrap().unwrap().get(0).unwrap()
}

/// The stored cancel claim is a compare-and-set: a repeat keeps the first id, and a closed ticket never changes.
#[tokio::test]
async fn repeat_cancel_keeps_the_first_request_id_and_closed_tickets_do_not_change() {
    let directory = tempdir().unwrap();
    apply_all_migrations(directory.path()).await.unwrap();
    let database = open_local_db(directory.path()).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    connection.execute(SEED_ACTIVE_TICKET, ()).await.unwrap();
    let ticket = TicketId("ticket-1".to_owned());

    let first = Uuid::new_v4();
    assert_eq!(
        record_cancel_request(directory.path(), &ticket, first)
            .await
            .unwrap(),
        1
    );
    let stored = stored_ticket_state(directory.path()).await;
    assert_eq!(
        stored,
        serde_json::to_string(&TicketState::Cancelling { request_id: first }).unwrap()
    );
    assert_eq!(
        record_cancel_request(directory.path(), &ticket, Uuid::new_v4())
            .await
            .unwrap(),
        0
    );
    assert_eq!(stored_ticket_state(directory.path()).await, stored);

    let closed = serde_json::to_string(&TicketState::Closed {
        reason: CloseReason::Completed,
    })
    .unwrap();
    connection
        .execute(
            "UPDATE tickets SET state = ?1 WHERE id = 'ticket-1'",
            (closed.as_str(),),
        )
        .await
        .unwrap();
    assert_eq!(
        record_cancel_request(directory.path(), &ticket, Uuid::new_v4())
            .await
            .unwrap(),
        0
    );
    assert_eq!(stored_ticket_state(directory.path()).await, closed);
}

#[test]
fn just_do_it_creation_round_trips_on_the_public_bus() {
    let request = TicketRequestPayload::CreateJustDoIt {
        chat: None,
        project_id: "project".to_owned(),
        title: "First ticket".to_owned(),
        creation_key: None,
        work_instruction: None,
    };
    let encoded = serde_json::to_string(&request).unwrap();
    let decoded: TicketRequestPayload = serde_json::from_str(&encoded).unwrap();
    assert!(
        matches!(decoded, TicketRequestPayload::CreateJustDoIt { project_id, title, creation_key: None, work_instruction: None, chat: None }
        if project_id == "project" && title == "First ticket")
    );
}

#[test]
fn just_do_it_creation_accepts_an_omitted_creation_key() {
    let decoded: TicketRequestPayload =
        serde_json::from_str(r#"{"CreateJustDoIt":{"project_id":"project","title":"Ticket"}}"#).unwrap();
    assert!(matches!(
        decoded,
        TicketRequestPayload::CreateJustDoIt { creation_key: None, .. }
    ));
}

#[test]
fn launch_remains_public_and_approval_remains_privileged() {
    let launch = TicketRequestPayload::LaunchCurrentStage {
        ticket_id: TicketId("ticket".to_owned()),
    };
    assert!(serde_json::to_string(&launch).is_ok());
    let approval = TicketRequestPayload::ApproveStage {
        ticket_id: TicketId("ticket".to_owned()),
        stage_number: 1,
        run: crate::gate::StageRunBasis::Execution {
            flow_id: aves::flow::FlowId(Uuid::nil()),
            execution_id: aves::flow::FlowExecutionId(Uuid::nil()),
        },
        destination_override: None,
        prepared_message_edit: None,
    };
    assert!(serde_json::to_string(&approval).is_err());
}

#[test]
fn publication_context_request_is_privileged() {
    let request = TicketRequestPayload::ReadPublicationContext {
        flow_id: aves::flow::FlowId(Uuid::nil()),
        execution_id: aves::flow::FlowExecutionId(Uuid::nil()),
    };
    assert!(serde_json::to_string(&request).is_err());
}

#[test]
fn archive_request_is_privileged() {
    let request = TicketRequestPayload::ArchiveTicket {
        ticket_id: TicketId("ticket".to_owned()),
    };
    assert!(serde_json::to_string(&request).is_err());
}

#[tokio::test]
async fn finalized_archive_is_idempotent_during_unrelated_work() {
    use crate::ticket::handle::ServiceReaders;
    use aves::bus::BusRpcContext;
    use aves::runtime::ServiceReader;
    use std::sync::Arc;
    use tokio::sync::{mpsc, oneshot};

    let directory = tempdir().unwrap();
    apply_all_migrations(directory.path()).await.unwrap();
    let database = open_local_db(directory.path()).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    connection.execute(SEED_ACTIVE_TICKET, ()).await.unwrap();
    let closed = serde_json::to_string(&TicketState::Closed {
        reason: CloseReason::Completed,
    })
    .unwrap();
    connection
        .execute("UPDATE tickets SET state = ?1 WHERE id = 'ticket-1'", (closed,))
        .await
        .unwrap();
    let ticket_id = TicketId("ticket-1".to_owned());
    assert!(
        crate::ticket::archive::request(directory.path(), &ticket_id)
            .await
            .unwrap()
    );
    connection.execute("INSERT INTO ticket_archive_index (ticket_id, artifact_locator, artifact_digest, change_id) VALUES ('ticket-1', 'file', 'digest', 'change')", ()).await.unwrap();
    connection.execute("UPDATE ticket_archive_index SET sessions_done = 1, ticket_data_done = 1, documents_done = 1, tasks_done = 1, reviews_done = 1, builds_done = 1, staging_done = 1 WHERE ticket_id = 'ticket-1'", ()).await.unwrap();
    connection
        .execute(
            include_str!("../queries/archive_sessions_stopped.sql"),
            (ticket_id.0.as_str(),),
        )
        .await
        .unwrap();
    assert!(
        crate::ticket::archive::finalize(directory.path(), &ticket_id)
            .await
            .unwrap()
    );
    let (_sender, receiver) = mpsc::channel(2);
    let (broadcasts, _events) = mpsc::channel(2);
    let readers = ServiceReaders {
        documents: None,
        tasks: None,
        gate: ServiceReader::from_published_test_service(crate::gate::unavailable_test_service()),
        discuss: ServiceReader::from_published_test_service(Arc::new(UnusedDiscuss)),
        project: ServiceReader::from_published_test_service(crate::project::unavailable_test_service()),
    };
    let (sequence_sender, sequence_events) = mpsc::channel(2);
    let mut actor = super::Actor::new(
        ProfileRoots::new(directory.path().to_path_buf(), directory.path().join("cache")),
        BusRpcContext::unavailable(),
        receiver,
        broadcasts,
        readers,
        crate::ticket::unavailable_test_service(),
        (sequence_sender, sequence_events),
    );
    let mut work = super::ExecutionWork::new();
    work.operations
        .spawn(std::future::pending::<super::OperationCompletion>());
    work.reconcile_inflight = true;
    work.track_ticket(TicketId("other-ticket".to_owned()));
    actor
        .reconciling_tickets
        .lock()
        .await
        .insert(TicketId("other-ticket".to_owned()));
    let (reply_to, reply) = oneshot::channel();
    actor
        .handle_message(
            super::TicketRequest {
                payload: TicketRequestPayload::ArchiveTicket {
                    ticket_id: ticket_id.clone(),
                },
                reply_to,
            },
            &mut work,
            false,
        )
        .await;
    assert!(
        matches!(reply.await.unwrap(), Ok(super::TicketResponse::TicketArchiveRequested { ticket_id: id, pending: false }) if id == ticket_id)
    );
    connection.execute(
        "INSERT INTO tickets (id, project_id, title, state, current_stage, shape_path) VALUES ('ticket-2', 'project-1', 'ticket', ?1, 1, '')",
        (serde_json::to_string(&TicketState::Closed { reason: CloseReason::Completed }).unwrap(),),
    ).await.unwrap();
    let second = TicketId("ticket-2".to_owned());
    let (reply_to, reply) = oneshot::channel();
    actor
        .handle_message(
            super::TicketRequest {
                payload: TicketRequestPayload::ArchiveTicket {
                    ticket_id: second.clone(),
                },
                reply_to,
            },
            &mut work,
            false,
        )
        .await;
    assert!(
        matches!(reply.await.unwrap(), Ok(super::TicketResponse::TicketArchiveRequested { ticket_id: id, pending: true }) if id == second)
    );
}

struct UnusedDiscuss;

#[async_trait::async_trait]
impl DiscussStreamingService for UnusedDiscuss {
    async fn import_custom_agent_from_url(
        &self,
        _: ImportCustomAgentFromUrlInput,
    ) -> Result<GetCustomAgentOutput, DiscussError> {
        unreachable!()
    }
    async fn import_custom_skill_from_url(
        &self,
        _: ImportCustomSkillFromUrlInput,
    ) -> Result<GetCustomSkillOutput, DiscussError> {
        unreachable!()
    }
    async fn create_custom_mcp(&self, _: CreateCustomMcpInput) -> Result<SuccessOutput, DiscussError> {
        unreachable!()
    }
    async fn update_custom_mcp(&self, _: UpdateCustomMcpInput) -> Result<SuccessOutput, DiscussError> {
        unreachable!()
    }
    async fn delete_custom_mcp(&self, _: DeleteCustomMcpInput) -> Result<SuccessOutput, DiscussError> {
        unreachable!()
    }
    async fn assign_mcp(&self, _: AssignMcpInput) -> Result<SuccessOutput, DiscussError> {
        unreachable!()
    }
    async fn unassign_mcp(&self, _: UnassignMcpInput) -> Result<SuccessOutput, DiscussError> {
        unreachable!()
    }
    async fn send_user_turn(&self, _: SendUserTurnInput) -> Result<SuccessOutput, DiscussError> {
        unreachable!()
    }
    async fn get_session_connection(
        &self,
        _: GetSessionConnectionInput,
    ) -> Result<SessionConnectionOutput, DiscussError> {
        unreachable!()
    }
    async fn answer_permission(&self, _: AnswerPermissionInput) -> Result<SuccessOutput, DiscussError> {
        unreachable!()
    }
    async fn answer_elicitation(&self, _: AnswerElicitationInput) -> Result<SuccessOutput, DiscussError> {
        unreachable!()
    }
    async fn cancel_elicitation(&self, _: CancelElicitationInput) -> Result<SuccessOutput, DiscussError> {
        unreachable!()
    }
    async fn cancel_turn(&self, _: CancelTurnInput) -> Result<SuccessOutput, DiscussError> {
        unreachable!()
    }
    async fn cancel_session(&self, _: CancelSessionInput) -> Result<SuccessOutput, DiscussError> {
        unreachable!()
    }
    async fn change_session_working_dir(&self, _: ChangeSessionWorkingDirInput) -> Result<SuccessOutput, DiscussError> {
        unreachable!()
    }
    async fn ensure_attached_session(
        &self,
        _: EnsureAttachedSessionInput,
    ) -> Result<AttachedSessionEnsuredOutput, DiscussError> {
        unreachable!()
    }
    async fn export_session_history(
        &self,
        _: corv::ExportSessionHistoryInput,
    ) -> Result<corv::SessionHistoryOutput, DiscussError> {
        unreachable!()
    }
    async fn reserve_inspector(&self, _: ReserveInspectorInput) -> Result<ReserveInspectorOutput, DiscussError> {
        unreachable!()
    }
    async fn start_inspector(&self, _: StartInspectorInput) -> Result<SuccessOutput, DiscussError> {
        unreachable!()
    }
    async fn dispose_inspector(&self, _: DisposeInspectorInput) -> Result<SuccessOutput, DiscussError> {
        unreachable!()
    }
}

#[tokio::test]
async fn publication_context_reads_and_validates_the_durable_launch() {
    use crate::gate::GatePolicySelection;
    use crate::ticket::handle::ServiceReaders;
    use crate::ticket::types::{
        ChildSource, EntryStatus, FinishedStage, SequenceDefinition, StageDefinition, TicketError,
    };
    use aves::auth::Jwt;
    use aves::bus::BusRpcContext;
    use aves::flow::{FlowExecutionId, FlowId};
    use aves::runtime::ServiceReader;
    use aves::utils::test_support::MockBus;
    use std::sync::Arc;
    use tokio::sync::mpsc;

    let directory = tempdir().unwrap();
    apply_all_migrations(directory.path()).await.unwrap();
    let database = open_local_db(directory.path()).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    connection.execute(SEED_ACTIVE_TICKET, ()).await.unwrap();
    connection
        .execute("UPDATE tickets SET current_stage = 2 WHERE id = 'ticket-1'", ())
        .await
        .unwrap();
    let flow = FlowId(Uuid::from_u128(1));
    let execution = FlowExecutionId(Uuid::from_u128(2));
    let stage = SequenceDefinition::Stage {
        stage: Box::new(StageDefinition {
            merge_back: None,
            commit_preparation: None,
            name: None,
            child: ChildSource::Referenced {
                flow_id: FlowId(Uuid::from_u128(3)),
            },
            gate: GatePolicySelection::UserOpen,
            task: StageTaskSetup::Unconfigured,
            workbook: None,
            global_workbooks: Vec::new(),
            review_schema_id: None,
            workspace: Default::default(),
        }),
    };
    let publication = SequenceDefinition::Publication {
        child: Box::new(ChildSource::Referenced { flow_id: flow }),
        name: None,
    };
    let stage_json = serde_json::to_string(&stage).unwrap();
    let publication_json = serde_json::to_string(&publication).unwrap();
    let finished = serde_json::to_string(&EntryStatus::Finished {
        outcome: FinishedStage::Completed,
    })
    .unwrap();
    let upcoming = serde_json::to_string(&EntryStatus::Upcoming).unwrap();
    connection
        .execute(
            "INSERT INTO ticket_stages (ticket_id, stage_number, definition, status) VALUES ('ticket-1', 1, ?1, ?2)",
            (stage_json.as_str(), finished.as_str()),
        )
        .await
        .unwrap();
    connection.execute("INSERT INTO ticket_stages (ticket_id, stage_number, definition, status, child_flow_id) VALUES ('ticket-1', 2, ?1, ?2, ?3)", (publication_json.as_str(), upcoming.as_str(), flow.to_string())).await.unwrap();
    connection.execute("INSERT INTO ticket_stage_launches (ticket_id, stage_number, flow_id, execution_id) VALUES ('ticket-1', 2, ?1, ?2)", (flow.to_string(), execution.to_string())).await.unwrap();

    let (sender, _bus) = MockBus::new(1);
    let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("test".into()));
    let (_requests, receiver) = mpsc::channel(1);
    let (broadcasts, _events) = mpsc::channel(1);
    let readers = ServiceReaders {
        documents: None,
        tasks: None,
        gate: ServiceReader::from_published_test_service(crate::gate::unavailable_test_service()),
        discuss: ServiceReader::from_published_test_service(Arc::new(UnusedDiscuss)),
        project: ServiceReader::from_published_test_service(crate::project::unavailable_test_service()),
    };
    let (sequence_sender, sequence_events) = mpsc::channel(1);
    let actor = super::Actor::new(
        ProfileRoots::new(directory.path().to_path_buf(), directory.path().join("cache")),
        context,
        receiver,
        broadcasts,
        readers,
        crate::ticket::unavailable_test_service(),
        (sequence_sender, sequence_events),
    );

    let context = actor
        .read_publication_context(flow, execution)
        .await
        .unwrap();
    assert_eq!(context.ticket_id, TicketId("ticket-1".into()));
    assert_eq!(context.project_id.0, "project-1");
    assert!(matches!(
        actor
            .read_publication_context(FlowId(Uuid::from_u128(9)), execution)
            .await,
        Err(TicketError::NotPublication)
    ));
    let other = FlowExecutionId(Uuid::from_u128(4));
    assert!(matches!(
        actor.read_publication_context(flow, other).await,
        Err(TicketError::PublicationExecutionMismatch)
    ));
    connection
        .execute(
            "UPDATE ticket_stage_launches SET execution_id = NULL WHERE flow_id = ?1",
            (flow.to_string(),),
        )
        .await
        .unwrap();
    assert!(
        actor
            .read_publication_context(flow, execution)
            .await
            .is_ok()
    );
    connection
        .execute(
            "UPDATE ticket_stages SET definition = ?1 WHERE ticket_id = 'ticket-1' AND stage_number = 2",
            (stage_json.as_str(),),
        )
        .await
        .unwrap();
    assert!(matches!(
        actor.read_publication_context(flow, execution).await,
        Err(TicketError::NotPublication)
    ));
    connection
        .execute(
            "UPDATE ticket_stages SET definition = ?1 WHERE ticket_id = 'ticket-1' AND stage_number = 2",
            (publication_json.as_str(),),
        )
        .await
        .unwrap();
    connection
        .execute(
            "INSERT INTO ticket_stages (ticket_id, stage_number, definition, status) VALUES ('ticket-1', 3, ?1, ?2)",
            (stage_json.as_str(), upcoming.as_str()),
        )
        .await
        .unwrap();
    assert!(matches!(
        actor.read_publication_context(flow, execution).await,
        Err(TicketError::NotPublication)
    ));
    connection
        .execute(
            "DELETE FROM ticket_stages WHERE ticket_id = 'ticket-1' AND stage_number = 3",
            (),
        )
        .await
        .unwrap();
    let running = serde_json::to_string(&EntryStatus::Running).unwrap();
    connection
        .execute(
            "UPDATE ticket_stages SET status = ?1 WHERE ticket_id = 'ticket-1' AND stage_number = 1",
            (running.as_str(),),
        )
        .await
        .unwrap();
    assert!(matches!(
        actor.read_publication_context(flow, execution).await,
        Err(TicketError::PublicationPreviousUnsettled)
    ));
    connection
        .execute(
            "UPDATE ticket_stages SET status = ?1 WHERE ticket_id = 'ticket-1' AND stage_number = 1",
            (finished.as_str(),),
        )
        .await
        .unwrap();
    let closed = serde_json::to_string(&TicketState::Closed {
        reason: CloseReason::Completed,
    })
    .unwrap();
    connection
        .execute(
            "UPDATE tickets SET state = ?1 WHERE id = 'ticket-1'",
            (closed.as_str(),),
        )
        .await
        .unwrap();
    assert!(matches!(
        actor.read_publication_context(flow, execution).await,
        Err(TicketError::NotPublication)
    ));
}

/// Unnamed steps take their creation defaults, chosen names are trimmed, and old records read the same defaults.
#[test]
fn step_names_fill_trim_and_default_for_old_records() {
    use crate::gate::GatePolicySelection;
    use crate::ticket::types::{ChildSource, SequenceDefinition, StageDefinition};
    use aves::flow::FlowId;

    let child = || ChildSource::Referenced {
        flow_id: FlowId(Uuid::nil()),
    };
    let stage = |name: Option<&str>| SequenceDefinition::Stage {
        stage: Box::new(StageDefinition {
            merge_back: None,
            commit_preparation: None,
            name: name.map(str::to_owned),
            child: child(),
            gate: GatePolicySelection::UserOpen,
            task: StageTaskSetup::Unconfigured,
            workbook: None,
            global_workbooks: Vec::new(),
            review_schema_id: None,
            workspace: Default::default(),
        }),
    };
    let stored = |definition: SequenceDefinition| match definition {
        SequenceDefinition::Stage { stage } => stage.name,
        SequenceDefinition::Publication { name, .. } => name,
    };

    assert_eq!(stored(stage(None).with_step_name(2)), Some("stage-2".to_owned()));
    assert_eq!(
        stored(stage(Some("  plan  ")).with_step_name(1)),
        Some("plan".to_owned())
    );
    assert_eq!(stored(stage(Some("   ")).with_step_name(3)), Some("stage-3".to_owned()));
    let publication = SequenceDefinition::Publication {
        child: Box::new(child()),
        name: None,
    };
    assert_eq!(stored(publication.with_step_name(4)), Some("publish".to_owned()));

    let old: SequenceDefinition =
        serde_json::from_str(r#"{"stage":{"stage":{"child":{"referenced":{"flow_id":"00000000-0000-0000-0000-000000000000"}},"gate":"userOpen","permissionSetIds":[]}}}"#)
            .unwrap();
    assert_eq!(old.step_name(5), "stage-5");
}

/// Stage sessions are named `project | ticket | step`, using the stage's own step name.
#[test]
fn stage_sessions_are_named_project_ticket_step() {
    use crate::gate::GatePolicySelection;
    use crate::ticket::types::{
        ChildSource, EntryStatus, ProjectId, SequenceDefinition, StageDefinition, Ticket, TicketEntry,
    };
    use aves::flow::FlowId;

    let entry = |stage_number, definition| TicketEntry {
        stage_number,
        definition,
        status: EntryStatus::Upcoming,
        child_flow_id: None,
        execution_id: None,
        session_id: None,
        session_state: None,
        launch_failure: None,
        sequence_state: None,
        reopen_reason: None,
    };
    let child = || ChildSource::Referenced {
        flow_id: FlowId(Uuid::nil()),
    };
    let ticket = Ticket {
        creation_key: None,
        just_do_it: false,
        id: TicketId("ticket-1".to_owned()),
        project_id: ProjectId("project-1".to_owned()),
        title: "Tidy the README".to_owned(),
        work_instruction: None,
        tags: Vec::new(),
        state: TicketState::Active,
        current_stage: 1,
        entries: vec![
            entry(
                1,
                SequenceDefinition::Stage {
                    stage: Box::new(StageDefinition {
                        merge_back: None,
                        commit_preparation: None,
                        name: Some("plan".to_owned()),
                        child: child(),
                        gate: GatePolicySelection::UserOpen,
                        task: StageTaskSetup::Unconfigured,
                        workbook: None,
                        global_workbooks: Vec::new(),
                        review_schema_id: None,
                        workspace: Default::default(),
                    }),
                },
            ),
            entry(
                2,
                SequenceDefinition::Publication {
                    child: Box::new(child()),
                    name: None,
                },
            ),
        ],
        closed_at: None,
    };

    assert_eq!(ticket.stage_session_name("yach", 1), "yach | Tidy the README | plan");
    assert_eq!(ticket.stage_session_name("yach", 2), "yach | Tidy the README | publish");
}

#[tokio::test]
async fn publication_context_is_read_from_the_durable_launch() {
    use crate::gate::GatePolicySelection;
    use crate::ticket::compose::single_node;
    use crate::ticket::handle::ServiceReaders;
    use crate::ticket::types::{ChildSource, EntryStatus, FinishedStage, SequenceDefinition, StageDefinition};
    use aves::auth::Jwt;
    use aves::bus::BusRpcContext;
    use aves::flow::{FlowExecutionId, FlowId, RuntimeConstraints};
    use aves::runtime::ServiceReader;
    use aves::utils::test_support::MockBus;
    use std::sync::Arc;
    use tokio::sync::mpsc;

    let directory = tempdir().unwrap();
    apply_all_migrations(directory.path()).await.unwrap();
    let (sender, _bus) = MockBus::new(1);
    let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("test".into()));
    let (_requests, receiver) = mpsc::channel(1);
    let (broadcasts, _events) = mpsc::channel(4);
    let readers = ServiceReaders {
        documents: None,
        tasks: None,
        gate: ServiceReader::from_published_test_service(crate::gate::unavailable_test_service()),
        discuss: ServiceReader::from_published_test_service(Arc::new(UnusedDiscuss)),
        project: ServiceReader::from_published_test_service(crate::project::unavailable_test_service()),
    };
    let (sequence_sender, sequence_events) = mpsc::channel(1);
    let actor = super::Actor::new(
        ProfileRoots::new(directory.path().to_path_buf(), directory.path().join("cache")),
        context,
        receiver,
        broadcasts,
        readers,
        crate::ticket::unavailable_test_service(),
        (sequence_sender, sequence_events),
    );
    let entries = vec![
        SequenceDefinition::Stage {
            stage: Box::new(StageDefinition {
                merge_back: None,
                commit_preparation: None,
                name: None,
                child: ChildSource::Referenced {
                    flow_id: FlowId(Uuid::new_v4()),
                },
                gate: GatePolicySelection::UserOpen,
                task: StageTaskSetup::Unconfigured,
                workbook: None,
                global_workbooks: Vec::new(),
                review_schema_id: None,
                workspace: Default::default(),
            }),
        },
        SequenceDefinition::Publication {
            child: Box::new(ChildSource::Pinned {
                definition: single_node(
                    FlowId(Uuid::new_v4()),
                    "YachShare",
                    serde_json::json!({}),
                    RuntimeConstraints::default(),
                    false,
                ),
                provenance: None,
            }),
            name: None,
        },
    ];
    let ticket = actor
        .create_ticket("project".into(), "title".into(), entries, None, None)
        .await
        .unwrap();
    let database = open_local_db(directory.path()).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    let flow = FlowId(Uuid::new_v4());
    let execution = FlowExecutionId(Uuid::new_v4());
    connection
        .execute(
            "UPDATE tickets SET current_stage = 2 WHERE id = ?1",
            (ticket.id.0.as_str(),),
        )
        .await
        .unwrap();
    let finished = serde_json::to_string(&EntryStatus::Finished {
        outcome: FinishedStage::Completed,
    })
    .unwrap();
    connection
        .execute(
            "UPDATE ticket_stages SET status = ?1 WHERE ticket_id = ?2 AND stage_number = 1",
            (finished, ticket.id.0.as_str()),
        )
        .await
        .unwrap();
    connection
        .execute(
            "UPDATE ticket_stages SET child_flow_id = ?1 WHERE ticket_id = ?2 AND stage_number = 2",
            (flow.to_string(), ticket.id.0.as_str()),
        )
        .await
        .unwrap();
    connection
        .execute(
            "INSERT INTO ticket_stage_launches (ticket_id, stage_number, flow_id, execution_id) VALUES (?1, 2, ?2, ?3)",
            (ticket.id.0.as_str(), flow.to_string(), execution.to_string()),
        )
        .await
        .unwrap();
    let context = actor
        .read_publication_context(flow, execution)
        .await
        .unwrap();
    assert_eq!(context.ticket_id, ticket.id);
}
#[test]
fn ticket_history_import_is_not_a_public_operation() {
    let operations = crate::ticket::ticket_operation_descriptors_with_root_error::<crate::utils::error::YachError>();
    assert!(
        operations
            .iter()
            .all(|operation| operation.operation != "importTicketHistory")
    );
}

mod my_allocation_tests {
    use std::sync::Arc;

    use aves::flow::NodeExecutionId;
    use aves::runtime::ServiceReader;
    use chrono::{DateTime, Utc};
    use corv::{
        DiscussAllowanceProjection, DiscussAllowanceStale, DiscussAllowanceWindow, DiscussAllowanceWindows,
        DiscussError, DiscussIdentityService, ResolveSessionIdentityInput, SessionIdentityResolvedOutput,
    };
    use uuid::Uuid;

    use crate::ticket::messages::TicketResponse;
    use crate::ticket::my_allocation::{
        AllocationCaller, AllocationUnavailable, BoundScope, MyAllocation, ScopeEvidence, allocation_from_snapshot,
        attribute, entries_or_empty, production_evidence,
    };
    use crate::ticket::types::{TicketError, TicketShapeError};
    use crate::utils::{allowance::Pace, error::YachError};

    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-01-01T00:30:00Z")
            .unwrap()
            .to_utc()
    }

    fn caller() -> AllocationCaller {
        AllocationCaller {
            session_id: corv::DiscussSessionId::new(),
            provider: "provider-one".into(),
        }
    }

    fn bound(provider: &str, account: Option<&str>) -> ScopeEvidence {
        ScopeEvidence::Bound(BoundScope {
            provider: provider.into(),
            account: account.map(str::to_owned),
        })
    }

    fn window(used: f64, minutes: Option<i64>, reset: Option<&str>) -> DiscussAllowanceWindow {
        DiscussAllowanceWindow {
            used_percent: used,
            raw_used_percent: None,
            resets_at: reset.map(str::to_owned),
            window_minutes: minutes,
            window_kind: None,
            used_count: None,
            total_count: None,
        }
    }

    fn entry(provider: &str, account: Option<&str>) -> DiscussAllowanceProjection {
        DiscussAllowanceProjection {
            provider: provider.into(),
            display_provider: provider.into(),
            api_provider: Some("shared-api".into()),
            account: account.map(str::to_owned),
            account_info: None,
            fetched_at: Some("2026-01-01T00:29:00Z".into()),
            stale: None,
            error: None,
            error_class: None,
            windows: Some(DiscussAllowanceWindows {
                primary: Some(window(25.0, Some(60), Some("2026-01-01T01:00:00Z"))),
                secondary: None,
                tertiary: None,
                extra_rate_windows: None,
            }),
            pools: None,
            saved_resets: None,
        }
    }

    fn assert_unavailable(
        entries: &[DiscussAllowanceProjection],
        evidence: &ScopeEvidence,
        expected: AllocationUnavailable,
    ) {
        assert!(
            matches!(allocation_from_snapshot(&caller(), entries, evidence, now()), MyAllocation::Unavailable { reason } if reason == expected)
        );
    }

    #[test]
    fn bound_allocation_returns_only_measured_windows_and_shared_pace() {
        let mut observation = entry("provider-one", Some("account-a"));
        observation.stale = Some(DiscussAllowanceStale {
            since: "2026-01-01T00:29:30Z".into(),
            class: None,
        });
        observation.windows.as_mut().unwrap().secondary = Some(window(42.0, None, None));
        let pace = Pace::new(
            observation
                .windows
                .as_ref()
                .unwrap()
                .primary
                .as_ref()
                .unwrap(),
            now().timestamp_millis(),
        )
        .unwrap();
        let allocation = allocation_from_snapshot(
            &caller(),
            &[observation],
            &bound("provider-one", Some("account-a")),
            now(),
        );
        let MyAllocation::Available(reading) = &allocation else {
            panic!("expected verified allocation")
        };
        assert_eq!(reading.provider, "provider-one");
        assert_eq!(reading.observed_at.as_deref(), Some("2026-01-01T00:29:00Z"));
        assert_eq!(reading.age_seconds, Some(60));
        assert!(reading.stale);
        assert_eq!(reading.windows.len(), 2);
        assert_eq!(reading.windows[0].name, "primary");
        assert_eq!(reading.windows[0].used_percent, Some(25.0));
        assert_eq!(reading.windows[0].window_minutes, Some(60));
        assert_eq!(reading.windows[0].resets_at.as_deref(), Some("2026-01-01T01:00:00Z"));
        assert_eq!(reading.windows[0].even_pace_percent, Some(50.0));
        assert_eq!(reading.windows[0].even_pace_percent, Some(pace.even_pace_percent()));
        assert_eq!(reading.windows[1].used_percent, Some(42.0));
        assert_eq!(reading.windows[1].window_minutes, None);
        assert_eq!(reading.windows[1].resets_at, None);
        assert_eq!(reading.windows[1].even_pace_percent, None);
        let json = serde_json::to_string(&TicketResponse::MyAllocationFound { allocation }).unwrap();
        for forbidden in ["account", "accountInfo", "credential"] {
            assert!(!json.contains(forbidden));
        }
    }

    #[test]
    fn selection_requires_exact_provider_and_unambiguous_bound_scope() {
        let a = entry("provider-one", Some("account-a"));
        let b = entry("provider-one", Some("account-b"));
        assert_unavailable(
            &[a.clone(), b],
            &bound("provider-one", Some("account-a")),
            AllocationUnavailable::ScopeNotVerified,
        );
        assert_unavailable(
            &[a.clone()],
            &bound("provider-one", Some("account-b")),
            AllocationUnavailable::ScopeNotVerified,
        );
        assert_unavailable(
            &[a],
            &bound("provider-other", Some("account-a")),
            AllocationUnavailable::ScopeNotVerified,
        );
        for provider in ["provider-other", "provider-one-extra"] {
            assert_unavailable(
                &[entry(provider, Some("account-a"))],
                &bound("provider-one", Some("account-a")),
                AllocationUnavailable::NoObservation,
            );
        }
    }

    #[test]
    fn unbound_and_null_accounts_never_imply_scope() {
        let unlabelled = entry("provider-one", None);
        let a = entry("provider-one", Some("account-a"));
        let b = entry("provider-one", Some("account-b"));
        assert!(matches!(production_evidence(&caller()), ScopeEvidence::Unavailable));
        for entries in [vec![unlabelled.clone()], vec![a.clone()], vec![a, b]] {
            assert_unavailable(
                &entries,
                &ScopeEvidence::Unavailable,
                AllocationUnavailable::ScopeNotVerified,
            );
        }
        assert!(matches!(
            allocation_from_snapshot(&caller(), &[unlabelled.clone()], &bound("provider-one", None), now()),
            MyAllocation::Available(_)
        ));
        assert_unavailable(
            &[unlabelled],
            &bound("provider-one", Some("account-a")),
            AllocationUnavailable::ScopeNotVerified,
        );
    }

    #[test]
    fn empty_windows_are_distinct_from_missing_observations() {
        let mut observation = entry("provider-one", Some("account-a"));
        observation.windows.as_mut().unwrap().primary = Some(window(f64::NAN, None, Some("invalid")));
        assert_unavailable(
            &[observation],
            &bound("provider-one", Some("account-a")),
            AllocationUnavailable::NoApplicableWindow,
        );
        assert_unavailable(
            &[],
            &bound("provider-one", Some("account-a")),
            AllocationUnavailable::NoObservation,
        );
    }

    #[test]
    fn accounting_absence_is_empty_but_other_errors_are_preserved() {
        let entries = entries_or_empty(Err(YachError::Discuss(DiscussError::AccountingUnavailable))).unwrap();
        assert!(entries.is_empty());
        assert_unavailable(
            &entries,
            &ScopeEvidence::Unavailable,
            AllocationUnavailable::NoObservation,
        );
        assert!(
            matches!(entries_or_empty(Err(YachError::Discuss(DiscussError::SessionIdentityUnknown))), Err(TicketError::Shape(error)) if matches!(*error, TicketShapeError::Discuss(DiscussError::SessionIdentityUnknown)))
        );
        assert!(
            matches!(entries_or_empty(Err(YachError::DataDirectoryUnavailable)), Err(TicketError::ArchiveSource(error)) if matches!(error.downcast_ref::<YachError>(), Some(YachError::DataDirectoryUnavailable)))
        );
    }

    struct FlowIdentity {
        provider: &'static str,
    }

    #[async_trait::async_trait]
    impl DiscussIdentityService for FlowIdentity {
        async fn resolve_session_identity(
            &self,
            input: ResolveSessionIdentityInput,
        ) -> Result<SessionIdentityResolvedOutput, DiscussError> {
            let projection = super::my_work_projection();
            assert_eq!(input.issuer, projection.issuer);
            assert_eq!(input.subject, projection.sub);
            assert!(!input.allow_provider_label);
            Ok(SessionIdentityResolvedOutput {
                active_agent: None,
                discuss_session_id: "00000000-0000-4000-8000-000000000001".parse().unwrap(),
                agent_provider: self.provider.into(),
                agent_name: "agent".into(),
                node_execution_id: Some(NodeExecutionId(Uuid::nil())),
            })
        }
    }

    struct UnavailableIdentity;

    #[async_trait::async_trait]
    impl DiscussIdentityService for UnavailableIdentity {
        async fn resolve_session_identity(
            &self,
            _: ResolveSessionIdentityInput,
        ) -> Result<SessionIdentityResolvedOutput, DiscussError> {
            Err(DiscussError::UnsupportedCapability {
                capability: "identity service unavailable".into(),
            })
        }
    }

    #[tokio::test]
    async fn verified_flow_node_and_failed_identity_attribution() {
        let reader = |provider| {
            ServiceReader::from_published_test_service(
                Arc::new(FlowIdentity { provider }) as Arc<dyn DiscussIdentityService>
            )
        };
        let resolved = attribute(super::my_work_projection(), &reader("provider-one"))
            .await
            .unwrap();
        assert_eq!(resolved.provider, "provider-one");
        assert_eq!(resolved.session_id.to_string(), "00000000-0000-4000-8000-000000000001");
        assert!(matches!(
            attribute(super::my_work_projection(), &reader(" ")).await,
            Err(TicketError::CallerUnverified)
        ));
        let unknown = ServiceReader::from_published_test_service(
            Arc::new(super::MyWorkIdentity { session: None }) as Arc<dyn DiscussIdentityService>
        );
        assert!(matches!(
            attribute(super::my_work_projection(), &unknown).await,
            Err(TicketError::CallerUnverified)
        ));
        let unavailable = ServiceReader::from_published_test_service(
            Arc::new(UnavailableIdentity) as Arc<dyn DiscussIdentityService>
        );
        assert!(matches!(
            attribute(super::my_work_projection(), &unavailable).await,
            Err(TicketError::CallerUnverified)
        ));
    }

    #[tokio::test]
    async fn actor_rejects_unattributed_request() {
        let dir = tempfile::tempdir().unwrap();
        let mut actor = super::task_test_actor(dir.path());
        let (reply_to, reply) = tokio::sync::oneshot::channel();
        let mut work = super::super::ExecutionWork::new();
        actor
            .handle_message(
                crate::ticket::messages::TicketRequest {
                    payload: super::TicketRequestPayload::MyAllocation,
                    reply_to,
                },
                &mut work,
                false,
            )
            .await;
        assert!(matches!(reply.await.unwrap(), Err(TicketError::CallerUnverified)));
    }
}
#[cfg(test)]
mod ticket_file_fold_tests {
    use crate::project::{ProjectFileNoteReason, ProjectFileState, TicketFileEvidence};
    use crate::tasks::{
        ListTaskSchemaCaptureFieldsInput, ReadTicketFileDeclarationsInput, SetTaskSchemaCaptureFieldInput, TaskError,
        TaskFileDeclaration, TaskSchemaCaptureFieldSetOutput, TaskSchemaCaptureFieldsListedOutput, TaskSudoService,
        TicketFileDeclarationsReadOutput,
    };
    use crate::ticket::files::{FoldInput, TicketFileNoteKind, TicketFileState, fold_ticket_files};
    use aves::runtime::ServiceReader;
    use serde_json::{Value, json};
    use std::{future::Future, pin::Pin, sync::Arc};

    fn input() -> FoldInput {
        FoldInput {
            declarations: Vec::new(),
            omitted_paths: 0,
            evidence: TicketFileEvidence::default(),
            unrecorded_stages: Vec::new(),
            declarations_notes: Vec::new(),
            proven_before: Vec::new(),
        }
    }

    fn declaration(updated_at_ms: i64) -> TaskFileDeclaration {
        TaskFileDeclaration {
            task_id: "plan".into(),
            stage_number: 1,
            created_at_ms: 1,
            updated_at_ms,
            paths: vec!["src/a.rs".into()],
        }
    }

    struct MockTasks {
        fail: bool,
    }

    impl TaskSudoService for MockTasks {
        fn set_task_schema_capture_field<'a, 'b>(
            &'a self,
            _: SetTaskSchemaCaptureFieldInput,
        ) -> Pin<Box<dyn Future<Output = Result<TaskSchemaCaptureFieldSetOutput, TaskError>> + Send + 'b>>
        where
            'a: 'b,
            Self: 'b,
        {
            Box::pin(async { Err(TaskError::InvalidInput) })
        }
        fn list_task_schema_capture_fields<'a, 'b>(
            &'a self,
            _: ListTaskSchemaCaptureFieldsInput,
        ) -> Pin<Box<dyn Future<Output = Result<TaskSchemaCaptureFieldsListedOutput, TaskError>> + Send + 'b>>
        where
            'a: 'b,
            Self: 'b,
        {
            Box::pin(async { Err(TaskError::InvalidInput) })
        }
        fn read_ticket_file_declarations<'a, 'b>(
            &'a self,
            _: ReadTicketFileDeclarationsInput,
        ) -> Pin<Box<dyn Future<Output = Result<TicketFileDeclarationsReadOutput, TaskError>> + Send + 'b>>
        where
            'a: 'b,
            Self: 'b,
        {
            Box::pin(async move {
                if self.fail {
                    Err(TaskError::InvalidInput)
                } else {
                    Ok(TicketFileDeclarationsReadOutput {
                        declarations: vec![declaration(10)],
                        omitted_paths: 0,
                    })
                }
            })
        }
    }

    fn evidence(changes: Vec<Value>, edges: Vec<Value>, notes: Vec<Value>) -> TicketFileEvidence {
        serde_json::from_value(json!({"changes": changes, "edges": edges, "notes": notes})).unwrap()
    }

    fn edge(task: &str, at_ms: Option<i64>) -> Value {
        json!({"task_id": task, "path": "src/a.rs", "state": "Completed", "stage_number": 1,
            "execution_id": "old", "current_attempt": false, "at_ms": at_ms})
    }

    fn change(execution: &str, state: ProjectFileState, stage: u32) -> Value {
        json!({"path": "src/a.rs", "state": state, "stage_number": stage,
            "execution_id": execution, "current_attempt": execution == "new", "added": false})
    }

    #[test]
    fn later_other_capture_replaces_only_older_declarations() {
        for (updated, time, expected) in [
            (10, Some(11), false),
            (11, Some(10), true),
            (10, Some(10), true),
            (10, None, true),
        ] {
            let mut value = input();
            value.declarations.push(declaration(updated));
            value.evidence = evidence(vec![], vec![edge("other", time)], vec![]);
            let result = fold_ticket_files(value);
            assert_eq!(result.files[0].planned, expected);
        }
    }

    #[test]
    fn own_capture_without_strictly_later_time_keeps_plan() {
        for time in [None, Some(9), Some(10)] {
            let mut value = input();
            value.declarations.push(declaration(10));
            value.evidence = evidence(vec![], vec![edge("plan", time)], vec![]);
            assert_eq!(fold_ticket_files(value).files[0].planned_tasks, ["plan"]);
        }
    }

    #[test]
    fn checkpoint_or_later_acceptance_of_earlier_edit_keeps_plan() {
        let mut value = input();
        value.declarations.push(declaration(10));
        value.evidence = evidence(vec![change("old", ProjectFileState::Completed, 1)], vec![], vec![]);
        assert!(fold_ticket_files(value).files[0].planned);
    }

    #[test]
    fn reopened_stage_and_cross_stage_require_proven_chronology() {
        for later_stage in [1, 2] {
            let mut value = input();
            value.declarations.push(declaration(10));
            value.evidence = evidence(
                vec![
                    change("old", ProjectFileState::Completed, 1),
                    change("new", ProjectFileState::InProgress, later_stage),
                ],
                vec![],
                vec![],
            );
            value.proven_before.push(("old".into(), "new".into()));
            let file = &fold_ticket_files(value).files[0];
            assert!(file.planned && file.completed && file.in_progress);
            assert_eq!(file.earlier_state, Some(TicketFileState::Completed));
        }
    }

    #[test]
    fn ambiguous_and_conflicting_attempt_order_has_no_earlier_state() {
        for ordering in [vec![], vec![("old".into(), "new".into()), ("new".into(), "old".into())]] {
            let mut value = input();
            value.evidence = evidence(
                vec![
                    change("old", ProjectFileState::Completed, 1),
                    change("new", ProjectFileState::InProgress, 2),
                ],
                vec![],
                vec![],
            );
            value.proven_before = ordering;
            assert_eq!(fold_ticket_files(value).files[0].earlier_state, None);
        }
    }

    #[test]
    fn evidence_limitations_retain_known_paths() {
        let mut value = input();
        value.declarations.push(declaration(10));
        let notes = [
            ProjectFileNoteReason::TreeBound,
            ProjectFileNoteReason::AssociationAbsent,
            ProjectFileNoteReason::UnboundRecord,
        ]
        .into_iter()
        .map(|reason| json!({"reason": reason, "stage_number": 1}))
        .collect();
        value.evidence = evidence(vec![], vec![], notes);
        let result = fold_ticket_files(value);
        assert_eq!(result.files[0].path, "src/a.rs");
        assert_eq!(
            result
                .notes
                .iter()
                .map(|note| note.kind)
                .collect::<Vec<_>>(),
            [
                TicketFileNoteKind::EvidenceCutShort,
                TicketFileNoteKind::CoverageUnknown,
                TicketFileNoteKind::CoverageUnknown
            ]
        );
    }

    #[test]
    fn rename_evidence_keeps_both_changed_paths_without_marking_destination_new() {
        let mut value = input();
        let source = change("old", ProjectFileState::Completed, 1);
        let mut destination = change("old", ProjectFileState::Completed, 1);
        destination["path"] = json!("src/renamed.rs");
        value.evidence = evidence(vec![source, destination], vec![], vec![]);
        let result = fold_ticket_files(value);
        assert_eq!(result.files.len(), 2);
        assert_eq!(result.files[0].path, "src/a.rs");
        assert_eq!(result.files[1].path, "src/renamed.rs");
        assert!(result.files.iter().all(|file| file.completed));
        assert!(!result.files[1].is_new);
    }

    #[test]
    fn distinct_declaring_and_capturing_tasks_are_deduplicated() {
        let mut value = input();
        value.declarations.push(declaration(10));
        value.evidence = evidence(vec![], vec![edge("other", Some(11)), edge("plan", Some(11))], vec![]);
        let result = fold_ticket_files(value);
        assert_eq!(result.files.len(), 1);
        assert_eq!(result.files[0].tasks, ["other", "plan"]);
    }

    #[test]
    fn newly_added_file_stays_new_after_modification() {
        let mut value = input();
        let mut added = change("old", ProjectFileState::Completed, 1);
        added["added"] = json!(true);
        value.evidence = evidence(
            vec![added, change("new", ProjectFileState::InProgress, 2)],
            vec![],
            vec![],
        );
        let result = fold_ticket_files(value);
        assert!(result.files[0].is_new);
        assert!(result.files[0].completed && result.files[0].in_progress);
    }

    #[test]
    fn unattributed_binary_completed_change_has_no_tasks() {
        let mut value = input();
        let mut binary = change("old", ProjectFileState::Completed, 1);
        binary["path"] = json!("assets/icon.bin");
        value.evidence = evidence(vec![binary], vec![], vec![]);
        let result = fold_ticket_files(value);
        assert!(result.files[0].completed);
        assert!(result.files[0].tasks.is_empty());
    }

    #[test]
    fn discard_without_change_never_reports_completed() {
        let mut value = input();
        value.declarations.push(declaration(10));
        let result = fold_ticket_files(value);
        assert!(result.files[0].planned);
        assert!(!result.files[0].completed);
    }

    fn archive() -> crate::ticket::types::ArchivedTicketDetail {
        use crate::ticket::types::{
            ArchivedStagePlan, ArchivedTask, ArchivedTicketDetail, ProjectId, Ticket, TicketId, TicketState,
        };
        let ticket = Ticket {
            id: TicketId("ticket".into()),
            project_id: ProjectId("project".into()),
            creation_key: None,
            just_do_it: false,
            title: "ticket".into(),
            work_instruction: None,
            tags: vec![],
            state: TicketState::Active,
            current_stage: 1,
            entries: vec![],
            closed_at: None,
        };
        ArchivedTicketDetail {
            detail: crate::ticket::read_model::artifact_detail(ticket, "project".into(), vec![], None),
            fields: vec![],
            shapes: vec![],
            reopen_history: vec![],
            provenance: vec![],
            receipts: vec![],
            tasks: vec![
                ArchivedTask {
                    id: "kept".into(),
                    stage: Some(1),
                    title: "kept".into(),
                    fields: serde_json::json!({"files": ["src/kept.rs"]}),
                    progress: "pending".into(),
                    dependencies: vec![],
                    created_at: 1,
                    updated_at: 2,
                },
                ArchivedTask {
                    id: "cancelled".into(),
                    stage: Some(1),
                    title: "cancelled".into(),
                    fields: serde_json::json!({"files": ["src/cancelled.rs"]}),
                    progress: "cancelled".into(),
                    dependencies: vec![],
                    created_at: 1,
                    updated_at: 2,
                },
            ],
            stage_plans: vec![ArchivedStagePlan {
                stage: 1,
                plan: serde_json::json!({"dynamic_schema": {"capture_field": "files"}}),
            }],
            reviews: vec![],
            builds: vec![],
            documents: vec![],
            gallery: vec![],
            chats: vec![],
        }
    }

    async fn read_archive(
        archive: crate::ticket::types::ArchivedTicketDetail,
    ) -> crate::ticket::files::TicketFilesAggregate {
        use crate::ticket::files::{FilesSources, TicketFilesSubject, read_ticket_files};
        use crate::ticket::types::TicketId;
        use aves::runtime::ServiceReader;
        let sources = FilesSources {
            config_dir: Default::default(),
            tasks: None,
            project: ServiceReader::from_published_test_service(crate::project::unavailable_test_service()),
        };
        read_ticket_files(
            sources,
            TicketFilesSubject::Archived(Box::new(archive)),
            TicketId("ticket".into()),
        )
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn archived_declarations_survive_failed_project_read_and_exclude_cancelled() {
        let result = read_archive(archive()).await;
        assert_eq!(result.files.len(), 1);
        assert_eq!(result.files[0].path, "src/kept.rs");
        assert_eq!(result.files[0].planned_tasks, ["kept"]);
        assert!(
            result
                .notes
                .iter()
                .any(|n| n.kind == TicketFileNoteKind::EvidenceUnreadable)
        );
        assert!(
            result
                .notes
                .iter()
                .any(|n| n.kind == TicketFileNoteKind::CoverageUnknown)
        );
    }

    #[tokio::test]
    async fn undecodable_archived_plan_keeps_other_stage_paths_and_reports_gap() {
        use crate::ticket::types::ArchivedStagePlan;
        let mut value = archive();
        value.stage_plans.push(ArchivedStagePlan {
            stage: 2,
            plan: serde_json::json!("undecodable"),
        });
        let result = read_archive(value).await;
        assert_eq!(result.files[0].path, "src/kept.rs");
        assert!(
            result
                .notes
                .iter()
                .any(|n| n.kind == TicketFileNoteKind::DeclarationsUnavailable && n.stage_number == Some(2))
        );
    }

    #[tokio::test]
    async fn empty_archived_plan_reports_unknown_coverage() {
        let mut value = archive();
        value.stage_plans.clear();
        let result = read_archive(value).await;
        assert!(
            result
                .notes
                .iter()
                .any(|n| n.kind == TicketFileNoteKind::CoverageUnknown)
        );
        assert!(
            result
                .notes
                .iter()
                .any(|n| n.kind == TicketFileNoteKind::DeclarationsUnavailable)
        );
    }

    #[tokio::test]
    async fn legacy_archive_reports_both_missing_sources() {
        use crate::ticket::files::{FilesSources, TicketFilesSubject, read_ticket_files};
        use crate::ticket::types::TicketId;
        use aves::runtime::ServiceReader;
        let sources = FilesSources {
            config_dir: Default::default(),
            tasks: None,
            project: ServiceReader::from_published_test_service(crate::project::unavailable_test_service()),
        };
        let ticket = archive().detail.view.ticket;
        let result = read_ticket_files(
            sources,
            TicketFilesSubject::Legacy(Box::new(ticket)),
            TicketId("ticket".into()),
        )
        .await
        .unwrap();
        assert!(result.files.is_empty());
        assert!(
            result
                .notes
                .iter()
                .any(|n| n.kind == TicketFileNoteKind::DeclarationsUnavailable)
        );
        assert!(
            result
                .notes
                .iter()
                .any(|n| n.kind == TicketFileNoteKind::EvidenceUnreadable)
        );
    }

    #[tokio::test]
    async fn live_declarations_survive_failed_project_evidence_read() {
        use crate::ticket::files::{FilesSources, TicketFilesSubject, read_ticket_files};
        use crate::ticket::types::TicketId;
        let sources = FilesSources {
            config_dir: Default::default(),
            tasks: Some(ServiceReader::from_published_test_service(
                Arc::new(MockTasks { fail: false }) as Arc<dyn TaskSudoService>,
            )),
            project: ServiceReader::from_published_test_service(crate::project::unavailable_test_service()),
        };
        let ticket = archive().detail.view.ticket;
        let result = read_ticket_files(
            sources,
            TicketFilesSubject::Live(Box::new(ticket)),
            TicketId("ticket".into()),
        )
        .await
        .unwrap();
        assert_eq!(result.files[0].path, "src/a.rs");
        assert!(result.files[0].planned);
        assert!(
            result
                .notes
                .iter()
                .any(|n| n.kind == TicketFileNoteKind::EvidenceUnreadable)
        );
    }

    #[tokio::test]
    async fn live_evidence_survives_failed_declarations_read() {
        use crate::project::{ProjectRequestPayload, ProjectResponse};
        use crate::ticket::files::{FilesSources, TicketFilesSubject, read_ticket_files};
        use crate::ticket::types::TicketId;

        let (service, mut requests) = crate::project::recording_test_service();
        let receiver = tokio::spawn(async move {
            let request = requests.recv().await.unwrap();
            assert!(matches!(
                request.payload,
                ProjectRequestPayload::ReadTicketFileEvidence { .. }
            ));
            let evidence = evidence(vec![change("run", ProjectFileState::Completed, 1)], vec![], vec![]);
            request
                .reply_to
                .send(Ok(ProjectResponse::TicketFileEvidenceRead { evidence }))
                .unwrap();
        });
        let sources = FilesSources {
            config_dir: Default::default(),
            tasks: Some(ServiceReader::from_published_test_service(
                Arc::new(MockTasks { fail: true }) as Arc<dyn TaskSudoService>,
            )),
            project: ServiceReader::from_published_test_service(service),
        };
        let ticket = archive().detail.view.ticket;
        let result = read_ticket_files(
            sources,
            TicketFilesSubject::Live(Box::new(ticket)),
            TicketId("ticket".into()),
        )
        .await
        .unwrap();
        receiver.await.unwrap();
        assert_eq!(result.files.len(), 1);
        assert_eq!(result.files[0].path, "src/a.rs");
        assert!(result.files[0].completed);
        assert!(
            result
                .notes
                .iter()
                .any(|n| n.kind == TicketFileNoteKind::DeclarationsUnavailable)
        );
    }

    async fn composition_fixture() -> (crate::ticket::files::TicketFilesAggregate, Vec<String>, Vec<String>) {
        use crate::ticket::files::{FilesSources, TicketFilesSubject, read_ticket_files};
        use crate::ticket::types::{
            EntryStatus, FinishedStage, SequenceDefinition, SequenceState, StageLandingState, StageWorkspace,
            TicketEntry,
        };
        use crate::utils::{database::open_local_db, migrations::apply_all_migrations};
        use aves::flow::{FlowExecutionId, FlowId};
        use aves::utils::database::connect_database;
        use uuid::Uuid;

        let dir = tempfile::tempdir().unwrap();
        apply_all_migrations(dir.path()).await.unwrap();
        let db = open_local_db(dir.path()).await.unwrap();
        let connection = connect_database(&db).await.unwrap();
        let mut ticket = archive().detail.view.ticket;
        let ids: Vec<_> = (1..=4)
            .map(|n| FlowExecutionId(Uuid::from_u128(n)))
            .collect();
        for (index, id) in ids.iter().enumerate() {
            let flow = FlowId(Uuid::from_u128(100 + index as u128));
            let mut definition = super::task_stage("stage");
            if index == 3
                && let SequenceDefinition::Stage { stage } = &mut definition
            {
                stage.workspace = StageWorkspace::User;
            }
            ticket.entries.push(TicketEntry {
                stage_number: index as u32 + 1,
                definition,
                status: EntryStatus::Finished {
                    outcome: FinishedStage::Completed,
                },
                child_flow_id: Some(flow),
                execution_id: Some(*id),
                session_id: None,
                session_state: None,
                launch_failure: None,
                reopen_reason: None,
                sequence_state: Some(SequenceState {
                    landing: if index == 0 {
                        StageLandingState::Landed {
                            record_location: "record".into(),
                            has_work: true,
                            work_commit: None,
                        }
                    } else {
                        StageLandingState::NotLanded { reason: None }
                    },
                    gate: crate::gate::GateEvaluation::WaitingForWork,
                    handoff_pending: false,
                }),
            });
        }
        connection.execute("INSERT INTO ticket_landing_dispositions (execution_id, ticket_id, stage_number, flow_id, decision, basis, landing_effect) VALUES (?1, 'ticket', 3, ?2, 'discarded', 'gate', 'pending')", (ids[2].to_string(), ticket.entries[2].child_flow_id.unwrap().to_string())).await.unwrap();
        let (service, mut requests) = crate::project::recording_test_service();
        let expected = ids.clone();
        let receiver = tokio::spawn(async move {
            let request = requests.recv().await.unwrap();
            let crate::project::ProjectRequestPayload::ReadTicketFileEvidence { attempts, .. } = request.payload else {
                panic!("expected evidence request")
            };
            let requested = attempts
                .iter()
                .map(|a| a.execution_id.clone())
                .collect::<Vec<_>>();
            let mut old = change("reopened-old", ProjectFileState::Completed, 2);
            old["path"] = json!("src/reopened.rs");
            let mut current = change(&expected[1].to_string(), ProjectFileState::InProgress, 2);
            current["path"] = old["path"].clone();
            current["current_attempt"] = json!(true);
            let evidence = evidence(
                vec![
                    change(&expected[0].to_string(), ProjectFileState::Completed, 1),
                    change(&expected[1].to_string(), ProjectFileState::InProgress, 2),
                    old,
                    current,
                ],
                vec![],
                vec![],
            );
            request
                .reply_to
                .send(Ok(crate::project::ProjectResponse::TicketFileEvidenceRead { evidence }))
                .unwrap();
            requested
        });
        let sources = FilesSources {
            config_dir: dir.path().into(),
            tasks: None,
            project: ServiceReader::from_published_test_service(service),
        };
        let result = read_ticket_files(
            sources,
            TicketFilesSubject::Live(Box::new(ticket)),
            crate::ticket::types::TicketId("ticket".into()),
        )
        .await
        .unwrap();
        let requested = receiver.await.unwrap();
        (result, requested, ids.iter().map(ToString::to_string).collect())
    }

    #[tokio::test]
    async fn composition_requests_only_non_discarded_managed_attempts() {
        let (_, requested, ids) = composition_fixture().await;
        assert_eq!(requested, [ids[0].clone(), ids[1].clone()]);
    }

    #[tokio::test]
    async fn composition_notes_user_workspace_without_recorded_evidence() {
        let (result, _, _) = composition_fixture().await;
        assert!(
            result
                .notes
                .iter()
                .any(|n| n.kind == TicketFileNoteKind::NoRecordedEvidence && n.stage_number == Some(4))
        );
    }

    #[tokio::test]
    async fn composition_orders_same_stage_reopened_attempts() {
        let (result, _, _) = composition_fixture().await;
        assert_eq!(result.files[1].earlier_state, Some(TicketFileState::Completed));
    }

    #[tokio::test]
    async fn composition_orders_accepted_stage_before_later_stage() {
        let (result, _, _) = composition_fixture().await;
        assert_eq!(result.files[0].earlier_state, Some(TicketFileState::Completed));
    }

    #[tokio::test]
    async fn unavailable_archive_keeps_accepted_project_paths() {
        use crate::ticket::files::{FilesSources, TicketFilesSubject, read_ticket_files};
        let (service, mut requests) = crate::project::recording_test_service();
        let receiver = tokio::spawn(async move {
            let request = requests.recv().await.unwrap();
            let crate::project::ProjectRequestPayload::ReadTicketFileEvidence { attempts, .. } = request.payload else {
                panic!("expected evidence request")
            };
            assert!(attempts.is_empty());
            let evidence = evidence(vec![change("accepted", ProjectFileState::Completed, 1)], vec![], vec![]);
            request
                .reply_to
                .send(Ok(crate::project::ProjectResponse::TicketFileEvidenceRead { evidence }))
                .unwrap();
        });
        let ticket = archive().detail.view.ticket;
        let sources = FilesSources {
            config_dir: Default::default(),
            tasks: None,
            project: ServiceReader::from_published_test_service(service),
        };
        let result = read_ticket_files(
            sources,
            TicketFilesSubject::Legacy(Box::new(ticket)),
            crate::ticket::types::TicketId("ticket".into()),
        )
        .await
        .unwrap();
        receiver.await.unwrap();
        assert_eq!(result.files[0].path, "src/a.rs");
        assert!(
            result
                .notes
                .iter()
                .any(|n| n.kind == TicketFileNoteKind::DeclarationsUnavailable)
        );
    }
}
