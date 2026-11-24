use super::Actor;
use crate::gate::messages::{GateRequestPayload, GateResponse};
use crate::gate::types::{DecisionKind, DecisionSigner};
use crate::utils::migrations::apply_all_migrations;
use tokio::sync::mpsc;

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
