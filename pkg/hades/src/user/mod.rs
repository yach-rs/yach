mod actor;
mod domain;
mod handle;
mod messages;
mod types;

use std::path::Path;

use aves::coordination::UserId;
use aves::utils::database::connect_database;

use crate::enclave::certificates::PairingProfile;
use crate::utils::database::open_local_db;
use types::BillUnlock;

#[cfg(any(test, feature = "test-support"))]
pub use messages::{UserRequest, UserRequestPayload, UserResponse};

pub(crate) use actor::{normalize_image, read_avatar_file};
pub(crate) use domain::LocalSonyaProjectId;
pub use domain::{UserDomain, UserSudoService};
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
pub use messages::{
    CreateSavedResponseInput, DeleteSavedResponseInput, ListSavedResponsesInput, UpdateSavedResponseInput,
    dispatch_create_saved_response, dispatch_delete_saved_response, dispatch_list_saved_responses,
    dispatch_update_saved_response,
};
pub use messages::{
    CreateStickyNoteInput, DeleteStickyNoteInput, ListStickyNotesInput, UpdateStickyNoteInput,
    dispatch_create_sticky_note, dispatch_delete_sticky_note, dispatch_list_sticky_notes, dispatch_update_sticky_note,
};
pub use messages::{GetUserStateInput, MarkCelebrationShownInput, MarkViewVisitedInput};
pub use messages::{ReadLocalAvatarInput, SetLocalAvatarInput, dispatch_read_local_avatar};
pub use messages::{RecordWelcomeSessionInput, dispatch_record_welcome_session};
pub use messages::{SelectFirstTouchProviderInput, dispatch_select_first_touch_provider};
pub use messages::{UserBroadcast, user_operation_descriptors_with_root_error};
pub use messages::{dispatch_finish_first_touch, dispatch_record_existing_profile, dispatch_record_provider_connected};
pub use types::{
    Bill, BillNumber, BillScene, DayBriefing, DayBriefingAction, DayBriefingMoved, DayBriefingWaiting,
    PersonalChainPendingReason, PersonalChainState, PersonalValidatorRoster, PersonalValidatorSubmissionState,
    PersonalValidatorUpdate, UserError, UserPublicIdentity, UserState, ViewKey, WorkshopRoom,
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

/// Resets the approved history and replaces the user record in one transaction.
pub(crate) async fn reset_for_adoption(config_dir: &Path, user_id: UserId) -> Result<(), UserError> {
    let database = open_local_db(config_dir).await?;
    let mut connection = connect_database(&database).await?;
    let transaction = connection.transaction().await?;
    transaction.execute_batch(ADOPTION_RESET_SQL).await?;
    let state = UserState {
        public_id: Some(user_id),
        ..UserState::default()
    };
    transaction
        .execute(WRITE_SQL, (serde_json::to_string(&state)?,))
        .await?;
    transaction.commit().await?;
    Ok(())
}

/// Replaces the local user record with the verified adopted identity.
pub(crate) async fn write_adopted_user(
    config_dir: &Path,
    user_id: UserId,
    profile: &PairingProfile,
) -> Result<(), UserError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut state = UserState {
        public_id: Some(user_id),
        sonya_project_id: profile.sonya_project_id.clone(),
        display_name: profile.display_name.clone(),
        avatar_letter: profile.avatar_letter.clone(),
        identity_collected: profile.display_name.is_some() && profile.avatar_letter.is_some(),
        ..UserState::default()
    };
    for bill in &profile.bills {
        if let BillUnlock::View(view) = bill.number.unlock() {
            state.unlocked_views.insert(view);
            if bill.number != BillNumber::Bill01 {
                state.unlocked_views.insert(ViewKey::Now);
            }
        }
        state.bills.push(Bill {
            number: bill.number,
            reason: bill.reason.clone(),
            earned_at: bill.earned_at,
            scene: None,
            celebration_shown: true,
        });
    }
    connection
        .execute(WRITE_SQL, (serde_json::to_string(&state)?,))
        .await?;
    Ok(())
}

/// Replaces the local user record without the onboarding checks; QA profiles only.
#[cfg(feature = "qa")]
pub async fn write_qa_user(data_dir: &Path, state: &UserState) -> Result<(), UserError> {
    let database = open_local_db(data_dir).await?;
    let connection = connect_database(&database).await?;
    connection
        .execute(WRITE_SQL, (serde_json::to_string(state)?,))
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
