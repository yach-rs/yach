use aves::bus::BusRpcContext;
use aves::coordination::{MachineId, UserId};
use corv::DiscussSessionId;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use tokio::sync::oneshot;
use uuid::Uuid;

use super::domain::UserDomain;
use super::types::{
    BillNumber, CreateResponse, CreateStickyNote, DayBriefingMoved, DayBriefingWaiting, PersonalChainState,
    StickyNoteId, UpdateResponse, UpdateStickyNote, UserError, UserPublicIdentity, UserState, ViewKey, WorkshopRoom,
};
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
    #[operation(name = "readPersonalChainState", kind = "query", response = PersonalChainStateReadOutput, response_variant = "PersonalChainStateRead")]
    ReadPersonalChainState,
    #[operation(name = "setPersonalValidators", kind = "mutation", response = PersonalValidatorsSetOutput, response_variant = "PersonalValidatorsSet")]
    SetPersonalValidators {
        machines: Vec<(MachineId, u32)>,
        total: u64,
    },
    #[operation(name = "readPersonalValidators", kind = "query", response = PersonalValidatorsReadOutput, response_variant = "PersonalValidatorsRead")]
    ReadPersonalValidators,
    #[operation(name = "getUserState", kind = "query", response = UserStateReadOutput, response_variant = "UserStateRead")]
    GetUserState,
    #[operation(name = "getUserPublicIdentity", kind = "query", response = UserPublicIdentityReadOutput, response_variant = "UserPublicIdentityRead")]
    GetUserPublicIdentity,
    #[operation(name = "setIdentity", kind = "mutation", response = UserStateChangedOutput, response_variant = "UserStateChanged")]
    SetIdentity {
        display_name: String,
        avatar_letter: String,
    },
    /// Award orientation after the app Sonya has completed the tour.
    #[operation(name = "grantOrientation", kind = "mutation", response = UserStateChangedOutput, response_variant = "UserStateChanged")]
    GrantOrientation { reason: String },
    /// Retain the user's stated task before creating a ticket; none explicitly clears it.
    #[operation(name = "setFirstTouchTaskContext", kind = "mutation", response = UserStateChangedOutput, response_variant = "UserStateChanged")]
    SetFirstTouchTaskContext { text: Option<String> },
    /// Verified ingress only; cannot be constructed by a remote caller.
    #[serde(skip)]
    VerifiedSonya { payload: Box<UserRequestPayload> },
    #[privileged(reason = "First-touch task context is read by application machinery")]
    #[serde(skip)]
    ReadFirstTouchTaskContext,
    #[privileged(reason = "Handoff cues are managed by application machinery")]
    #[serde(skip)]
    RecordHelloWorldCue,
    #[privileged(reason = "Handoff cues are managed by application machinery")]
    #[serde(skip)]
    ResolveHelloWorldCue,
    #[privileged(reason = "Handoff cues are managed by application machinery")]
    #[serde(skip)]
    FailHelloWorldCue,
    #[privileged(reason = "Handoff cues are managed by application machinery")]
    #[serde(skip)]
    ReadHelloWorldCue,
    #[privileged(reason = "Pending profile import is managed by the local application")]
    #[serde(skip)]
    ClearPendingProfileImport,
    #[privileged(reason = "First-touch import failures are managed by the application")]
    #[serde(skip)]
    RecordFirstTouchProjectFailure { path: String, error: String },
    #[privileged(reason = "First-touch import failures are managed by the application")]
    #[serde(skip)]
    ClearFirstTouchProjectFailure,
    #[operation(name = "saveDayBriefing", kind = "mutation", response = DayBriefingSavedOutput, response_variant = "DayBriefingSaved")]
    SaveDayBriefing {
        greeting: String,
        waiting: Vec<DayBriefingWaiting>,
        waiting_note: String,
        moved: Vec<DayBriefingMoved>,
        handled: String,
    },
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
    #[privileged(reason = "Room Bills are awarded only from verified Workshop evidence")]
    #[serde(skip)]
    AwardRoomBill { room: WorkshopRoom, reason: String },
    #[operation(name = "readLocalAvatar", kind = "query", response = LocalAvatarReadOutput, response_variant = "LocalAvatarRead")]
    ReadLocalAvatar,
    #[privileged(reason = "Only a local user may choose a profile picture")]
    #[serde(skip)]
    SetLocalAvatar { path: PathBuf },
    #[operation(name = "listSavedResponses", kind = "query", response = SavedResponsesListedOutput, response_variant = "SavedResponsesListed")]
    ListSavedResponses,
    #[operation(name = "createSavedResponse", kind = "mutation", response = SavedResponseCreatedOutput, response_variant = "SavedResponseCreated")]
    CreateSavedResponse { response: CreateResponse },
    #[operation(name = "updateSavedResponse", kind = "mutation", response = SavedResponseUpdatedOutput, response_variant = "SavedResponseUpdated")]
    UpdateSavedResponse { response: UpdateResponse },
    #[operation(name = "deleteSavedResponse", kind = "mutation", response = SavedResponseDeletedOutput, response_variant = "SavedResponseDeleted")]
    DeleteSavedResponse { id: Uuid },
    #[operation(name = "listStickyNotes", kind = "query", response = StickyNotesListedOutput, response_variant = "StickyNotesListed")]
    ListStickyNotes,
    #[operation(name = "createStickyNote", kind = "mutation", response = StickyNoteCreatedOutput, response_variant = "StickyNoteCreated")]
    CreateStickyNote { note: CreateStickyNote },
    #[operation(name = "updateStickyNote", kind = "mutation", response = StickyNoteUpdatedOutput, response_variant = "StickyNoteUpdated")]
    UpdateStickyNote { note: UpdateStickyNote },
    #[operation(name = "deleteStickyNote", kind = "mutation", response = StickyNoteDeletedOutput, response_variant = "StickyNoteDeleted")]
    DeleteStickyNote { id: StickyNoteId },
}

