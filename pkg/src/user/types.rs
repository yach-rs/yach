use std::collections::BTreeSet;

use aves::auth::AvesAuthError;
use aves::bus::DispatchContextError;
use aves::coordination::{CoordinationEventId, DomainId, MachineId, UserId};
use aves::flow::FlowExecutionId;
use aves::machine::{MachineError, MachineStatus};
use aves::runtime::GeneratedCallError;
use aves::utils::database::DatabaseError;
use corv::DiscussSessionId;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::application_ui::labels::profile as profile_labels;
use crate::application_ui::labels::user as labels;
use crate::enclave::EnclaveError;
use crate::gate::GateError;
use crate::ticket::{ProjectId, TicketError, TicketId};

/// Why personal-chain initialization is waiting.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum PersonalChainPendingReason {
    ServicesUnavailable,
    RootLocked,
    AwaitingCreatorSelection,
}

/// This machine's role in the personal chain.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum PersonalChainRole {
    Creator,
    Joiner,
}

/// The current local personal-chain initialization state.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum PersonalChainState {
    Pending { reason: PersonalChainPendingReason },
    Initializing,
    Hosted { domain: DomainId, role: PersonalChainRole },
    Conflict,
}

/// Local machine power derived from the committed personal-chain roster.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct PersonalValidatorWeight {
    pub machine: MachineId,
    pub parts: u64,
    pub effective_weight: u64,
    pub state: PersonalValidatorSubmissionState,
}

/// Committed validator allocations for the user's certified machines.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct PersonalValidatorRoster {
    pub total: u64,
    pub validators: Vec<PersonalValidatorWeight>,
}

/// Durable submission state for a personal validator record.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum PersonalValidatorSubmissionState {
    Absent,
    Admitted,
    Committed,
    Rejected,
}

/// Result and durable disposition of a requested validator update.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct PersonalValidatorUpdate {
    pub roster: PersonalValidatorRoster,
    pub power_event: CoordinationEventId,
    pub power_status: PersonalValidatorSubmissionState,
    pub split_event: CoordinationEventId,
    pub split_status: PersonalValidatorSubmissionState,
}

/// Project views unlocked for this user across all projects.
#[derive(
    Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize, specta::Type, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum ViewKey {
    Now,
    Flows,
    River,
    Context,
    Terrain,
}

/// Supported onboarding achievements.
#[derive(
    Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize, specta::Type, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum BillNumber {
    Bill01,
    Bill02s,
    Bill02r,
    Bill02c,
    Bill03Stages,
    Bill03Tasks,
    Bill03Publication,
    Bill03Context,
    Bill03Terrain,
}

/// A Workshop room unlocked by its corresponding room Bill.
#[derive(
    Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize, specta::Type, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum WorkshopRoom {
    Stages,
    Tasks,
    Publication,
    Context,
    Terrain,
}

impl WorkshopRoom {
    /// Returns the room associated with a room Bill.
    pub fn of_bill(bill: BillNumber) -> Option<Self> {
        match bill {
            BillNumber::Bill03Stages => Some(Self::Stages),
            BillNumber::Bill03Tasks => Some(Self::Tasks),
            BillNumber::Bill03Publication => Some(Self::Publication),
            BillNumber::Bill03Context => Some(Self::Context),
            BillNumber::Bill03Terrain => Some(Self::Terrain),
            BillNumber::Bill01 | BillNumber::Bill02s | BillNumber::Bill02r | BillNumber::Bill02c => None,
        }
    }

