use aves::bus::BusRpcContext;
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;
use uuid::Uuid;

use super::domain::ReviewDomain;
use super::types::{
    DecisionKind, Finding, FindingDraft, FindingId, Review, ReviewBinding, ReviewDetail, ReviewError, ReviewId,
    ReviewSummary,
};
use crate::tasks::TaskId;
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
    /// Create a ticket review with optional task, workbook and child review links.
    #[operation(name = "createReview", kind = "mutation", response = ReviewCreatedOutput, response_variant = "ReviewCreated")]
    CreateReview {
        ticket_id: TicketId,
        request: String,
        #[serde(default)]
        tasks: Vec<TaskId>,
        #[serde(default)]
        workbooks: Vec<Uuid>,
        #[serde(default)]
        parent_of: Vec<ReviewId>,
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
    /// Add findings; each requires title, expected, actual, impact, risk and evidence.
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
    },
    /// Link a remediation task to a finding.
    #[operation(name = "linkRemediationTask", kind = "mutation", response = RemediationTaskLinkedOutput, response_variant = "RemediationTaskLinked")]
    LinkRemediationTask { finding_id: FindingId, task_id: TaskId },
    /// Finalize when every finding is decided and no Modify remains outstanding; no findings means Pass.
    #[operation(name = "finalizeReview", kind = "mutation", response = ReviewFinalizedOutput, response_variant = "ReviewFinalized")]
    FinalizeReview { review_id: ReviewId },
    /// List ticket reviews, newest request first.
    #[operation(name = "listReviews", kind = "query", response = ReviewsListedOutput, response_variant = "ReviewsListed")]
    ListReviews { ticket_id: TicketId },
    /// Read a review with its findings and resolved links.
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
    use super::{Finding, Review, ReviewDetail, ReviewSummary};
    use serde::{Deserialize, Serialize};

    /// Responses to review requests.
    #[aves::bus_responses]
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub enum ReviewResponse {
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
    ReviewFinalizedOutput, ReviewReadOutput, ReviewResponse, ReviewUpdatedOutput, ReviewsListedOutput,
};

/// Ticket review changes.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ReviewBroadcast {
    ReviewsChanged { ticket_id: TicketId },
}
