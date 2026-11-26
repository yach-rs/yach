use turso::Connection;
use uuid::Uuid;

use super::actor::ReviewsActor;
use super::finalize::summary;
use super::types::{Finding, FindingDetail, Review, ReviewDetail, ReviewError, ReviewId, ReviewSummary, ReviewTaskRef};
use super::write_findings::load_findings;
use super::write_review::load_review;
use crate::ticket::TicketId;

const REVIEW_LIST: &str = include_str!("queries/review_list.sql");

impl ReviewsActor {
    pub(super) async fn list_reviews(&self, ticket_id: TicketId) -> Result<Vec<ReviewSummary>, ReviewError> {
        let conn = self.connection().await?;
        let mut rows = conn.query(REVIEW_LIST, (ticket_id.0.clone(),)).await?;
        let mut ids = Vec::new();
        while let Some(row) = rows.next().await? {
            let value: String = row.get(0)?;
            let id = Uuid::parse_str(&value).map_err(|_| ReviewError::UnexpectedResponse {
                expected: "UUID".to_owned(),
                actual: value,
            })?;
            ids.push(ReviewId(id));
        }
        drop(rows);
        let mut reviews = Vec::with_capacity(ids.len());
        for id in ids {
            reviews.push(Self::review_summary(&conn, &id).await?);
        }
        Ok(reviews)
    }

    pub(super) async fn read_review(&self, review_id: ReviewId) -> Result<ReviewDetail, ReviewError> {
        let conn = self.connection().await?;
        let review = load_review(&conn, &review_id).await?;
        let findings = Self::review_findings(&conn, &review).await?;
        let mut children = Vec::with_capacity(review.parent_of.len());
        for id in &review.parent_of {
            children.push(Self::review_summary(&conn, id).await?);
        }
        drop(conn);

        let ids = review
            .tasks
            .iter()
            .copied()
            .chain(
                findings
                    .iter()
                    .filter_map(|finding| finding.remediation_task),
            )
            .collect();
        let resolved = self.resolve_tasks(ids).await?;
        let tasks = review
            .tasks
            .iter()
            .map(|id| {
                resolved
                    .get(id)
                    .cloned()
                    .unwrap_or(ReviewTaskRef::Unavailable { id: *id })
            })
            .collect();
        let findings = findings
            .into_iter()
            .map(|finding| {
                let remediation = finding.remediation_task.map(|id| {
                    resolved
                        .get(&id)
                        .cloned()
                        .unwrap_or(ReviewTaskRef::Unavailable { id })
                });
                FindingDetail { finding, remediation }
            })
            .collect();
        let workbooks = self
            .resolve_workbooks(&review.ticket_id, &review.workbooks)
            .await?;
        Ok(ReviewDetail {
            id: review.id,
            ticket_id: review.ticket_id,
            request: review.request,
            result: review.result,
            requested_at: review.requested_at,
            finalized_at: review.finalized_at,
            tasks,
            workbooks,
            children,
            findings,
        })
    }

    async fn review_findings(conn: &Connection, review: &Review) -> Result<Vec<Finding>, ReviewError> {
        load_findings(conn, &review.id).await
    }

    async fn review_summary(conn: &Connection, id: &ReviewId) -> Result<ReviewSummary, ReviewError> {
        let review = load_review(conn, id).await?;
        let findings = Self::review_findings(conn, &review).await?;
        let states = findings
            .iter()
            .map(|finding| finding.effective)
            .collect::<Vec<_>>();
        Ok(summary(&review, &states))
    }
}
