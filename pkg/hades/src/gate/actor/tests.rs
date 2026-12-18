use super::Actor;
use crate::gate::messages::{GateRequestPayload, GateResponse};
use crate::gate::types::{DecisionKind, DecisionSigner};
use crate::utils::migrations::apply_all_migrations;
use tokio::sync::mpsc;

#[tokio::test]
async fn debate_binding_actor_reserves_progresses_and_rejects_mismatched_correlation() {
    use crate::gate::{
        DebateBindingLookup, DebateBindingState, DebateBindingWrite, DebateChildCorrelation, DebateLaunchState,
        DebateOutcomeRecord, FrozenRoster, GateError, GatePolicySelection, StageOutcomeEvidence, StageRunBasis,
    };
    use aves::flow::{FlowExecutionId, FlowId, NodeExecutionId};
    use uuid::Uuid;

    let dir = tempfile::tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let (_sender, receiver) = mpsc::channel(4);
    let (broadcasts, _events) = mpsc::channel(32);
    let actor = Actor::new(dir.path().to_owned(), receiver, broadcasts);
    let execution = FlowExecutionId(Uuid::new_v4());
    let parent = FlowId(Uuid::new_v4());
    let child = FlowId(Uuid::new_v4());
    let selection = GatePolicySelection::Quorum {
        policy_id: "missing".into(),
        question: None,
        policy: None,
    };
    actor
        .evaluate(
            "project".into(),
            selection,
            StageOutcomeEvidence {
                ticket_id: "ticket".into(),
                stage_number: 1,
                run: StageRunBasis::Execution {
                    flow_id: parent,
                    execution_id: execution,
                },
                flow_completed: true,
            },
        )
        .await
        .unwrap();
    let reserve = DebateBindingWrite::Reserve {
        flow_id: child,
        node_id: "node".into(),
        roster: FrozenRoster {
            roles: vec![],
            members: vec![],
        },
    };
    let write = |write| actor.record_debate_binding("ticket".into(), 1, execution, write);
    let first = write(reserve.clone()).await.unwrap();
    assert_eq!(first.state, DebateBindingState::Reserved);
    assert_eq!(write(reserve).await.unwrap(), first);
    assert_eq!(
        actor
            .read_debate_binding(DebateBindingLookup::Flow { flow_id: child })
            .await
            .unwrap(),
        Some(first)
    );
    assert_eq!(
        write(DebateBindingWrite::State {
            state: DebateLaunchState::Started
        })
        .await
        .unwrap()
        .state,
        DebateBindingState::Started
    );
    let correlation = DebateChildCorrelation {
        flow_id: child,
        flow_execution_id: FlowExecutionId(Uuid::new_v4()),
        node_execution_id: NodeExecutionId(Uuid::new_v4()),
        node_id: "node".into(),
    };
    let mut wrong = correlation.clone();
    wrong.node_id = "wrong".into();
    assert!(matches!(
        write(DebateBindingWrite::Bound {
            correlation: wrong,
            room_id: "room".into(),
            participants: vec![]
        })
        .await,
        Err(GateError::BasisMismatch)
    ));
    let bound = write(DebateBindingWrite::Bound {
        correlation: correlation.clone(),
        room_id: "room".into(),
        participants: vec![],
    })
    .await
    .unwrap();
    assert_eq!(bound.state, DebateBindingState::Bound);
    let outcome = DebateOutcomeRecord::Cancelled;
    let terminal = write(DebateBindingWrite::Outcome { correlation, outcome })
        .await
        .unwrap();
    assert_eq!(terminal.state, DebateBindingState::Terminal);
    assert!(terminal.evidence_stored);
    assert_eq!(
        write(DebateBindingWrite::State {
            state: DebateLaunchState::Started
        })
        .await
        .unwrap()
        .state,
        DebateBindingState::Terminal
    );
}