    /// Returns the Bill that unlocks this room.
    pub fn bill(self) -> BillNumber {
        match self {
            Self::Stages => BillNumber::Bill03Stages,
            Self::Tasks => BillNumber::Bill03Tasks,
            Self::Publication => BillNumber::Bill03Publication,
            Self::Context => BillNumber::Bill03Context,
            Self::Terrain => BillNumber::Bill03Terrain,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum BillUnlock {
    View(ViewKey),
    Room,
}

/// Stable artwork choice retained for an earned Bill.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BillScene {
    Welcome,
    Cache,
    Cleanup,
    Debugging,
    Dependency,
    Friday,
    Localhost,
    Meeting,
    Prototype,
    Rebase,
    Review,
    Standup,
    Tests,
}

// Stable alphabetical filename order; the first hash byte indexes this list.
const BILL_SCENES: [BillScene; 12] = [
    BillScene::Cache,
    BillScene::Cleanup,
    BillScene::Debugging,
    BillScene::Dependency,
    BillScene::Friday,
    BillScene::Localhost,
    BillScene::Meeting,
    BillScene::Prototype,
    BillScene::Rebase,
    BillScene::Review,
    BillScene::Standup,
    BillScene::Tests,
];

impl BillNumber {
    fn discriminant_byte(self) -> u8 {
        match self {
            Self::Bill01 => 1,
            Self::Bill02s => 2,
            Self::Bill02r => 3,
            Self::Bill02c => 4,
            Self::Bill03Stages => 5,
            Self::Bill03Tasks => 6,
            Self::Bill03Publication => 7,
            Self::Bill03Context => 8,
            Self::Bill03Terrain => 9,
        }
    }

    pub(super) fn unlock(self) -> BillUnlock {
        match self {
            Self::Bill01 => BillUnlock::View(ViewKey::Flows),
            Self::Bill02s => BillUnlock::View(ViewKey::Context),
            Self::Bill02r => BillUnlock::View(ViewKey::River),
            Self::Bill02c => BillUnlock::View(ViewKey::Terrain),
            Self::Bill03Stages
            | Self::Bill03Tasks
            | Self::Bill03Publication
            | Self::Bill03Context
            | Self::Bill03Terrain => BillUnlock::Room,
        }
    }
}

/// A durable achievement and its once-only celebration state.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct Bill {
    pub number: BillNumber,
    pub reason: String,
    pub earned_at: i64,
    /// Persisted artwork assignment; missing legacy values normalize on a user-state write.
    #[serde(default)]
    pub scene: Option<BillScene>,
    pub celebration_shown: bool,
}

impl Bill {
    /// Returns the retained scene, or its deterministic legacy assignment.
    pub fn scene(&self) -> BillScene {
        self.scene
            .unwrap_or_else(|| assigned_scene(self.number, self.earned_at))
    }
}

fn assigned_scene(number: BillNumber, earned_at: i64) -> BillScene {
    if number == BillNumber::Bill01 {
        return BillScene::Welcome;
    }
    let mut input = [0_u8; 9];
    input[0] = number.discriminant_byte();
    input[1..].copy_from_slice(&earned_at.to_be_bytes());
    BILL_SCENES[blake3::hash(&input).as_bytes()[0] as usize % BILL_SCENES.len()]
}

/// Independent first-touch facts; configuration is not proof of connection.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct FirstTouch {
    pub provider_connected: bool,
    pub existing_profile_observed: bool,
    pub finished: bool,
    pub welcome_session_id: Option<DiscussSessionId>,
    /// Registry key chosen for onboarding, independent of connection progress.
    #[serde(default)]
    pub selected_provider: Option<String>,
    /// Project explicitly created during this first-touch journey.
    #[serde(default)]
    pub project_id: Option<ProjectId>,
}

/// The single profile's durable state; missing identity is never fabricated.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct UserState {
    /// Durable shared identity; absent until rooted locally or adopted by pairing.
    #[serde(default)]
    pub public_id: Option<UserId>,
    /// Shared Sonya project identity, when established by its owner or pairing.
    #[serde(default)]
    pub sonya_project_id: Option<ProjectId>,
    pub display_name: Option<String>,
    pub avatar_letter: Option<String>,
    pub identity_collected: bool,
    pub unlocked_views: BTreeSet<ViewKey>,
    #[serde(default)]
    pub visited_views: BTreeSet<ViewKey>,
    pub bills: Vec<Bill>,
    pub first_touch: FirstTouch,
    #[serde(default)]
    pub day_briefing: Option<DayBriefing>,
}