#[expect(
    clippy::disallowed_macros,
    reason = "Aves-generated protocol diagnostics use format!"
)]
mod responses {
    use super::{PersonalChainState, UserPublicIdentity, UserState};
    use crate::user::types::HelloWorldCueState;
    use crate::user::types::{PersonalValidatorRoster, PersonalValidatorUpdate};
    use crate::user::types::{SavedResponse, StickyNote};
    use serde::{Deserialize, Serialize};

    /// Responses from the User actor.
    #[aves::bus_responses]
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub enum UserResponse {
        PersonalChainStateRead { state: PersonalChainState },
        PersonalValidatorsSet { update: PersonalValidatorUpdate },
        PersonalValidatorsRead { roster: PersonalValidatorRoster },
        UserStateRead { state: UserState },
        UserPublicIdentityRead { identity: UserPublicIdentity },
        UserStateChanged { state: UserState },
        FirstTouchTaskContextRead { text: Option<String> },
        HelloWorldCueRead { cue: HelloWorldCueState },
        DayBriefingSaved { state: UserState },
        CelebrationShown,
        ViewVisited,
        IdentityAdopted,
        LocalAvatarRead { png: Option<Vec<u8>> },
        SavedResponsesListed { responses: Vec<SavedResponse> },
        SavedResponseCreated { response: SavedResponse },
        SavedResponseUpdated,
        SavedResponseDeleted,
        StickyNotesListed { notes: Vec<StickyNote> },
        StickyNoteCreated { note: StickyNote },
        StickyNoteUpdated,
        StickyNoteDeleted,
    }
}

pub use responses::{
    CelebrationShownOutput, DayBriefingSavedOutput, FirstTouchTaskContextReadOutput, HelloWorldCueReadOutput,
    IdentityAdoptedOutput, LocalAvatarReadOutput, PersonalChainStateReadOutput, PersonalValidatorsReadOutput,
    PersonalValidatorsSetOutput, SavedResponseCreatedOutput, SavedResponseDeletedOutput, SavedResponseUpdatedOutput,
    SavedResponsesListedOutput, StickyNoteCreatedOutput, StickyNoteDeletedOutput, StickyNoteUpdatedOutput,
    StickyNotesListedOutput, UserPublicIdentityReadOutput, UserResponse, UserStateChangedOutput, UserStateReadOutput,
    ViewVisitedOutput,
};

/// An unlock committed to durable user state.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum UserBroadcast {
    /// The durable profile or first-touch progress changed.
    StateChanged,
    /// The machine-local sticky notes changed.
    StickyNotesChanged,
    /// The machine-local saved responses changed.
    SavedResponsesChanged,
    UnlockChanged {
        views: Vec<ViewKey>,
        bills: Vec<BillNumber>,
    },
}
