use turso::Connection;
use uuid::Uuid;

use super::actor::ReviewsActor;
use super::adoption::{adopted_findings, adopted_tasks};
use super::finalize::{resolved, summary};
use super::types::{FindingDetail, ReviewDetail, ReviewError, ReviewId, ReviewSummary, ReviewTaskRef};
use super::write_review::{child_ids, load_review};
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
        let (branch, all_deferred) = Self::review_branch(&conn, &review).await?;
        let is_resolved = resolved(&review, branch.iter().flat_map(|(_, findings)| findings));
        let mut child_ids = child_ids(&conn, review_id).await?;
        for id in &review.parent_of {
            if !child_ids.contains(id) {
                child_ids.push(*id);
            }
        }
        let mut children = Vec::with_capacity(child_ids.len());
        for id in child_ids {
            children.push(Self::review_summary(&conn, &id).await?);
        }
        let adopted_findings = adopted_findings(&conn, review_id).await?;
        let adopted_tasks = adopted_tasks(&conn, review_id).await?;
        drop(conn);

        let ids = review
            .tasks
            .iter()
            .copied()
            .chain(
                branch
                    .iter()
                    .flat_map(|(_, findings)| findings)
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
        let findings = branch
            .into_iter()
            .flat_map(|(owner, findings)| {
                findings
                    .into_iter()
                    .map(move |finding| (owner.schema.clone(), finding))
            })
            .enumerate()
            .map(|(index, (schema, finding))| {
                let remediation = finding.remediation_task.map(|id| {
                    resolved
                        .get(&id)
                        .cloned()
                        .unwrap_or(ReviewTaskRef::Unavailable { id })
                });
                FindingDetail {
                    finding,
                    finding_number: Some(index + 1),
                    remediation,
                    schema,
                }
            })
            .collect();
        let workbooks = self
            .resolve_workbooks(&review.ticket_id, &review.workbooks)
            .await?;
        Ok(ReviewDetail {
            id: review.id,
            child_of: review.child_of,
            ticket_id: review.ticket_id,
            stage_number: review.stage_number,
            resolved: is_resolved,
            schema: review.schema,
            request: review.request,
            result: review.result,
            requested_at: review.requested_at,
            finalized_at: review.finalized_at,
            tasks,
            workbooks,
            children,
            awaiting_children: !all_deferred,
            adopted_findings,
            adopted_tasks,
            findings,
        })
    }

    async fn review_summary(conn: &Connection, id: &ReviewId) -> Result<ReviewSummary, ReviewError> {
        let review = load_review(conn, id).await?;
        let (branch, _) = Self::review_branch(conn, &review).await?;
        let findings = branch.iter().flat_map(|(_, findings)| findings);
        let states = findings
            .clone()
            .map(|finding| finding.effective)
            .collect::<Vec<_>>();
        Ok(ReviewSummary {
            resolved: resolved(&review, findings),
            ..summary(&review, &states)
        })
    }
}