#[tokio::test]
async fn debate_binding_actor_holds_missing_legacy_policy_without_outcome() {
    use crate::gate::{
        DebateBindingLookup, DebateBindingState, DebateBindingWrite, DebateBlockReason, FrozenRoster, GateEvaluation,
        GatePolicySelection, StageOutcomeEvidence, StageRunBasis,
    };
    use aves::flow::{FlowExecutionId, FlowId};
    use uuid::Uuid;

    let dir = tempfile::tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let (_sender, receiver) = mpsc::channel(4);
    let (broadcasts, _events) = mpsc::channel(32);
    let actor = Actor::new(dir.path().to_owned(), receiver, broadcasts);
    let execution = FlowExecutionId(Uuid::new_v4());
    let selection = GatePolicySelection::Quorum {
        policy_id: "missing".into(),
        question: None,
        policy: None,
    };
    let evidence = StageOutcomeEvidence {
        ticket_id: "ticket".into(),
        stage_number: 1,
        run: StageRunBasis::Execution {
            flow_id: FlowId(Uuid::new_v4()),
            execution_id: execution,
        },
        flow_completed: true,
    };
    actor
        .evaluate("project".into(), selection.clone(), evidence.clone())
        .await
        .unwrap();
    actor
        .record_debate_binding(
            "ticket".into(),
            1,
            execution,
            DebateBindingWrite::Reserve {
                flow_id: FlowId(Uuid::new_v4()),
                node_id: "node".into(),
                roster: FrozenRoster {
                    roles: vec![],
                    members: vec![],
                },
            },
        )
        .await
        .unwrap();
    let held = actor
        .record_debate_binding(
            "ticket".into(),
            1,
            execution,
            DebateBindingWrite::Blocked {
                reason: DebateBlockReason::NoFocusingQuestion,
            },
        )
        .await
        .unwrap();
    assert_eq!(held.state, DebateBindingState::Blocked);
    assert_eq!(held.block_reason, Some(DebateBlockReason::NoFocusingQuestion));
    assert!(held.room_id.is_none() && !held.evidence_stored);
    assert_eq!(
        actor
            .read_debate_binding(DebateBindingLookup::Correlation {
                ticket_id: "ticket".into(),
                stage_number: 1,
                execution_id: execution
            })
            .await
            .unwrap(),
        Some(held)
    );
    assert_eq!(
        actor
            .evaluate("project".into(), selection, evidence)
            .await
            .unwrap(),
        GateEvaluation::Blocked
    );
}

