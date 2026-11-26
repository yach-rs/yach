use aves::auth::AvesAuthError;
use aves::bus::DispatchContextError;
use aves::runtime::GeneratedCallError;
use aves::utils::database::DatabaseError;
use aves::utils::errors::SharedInfraError;
use corv::DiscussError;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use turso::Error as TursoError;
use uuid::Uuid;

use crate::documents::DocumentsError;
use crate::labels::reviews as labels;
use crate::project::ProjectError;
use crate::tasks::{TaskError, TaskId};
use crate::ticket::{TicketError, TicketId};
use crate::utils::session_attribution::UnresolvedSessionClass;

/// Identity of a review.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(transparent)]
pub struct ReviewId(pub Uuid);

/// Identity of a finding.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(transparent)]
pub struct FindingId(pub Uuid);

/// Outcome of a review.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ReviewResult {
    Pending,
    Pass,
    Fail,
}

/// An appended finding decision.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum DecisionKind {
    Fix,
    NoFix,
    Reject,
    Modify,
}

impl ReviewResult {
    /// Stable database representation.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Pass => "pass",
            Self::Fail => "fail",
        }
    }

    /// Decode a database representation.
    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "pending" => Some(Self::Pending),
            "pass" => Some(Self::Pass),
            "fail" => Some(Self::Fail),
            _ => None,
        }
    }
}

impl DecisionKind {
    /// Stable database representation.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fix => "fix",
            Self::NoFix => "nofix",
            Self::Reject => "reject",
            Self::Modify => "modify",
        }
    }

    /// Decode a database representation.
    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "fix" => Some(Self::Fix),
            "nofix" => Some(Self::NoFix),
            "reject" => Some(Self::Reject),
            "modify" => Some(Self::Modify),
            _ => None,
        }
    }
}

/// Current disposition of a finding.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum EffectiveState {
    Undecided,
    Outstanding,
    Fix,
    NoFix,
    Reject,
}

/// Verified identity of a reviewer or decision maker.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ReviewActor {
    User,
    Agent {
        provider: String,
        name: String,
        session_id: String,
    },
}

/// Verified authorization context, not a persisted record.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReviewBinding {
    pub ticket_id: TicketId,
    pub stage_number: u32,
    pub actor: ReviewActor,
}

/// One immutable decision in a finding's history.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Decision {
    pub sequence: u32,
    pub kind: DecisionKind,
    pub actor: ReviewActor,
    pub reason: Option<String>,
    pub decided_at: i64,
}

/// Stored finding and its decision history.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    pub id: FindingId,
    pub review_id: ReviewId,
    pub actor: ReviewActor,
    pub title: String,
    pub expected: String,
    pub actual: String,
    pub impact: String,
    pub risk: String,
    pub evidence: String,
    pub decisions: Vec<Decision>,
    pub remediation_task: Option<TaskId>,
    pub revision_marker: Option<u32>,
    pub effective: EffectiveState,
    pub requested_at: i64,
    pub finalized_at: Option<i64>,
}

/// Required authored fields of a new finding.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FindingDraft {
    pub title: String,
    pub expected: String,
    pub actual: String,
    pub impact: String,
    pub risk: String,
    pub evidence: String,
}

/// A ticket-wide review and its linked records.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Review {
    pub id: ReviewId,
    pub ticket_id: TicketId,
    pub request: String,
    pub result: ReviewResult,
    pub tasks: Vec<TaskId>,
    pub workbooks: Vec<Uuid>,
    pub findings: Vec<FindingId>,
    pub parent_of: Vec<ReviewId>,
    pub requested_at: i64,
    pub finalized_at: Option<i64>,
}

/// Summary of one review.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReviewSummary {
    pub id: ReviewId,
    pub request: String,
    pub result: ReviewResult,
    pub requested_at: i64,
    pub finalized_at: Option<i64>,
    pub finding_total: u32,
    pub finding_terminal: u32,
}

/// Review with resolved links and findings.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReviewDetail {
    pub id: ReviewId,
    pub ticket_id: TicketId,
    pub request: String,
    pub result: ReviewResult,
    pub requested_at: i64,
    pub finalized_at: Option<i64>,
    pub tasks: Vec<ReviewTaskRef>,
    pub workbooks: Vec<ReviewWorkbookRef>,
    pub children: Vec<ReviewSummary>,
    pub findings: Vec<FindingDetail>,
}

