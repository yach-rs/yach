use corv::DiscussSessionId;
use serde_json::{Value, from_value, to_value};
use tempfile::tempdir;
use tokio::sync::mpsc;

use super::Actor;
use crate::ticket::ProjectId;
use crate::user::messages::{UserRequestPayload, UserResponse};
use crate::user::types::{BillNumber, FirstTouch, UserError, ViewKey};
use crate::utils::migrations::apply_all_migrations;

#[test]
fn approval_is_unconditional_and_only_marked_override_qualifies() {
    use crate::gate::DecisionKind;
    assert!(super::qualifies(DecisionKind::Approval, false));
    assert!(super::qualifies(DecisionKind::Override, true));
    assert!(!super::qualifies(DecisionKind::Override, false));
    assert!(!super::qualifies(DecisionKind::Decline, true));
}

#[tokio::test]
async fn first_bill_two_is_durable_and_does_not_invent_identity() {
    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let (_tx, rx) = mpsc::channel(4);
    let (broadcast, mut events) = mpsc::channel(32);
    let mut actor = Actor::new(dir.path().to_owned(), rx, broadcast);
    let grant = UserRequestPayload::GrantUnlock {
        bill: BillNumber::Bill02s,
        reason: "Ready to shape".into(),
    };
    actor.handle_message(grant.clone()).await.unwrap();
    actor.handle_message(grant).await.unwrap();
    assert!(matches!(
        events.recv().await,
        Some(crate::user::UserBroadcast::StateChanged)
    ));
    assert!(matches!(
        events.recv().await,
        Some(crate::user::UserBroadcast::UnlockChanged { .. })
    ));
    assert!(events.try_recv().is_err());
    let UserResponse::UserStateRead { state } = actor
        .handle_message(UserRequestPayload::GetUserState)
        .await
        .unwrap()
    else {
        panic!("unexpected response")
    };
    assert!(state.unlocked_views.contains(&ViewKey::Now));
    assert!(state.unlocked_views.contains(&ViewKey::Context));
    assert_eq!(state.bills.len(), 1);
    assert!(!state.identity_collected);
    assert_eq!(state.display_name, None);
}

#[tokio::test]
async fn configured_connected_and_finished_are_independent() {
    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let (_tx, rx) = mpsc::channel(4);
    let (broadcast, _events) = mpsc::channel(32);
    let mut actor = Actor::new(dir.path().to_owned(), rx, broadcast);
    let UserResponse::UserStateChanged { state } = actor
        .handle_message(UserRequestPayload::RecordExistingProfile)
        .await
        .unwrap()
    else {
        panic!("unexpected response")
    };
    assert!(state.first_touch.existing_profile_observed);
    assert!(!state.first_touch.provider_connected);
    assert!(!state.first_touch.finished);
    assert_eq!(state.first_touch.welcome_session_id, None);
}

#[tokio::test]
async fn celebration_and_first_touch_survive_actor_recreation() {
    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let (_tx, rx) = mpsc::channel(4);
    let (broadcast, _events) = mpsc::channel(32);
    let mut actor = Actor::new(dir.path().to_owned(), rx, broadcast);
    actor
        .handle_message(UserRequestPayload::SetIdentity {
            display_name: "Ada".into(),
            avatar_letter: "A".into(),
        })
        .await
        .unwrap();
    let session = DiscussSessionId::new();
    actor
        .handle_message(UserRequestPayload::SelectFirstTouchProvider {
            provider: "provider".into(),
        })
        .await
        .unwrap();
    actor
        .handle_message(UserRequestPayload::RecordWelcomeSession {
            provider: "provider".into(),
            welcome_session_id: session,
        })
        .await
        .unwrap();
    actor
        .handle_message(UserRequestPayload::RecordProviderConnected {
            provider: "provider".into(),
            welcome_session_id: session,
        })
        .await
        .unwrap();
    let project_id = ProjectId("project".into());
    actor
        .handle_message(UserRequestPayload::RecordFirstTouchProject {
            project_id: project_id.clone(),
        })
        .await
        .unwrap();
    actor
        .handle_message(UserRequestPayload::FinishFirstTouch {
            provider: "provider".into(),
            welcome_session_id: session,
            project_id,
        })
        .await
        .unwrap();
    actor
        .handle_message(UserRequestPayload::GrantUnlock {
            bill: BillNumber::Bill01,
            reason: "Approved".into(),
        })
        .await
        .unwrap();
    actor
        .handle_message(UserRequestPayload::MarkCelebrationShown {
            bill: BillNumber::Bill01,
        })
        .await
        .unwrap();
    drop(actor);
    let (_tx, rx) = mpsc::channel(4);
    let (broadcast, _events) = mpsc::channel(32);
    let mut reopened = Actor::new(dir.path().to_owned(), rx, broadcast);
    let UserResponse::UserStateRead { state } = reopened
        .handle_message(UserRequestPayload::GetUserState)
        .await
        .unwrap()
    else {
        panic!("unexpected response")
    };
    assert_eq!(state.display_name.as_deref(), Some("Ada"));
    assert!(state.identity_collected);
    assert_eq!(state.first_touch.welcome_session_id, Some(session));
    assert!(state.first_touch.provider_connected);
    assert!(state.first_touch.finished);
    assert!(state.bills[0].celebration_shown);
}

