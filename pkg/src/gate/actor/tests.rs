use super::Actor;
use crate::gate::messages::{GateRequestPayload, GateResponse};
use crate::gate::types::{
    AgentDecision, DecisionKind, DecisionSigner, GateError, SONYA_AUTHORITY_PURPOSE, SonyaActionScope,
    SonyaAuthorityAction, SonyaAuthorityChange, SonyaDenialScope,
};
use crate::utils::database::open_local_db;
use crate::utils::migrations::apply_all_migrations;
use aves::coordination::{PublicKey, SignedBody};
use aves::flow::FlowExecutionId;
use aves::utils::database::connect_database;
use ed25519_dalek::{Signer, SigningKey};
use tokio::sync::mpsc;
use uuid::Uuid;

#[tokio::test]
async fn unlock_candidates_are_bounded_ordered_and_exclude_declines() {
    let dir = tempfile::tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let (_requests, receiver) = mpsc::channel(4);
    let (broadcasts, _events) = mpsc::channel(256);
    let mut actor = Actor::new(dir.path().to_owned(), receiver, broadcasts);
    actor
        .record_decision("declined".into(), 1, DecisionKind::Decline, DecisionSigner::User, None)
        .await
        .unwrap();
    for _ in 0..129 {
        actor
            .record_decision("ticket".into(), 1, DecisionKind::Override, DecisionSigner::User, None)
            .await
            .unwrap();
    }
    let GateResponse::UnlockCandidatesListed { candidates } = actor
        .handle_message(GateRequestPayload::ListUnlockCandidates { after: 0 })
        .await
        .unwrap()
    else {
        panic!("unexpected response")
    };
    assert_eq!(candidates.len(), 128);
    assert!(
        candidates
            .iter()
            .all(|candidate| candidate.3 == DecisionKind::Override)
    );
    let after = candidates.last().unwrap().0;
    let GateResponse::UnlockCandidatesListed { candidates } = actor
        .handle_message(GateRequestPayload::ListUnlockCandidates { after })
        .await
        .unwrap()
    else {
        panic!("unexpected response")
    };
    assert_eq!(candidates.len(), 1);
    assert!(candidates[0].0 > after);
}

async fn actor_in(dir: &tempfile::TempDir) -> Actor {
    apply_all_migrations(dir.path()).await.unwrap();
    let (_requests, receiver) = mpsc::channel(4);
    let (broadcasts, _events) = mpsc::channel(256);
    Actor::new(dir.path().to_owned(), receiver, broadcasts)
}

#[tokio::test]
async fn agent_insert_refuses_denial_added_after_policy_check() {
    let dir = tempfile::tempdir().unwrap();
    let actor = actor_in(&dir).await;
    let database = open_local_db(dir.path()).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    connection.execute("INSERT INTO tickets (id, project_id, title, state, current_stage, shape_path) VALUES ('t', 'p', 't', '\"active\"', 1, '')", ()).await.unwrap();
    actor.set_sonya_general_grant(true).await.unwrap();
    let scope = SonyaActionScope {
        project_id: "p".into(),
        ticket_id: "t".into(),
        stage_number: 1,
    };
    assert!(actor.read_sonya_authority().await.unwrap().permits(&scope));
    actor
        .add_sonya_denial(SonyaDenialScope::Project { project_id: "p".into() })
        .await
        .unwrap();
    assert!(matches!(
        actor
            .record_decision("t".into(), 1, DecisionKind::Override, DecisionSigner::Agent, None)
            .await,
        Err(GateError::AgentNotAuthorized)
    ));
    assert!(actor.list_decisions("t", 1).await.unwrap().is_empty());
}

