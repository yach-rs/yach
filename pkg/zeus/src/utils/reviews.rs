//! Shared ticket review reads. Surfaces follow the ticket with `ProjectStore::watch_ticket` and
//! re-read these held queries when notified.

use std::sync::Arc;

use hades::reviews::{
    DecideFindingAsUserInput, DecisionKind, FinalizeReviewAsUserInput, Finding, FindingId, ListReviewsInput,
    ReadReviewInput, ReviewDetail, ReviewError, ReviewId, ReviewSummary, dispatch_list_reviews, dispatch_read_review,
};
use hades::ticket::TicketId;
use hermes::{Scope, SharedProjects};

use crate::application::shell::services::DomainServices;

/// List the ticket's reviews through its held store query.
pub(crate) async fn list(store: &SharedProjects, ticket: &TicketId) -> Result<Vec<ReviewSummary>, ReviewError> {
    store
        .query(Scope::Ticket, &ticket.0, "reviews:list", |requests| {
            let ticket_id = ticket.clone();
            async move { dispatch_list_reviews(&requests, ListReviewsInput { ticket_id }).await }
        })
        .await
        .map(|output| output.reviews.clone())
}

/// Read one review; each review has a separate held question.
pub(crate) async fn detail(
    store: &SharedProjects,
    ticket: &TicketId,
    review_id: ReviewId,
) -> Result<Arc<ReviewDetail>, ReviewError> {
    let mut key = "reviews:detail:".to_owned();
    key.push_str(&review_id.0.to_string());
    store
        .query(Scope::Ticket, &ticket.0, &key, |requests| async move {
            dispatch_read_review(&requests, ReadReviewInput { review_id })
                .await
                .map(|output| output.detail)
        })
        .await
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
