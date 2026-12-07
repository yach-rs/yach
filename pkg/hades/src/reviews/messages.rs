use aves::bus::BusRpcContext;
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;
use uuid::Uuid;

use super::domain::ReviewDomain;
use super::types::{
    DecisionKind, Finding, FindingDraft, FindingFields, FindingId, Review, ReviewBinding, ReviewDetail, ReviewError,
    ReviewField, ReviewFinalizationMessage, ReviewId, ReviewSchema, ReviewSchemaId, ReviewSummary, ReviewTask,
};
use crate::tasks::{TaskId, TaskSchemaId};
use crate::ticket::TicketId;

/// Reviews actor request routed over the application bus.
pub struct ReviewRequest {
    pub payload: ReviewRequestPayload,
    pub reply_to: oneshot::Sender<Result<ReviewResponse, ReviewError>>,
}

/// Review and finding operations.
#[aves::bus_requests(marker = ReviewDomain, context = BusRpcContext, root_error = ReviewError, domain_error = ReviewError)]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ReviewRequestPayload {
    /// List reusable review schemas.
    #[operation(name = "listReviewSchemas", kind = "query", response = ReviewSchemasListedOutput, response_variant = "ReviewSchemasListed")]
    ListReviewSchemas,
    /// Create or revise a reusable review schema.
    #[operation(name = "saveReviewSchema", kind = "mutation", response = ReviewSchemaSavedOutput, response_variant = "ReviewSchemaSaved")]
    SaveReviewSchema {
        id: Option<ReviewSchemaId>,
        name: String,
        fields: Vec<ReviewField>,
        task_schema_id: Option<TaskSchemaId>,
        #[serde(default)]
        allow_parent: bool,
        #[serde(default)]
        finalization_message: Option<ReviewFinalizationMessage>,
    },
    /// Remove a reusable review schema. Reviews keep their own snapshot of it, and a phase that named it as its
    /// default opens new reviews without a schema.
    #[operation(name = "deleteReviewSchema", kind = "mutation", response = ReviewSchemaDeletedOutput, response_variant = "ReviewSchemaDeleted")]
    DeleteReviewSchema { schema_id: ReviewSchemaId },
    /// Create a review in the caller's phase, using its default schema unless one is selected.
    #[operation(name = "createReview", kind = "mutation", response = ReviewCreatedOutput, response_variant = "ReviewCreated")]
    CreateReview {
        ticket_id: TicketId,
        request: String,
        #[serde(default)]
        schema_id: Option<ReviewSchemaId>,
        #[serde(default)]
        /// Requires an opted-in schema and an existing pending parent in the same phase.
        child_of: Option<ReviewId>,
        #[serde(default)]
        tasks: Vec<TaskId>,
        #[serde(default)]
        workbooks: Vec<Uuid>,
        #[serde(default)]
        parent_of: Vec<ReviewId>,
    },
    /// Open a review in a phase selected by the user.
    #[privileged(reason = "Only the user can create a review outside a verified agent session")]
    #[serde(skip)]
    #[operation(name = "createReviewAsUser", kind = "mutation", response = ReviewCreatedOutput, response_variant = "ReviewCreated")]
    CreateReviewAsUser {
        ticket_id: TicketId,
        stage_number: u32,
        request: String,
        schema_id: Option<ReviewSchemaId>,
    },
    /// Update a pending review's request or replace its links.
    #[operation(name = "updateReview", kind = "mutation", response = ReviewUpdatedOutput, response_variant = "ReviewUpdated")]
    UpdateReview {
        review_id: ReviewId,
        request: Option<String>,
        tasks: Option<Vec<TaskId>>,
        workbooks: Option<Vec<Uuid>>,
        parent_of: Option<Vec<ReviewId>>,
    },
    /// Add findings governed by the review's pinned schema, with optional proposed tasks.
    #[operation(name = "addFindings", kind = "mutation", response = FindingsAddedOutput, response_variant = "FindingsAdded")]
    AddFindings {
        review_id: ReviewId,
        findings: Vec<FindingDraft>,
    },
    /// Decide a finding; Modify requires a reason telling the author what to change.
    #[operation(name = "decideFinding", kind = "mutation", response = FindingDecidedOutput, response_variant = "FindingDecided")]
    DecideFinding {
        finding_id: FindingId,
        decision: DecisionKind,
        reason: Option<String>,
    },
    /// As the author, revise a finding in response to the latest Modify decision's sequence.
    #[operation(name = "reviseFinding", kind = "mutation", response = FindingRevisedOutput, response_variant = "FindingRevised")]
    ReviseFinding {
        finding_id: FindingId,
        responds_to: u32,
        title: Option<String>,
        expected: Option<String>,
        actual: Option<String>,
        impact: Option<String>,
        risk: Option<String>,
        evidence: Option<String>,
        fields: Option<FindingFields>,
        tasks: Option<Vec<ReviewTask>>,
    },
    /// Link a remediation task to a finding.
    #[operation(name = "linkRemediationTask", kind = "mutation", response = RemediationTaskLinkedOutput, response_variant = "RemediationTaskLinked")]
    LinkRemediationTask { finding_id: FindingId, task_id: TaskId },
    /// Record explicit verification of an earlier finalized Fix. Visible when this review finalizes.
    #[operation(name = "verifyFixFinding", kind = "mutation", response = ReviewUpdatedOutput, response_variant = "ReviewUpdated")]
    VerifyFixFinding { review_id: ReviewId, finding_id: FindingId },
    /// Adopt a deferred descendant finding by reference, without adopting its proposed tasks.
    #[operation(name = "adoptFinding", kind = "mutation", response = ReviewUpdatedOutput, response_variant = "ReviewUpdated")]
    AdoptFinding { review_id: ReviewId, finding_id: FindingId },
    /// Copy one child proposal onto a finding written or adopted by the root. Indexes are zero-based.
    #[operation(name = "adoptTask", kind = "mutation", response = ReviewUpdatedOutput, response_variant = "ReviewUpdated")]
    AdoptTask {
        review_id: ReviewId,
        source_finding_id: FindingId,
        source_index: u32,
        target_finding_id: FindingId,
    },
    /// A child hands off to its parent without a verdict. A root finalizes only after adjudication.
    #[operation(name = "finalizeReview", kind = "mutation", response = ReviewFinalizedOutput, response_variant = "ReviewFinalized")]
    FinalizeReview { review_id: ReviewId },
    /// List ticket reviews, newest request first.
    #[operation(name = "listReviews", kind = "query", response = ReviewsListedOutput, response_variant = "ReviewsListed")]
    ListReviews { ticket_id: TicketId },
    /// Read a review with resolved links and user-facing finding numbers (e.g. Finding 07 is findingNumber 7).
    #[operation(name = "readReview", kind = "query", response = ReviewReadOutput, response_variant = "ReviewRead")]
    ReadReview { review_id: ReviewId },
    /// A write bound to a verified session by the forwarder.
    #[serde(skip)]
    AttributedWrite {
        payload: Box<ReviewRequestPayload>,
        binding: ReviewBinding,
    },
    /// Record a user decision on a finding.
    #[privileged(reason = "Only the user may decide as the user")]
    #[serde(skip)]
    DecideFindingAsUser {
        finding_id: FindingId,
        decision: DecisionKind,
        reason: Option<String>,
    },
    /// Finalize a review as the user.
    #[privileged(reason = "Only the user may finalize as the user")]
    #[serde(skip)]
    FinalizeReviewAsUser { review_id: ReviewId },
}