#[tokio::test]
async fn agent_approval_of_just_do_it_records_override() {
    let dir = tempfile::tempdir().unwrap();
    let mut actor = actor_in(&dir).await;
    let execution_id = FlowExecutionId(Uuid::new_v4());
    let database = open_local_db(dir.path()).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    connection.execute("INSERT INTO tickets (id, project_id, title, state, current_stage, shape_path) VALUES ('t', 'p', 't', '\"active\"', 1, '')", ()).await.unwrap();
    connection.execute("INSERT INTO ticket_stages (ticket_id, stage_number, definition, status, child_flow_id, execution_id, just_do_it) VALUES ('t', 1, '{}', '\"running\"', 'flow', ?1, 1)", (execution_id.to_string(),)).await.unwrap();
    actor.set_sonya_general_grant(true).await.unwrap();
    let response = actor
        .handle_message(GateRequestPayload::AgentDecide {
            ticket_id: "t".into(),
            stage_number: 1,
            execution_id,
            decision: AgentDecision::Approve,
        })
        .await
        .unwrap();
    let GateResponse::GateDecisionRecorded { decision } = response else {
        panic!("unexpected response")
    };
    assert_eq!(decision.kind, DecisionKind::Override);
    assert_eq!(decision.signer, DecisionSigner::Agent);
    assert!(decision.basis.is_none());
}

#[tokio::test]
async fn agent_decisions_require_grant_and_respect_project_denials() {
    let dir = tempfile::tempdir().unwrap();
    let mut actor = actor_in(&dir).await;
    let execution_id = FlowExecutionId(Uuid::new_v4());
    let database = open_local_db(dir.path()).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    connection.execute("INSERT INTO tickets (id, project_id, title, state, current_stage, shape_path) VALUES ('t', 'p', 't', '\"active\"', 1, '')", ()).await.unwrap();
    connection.execute("INSERT INTO ticket_stages (ticket_id, stage_number, definition, status, child_flow_id, execution_id) VALUES ('t', 1, '{}', '\"running\"', 'flow', ?1)", (execution_id.to_string(),)).await.unwrap();
    connection.execute("INSERT INTO flow_completions (execution_id, flow_id, status, completed_at) VALUES (?1, 'flow', 'Succeeded', 1)", (execution_id.to_string(),)).await.unwrap();
    let request = || GateRequestPayload::AgentDecide {
        ticket_id: "t".into(),
        stage_number: 1,
        execution_id,
        decision: AgentDecision::Approve,
    };
    assert!(matches!(
        actor.handle_message(request()).await,
        Err(GateError::AgentNotAuthorized)
    ));
    actor.set_sonya_general_grant(true).await.unwrap();
    actor
        .add_sonya_denial(SonyaDenialScope::Project { project_id: "p".into() })
        .await
        .unwrap();
    assert!(matches!(
        actor.handle_message(request()).await,
        Err(GateError::AgentNotAuthorized)
    ));
    actor
        .remove_sonya_denial(SonyaDenialScope::Project { project_id: "p".into() })
        .await
        .unwrap();
    let GateResponse::GateDecisionRecorded { decision } = actor.handle_message(request()).await.unwrap() else {
        panic!("unexpected response")
    };
    assert_eq!(decision.signer, DecisionSigner::Agent);
    assert_eq!(decision.kind, DecisionKind::Approval);
    assert_eq!(
        actor.list_decisions("t", 1).await.unwrap()[0].signer,
        DecisionSigner::Agent
    );
    let GateResponse::UnlockCandidatesListed { candidates } = actor
        .handle_message(GateRequestPayload::ListUnlockCandidates { after: 0 })
        .await
        .unwrap()
    else {
        panic!("unexpected response")
    };
    assert!(candidates.is_empty());
    let GateResponse::GateDecisionRecorded { decision } = actor
        .handle_message(GateRequestPayload::OverrideGate {
            ticket_id: "t".into(),
            stage_number: 1,
        })
        .await
        .unwrap()
    else {
        panic!("unexpected response")
    };
    assert_eq!(decision.signer, DecisionSigner::User);
}

