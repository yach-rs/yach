use std::collections::BTreeSet;
use std::fmt::{Debug, Formatter, Result as FmtResult};

use aves::auth::{AvesAuthError, MachineIssuerId};
use aves::bus::DispatchContextError;
use aves::coordination::{CoordinationEventId, DomainId, MachineId, UserId};
use aves::flow::FlowExecutionId;
use aves::machine::{MachineError, MachineStatus};
use aves::runtime::GeneratedCallError;
use aves::utils::database::DatabaseError;
use corv::DiscussSessionId;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::enclave::EnclaveError;
use crate::gate::GateError;
use crate::labels::user as labels;
use crate::ticket::{ProjectId, TicketError, TicketId};

/// A snapshot of the chat session from which a response was saved.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ResponseSourceSession {
    pub id: DiscussSessionId,
    pub title: String,
}

/// A machine-local response and its immutable provenance.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct SavedResponse {
    pub id: Uuid,
    pub name: String,
    pub message: String,
    /// When the response should be used.
    pub description: Option<String>,
    pub source_session: Option<ResponseSourceSession>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Fields supplied when creating a saved response.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct CreateResponse {
    pub name: String,
    pub message: String,
    /// When the response should be used; blank is stored as none.
    #[serde(default)]
    pub description: Option<String>,
    pub source_session: Option<ResponseSourceSession>,
}

/// Editable fields of a saved response.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct UpdateResponse {
    pub id: Uuid,
    pub name: String,
    pub message: String,
    /// When the response should be used; blank is stored as none.
    #[serde(default)]
    pub description: Option<String>,
}

impl Debug for SavedResponse {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> FmtResult {
        formatter.write_str("SavedResponse(<redacted>)")
    }
}

impl Debug for CreateResponse {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> FmtResult {
        formatter.write_str("CreateResponse(<redacted>)")
    }
}

impl Debug for UpdateResponse {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> FmtResult {
        formatter.write_str("UpdateResponse(<redacted>)")
    }
}

/// Machine-local sticky note identifier, assigned by storage.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct StickyNoteId(pub i64);

/// A machine-local Markdown note.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct StickyNote {
    pub id: StickyNoteId,
    pub markdown: String,
}

/// Fields supplied when creating a note.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct CreateStickyNote {
    pub markdown: String,
}

/// Editable content of a note.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct UpdateStickyNote {
    pub id: StickyNoteId,
    pub markdown: String,
}

impl Debug for StickyNote {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> FmtResult {
        formatter.write_str("StickyNote(<redacted>)")
    }
}

impl Debug for CreateStickyNote {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> FmtResult {
        formatter.write_str("CreateStickyNote(<redacted>)")
    }
}

impl Debug for UpdateStickyNote {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> FmtResult {
        formatter.write_str("UpdateStickyNote(<redacted>)")
    }
}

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
    Bill02Orientation,
    Bill02Approval,
    Bill03Stages,
    /// Earlier saves name it after the room's former "Tasks" title.
    #[serde(alias = "bill03Tasks")]
    Bill03Routines,
    Bill03Build,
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
    Build,
    Context,
    Terrain,
}

impl WorkshopRoom {
    /// Returns the room associated with a room Bill.
    pub fn of_bill(bill: BillNumber) -> Option<Self> {
        match bill {
            BillNumber::Bill03Stages => Some(Self::Stages),
            BillNumber::Bill03Routines => Some(Self::Tasks),
            BillNumber::Bill03Build => Some(Self::Build),
            BillNumber::Bill03Context => Some(Self::Context),
            BillNumber::Bill03Terrain => Some(Self::Terrain),
            BillNumber::Bill01
            | BillNumber::Bill02s
            | BillNumber::Bill02r
            | BillNumber::Bill02c
            | BillNumber::Bill02Orientation
            | BillNumber::Bill02Approval => None,
        }
    }

    /// Returns the Bill that unlocks this room, if it has one.
    pub fn bill(self) -> Option<BillNumber> {
        match self {
            Self::Stages => Some(BillNumber::Bill03Stages),
            Self::Tasks => Some(BillNumber::Bill03Routines),
            Self::Build => Some(BillNumber::Bill03Build),
            Self::Context => Some(BillNumber::Bill03Context),
            Self::Terrain => Some(BillNumber::Bill03Terrain),
        }
    }

