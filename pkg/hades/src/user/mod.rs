mod actor;
mod domain;
mod handle;
mod messages;
mod types;

use std::path::Path;

use aves::auth::MachineIssuerId;
use aves::coordination::UserId;
use aves::utils::database::connect_database;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::enclave::certificates::PairingProfile;
use crate::utils::database::open_local_db;
use types::FirstTouch;

#[cfg(any(test, feature = "test-support"))]
pub use messages::{UserRequest, UserRequestPayload, UserResponse};

pub(crate) use actor::{normalize_image, read_avatar_file};
pub(crate) use domain::LocalSonyaProjectId;
pub use domain::{UserDomain, UserSudoService};
pub use messages::ClearPendingProfileImportInput;
pub use messages::SavedResponseCreatedOutput;
pub use messages::dispatch_get_user_state;
pub use messages::{FinishFirstTouchInput, RecordExistingProfileInput, RecordProviderConnectedInput};
pub use messages::{GetUserPublicIdentityInput, dispatch_get_user_public_identity};
#[cfg(feature = "qa")]
pub use messages::{GrantEverythingInput, dispatch_grant_everything};
pub use messages::{ReadPersonalChainStateInput, dispatch_read_personal_chain_state};
pub use messages::{
    ReadPersonalValidatorsInput, SetPersonalValidatorsInput, dispatch_read_personal_validators,
    dispatch_set_personal_validators,
};
// --- bill evidence (subtask 14) ---
pub(crate) use messages::AwardRoomBillInput;
pub use messages::{ClearFirstTouchProjectFailureInput, RecordFirstTouchProjectFailureInput};
pub use messages::{
    CreateSavedResponseInput, DeleteSavedResponseInput, ListSavedResponsesInput, UpdateSavedResponseInput,
    dispatch_create_saved_response, dispatch_delete_saved_response, dispatch_list_saved_responses,
    dispatch_update_saved_response,
};
pub use messages::{
    CreateStickyNoteInput, DeleteStickyNoteInput, ListStickyNotesInput, UpdateStickyNoteInput,
    dispatch_create_sticky_note, dispatch_delete_sticky_note, dispatch_list_sticky_notes, dispatch_update_sticky_note,
};
pub use messages::{
    FailHelloWorldCueInput, FirstTouchTaskContextReadOutput, HelloWorldCueReadOutput, ReadFirstTouchTaskContextInput,
    ReadHelloWorldCueInput, RecordHelloWorldCueInput, ResolveHelloWorldCueInput,
};
pub use messages::{GetUserStateInput, MarkCelebrationShownInput, MarkViewVisitedInput};
pub use messages::{ReadLocalAvatarInput, SetLocalAvatarInput, dispatch_read_local_avatar};
pub use messages::{RecordFirstTouchProjectInput, dispatch_record_first_touch_project};
pub use messages::{RecordWelcomeSessionInput, dispatch_record_welcome_session};
pub use messages::{SelectFirstTouchProviderInput, dispatch_select_first_touch_provider};
pub use messages::{UserBroadcast, user_operation_descriptors_with_root_error};
pub use messages::{dispatch_finish_first_touch, dispatch_record_existing_profile, dispatch_record_provider_connected};
pub use types::{
    Bill, BillNumber, BillScene, HelloWorldCueState, PersonalChainPendingReason, PersonalChainState,
    PersonalValidatorRoster, PersonalValidatorSubmissionState, PersonalValidatorUpdate, UserError, UserPublicIdentity,
    UserState, ViewKey, WorkshopRoom,
};
pub use types::{CreateResponse, Researcher, ResponseSourceSession, SavedResponse, UpdateResponse};
pub use types::{CreateStickyNote, StickyNote, StickyNoteId, UpdateStickyNote};