#[tokio::test]
async fn quorum_binding_controls_blocking_without_votes() {
    use crate::gate::policy::{
        CombinationMode, GateIdentity, GatePolicySelection, QuorumPolicy, QuorumRule, RoleScope,
    };
    use crate::gate::types::{
        FrozenMember, FrozenRole, FrozenRoster, GateEvaluation, StageOutcomeEvidence, StageRunBasis,
    };
    use crate::utils::database::open_local_db;
    use aves::flow::{FlowExecutionId, FlowId};
    use aves::utils::database::connect_database;
    use uuid::Uuid;

    let dir = tempfile::tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let database = open_local_db(dir.path()).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    let flow = FlowId(Uuid::new_v4());
    let execution = FlowExecutionId(Uuid::new_v4());
    let selection = GatePolicySelection::Quorum {
        policy_id: "policy".into(),
        question: Some("Question?".into()),
        policy: Some(Box::new(QuorumPolicy {
            id: "policy".into(),
            scope: RoleScope::Global,
            mode: CombinationMode::And,
            revision: 1,
            rules: vec![QuorumRule {
                role_id: "reviewer".into(),
                required_approvals: 1,
            }],
        })),
    };
    let evidence = StageOutcomeEvidence {
        ticket_id: "ticket".into(),
        stage_number: 1,
        run: StageRunBasis::Execution {
            flow_id: flow,
            execution_id: execution,
        },
        flow_completed: true,
    };
    assert_eq!(
        Actor::evaluate_on(&connection, "project".into(), selection.clone(), evidence.clone())
            .await
            .unwrap(),
        GateEvaluation::WaitingForApproval
    );
    let (_sender, receiver) = mpsc::channel(4);
    let (broadcasts, _events) = mpsc::channel(16);
    let mut actor = Actor::new(dir.path().to_owned(), receiver, broadcasts);
    let result = actor
        .handle_message(GateRequestPayload::CastUserVote {
            ticket_id: "ticket".into(),
            stage_number: 1,
            execution_id: execution,
            decision: crate::gate::types::VoteDecision::Yes,
            reason: None,
        })
        .await;
    assert!(matches!(result, Err(crate::gate::types::GateError::QuorumVoteRefused)));
    let result = actor
        .handle_message(GateRequestPayload::RecordReviewVote {
            ticket_id: "ticket".into(),
            stage_number: 1,
            execution_id: execution,
            decision: crate::gate::types::VoteDecision::Yes,
            request_correlation: "review".into(),
            decided_at: 1,
        })
        .await;
    assert!(matches!(result, Err(crate::gate::types::GateError::QuorumVoteRefused)));
    let result = actor
        .handle_message(GateRequestPayload::AttributedAgentVote {
            ticket_id: "ticket".into(),
            stage_number: 1,
            execution_id: execution,
            decision: crate::gate::types::VoteDecision::Yes,
            reason: None,
            attribution: crate::gate::types::VoteAttribution {
                discuss_session_id: "session".into(),
                agent_provider: "provider".into(),
                agent_name: "agent".into(),
                node_execution_id: None,
            },
        })
        .await;
    assert!(matches!(result, Err(crate::gate::types::GateError::QuorumVoteRefused)));
    let mut rows = connection
        .query("SELECT COUNT(*) FROM gate_votes", ())
        .await
        .unwrap();
    assert_eq!(rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(), 0);
    drop(rows);
    connection.execute("INSERT INTO gate_votes (vote_id, ticket_id, stage_number, execution_id, identity_kind, decision, recorded_at) VALUES ('old', 'ticket', 1, ?1, 'user', 'yes', 1)", (execution.to_string(),)).await.unwrap();
    assert_eq!(
        Actor::evaluate_on(&connection, "project".into(), selection.clone(), evidence.clone())
            .await
            .unwrap(),
        GateEvaluation::WaitingForApproval
    );
    let roster = FrozenRoster {
        members: vec![FrozenMember {
            identity: GateIdentity::User,
            role_ids: vec!["reviewer".into()],
            label: "Reviewer".into(),
        }],
        roles: vec![FrozenRole {
            role_id: "reviewer".into(),
            scope: RoleScope::Global,
        }],
    };
    connection.execute("INSERT INTO gate_debate_bindings (ticket_id, stage_number, execution_id, flow_id, node_id, definition_json, roster_json, state, created_at, updated_at) VALUES (?1, 1, ?2, ?3, 'node', ?4, ?5, 'reserved', 0, 0)",
        ("ticket", execution.to_string(), flow.to_string(), serde_json::to_string(&selection).unwrap(), serde_json::to_string(&roster).unwrap())).await.unwrap();
    for state in ["reserved", "launch_unknown", "started", "bound"] {
        connection
            .execute("UPDATE gate_debate_bindings SET state = ?1", (state,))
            .await
            .unwrap();
        assert_eq!(
            Actor::evaluate_on(&connection, "project".into(), selection.clone(), evidence.clone())
                .await
                .unwrap(),
            GateEvaluation::WaitingForApproval
        );
    }
    connection
        .execute("UPDATE gate_debate_bindings SET state = 'blocked'", ())
        .await
        .unwrap();
    assert_eq!(
        Actor::evaluate_on(&connection, "project".into(), selection.clone(), evidence.clone())
            .await
            .unwrap(),
        GateEvaluation::Blocked
    );
    let no_consensus = serde_json::to_string(&crate::gate::DebateOutcomeRecord::NoConsensus {
        reason: "ended".into(),
        end_kind: "user_ended".into(),
    })
    .unwrap();
    connection
        .execute(
            "UPDATE gate_debate_bindings SET state = 'terminal', outcome_kind = 'no_consensus', outcome_json = ?1",
            (no_consensus,),
        )
        .await
        .unwrap();
    assert_eq!(
        Actor::evaluate_on(&connection, "project".into(), selection.clone(), evidence.clone())
            .await
            .unwrap(),
        GateEvaluation::Blocked
    );
    assert_eq!(
        actor
            .verify_debate("ticket".into(), 1, execution)
            .await
            .unwrap(),
        GateEvaluation::Blocked
    );
    let empty = FrozenRoster {
        members: vec![],
        roles: roster.roles,
    };
    connection
        .execute(
            "UPDATE gate_debate_bindings SET outcome_kind = NULL, outcome_json = NULL, roster_json = ?1",
            (serde_json::to_string(&empty).unwrap(),),
        )
        .await
        .unwrap();
    assert_eq!(
        Actor::evaluate_on(&connection, "project".into(), selection, evidence)
            .await
            .unwrap(),
        GateEvaluation::Blocked
    );

    let user_evidence = StageOutcomeEvidence {
        ticket_id: "user-ticket".into(),
        stage_number: 1,
        run: StageRunBasis::Execution {
            flow_id: flow,
            execution_id: execution,
        },
        flow_completed: true,
    };
    assert_eq!(
        Actor::evaluate_on(
            &connection,
            "project".into(),
            GatePolicySelection::UserOpen,
            user_evidence.clone()
        )
        .await
        .unwrap(),
        GateEvaluation::WaitingForApproval
    );
    actor
        .handle_message(GateRequestPayload::CastUserVote {
            ticket_id: "user-ticket".into(),
            stage_number: 1,
            execution_id: execution,
            decision: crate::gate::types::VoteDecision::Yes,
            reason: None,
        })
        .await
        .unwrap();
    assert_eq!(
        Actor::evaluate_on(
            &connection,
            "project".into(),
            GatePolicySelection::UserOpen,
            user_evidence
        )
        .await
        .unwrap(),
        GateEvaluation::Open
    );
}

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