#[tokio::test]
async fn welcome_and_connection_reject_stale_provider_and_session() {
    let dir = tempdir().unwrap();
    apply_all_migrations(dir.path()).await.unwrap();
    let (_tx, rx) = mpsc::channel(4);
    let (broadcast, _events) = mpsc::channel(32);
    let mut actor = Actor::new(dir.path().to_owned(), rx, broadcast);
    let first = DiscussSessionId::new();
    let second = DiscussSessionId::new();
    actor
        .handle_message(UserRequestPayload::SelectFirstTouchProvider { provider: "a".into() })
        .await
        .unwrap();
    let UserResponse::UserStateChanged { state } = actor
        .handle_message(UserRequestPayload::RecordWelcomeSession {
            provider: "a".into(),
            welcome_session_id: first,
        })
        .await
        .unwrap()
    else {
        panic!("unexpected response")
    };
    assert!(!state.first_touch.provider_connected);
    assert_eq!(state.first_touch.welcome_session_id, Some(first));
    assert!(matches!(
        actor
            .handle_message(UserRequestPayload::FinishFirstTouch {
                provider: "a".into(),
                welcome_session_id: first,
                project_id: ProjectId("project".into())
            })
            .await,
        Err(UserError::FirstTouchStale)
    ));
    assert!(matches!(
        actor
            .handle_message(UserRequestPayload::RecordProviderConnected {
                provider: "a".into(),
                welcome_session_id: second
            })
            .await,
        Err(UserError::FirstTouchStale)
    ));
    assert!(matches!(
        actor
            .handle_message(UserRequestPayload::RecordProviderConnected {
                provider: "b".into(),
                welcome_session_id: first
            })
            .await,
        Err(UserError::FirstTouchStale)
    ));
    actor
        .handle_message(UserRequestPayload::RecordProviderConnected {
            provider: "a".into(),
            welcome_session_id: first,
        })
        .await
        .unwrap();
    let project_id = ProjectId("project".into());
    actor
        .handle_message(UserRequestPayload::RecordFirstTouchProject {
            project_id: project_id.clone(),
        })
        .await
        .unwrap();
    assert!(matches!(
        actor
            .handle_message(UserRequestPayload::FinishFirstTouch {
                provider: "a".into(),
                welcome_session_id: first,
                project_id: project_id.clone()
            })
            .await,
        Err(UserError::FirstTouchStale)
    ));
    actor
        .handle_message(UserRequestPayload::SetIdentity {
            display_name: "Ada".into(),
            avatar_letter: "A".into(),
        })
        .await
        .unwrap();
    let finish = UserRequestPayload::FinishFirstTouch {
        provider: "a".into(),
        welcome_session_id: first,
        project_id: project_id.clone(),
    };
    assert!(matches!(
        actor
            .handle_message(UserRequestPayload::FinishFirstTouch {
                provider: "b".into(),
                welcome_session_id: first,
                project_id: project_id.clone()
            })
            .await,
        Err(UserError::FirstTouchStale)
    ));
    assert!(matches!(
        actor
            .handle_message(UserRequestPayload::FinishFirstTouch {
                provider: "a".into(),
                welcome_session_id: second,
                project_id: project_id.clone()
            })
            .await,
        Err(UserError::FirstTouchStale)
    ));
    assert!(matches!(
        actor
            .handle_message(UserRequestPayload::FinishFirstTouch {
                provider: "a".into(),
                welcome_session_id: first,
                project_id: ProjectId("other".into())
            })
            .await,
        Err(UserError::FirstTouchStale)
    ));
    actor.handle_message(finish).await.unwrap();
    let UserResponse::UserStateChanged { state } = actor
        .handle_message(UserRequestPayload::SelectFirstTouchProvider { provider: "b".into() })
        .await
        .unwrap()
    else {
        panic!("unexpected response")
    };
    assert!(!state.first_touch.provider_connected);
    assert_eq!(state.first_touch.welcome_session_id, None);
    assert!(state.first_touch.finished);
    assert!(matches!(
        actor
            .handle_message(UserRequestPayload::RecordWelcomeSession {
                provider: "a".into(),
                welcome_session_id: first
            })
            .await,
        Err(UserError::FirstTouchStale)
    ));
    assert!(matches!(
        actor
            .handle_message(UserRequestPayload::RecordProviderConnected {
                provider: "a".into(),
                welcome_session_id: first
            })
            .await,
        Err(UserError::FirstTouchStale)
    ));
    let UserResponse::UserStateRead { state } = actor
        .handle_message(UserRequestPayload::GetUserState)
        .await
        .unwrap()
    else {
        panic!("unexpected response")
    };
    assert_eq!(state.first_touch.selected_provider.as_deref(), Some("b"));
    assert_eq!(state.first_touch.welcome_session_id, None);
    assert!(!state.first_touch.provider_connected);
    assert!(state.first_touch.finished);
}

#[test]
fn malformed_stored_welcome_identity_is_rejected_at_deserialization() {
    let session = DiscussSessionId::new();
    let stored = FirstTouch {
        welcome_session_id: Some(session),
        ..Default::default()
    };
    let value = to_value(&stored).unwrap();
    assert_eq!(from_value::<FirstTouch>(value.clone()).unwrap(), stored);
    let mut malformed = value;
    malformed["welcome_session_id"] = Value::String("not-a-uuid".into());
    assert!(from_value::<FirstTouch>(malformed).is_err());
}