/// Stored finding and the projection of its remediation task, when linked.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FindingDetail {
    pub finding: Finding,
    pub remediation: Option<ReviewTaskRef>,
}

/// A task reference, including unavailable targets.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ReviewTaskRef {
    Resolved {
        id: TaskId,
        title: String,
        stage_number: u32,
    },
    Unavailable {
        id: TaskId,
    },
}

/// Scope of a workbook, including a ticket's own workbook.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum WorkbookLevel {
    Global,
    Project,
    Ticket,
}

/// A workbook reference, including unavailable targets.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ReviewWorkbookRef {
    Resolved {
        id: Uuid,
        name: String,
        level: WorkbookLevel,
    },
    Unavailable {
        id: Uuid,
    },
}

/// Failures of a reviews operation.
#[derive(Debug, Error, specta::Type)]
pub enum ReviewError {
    /// The review does not exist.
    #[error("{}", labels::REVIEW_NOT_FOUND)]
    ReviewNotFound,
    /// The finding does not exist.
    #[error("{}", labels::FINDING_NOT_FOUND)]
    FindingNotFound,
    /// The request is empty.
    #[error("{}", labels::REQUEST_EMPTY)]
    RequestEmpty,
    /// A required finding field is empty.
    #[error("{}", labels::FINDING_FIELD_EMPTY)]
    FindingFieldEmpty,
    /// The linked task is unavailable.
    #[error("{}", labels::TASK_UNAVAILABLE)]
    TaskUnavailable,
    /// The task belongs to another ticket.
    #[error("{}", labels::TASK_WRONG_TICKET)]
    TaskWrongTicket,
    /// The linked workbook is unavailable.
    #[error("{}", labels::WORKBOOK_UNAVAILABLE)]
    WorkbookUnavailable,
    /// The parent reference is invalid.
    #[error("{}", labels::PARENT_INVALID)]
    ParentInvalid,
    /// The review is no longer pending.
    #[error("{}", labels::REVIEW_NOT_PENDING)]
    ReviewNotPending,
    /// The review cannot yet be finalized.
    #[error("{}", labels::REVIEW_NOT_FINALIZABLE)]
    ReviewNotFinalizable,
    /// A reason is required.
    #[error("{}", labels::REASON_REQUIRED)]
    ReasonRequired,
    /// The decision was based on stale state.
    #[error("{}", labels::DECISION_STALE)]
    DecisionStale,
    /// The finding is not outstanding.
    #[error("{}", labels::NOT_OUTSTANDING)]
    NotOutstanding,
    /// The caller is not the author.
    #[error("{}", labels::NOT_AUTHOR)]
    NotAuthor,
    /// The verified binding does not match the ticket.
    #[error("{}", labels::BINDING_MISMATCH)]
    BindingMismatch,
    /// The session cannot be resolved to a ticket stage.
    #[error("{}", labels::SESSION_UNRESOLVED)]
    SessionUnresolved(UnresolvedSessionClass),
    /// Resolving the caller's identity failed.
    #[error("{}", labels::RESPONSE)]
    #[specta(skip)]
    IdentityResolution(#[source] DiscussError),
    /// The ticket is not active.
    #[error("{}", labels::TICKET_NOT_ACTIVE)]
    TicketNotActive,
    /// The ticket is archived.
    #[error("{}", labels::TICKET_ARCHIVED)]
    TicketArchived,
    /// The ticket does not exist.
    #[error("{}", labels::TICKET_NOT_FOUND)]
    TicketNotFound,
    /// Ticket operation failed.
    #[error("{}", labels::TICKET_OPERATION)]
    #[specta(skip)]
    Ticket(#[from] TicketError),
    /// Task operation failed.
    #[error("{}", labels::TASK_OPERATION)]
    #[specta(skip)]
    Tasks(#[from] TaskError),
    /// Project operation failed.
    #[error("{}", labels::PROJECT_OPERATION)]
    #[specta(skip)]
    Project(#[from] ProjectError),
    /// Documents operation failed.
    #[error("{}", labels::DOCUMENTS_OPERATION)]
    #[specta(skip)]
    Documents(#[from] DocumentsError),
    /// Review storage failed.
    #[error("{}", labels::STORAGE)]
    #[specta(skip)]
    Storage(#[from] DatabaseError),
    /// JSON processing failed; the source is retained for diagnostics.
    #[error("{}", labels::SERIALIZATION)]
    #[specta(skip)]
    Serialization(#[from] serde_json::Error),
    /// Authentication failed.
    #[error("{}", labels::RESPONSE)]
    #[specta(skip)]
    Auth(#[from] AvesAuthError),
    /// Dispatch context could not be constructed.
    #[error("{}", labels::RESPONSE)]
    #[specta(skip)]
    DispatchContext(#[from] DispatchContextError),
    /// A dispatched operation returned an unexpected response.
    #[error("{}", labels::RESPONSE)]
    UnexpectedResponse { expected: String, actual: String },
    /// The request channel closed.
    #[error("{}", labels::REQUEST)]
    ChannelSend,
    /// The response channel closed.
    #[error("{}", labels::RESPONSE)]
    ChannelReceive,
}

impl rspc::Error for ReviewError {
    fn into_procedure_error(self) -> rspc::ProcedureError {
        rspc::ProcedureError::Resolver(rspc::ResolverError::new(self.to_string(), Some(self)))
    }
}

impl From<TursoError> for ReviewError {
    fn from(error: TursoError) -> Self {
        Self::Storage(DatabaseError::from(error))
    }
}

impl From<SharedInfraError> for ReviewError {
    fn from(error: SharedInfraError) -> Self {
        match error {
            SharedInfraError::ChannelSend { .. } => Self::ChannelSend,
            SharedInfraError::ChannelRecv { .. }
            | SharedInfraError::OneshotReplyTimeout { .. }
            | SharedInfraError::OneshotReplyMissing { .. } => Self::ChannelReceive,
        }
    }
}

macro_rules! generated_error {
    ($error:ty, $convert:expr) => {
        impl From<GeneratedCallError<$error>> for ReviewError {
            fn from(error: GeneratedCallError<$error>) -> Self {
                match error {
                    GeneratedCallError::DomainError(error) => $convert(error),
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
    };
}
generated_error!(ReviewError, std::convert::identity);
generated_error!(TicketError, Self::Ticket);
generated_error!(TaskError, Self::Tasks);
generated_error!(ProjectError, Self::Project);
generated_error!(DocumentsError, Self::Documents);

impl ReviewError {
    /// Returns the stable RPC classification.
    pub fn rpc_code(&self) -> &'static str {
        match self {
            Self::ReviewNotFound => "review_not_found",
            Self::FindingNotFound => "finding_not_found",
            Self::RequestEmpty => "request_empty",
            Self::FindingFieldEmpty => "finding_field_empty",
            Self::TaskUnavailable => "task_unavailable",
            Self::TaskWrongTicket => "task_wrong_ticket",
            Self::WorkbookUnavailable => "workbook_unavailable",
            Self::ParentInvalid => "parent_invalid",
            Self::ReviewNotPending => "review_not_pending",
            Self::ReviewNotFinalizable => "review_not_finalizable",
            Self::ReasonRequired => "reason_required",
            Self::DecisionStale => "decision_stale",
            Self::NotOutstanding => "not_outstanding",
            Self::NotAuthor => "not_author",
            Self::BindingMismatch => "binding_mismatch",
            Self::SessionUnresolved(_) => "session_unresolved",
            Self::TicketNotActive => "ticket_not_active",
            Self::TicketArchived => "ticket_archived",
            Self::TicketNotFound => "ticket_not_found",
            Self::Storage(_) => "database",
            Self::Serialization(_) => "serialization",
            Self::UnexpectedResponse { .. } => "unexpected_response",
            Self::IdentityResolution(_)
            | Self::Ticket(_)
            | Self::Tasks(_)
            | Self::Project(_)
            | Self::Documents(_)
            | Self::Auth(_)
            | Self::DispatchContext(_)
            | Self::ChannelSend
            | Self::ChannelReceive => "infrastructure",
        }
    }
}