impl UserState {
    /// The Workshop is visible exactly when Bills 02s, 02r and 02c have all been earned.
    pub fn workshop_visible(&self) -> bool {
        [BillNumber::Bill02s, BillNumber::Bill02r, BillNumber::Bill02c]
            .into_iter()
            .all(|number| self.bills.iter().any(|bill| bill.number == number))
    }

    /// A room is unlocked exactly when its Bill 03 has been earned.
    pub fn room_unlocked(&self, room: WorkshopRoom) -> bool {
        self.bills.iter().any(|bill| bill.number == room.bill())
    }
}

/// A saved, latest-only My Day briefing.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DayBriefing {
    pub saved_at: i64,
    pub greeting: String,
    pub waiting: Vec<DayBriefingWaiting>,
    pub waiting_note: String,
    pub moved: Vec<DayBriefingMoved>,
    pub handled: String,
}

/// A waiting item bound to the exact ticket stage execution.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DayBriefingWaiting {
    pub summary: String,
    pub project_id: ProjectId,
    pub ticket_id: TicketId,
    pub stage_number: u32,
    pub execution_id: FlowExecutionId,
    pub action: DayBriefingAction,
}

/// An action Sonya suggests for a waiting item.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum DayBriefingAction {
    Approve,
    LookInto,
}

/// A project with movement worth noting in the briefing.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DayBriefingMoved {
    pub project_id: ProjectId,
    pub summary: String,
}

/// Live public facts from their respective owners; no local onboarding state is included.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct UserPublicIdentity {
    /// Stable shared identifier; unknown on an unadopted rootless machine.
    pub user_id: Option<UserId>,
    /// Shared Sonya project identity, if established.
    pub sonya_project_id: Option<ProjectId>,
    /// The user's chosen public name, when collected.
    pub display_name: Option<String>,
    /// The user's chosen public avatar, when collected.
    pub avatar_letter: Option<String>,
    /// Earned achievements, excluding local celebration bookkeeping and reasons.
    pub earned_bills: Vec<BillNumber>,
    /// Public key of the locally held root, if one exists. Rootless does not imply an unpaired machine.
    pub local_root_public_key: Option<[u8; 32]>,
    /// Machine-owned inventory and admission facts, read without copying their authority.
    pub machine: MachineStatus,
}