    /// Returns the researcher behind this room: one per Workshop tab colour.
    pub const fn researcher(self) -> Researcher {
        match self {
            Self::Stages | Self::Tasks | Self::Build => Researcher::Phases,
            Self::Context => Researcher::Context,
            Self::Terrain => Researcher::Machines,
        }
    }
}

/// A Workshop researcher, one per tab colour: green (Team and Phases), yellow (Context), cyan (Machines).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Researcher {
    Phases,
    Context,
    Machines,
}

impl Researcher {
    /// The researcher's agent and project root identity.
    pub(crate) const fn agent_id(self) -> &'static str {
        match self {
            Self::Phases => "phase-researcher",
            Self::Context => "context-researcher",
            Self::Machines => "machines-researcher",
        }
    }

    /// The stable name used when creating the researcher's session.
    pub const fn stable_name(self) -> &'static str {
        match self {
            Self::Phases => "Phase researcher",
            Self::Context => "Context researcher",
            Self::Machines => "Machines researcher",
        }
    }

    /// The reserved session purpose of the researcher's conversation.
    pub(crate) const fn purpose(self) -> &'static str {
        match self {
            Self::Phases => "researcher-phases",
            Self::Context => "researcher-context",
            Self::Machines => "researcher-machines",
        }
    }

    /// The room the researcher's project registration is stored under.
    pub const fn home_room(self) -> WorkshopRoom {
        match self {
            Self::Phases => WorkshopRoom::Stages,
            Self::Context => WorkshopRoom::Context,
            Self::Machines => WorkshopRoom::Terrain,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum BillUnlock {
    View,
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
    /// Reserved for the pairing celebration; never assigned to an earned Bill.
    Pairing,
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
            Self::Bill03Routines => 6,
            Self::Bill03Context => 8,
            Self::Bill03Terrain => 9,
            Self::Bill02Orientation => 10,
            Self::Bill02Approval => 11,
            Self::Bill03Build => 12,
        }
    }

    pub(super) fn unlock(self) -> BillUnlock {
        match self {
            Self::Bill02Approval => BillUnlock::View,
            _ => BillUnlock::Room,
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

/// Durable disposition of the most recent Hello World handoff cue.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum HelloWorldCueState {
    #[default]
    None,
    Pending,
    Resolved,
    SettledFailure,
}

/// A project import that can be retried with the user's original path.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct FailedProjectAttempt {
    pub path: String,
    pub error: String,
}

/// Independent first-touch facts; configuration is not proof of connection.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct FirstTouch {
    /// The paired machine whose profile import remains to be reviewed.
    #[serde(default)]
    #[schemars(with = "Option<String>")]
    #[specta(skip)]
    pub pending_profile_import: Option<MachineIssuerId>,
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
    /// The latest failed import of a user-supplied project directory.
    #[serde(default)]
    pub failed_project_attempt: Option<FailedProjectAttempt>,
    /// The latest explicitly supplied task, retained independently of ticket creation.
    #[serde(default)]
    pub task_context: Option<String>,
    /// The handoff cue's durable disposition.
    #[serde(default)]
    pub hello_world_cue: HelloWorldCueState,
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
    /// First touch or legacy evidence permits entry to Workshop.
    pub fn workshop_visible(&self) -> bool {
        self.first_touch.finished || self.has_legacy_bill02()
    }

    fn has_legacy_bill02(&self) -> bool {
        self.bills.iter().any(|bill| {
            matches!(
                bill.number,
                BillNumber::Bill02s | BillNumber::Bill02r | BillNumber::Bill02c
            )
        })
    }

    /// Approval or preserved legacy access opens all Workshop tabs.
    pub fn tabs_unlocked(&self) -> bool {
        !self.unlocked_views.is_empty()
            || self.has_legacy_bill02()
            || self
                .bills
                .iter()
                .any(|bill| bill.number == BillNumber::Bill02Approval)
    }

    /// All rooms share the approval access condition.
    pub fn room_unlocked(&self, _room: WorkshopRoom) -> bool {
        self.tabs_unlocked()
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
    /// Only the reserved application Sonya session may perform this operation.
    #[error("{}", labels::SONYA_SCOPE_REQUIRED)]
    SonyaScopeRequired,
    /// A cue cannot be started or settled in the current state.
    #[error("{}", labels::CUE_STATE_INVALID)]
    CueStateInvalid,
    /// The user database could not be opened, migrated or maintained.
    #[error("Unable to access user state.")]
    #[specta(skip)]
    Database(#[from] DatabaseError),
    /// A user-state query or statement failed in the database driver.
    #[error("Unable to access user state.")]
    #[specta(skip)]
    Query(#[from] turso::Error),
    /// Stored user state could not be encoded or decoded as JSON.
    #[error("The saved user state is invalid.")]
    #[specta(skip)]
    Serialization(#[from] serde_json::Error),
    /// The bus dispatch context needed for a user operation was unavailable.
    #[error("The user service is unavailable.")]
    #[specta(skip)]
    DispatchContext(#[from] DispatchContextError),
    /// Authentication for a generated user operation failed.
    #[error("The user service is unavailable.")]
    #[specta(skip)]
    Auth(#[from] AvesAuthError),
    /// The internal request channel closed before the operation was delivered.
    #[error("The user service is unavailable.")]
    ChannelSend,
    /// The internal reply channel closed before the operation answered.
    #[error("The user service is unavailable.")]
    ChannelReceive,
    /// A gate operation failed; the source error is retained.
    #[error("The user service is unavailable.")]
    #[specta(skip)]
    Gate(#[source] Box<GateError>),
    /// A ticket operation failed; the source error is retained.
    #[error("The user service is unavailable.")]
    #[specta(skip)]
    Ticket(#[source] Box<TicketError>),
    /// The enclave could not read local public root metadata.
    #[error("The user service is unavailable.")]
    #[specta(skip)]
    Enclave(#[source] Box<EnclaveError>),
    /// Machine inventory could not be read.
    #[error("The user service is unavailable.")]
    #[specta(skip)]
    Machine(#[source] Box<MachineError>),
    /// Operating-system entropy was unavailable for a new public identifier.
    #[error("The user service is unavailable.")]
    EntropyUnavailable,
    /// Root custody is locked; personal validator changes require an unlocked root.
    #[error("Unlock your root to change personal validators.")]
    PersonalValidatorRootLocked,
    /// Personal validator changes require an unlocked root, not plaintext custody.
    #[error("Personal validators require an unlocked root.")]
    PersonalValidatorRootNotUnlocked,
    /// The personal chain or its committed validator state is unavailable.
    #[error("The personal validator roster is unavailable.")]
    PersonalValidatorChainUnavailable,
    /// The validator update was rejected and the committed roster is unchanged.
    #[error("The validator change was rejected; the previous roster remains active.")]
    PersonalValidatorUpdateRejected,
    /// The request carried a value the user domain does not accept.
    #[error("The user information is invalid.")]
    InvalidInput,
    /// A response name must contain non-whitespace characters.
    #[error("Enter a name for the response.")]
    ResponseNameBlank,
    /// A response message must contain non-whitespace characters.
    #[error("Enter a message for the response.")]
    ResponseMessageBlank,
    /// The requested saved response does not exist.
    #[error("The response no longer exists.")]
    ResponseNotFound,
    /// A sticky note must contain non-whitespace characters.
    #[error("{}", labels::STICKY_NOTE_BLANK)]
    StickyNoteBlank,
    /// The requested sticky note does not exist.
    #[error("{}", labels::STICKY_NOTE_NOT_FOUND)]
    StickyNoteNotFound,
    /// Stored response identity or provenance is malformed.
    #[error("The saved user state is invalid.")]
    ResponseDataInvalid,
    /// A machine-local avatar asset could not be read or replaced.
    #[error("The profile picture could not be stored or read.")]
    #[specta(skip)]
    AvatarStorage(#[source] std::io::Error),
    /// The selected provider or welcome session changed before the operation completed.
    #[error("The selected provider or welcome session has changed.")]
    FirstTouchStale,
    /// The system clock was unavailable for a timestamped user change.
    #[error("The current time is unavailable.")]
    Clock,
    /// The requested bill does not exist for this user.
    #[error("The achievement has not been earned.")]
    BillMissing,
    /// A generated operation returned a response kind other than the one expected.
    #[error("Unexpected user response: expected {expected}, received {actual}")]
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
            Self::SonyaScopeRequired => "sonya_scope_required",
            Self::CueStateInvalid => "cue_state_invalid",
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