#[expect(
    clippy::disallowed_macros,
    reason = "Aves-generated protocol diagnostics use format!"
)]
mod responses {
    use super::{Finding, Review, ReviewDetail, ReviewSchema, ReviewSchemaId, ReviewSummary};
    use serde::{Deserialize, Serialize};

    /// Responses to review requests.
    #[aves::bus_responses]
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub enum ReviewResponse {
        ReviewSchemasListed { schemas: Vec<ReviewSchema> },
        ReviewSchemaSaved { schema: ReviewSchema },
        ReviewSchemaDeleted { schema_id: ReviewSchemaId },
        ReviewCreated { review: Review },
        ReviewUpdated { review: Review },
        FindingsAdded { findings: Vec<Finding> },
        FindingDecided { finding: Finding },
        FindingRevised { finding: Finding },
        RemediationTaskLinked { finding: Finding },
        ReviewFinalized { review: ReviewSummary },
        ReviewsListed { reviews: Vec<ReviewSummary> },
        ReviewRead { detail: ReviewDetail },
    }
}

pub use responses::{
    FindingDecidedOutput, FindingRevisedOutput, FindingsAddedOutput, RemediationTaskLinkedOutput, ReviewCreatedOutput,
    ReviewFinalizedOutput, ReviewReadOutput, ReviewResponse, ReviewSchemaDeletedOutput, ReviewSchemaSavedOutput,
    ReviewSchemasListedOutput, ReviewUpdatedOutput, ReviewsListedOutput,
};

/// Ticket review changes.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ReviewBroadcast {
    ReviewsChanged { ticket_id: TicketId },
    SchemasChanged,
}
