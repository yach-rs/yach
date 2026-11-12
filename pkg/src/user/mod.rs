mod actor;
mod domain;
mod handle;
mod messages;
mod types;

#[cfg(test)]
pub(super) use messages::{UserRequest, UserRequestPayload, UserResponse};

pub use domain::{UserDomain, UserSudoService};
pub use messages::dispatch_get_user_state;
pub use messages::{FinishFirstTouchInput, RecordExistingProfileInput, RecordProviderConnectedInput};
pub use messages::{GetUserStateInput, MarkCelebrationShownInput, MarkViewVisitedInput};
pub use messages::{RecordWelcomeSessionInput, dispatch_record_welcome_session};
pub use messages::{SelectFirstTouchProviderInput, dispatch_select_first_touch_provider};
pub use messages::{UserBroadcast, user_operation_descriptors_with_root_error};
pub use messages::{dispatch_finish_first_touch, dispatch_record_existing_profile, dispatch_record_provider_connected};
pub use types::{Bill, BillNumber, UserError, UserState, ViewKey};

const READ_SQL: &str = include_str!("queries/read.sql");
const WRITE_SQL: &str = include_str!("queries/write.sql");

#[cfg(test)]
pub(super) fn unavailable_test_service() -> std::sync::Arc<dyn UserSudoService> {
    use self::domain::UserSudoServiceImpl;

    let (service, receiver) = UserSudoServiceImpl::channel(1);
    drop(receiver);
    service
}