async fn permitted(actor: &mut Actor, project_id: &str, ticket_id: &str, stage_number: u32) -> bool {
    let scope = SonyaActionScope {
        project_id: project_id.into(),
        ticket_id: ticket_id.into(),
        stage_number,
    };
    match actor
        .handle_message(GateRequestPayload::EvaluateSonyaAuthority { scope })
        .await
        .unwrap()
    {
        GateResponse::SonyaAuthorityEvaluated { permitted } => permitted,
        other => panic!("unexpected response: {other:?}"),
    }
}

#[tokio::test]
async fn sonya_authority_storage_needs_general_grant_and_any_applicable_denial_wins() {
    let dir = tempfile::tempdir().unwrap();
    let mut actor = actor_in(&dir).await;

    // Absent general grant denies everything.
    assert!(!permitted(&mut actor, "project-a", "ticket-a", 2).await);

    actor.set_sonya_general_grant(true).await.unwrap();
    assert!(actor.read_sonya_authority().await.unwrap().general_grant);
    assert!(permitted(&mut actor, "project-a", "ticket-a", 2).await);

    // Flow denial applies only to its own stage.
    actor
        .add_sonya_denial(SonyaDenialScope::Flow {
            ticket_id: "ticket-a".into(),
            stage_number: 2,
        })
        .await
        .unwrap();
    assert!(!permitted(&mut actor, "project-a", "ticket-a", 2).await);
    assert!(permitted(&mut actor, "project-a", "ticket-a", 3).await);

    // Project denial covers every ticket in that project.
    actor
        .add_sonya_denial(SonyaDenialScope::Project {
            project_id: "project-a".into(),
        })
        .await
        .unwrap();
    assert!(!permitted(&mut actor, "project-a", "ticket-b", 1).await);
    assert!(permitted(&mut actor, "project-c", "ticket-b", 1).await);

    // Ticket denial covers every stage of that ticket.
    actor
        .add_sonya_denial(SonyaDenialScope::Ticket {
            ticket_id: "ticket-d".into(),
        })
        .await
        .unwrap();
    assert!(!permitted(&mut actor, "project-c", "ticket-d", 5).await);

    // Removing a revocation restores only what it covered.
    actor
        .remove_sonya_denial(SonyaDenialScope::Project {
            project_id: "project-a".into(),
        })
        .await
        .unwrap();
    assert!(permitted(&mut actor, "project-a", "ticket-b", 1).await);
    assert!(!permitted(&mut actor, "project-a", "ticket-a", 2).await);

    let authority = actor.read_sonya_authority().await.unwrap();
    assert!(authority.general_grant);
    assert_eq!(authority.denials.len(), 2);

    actor.set_sonya_general_grant(false).await.unwrap();
    assert!(!actor.read_sonya_authority().await.unwrap().general_grant);
    assert!(!permitted(&mut actor, "project-a", "ticket-b", 1).await);
}

#[tokio::test]
async fn sonya_policy_service_writes_fail_closed_and_leave_storage_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let mut actor = actor_in(&dir).await;
    actor.set_sonya_general_grant(true).await.unwrap();
    actor
        .add_sonya_denial(SonyaDenialScope::Flow {
            ticket_id: "ticket-a".into(),
            stage_number: 2,
        })
        .await
        .unwrap();
    let before = actor.read_sonya_authority().await.unwrap();

    let refused_grant = actor
        .handle_message(GateRequestPayload::SetSonyaGeneralGrant {
            granted: false,
            authorization: signed(SonyaAuthorityAction::SetGeneralGrant { granted: false }, Uuid::new_v4()),
        })
        .await
        .unwrap_err();
    assert!(matches!(refused_grant, GateError::SonyaAuthorizationUnavailable));

    let refused_add = actor
        .handle_message(GateRequestPayload::AddSonyaDenial {
            scope: SonyaDenialScope::Project {
                project_id: "project-c".into(),
            },
            authorization: signed(
                SonyaAuthorityAction::AddDenial {
                    scope: SonyaDenialScope::Project {
                        project_id: "project-c".into(),
                    },
                },
                Uuid::new_v4(),
            ),
        })
        .await
        .unwrap_err();
    assert!(matches!(refused_add, GateError::SonyaAuthorizationUnavailable));

    let refused_remove = actor
        .handle_message(GateRequestPayload::RemoveSonyaDenial {
            scope: SonyaDenialScope::Flow {
                ticket_id: "ticket-a".into(),
                stage_number: 2,
            },
            authorization: signed(
                SonyaAuthorityAction::RemoveDenial {
                    scope: SonyaDenialScope::Flow {
                        ticket_id: "ticket-a".into(),
                        stage_number: 2,
                    },
                },
                Uuid::new_v4(),
            ),
        })
        .await
        .unwrap_err();
    assert!(matches!(refused_remove, GateError::SonyaAuthorizationUnavailable));

    // Storage is byte-for-byte the same authority after every refused write.
    let after = actor.read_sonya_authority().await.unwrap();
    assert_eq!(before, after);
    assert!(!permitted(&mut actor, "project-a", "ticket-a", 2).await);
    assert!(permitted(&mut actor, "project-c", "ticket-b", 1).await);
}

