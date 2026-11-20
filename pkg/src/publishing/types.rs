use aves::auth::AvesAuthError;
use aves::bus::DispatchContextError;
use aves::flow::{FlowExecutionId, FlowId};
use aves::runtime::GeneratedCallError;
use aves::utils::database::DatabaseError;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;
use turso::Error as TursoError;
use uuid::Uuid;

use crate::application_ui::labels::publishing as labels;
use crate::ticket::{ProjectId, PublicationPin, TicketId};

/// Publishing failures at the bus boundary.
#[derive(Debug, Error, specta::Type)]
pub enum PublishingError {
    #[error("{}", labels::PROFILE_NOT_FOUND)]
    ProfileNotFound,
    #[error("{}", labels::PROFILE_NAME_TAKEN)]
    ProfileNameTaken,
    #[error("{}", labels::PROVIDER_UNKNOWN)]
    ProviderUnknown,
    #[error("{}", labels::SETTINGS_INVALID)]
    SettingsInvalid,
    #[error("{}", labels::ASSIGNMENT_MISSING)]
    AssignmentMissing,
    #[error("{}", labels::GRANT_MISSING)]
    GrantMissing,
    #[error("{}", labels::CREDENTIAL_MISSING)]
    CredentialMissing,
    #[error("{}", labels::PROVENANCE_DENIED)]
    ProvenanceDenied,
    #[error("{}", labels::CREDENTIAL_REFUSED)]
    CredentialRefused,
    #[error("{}", labels::SERVICE_UNAVAILABLE)]
    ServiceUnavailable,
    #[error("{}", labels::STORAGE)]
    #[specta(skip)]
    Storage(#[from] DatabaseError),
    /// JSON data could not be encoded or decoded.
    #[error("{}", labels::JSON_FAILED)]
    #[specta(skip)]
    Decode(#[from] serde_json::Error),
    /// A persisted identifier is invalid.
    #[error("{}", labels::INVALID_IDENTIFIER)]
    #[specta(skip)]
    InvalidIdentifier(#[from] uuid::Error),
    /// A persisted operation has an unknown status.
    #[error("{}", labels::INVALID_OPERATION_STATUS)]
    InvalidOperationStatus,
    /// An ignored operation insert had no existing record.
    #[error("{}", labels::OPERATION_RECORD_MISSING)]
    OperationRecordMissing,
    /// A shared publication changed or its expected revision is stale.
    #[error("{}", labels::shared_envelope::CONFLICT)]
    SharedIntentConflict,
    /// The persisted shared publication phase is invalid.
    #[error("{}", labels::shared_envelope::INVALID_PHASE)]
    InvalidSharedIntentPhase,
    #[error("{}", labels::DISPATCH)]
    #[specta(skip)]
    DispatchContext(#[from] DispatchContextError),
    #[error("{}", labels::AUTH)]
    #[specta(skip)]
    Auth(#[from] AvesAuthError),
    #[error("{}", labels::CHANNEL_SEND)]
    ChannelSend,
    #[error("{}", labels::CHANNEL_RECEIVE)]
    ChannelReceive,
    #[error("{}", labels::unexpected_response(.expected, .actual))]
    UnexpectedResponse { expected: String, actual: String },
}

impl From<TursoError> for PublishingError {
    fn from(error: TursoError) -> Self {
        Self::Storage(DatabaseError::from(error))
    }
}

impl rspc::Error for PublishingError {
    fn into_procedure_error(self) -> rspc::ProcedureError {
        rspc::ProcedureError::Resolver(rspc::ResolverError::new(self.to_string(), Some(self)))
    }
}

impl PublishingError {
    pub(crate) fn rpc_code(&self) -> &'static str {
        match self {
            Self::ProfileNotFound => "profile_not_found",
            Self::ProfileNameTaken => "profile_name_taken",
            Self::ProviderUnknown => "provider_unknown",
            Self::SettingsInvalid => "settings_invalid",
            Self::AssignmentMissing => "assignment_missing",
            Self::GrantMissing => "grant_missing",
            Self::CredentialMissing => "credential_missing",
            Self::ProvenanceDenied => "provenance_denied",
            Self::CredentialRefused => "credential_refused",
            Self::ServiceUnavailable => "service_unavailable",
            Self::Storage(_) => "database",
            Self::Decode(_) => "publishing_decode",
            Self::InvalidIdentifier(_) => "invalid_identifier",
            Self::InvalidOperationStatus => "invalid_operation_status",
            Self::OperationRecordMissing => "operation_record_missing",
            Self::SharedIntentConflict => "shared_intent_conflict",
            Self::InvalidSharedIntentPhase => "invalid_shared_intent_phase",
            Self::DispatchContext(_) | Self::Auth(_) | Self::ChannelSend | Self::ChannelReceive => "infrastructure",
            Self::UnexpectedResponse { .. } => "unexpected_response",
        }
    }
}

impl From<GeneratedCallError<PublishingError>> for PublishingError {
    fn from(error: GeneratedCallError<PublishingError>) -> Self {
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

/// Lifecycle state of a publication operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OperationStatus {
    Running,
    Succeeded,
    Failed,
    Cancelled,
    Uncertain,
}

/// Durable effect boundary for a shared publication.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum SharedIntentPhase {
    Frozen,
    Persisted,
    WrapsStaged,
    SubmissionStarted,
    PendingUncertain,
    Committed,
    Rejected,
    CancelledBeforeSubmission,
}

impl SharedIntentPhase {
    pub(super) fn parse(value: &str) -> Result<Self, PublishingError> {
        match value {
            "frozen" => Ok(Self::Frozen),
            "persisted" => Ok(Self::Persisted),
            "wraps_staged" => Ok(Self::WrapsStaged),
            "submission_started" => Ok(Self::SubmissionStarted),
            "pending_uncertain" => Ok(Self::PendingUncertain),
            "committed" => Ok(Self::Committed),
            "rejected" => Ok(Self::Rejected),
            "cancelled_before_submission" => Ok(Self::CancelledBeforeSubmission),
            _ => Err(PublishingError::InvalidSharedIntentPhase),
        }
    }
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Frozen => "frozen",
            Self::Persisted => "persisted",
            Self::WrapsStaged => "wraps_staged",
            Self::SubmissionStarted => "submission_started",
            Self::PendingUncertain => "pending_uncertain",
            Self::Committed => "committed",
            Self::Rejected => "rejected",
            Self::CancelledBeforeSubmission => "cancelled_before_submission",
        }
    }

    pub(super) fn permits(self, next: Self) -> bool {
        matches!(
            (self, next),
            (Self::Frozen, Self::Persisted | Self::CancelledBeforeSubmission)
                | (Self::Persisted, Self::WrapsStaged | Self::CancelledBeforeSubmission)
                | (
                    Self::WrapsStaged,
                    Self::SubmissionStarted | Self::CancelledBeforeSubmission
                )
                | (
                    Self::SubmissionStarted,
                    Self::PendingUncertain | Self::Committed | Self::Rejected
                )
                | (Self::PendingUncertain, Self::Committed | Self::Rejected)
        )
    }
}

/// Per-item outcome classification.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ItemCategory {
    Applied,
    AlreadyCurrent,
    Rejected,
    Denied,
    Unavailable,
    Cancelled,
    Uncertain,
    Failed,
}

/// Result of publishing one item.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ItemResult {
    pub item: String,
    pub category: ItemCategory,
    pub object_id: Option<String>,
    pub summary: Option<String>,
}
/// Collected per-item outcomes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct OperationResult {
    pub items: Vec<ItemResult>,
}
/// Durable operation identity and outcome.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct OperationRecord {
    pub id: Uuid,
    #[schemars(with = "String")]
    pub flow_id: FlowId,
    pub flow_node_id: String,
    #[schemars(with = "String")]
    pub flow_execution_id: FlowExecutionId,
    pub project_id: Option<ProjectId>,
    pub ticket_id: Option<TicketId>,
    pub provider: String,
    pub destination: String,
    pub status: OperationStatus,
    pub result: Option<OperationResult>,
    pub started_at: i64,
    pub finished_at: Option<i64>,
    #[serde(default)]
    pub workshop_pin_json: Option<PublicationPin>,
    #[serde(default)]
    pub workshop_pin_matched: Option<bool>,
}
/// Provider identity and configuration schema.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ProviderInfo {
    pub identity: String,
    pub display_name: String,
    pub schema: Value,
}
/// Named provider configuration and assignments.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct Profile {
    pub id: Uuid,
    pub name: String,
    pub provider: String,
    pub settings: Value,
    pub project_ids: Vec<ProjectId>,
}
/// Locally known credential configuration.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum CredentialFact {
    NotRequired,
    Missing,
    Present { granted: bool, origin_matches: bool },
}
/// Reason configuration facts cannot be determined.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub enum UnavailableReason {
    SharingNotEnabled,
}
/// Configuration state only, never proof of network authentication.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct ConfigurationFacts {
    pub profile_id: Uuid,
    pub provider: String,
    pub credential: CredentialFact,
    pub unavailable: Option<UnavailableReason>,
}
/// Non-secret credential metadata.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct CredentialSummary {
    pub id: Uuid,
    pub name: String,
    pub kind: String,
    pub origin: String,
    pub created_at: i64,
    pub updated_at: i64,
}
/// A credential's project grant and current existence.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct CredentialGrant {
    pub credential_id: Uuid,
    pub project_id: ProjectId,
    pub granted_at: i64,
    pub credential_present: bool,
}
/// Materialized Flow node configuration.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct Materialized {
    pub node_kind: String,
    pub node_configuration: Value,
}