const READ_SQL: &str = include_str!("queries/read.sql");
const WRITE_SQL: &str = include_str!("queries/write.sql");
const ADOPTION_RESET_SQL: &str = include_str!("queries/adoption_reset.sql");
const LIST_RESPONSES_SQL: &str = include_str!("queries/list_responses.sql");
const INSERT_RESPONSE_SQL: &str = include_str!("queries/insert_response.sql");
const UPDATE_RESPONSE_SQL: &str = include_str!("queries/update_response.sql");
const DELETE_RESPONSE_SQL: &str = include_str!("queries/delete_response.sql");
const LIST_STICKY_NOTES_SQL: &str = include_str!("queries/list_sticky_notes.sql");
const INSERT_STICKY_NOTE_SQL: &str = include_str!("queries/insert_sticky_note.sql");
const UPDATE_STICKY_NOTE_SQL: &str = include_str!("queries/update_sticky_note.sql");
const DELETE_STICKY_NOTE_SQL: &str = include_str!("queries/delete_sticky_note.sql");

#[derive(Default, Serialize, Deserialize)]
struct StoredUserState {
    #[serde(flatten)]
    state: UserState,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "present_json")]
    day_briefing: Option<Value>,
}

// Distinguish a missing key from a key whose stored value is JSON null.
fn present_json<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(deserializer).map(Some)
}

/// Resets the approved history and replaces the user record in one transaction.
pub(crate) async fn reset_for_adoption(config_dir: &Path, user_id: UserId) -> Result<(), UserError> {
    let database = open_local_db(config_dir).await?;
    let mut connection = connect_database(&database).await?;
    let transaction = connection.transaction().await?;
    let mut rows = transaction.query(READ_SQL, ()).await?;
    let selected_provider = match rows.next().await? {
        Some(row) => {
            serde_json::from_str::<StoredUserState>(&row.get::<String>(0)?)?
                .state
                .first_touch
                .selected_provider
        }
        None => None,
    };
    drop(rows);
    transaction.execute_batch(ADOPTION_RESET_SQL).await?;
    let state = UserState {
        public_id: Some(user_id),
        first_touch: FirstTouch {
            selected_provider,
            ..FirstTouch::default()
        },
        ..UserState::default()
    };
    transaction
        .execute(
            WRITE_SQL,
            (serde_json::to_string(&StoredUserState {
                state,
                ..Default::default()
            })?,),
        )
        .await?;
    transaction.commit().await?;
    Ok(())
}

/// Merges the verified adopted identity into the reset local record.
pub(crate) async fn write_adopted_user(
    config_dir: &Path,
    user_id: UserId,
    profile: &PairingProfile,
    source_machine: MachineIssuerId,
) -> Result<(), UserError> {
    let database = open_local_db(config_dir).await?;
    let mut connection = connect_database(&database).await?;
    let transaction = connection.transaction().await?;
    let mut rows = transaction.query(READ_SQL, ()).await?;
    let mut stored: StoredUserState = match rows.next().await? {
        Some(row) => serde_json::from_str(&row.get::<String>(0)?)?,
        None => StoredUserState::default(),
    };
    drop(rows);
    let state = &mut stored.state;
    state.public_id = Some(user_id);
    state.sonya_project_id = profile.sonya_project_id.clone();
    state.display_name = profile.display_name.clone();
    state.avatar_letter = profile.avatar_letter.clone();
    state.identity_collected = profile.display_name.is_some() && profile.avatar_letter.is_some();
    state.first_touch.finished = true;
    state.first_touch.pending_profile_import = Some(source_machine);
    state.bills.clear();
    for bill in &profile.bills {
        state.bills.push(Bill {
            number: bill.number,
            reason: bill.reason.clone(),
            earned_at: bill.earned_at,
            scene: None,
            celebration_shown: true,
        });
    }
    if profile.approval_evidence.is_none()
        && !state
            .bills
            .iter()
            .any(|bill| bill.number == BillNumber::Bill02Approval)
        && let Some(legacy) = state
            .bills
            .iter()
            .find(|bill| bill.number == BillNumber::Bill01)
            .cloned()
    {
        state.bills.push(Bill {
            number: BillNumber::Bill02Approval,
            scene: None,
            celebration_shown: true,
            ..legacy
        });
    }
    if state.bills.iter().any(|bill| {
        matches!(
            bill.number,
            BillNumber::Bill02Approval | BillNumber::Bill02s | BillNumber::Bill02r | BillNumber::Bill02c
        )
    }) {
        state.unlocked_views.extend([
            ViewKey::Now,
            ViewKey::Flows,
            ViewKey::River,
            ViewKey::Context,
            ViewKey::Terrain,
        ]);
    }
    transaction
        .execute(WRITE_SQL, (serde_json::to_string(&stored)?,))
        .await?;
    transaction.commit().await?;
    Ok(())
}