/// Typed failures from user storage and bus operations.
#[derive(Debug, Error, specta::Type)]
pub enum UserError {
    /// The user database could not be opened, migrated or maintained.
    #[error("{}", labels::DATABASE)]
    #[specta(skip)]
    Database(#[from] DatabaseError),
    /// A user-state query or statement failed in the database driver.
    #[error("{}", labels::DATABASE)]
    #[specta(skip)]
    Query(#[from] turso::Error),
    /// Stored user state could not be encoded or decoded as JSON.
    #[error("{}", labels::STORED_STATE)]
    #[specta(skip)]
    Serialization(#[from] serde_json::Error),
    /// The bus dispatch context needed for a user operation was unavailable.
    #[error("{}", labels::INFRASTRUCTURE)]
    #[specta(skip)]
    DispatchContext(#[from] DispatchContextError),
    /// Authentication for a generated user operation failed.
    #[error("{}", labels::INFRASTRUCTURE)]
    #[specta(skip)]
    Auth(#[from] AvesAuthError),
    /// The internal request channel closed before the operation was delivered.
    #[error("{}", labels::INFRASTRUCTURE)]
    ChannelSend,
    /// The internal reply channel closed before the operation answered.
    #[error("{}", labels::INFRASTRUCTURE)]
    ChannelReceive,
    /// A gate operation failed; the source error is retained.
    #[error("{}", labels::INFRASTRUCTURE)]
    #[specta(skip)]
    Gate(#[source] Box<GateError>),
    /// A ticket operation failed; the source error is retained.
    #[error("{}", labels::INFRASTRUCTURE)]
    #[specta(skip)]
    Ticket(#[source] Box<TicketError>),
    /// The enclave could not read local public root metadata.
    #[error("{}", labels::INFRASTRUCTURE)]
    #[specta(skip)]
    Enclave(#[source] Box<EnclaveError>),
    /// Machine inventory could not be read.
    #[error("{}", labels::INFRASTRUCTURE)]
    #[specta(skip)]
    Machine(#[source] Box<MachineError>),
    /// Operating-system entropy was unavailable for a new public identifier.
    #[error("{}", labels::INFRASTRUCTURE)]
    EntropyUnavailable,
    /// Root custody is locked; personal validator changes require an unlocked root.
    #[error("{}", labels::personal_validators::ROOT_LOCKED)]
    PersonalValidatorRootLocked,
    /// Personal validator changes require an unlocked root, not plaintext custody.
    #[error("{}", labels::personal_validators::ROOT_NOT_UNLOCKED)]
    PersonalValidatorRootNotUnlocked,
    /// The personal chain or its committed validator state is unavailable.
    #[error("{}", labels::personal_validators::CHAIN_UNAVAILABLE)]
    PersonalValidatorChainUnavailable,
    /// The validator update was rejected and the committed roster is unchanged.
    #[error("{}", labels::personal_validators::UPDATE_REJECTED)]
    PersonalValidatorUpdateRejected,
    /// The request carried a value the user domain does not accept.
    #[error("{}", labels::INVALID_INPUT)]
    InvalidInput,
    /// A machine-local avatar asset could not be read or replaced.
    #[error("{}", profile_labels::AVATAR_STORAGE_FAILED)]
    #[specta(skip)]
    AvatarStorage(#[source] std::io::Error),
    /// The selected provider or welcome session changed before the operation completed.
    #[error("{}", labels::FIRST_TOUCH_STALE)]
    FirstTouchStale,
    /// The system clock was unavailable for a timestamped user change.
    #[error("{}", labels::CLOCK)]
    Clock,
    /// The requested bill does not exist for this user.
    #[error("{}", labels::BILL_MISSING)]
    BillMissing,
    /// A generated operation returned a response kind other than the one expected.
    #[error("{}", labels::unexpected_response(.expected, .actual))]
    UnexpectedResponse { expected: String, actual: String },
}

impl rspc::Error for UserError {
    fn into_procedure_error(self) -> rspc::ProcedureError {
        rspc::ProcedureError::Resolver(rspc::ResolverError::new(self.to_string(), Some(self)))
    }
}

impl UserError {
    pub(crate) fn rpc_code(&self) -> &'static str {
        match self {
            Self::Database(_) | Self::Query(_) => "database",
            Self::Serialization(_) => "stored_state_invalid",
            Self::InvalidInput => "invalid_input",
            Self::FirstTouchStale => "first_touch_stale",
            Self::Clock => "clock_unavailable",
            Self::BillMissing => "bill_missing",
            Self::UnexpectedResponse { .. } => "unexpected_response",
            _ => "infrastructure",
        }
    }
}

impl From<GeneratedCallError<UserError>> for UserError {
    fn from(error: GeneratedCallError<UserError>) -> Self {
        match error {
            GeneratedCallError::DomainError(error) => error,
            GeneratedCallError::Authentication(error) => error.into(),
            GeneratedCallError::InputClosed => Self::ChannelSend,
            GeneratedCallError::ReplyDropped => Self::ChannelReceive,
            GeneratedCallError::UnexpectedResponse { expected, actual } => Self::UnexpectedResponse {
                expected: expected.to_owned(),
                actual: actual.to_owned(),
            },
        }
    }
}
