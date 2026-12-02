//! Shared ticket review reads. Surfaces follow the ticket with `ProjectStore::watch_ticket` and
//! re-read these held queries when notified.

use std::sync::Arc;

use hades::reviews::{
    DecideFindingAsUserInput, DecisionKind, FinalizeReviewAsUserInput, Finding, FindingId, ReviewDetail, ReviewError,
    ReviewId, ReviewSummary,
};
use hades::ticket::TicketId;
use hermes::{Scope, Store, shared};

use crate::application::shell::services::DomainServices;

/// List the ticket's reviews through its held store query.
pub(crate) async fn list(store: &Store, ticket: &TicketId) -> Result<Vec<ReviewSummary>, Option<ReviewError>> {
    shared::reviews(ticket)
        .ask(store)
        .await
        .map(|output| output.reviews.clone())
}

/// Read one review; each review has a separate held question.
pub(crate) async fn detail(
    store: &Store,
    ticket: &TicketId,
    review_id: ReviewId,
) -> Result<Arc<ReviewDetail>, Option<ReviewError>> {
    shared::review(ticket, review_id)
        .ask(store)
        .await
        .map(|output| Arc::new(output.detail.clone()))
}

/// Record a user decision and invalidate the ticket's held answers after success.
pub(crate) async fn decide(
    domains: &DomainServices,
    ticket: &TicketId,
    finding_id: FindingId,
    decision: DecisionKind,
    reason: Option<String>,
) -> Result<Finding, ReviewError> {
    let output = domains
        .reviews
        .decide_finding_as_user(DecideFindingAsUserInput {
            finding_id,
            decision,
            reason,
        })
        .await?;
    domains.store.invalidate(Scope::Ticket, &ticket.0);
    Ok(output.finding)
}

/// Finalize as the user and invalidate the ticket's held answers after success.
pub(crate) async fn finalize(
    domains: &DomainServices,
    ticket: &TicketId,
    review_id: ReviewId,
) -> Result<ReviewSummary, ReviewError> {
    let output = domains
        .reviews
        .finalize_review_as_user(FinalizeReviewAsUserInput { review_id })
        .await?;
    domains.store.invalidate(Scope::Ticket, &ticket.0);
    Ok(output.review)
}
