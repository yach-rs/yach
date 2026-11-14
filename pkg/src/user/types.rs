use std::collections::BTreeSet;

use aves::auth::AvesAuthError;
use aves::bus::DispatchContextError;
use aves::coordination::UserId;
use aves::machine::{MachineError, MachineStatus};
use aves::runtime::GeneratedCallError;
use aves::utils::database::DatabaseError;
use corv::DiscussSessionId;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::application_ui::labels::user as labels;
use crate::enclave::EnclaveError;
use crate::gate::GateError;
use crate::ticket::{ProjectId, TicketError};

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
}

impl BillNumber {
    pub(super) fn view(self) -> ViewKey {
        match self {
            Self::Bill01 => ViewKey::Flows,
            Self::Bill02s => ViewKey::Context,
            Self::Bill02r => ViewKey::River,
            Self::Bill02c => ViewKey::Terrain,
        }
    }
}

/// A durable achievement and its once-only celebration state.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct Bill {
    pub number: BillNumber,
    pub reason: String,
    pub earned_at: i64,
    pub celebration_shown: bool,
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
    /// The request carried a value the user domain does not accept.
    #[error("{}", labels::INVALID_INPUT)]
    InvalidInput,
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
