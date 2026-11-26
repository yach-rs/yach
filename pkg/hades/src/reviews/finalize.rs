use super::actor::ReviewsActor;
use super::state::{derive_result, is_finalizable, progress};
use super::types::{EffectiveState, Review, ReviewBinding, ReviewError, ReviewId, ReviewSummary};
use super::write_findings::{load_findings, require_pending};
use super::write_review::load_review;

const REVIEW_FINALIZE: &str = include_str!("queries/review_finalize.sql");
const FINDING_FINALIZE: &str = include_str!("queries/finding_finalize.sql");

impl ReviewsActor {
    pub(super) async fn finalize_review(
        &self,
        review_id: ReviewId,
        binding: Option<ReviewBinding>,
    ) -> Result<ReviewSummary, ReviewError> {
        let mut conn = self.connection().await?;
        let tx = Self::begin_write(&mut conn).await?;
        let mut review = load_review(&tx, &review_id).await?;
        Self::check_binding(binding.as_ref(), &review.ticket_id)?;
        require_pending(&review)?;
        Self::guard_ticket(&tx, review.ticket_id.clone()).await?;

        let states = load_findings(&tx, &review_id)
            .await?
            .into_iter()
            .map(|finding| finding.effective)
            .collect::<Vec<_>>();
        if !is_finalizable(states.iter().copied()) {
            return Err(ReviewError::ReviewNotFinalizable);
        }

        review.result = derive_result(states.iter().copied());
        let now = Self::now_millis();
        let key = review_id.0.to_string();
        let updated = tx
            .execute(REVIEW_FINALIZE, (key.as_str(), review.result.as_str(), now))
            .await?;
        if updated == 0 {
            return Err(ReviewError::ReviewNotPending);
        }
        tx.execute(FINDING_FINALIZE, (key.as_str(), now)).await?;
        review.finalized_at = Some(now);
        let result = summary(&review, &states);
        tx.commit().await?;
        self.broadcast_changed(review.ticket_id).await;
        Ok(result)
    }
}

/// Project a review and its current finding states into a summary.
pub(super) fn summary(review: &Review, states: &[EffectiveState]) -> ReviewSummary {
    let (finding_terminal, finding_total) = progress(states.iter().copied());
    ReviewSummary {
        id: review.id,
        request: review.request.clone(),
        result: review.result,
        requested_at: review.requested_at,
        finalized_at: review.finalized_at,
        finding_total,
        finding_terminal,
    }
}
