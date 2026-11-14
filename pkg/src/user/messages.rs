use aves::bus::BusRpcContext;
use aves::coordination::UserId;
use corv::DiscussSessionId;
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

use super::domain::UserDomain;
use super::types::{BillNumber, UserError, UserPublicIdentity, UserState, ViewKey};
use crate::ticket::ProjectId;

/// Request routed to the profile-owning actor.
pub struct UserRequest {
    pub payload: UserRequestPayload,
    pub reply_to: oneshot::Sender<Result<UserResponse, UserError>>,
}

/// Public profile operations and internal celebration bookkeeping.
#[aves::bus_requests(marker = UserDomain, context = BusRpcContext, root_error = UserError, domain_error = UserError)]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum UserRequestPayload {
    #[operation(name = "getUserState", kind = "query", response = UserStateReadOutput, response_variant = "UserStateRead")]
    GetUserState,
    #[operation(name = "getUserPublicIdentity", kind = "query", response = UserPublicIdentityReadOutput, response_variant = "UserPublicIdentityRead")]
    GetUserPublicIdentity,
    #[operation(name = "setIdentity", kind = "mutation", response = UserStateChangedOutput, response_variant = "UserStateChanged")]
    SetIdentity {
        display_name: String,
        avatar_letter: String,
    },
    #[operation(name = "grantUnlock", kind = "mutation", response = UserStateChangedOutput, response_variant = "UserStateChanged")]
    GrantUnlock { bill: BillNumber, reason: String },
    #[operation(name = "grantEverything", kind = "mutation", response = UserStateChangedOutput, response_variant = "UserStateChanged")]
    GrantEverything { reason: String },
    #[operation(name = "recordProviderConnected", kind = "mutation", response = UserStateChangedOutput, response_variant = "UserStateChanged")]
    RecordProviderConnected {
        provider: String,
        welcome_session_id: DiscussSessionId,
    },
    #[operation(name = "recordWelcomeSession", kind = "mutation", response = UserStateChangedOutput, response_variant = "UserStateChanged")]
    RecordWelcomeSession {
        provider: String,
        welcome_session_id: DiscussSessionId,
    },
    #[operation(name = "selectFirstTouchProvider", kind = "mutation", response = UserStateChangedOutput, response_variant = "UserStateChanged")]
    SelectFirstTouchProvider { provider: String },
    #[operation(name = "recordFirstTouchProject", kind = "mutation", response = UserStateChangedOutput, response_variant = "UserStateChanged")]
    RecordFirstTouchProject { project_id: ProjectId },
    #[operation(name = "recordExistingProfile", kind = "mutation", response = UserStateChangedOutput, response_variant = "UserStateChanged")]
    RecordExistingProfile,
    #[operation(name = "finishFirstTouch", kind = "mutation", response = UserStateChangedOutput, response_variant = "UserStateChanged")]
    FinishFirstTouch {
        provider: String,
        welcome_session_id: DiscussSessionId,
        project_id: ProjectId,
    },
    #[privileged(reason = "Celebration display is application-owned bookkeeping")]
    #[serde(skip)]
    MarkCelebrationShown { bill: BillNumber },
    #[privileged(reason = "Visited views are application-owned bookkeeping")]
    #[serde(skip)]
    MarkViewVisited { view: ViewKey },
    #[privileged(reason = "Pairing adopts an already verified shared identity")]
    #[serde(skip)]
    AdoptVerifiedIdentity {
        user_id: UserId,
        sonya_project_id: Option<ProjectId>,
    },
}

#[expect(
    clippy::disallowed_macros,
    reason = "Aves-generated protocol diagnostics use format!"
)]
mod responses {
    use super::{UserPublicIdentity, UserState};
    use serde::{Deserialize, Serialize};

    /// Responses from the User actor.
    #[aves::bus_responses]
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub enum UserResponse {
        UserStateRead { state: UserState },
        UserPublicIdentityRead { identity: UserPublicIdentity },
        UserStateChanged { state: UserState },
        CelebrationShown,
        ViewVisited,
        IdentityAdopted,
    }
}

pub use responses::{
    CelebrationShownOutput, IdentityAdoptedOutput, UserPublicIdentityReadOutput, UserResponse, UserStateChangedOutput,
    UserStateReadOutput, ViewVisitedOutput,
};

/// An unlock committed to durable user state.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum UserBroadcast {
    /// The durable profile or first-touch progress changed.
    StateChanged,
    UnlockChanged {
        views: Vec<ViewKey>,
        bills: Vec<BillNumber>,
    },
}