fn signed(action: SonyaAuthorityAction, request_id: Uuid) -> SignedBody<SonyaAuthorityChange> {
    let key = SigningKey::from_bytes(&[7; 32]);
    let body = SonyaAuthorityChange { request_id, action };
    let mut preimage = Vec::from(SONYA_AUTHORITY_PURPOSE.as_bytes());
    serde_json::to_writer(&mut preimage, &body).unwrap();
    SignedBody {
        body,
        signer: PublicKey(key.verifying_key().to_bytes()),
        sig: key.sign(&preimage).to_bytes(),
    }
}

#[test]
fn authority_signature_rejects_wrong_root_and_action() {
    let action = SonyaAuthorityAction::SetGeneralGrant { granted: true };
    let authorization = signed(action.clone(), Uuid::new_v4());
    let root = SigningKey::from_bytes(&[7; 32]).verifying_key().to_bytes();
    assert!(super::verify_sonya_authorization(&action, &authorization, root).is_ok());
    assert!(super::verify_sonya_authorization(&action, &authorization, [8; 32]).is_err());
    assert!(
        super::verify_sonya_authorization(
            &SonyaAuthorityAction::SetGeneralGrant { granted: false },
            &authorization,
            root
        )
        .is_err()
    );
}

#[tokio::test]
async fn authority_nonce_replay_does_not_restore_a_revoked_grant() {
    let dir = tempfile::tempdir().unwrap();
    let actor = actor_in(&dir).await;
    let id = Uuid::new_v4();
    let grant = SonyaAuthorityChange {
        request_id: id,
        action: SonyaAuthorityAction::SetGeneralGrant { granted: true },
    };
    actor.persist_sonya_change(&grant).await.unwrap();
    actor
        .persist_sonya_change(&SonyaAuthorityChange {
            request_id: Uuid::new_v4(),
            action: SonyaAuthorityAction::SetGeneralGrant { granted: false },
        })
        .await
        .unwrap();
    actor.persist_sonya_change(&grant).await.unwrap();
    assert!(!actor.read_sonya_authority().await.unwrap().general_grant);
    let conflict = SonyaAuthorityChange {
        request_id: id,
        action: SonyaAuthorityAction::SetGeneralGrant { granted: false },
    };
    assert!(actor.persist_sonya_change(&conflict).await.is_err());
}

#[tokio::test]
async fn sonya_denial_storage_rejects_empty_identifiers_and_zero_stage() {
    let dir = tempfile::tempdir().unwrap();
    let actor = actor_in(&dir).await;

    let empty = actor
        .add_sonya_denial(SonyaDenialScope::Project {
            project_id: "  ".into(),
        })
        .await
        .unwrap_err();
    assert!(matches!(empty, GateError::SonyaScopeInvalid));

    let zero_stage = actor
        .add_sonya_denial(SonyaDenialScope::Flow {
            ticket_id: "ticket-a".into(),
            stage_number: 0,
        })
        .await
        .unwrap_err();
    assert!(matches!(zero_stage, GateError::InvalidStageNumber));
}