/// Replaces the local user record without the onboarding checks; QA profiles only.
#[cfg(feature = "qa")]
pub async fn write_qa_user(data_dir: &Path, state: &UserState) -> Result<(), UserError> {
    let database = open_local_db(data_dir).await?;
    let connection = connect_database(&database).await?;
    connection
        .execute(
            WRITE_SQL,
            (serde_json::to_string(&StoredUserState {
                state: state.clone(),
                ..Default::default()
            })?,),
        )
        .await?;
    Ok(())
}

#[cfg(any(test, feature = "test-support"))]
pub fn unavailable_test_service() -> std::sync::Arc<dyn UserSudoService> {
    use self::domain::UserSudoServiceImpl;

    let (service, receiver) = UserSudoServiceImpl::channel(1);
    drop(receiver);
    service
}

#[cfg(test)]
mod adoption_tests {
    use aves::coordination::UserId;
    use aves::utils::database::connect_database;

    use super::reset_for_adoption;
    use crate::utils::database::open_local_db;
    use crate::utils::migrations::apply_all_migrations;

    #[tokio::test]
    async fn reset_repeats_and_preserves_project_and_configuration() {
        let directory = tempfile::tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let database = open_local_db(directory.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        connection
            .execute(
                "INSERT INTO projects (id, name, created_at) VALUES ('p', 'project', 0)",
                (),
            )
            .await
            .unwrap();
        connection
            .execute(
                "INSERT INTO project_local_bindings (project_id, root_path, agent_root) VALUES ('p', '/external', 0)",
                (),
            )
            .await
            .unwrap();
        let config = b"[chat_provider]\nlast_used = \"preserve\"\n";
        std::fs::write(directory.path().join("config.toml"), config).unwrap();
        connection
            .execute(
                "INSERT INTO project_delegations (id, manifest, phase) VALUES ('d', '{}', 'pending')",
                (),
            )
            .await
            .unwrap();
        drop(connection);

        reset_for_adoption(directory.path(), UserId([7; 32]))
            .await
            .unwrap();
        reset_for_adoption(directory.path(), UserId([7; 32]))
            .await
            .unwrap();

        let connection = connect_database(&database).await.unwrap();
        let mut projects = connection
            .query("SELECT name FROM projects WHERE id = 'p'", ())
            .await
            .unwrap();
        assert_eq!(
            projects
                .next()
                .await
                .unwrap()
                .unwrap()
                .get::<String>(0)
                .unwrap(),
            "project"
        );
        drop(projects);
        let mut bindings = connection
            .query(
                "SELECT root_path FROM project_local_bindings WHERE project_id = 'p'",
                (),
            )
            .await
            .unwrap();
        assert_eq!(
            bindings
                .next()
                .await
                .unwrap()
                .unwrap()
                .get::<String>(0)
                .unwrap(),
            "/external"
        );
        drop(bindings);
        assert_eq!(std::fs::read(directory.path().join("config.toml")).unwrap(), config);
        let mut delegations = connection
            .query("SELECT id FROM project_delegations", ())
            .await
            .unwrap();
        assert!(delegations.next().await.unwrap().is_none());
    }
}
