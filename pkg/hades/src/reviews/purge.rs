use turso::Connection;

use super::types::ReviewError;
use crate::ticket::TicketId;

const PURGE_TICKET_REVIEWS: &str = include_str!("queries/purge_ticket_reviews.sql");
const CROSS_REFERENCE: &str = include_str!("queries/purge_ticket_reviews_cross_reference.sql");

/// Remove ticket reviews and their dependent records in the caller's archive transaction.
pub(crate) async fn purge_ticket_reviews(tx: &Connection, ticket_id: &TicketId) -> Result<[u64; 9], ReviewError> {
    let mut rows = tx.query(CROSS_REFERENCE, (ticket_id.0.as_str(),)).await?;
    if rows.next().await?.is_some() {
        return Err(ReviewError::BindingMismatch);
    }
    drop(rows);
    let mut counts = [0; 9];
    for (count, statement) in counts.iter_mut().zip(
        PURGE_TICKET_REVIEWS
            .split(';')
            .filter(|s| !s.trim().is_empty()),
    ) {
        *count = tx.execute(statement, (ticket_id.0.as_str(),)).await?;
    }
    Ok(counts)
}
