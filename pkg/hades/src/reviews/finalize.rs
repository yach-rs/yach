use super::actor::ReviewsActor;
use super::adoption::adopted_tasks;
use super::state::{derive_result, is_finalizable, progress};
use super::types::{
    EffectiveState, Finding, FindingId, Review, ReviewBinding, ReviewError, ReviewId, ReviewResult, ReviewSummary,
    ReviewTask,
};
use super::write_findings::{load_finding, load_findings, require_pending};
use super::write_review::{child_ids, load_review};
use crate::tasks::insert_review_task;
use turso::Connection;

const REVIEW_FINALIZE: &str = include_str!("queries/review_finalize.sql");
const FINDING_FINALIZE: &str = include_str!("queries/finding_finalize.sql");
const CREATED_TASKS: &str = include_str!("queries/finding_created_tasks.sql");
const RECORD_VERIFICATION: &str = include_str!("queries/record_verification.sql");
const REVIEW_DEFER: &str = include_str!("queries/review_defer.sql");
const SEAL_DEFERRED: &str = include_str!("queries/review_seal_deferred.sql");

impl ReviewsActor {
    pub(super) async fn verify_fix_finding(
        &self,
        id: ReviewId,
        target: FindingId,
        binding: ReviewBinding,
    ) -> Result<Review, ReviewError> {
        let mut conn = self.connection().await?;
        let tx = Self::begin_write(&mut conn).await?;
        let review = load_review(&tx, &id).await?;
        Self::check_binding(Some(&binding), &review)?;
        require_pending(&review)?;
        Self::guard_ticket(&tx, review.ticket_id.clone()).await?;
        let (finding, original) = load_finding(&tx, &target).await?;
        if original.id == id
            || original.ticket_id != review.ticket_id
            || original
                .finalized_at
                .is_none_or(|time| time > review.requested_at)
            || finding.effective != EffectiveState::Fix
        {
            return Err(ReviewError::InvalidVerification);
        }
        let changed = tx
            .execute(RECORD_VERIFICATION, (id.0.to_string(), target.0.to_string()))
            .await?;
        tx.commit().await?;
        if changed != 0 {
            self.broadcast_changed(review.ticket_id.clone()).await;
        }
        Ok(review)
    }

    pub(super) async fn finalize_review(
        &self,
        review_id: ReviewId,
        binding: Option<ReviewBinding>,
    ) -> Result<ReviewSummary, ReviewError> {
        let mut conn = self.connection().await?;
        let tx = Self::begin_write(&mut conn).await?;
        let mut review = load_review(&tx, &review_id).await?;
        Self::check_binding(binding.as_ref(), &review)?;
        require_pending(&review)?;
        Self::guard_ticket(&tx, review.ticket_id.clone()).await?;

        let (branch, all_deferred) = Self::review_branch(&tx, &review).await?;
        if !all_deferred {
            return Err(ReviewError::ReviewNotFinalizable);
        }
        let states = branch
            .iter()
            .flat_map(|(_, findings)| findings.iter().map(|finding| finding.effective))
            .collect::<Vec<_>>();
        let now = Self::now_millis();
        let key = review_id.0.to_string();
        if review.child_of.is_some() {
            tx.execute(REVIEW_DEFER, (key.as_str(), now)).await?;
            review.result = ReviewResult::DeferredToParent;
            tx.commit().await?;
            self.broadcast_changed(review.ticket_id.clone()).await;
            return Ok(summary(&review, &states));
        }
        if !is_finalizable(states.iter().copied()) {
            return Err(ReviewError::ReviewNotFinalizable);
        }

        review.result = derive_result(states.iter().copied());
        let mut adopted = std::collections::HashMap::<FindingId, Vec<ReviewTask>>::new();
        for proposal in adopted_tasks(&tx, review_id).await? {
            adopted
                .entry(proposal.target_finding_id)
                .or_default()
                .push(proposal.task);
        }
        for (owner, findings) in branch {
            for mut finding in findings {
                if owner.id != review_id {
                    finding.tasks.clear();
                }
                if let Some(carried) = adopted.remove(&finding.id) {
                    finding.tasks.extend(carried);
                }
                Self::create_remediation(&tx, &review, &finding, now).await?;
            }
            let owner_key = owner.id.0.to_string();
            tx.execute(FINDING_FINALIZE, (owner_key.as_str(), now))
                .await?;
            if owner.id != review_id {
                tx.execute(SEAL_DEFERRED, (owner_key.as_str(), now)).await?;
            }
        }
        let updated = tx
            .execute(REVIEW_FINALIZE, (key.as_str(), review.result.as_str(), now))
            .await?;
        if updated == 0 {
            return Err(ReviewError::ReviewNotPending);
        }
        review.finalized_at = Some(now);
        let result = summary(&review, &states);
        tx.commit().await?;
        self.broadcast_changed(review.ticket_id).await;
        Ok(result)
    }

    async fn create_remediation(
        tx: &Connection,
        owner: &Review,
        finding: &Finding,
        now: i64,
    ) -> Result<(), ReviewError> {
        if finding.effective != EffectiveState::Fix || finding.tasks.is_empty() {
            return Ok(());
        }
        let stage = owner.stage_number.ok_or(ReviewError::BindingMismatch)?;
        let schema = owner
            .schema
            .as_ref()
            .and_then(|schema| schema.task_schema_id)
            .zip(owner.task_schema_revision)
            .ok_or(ReviewError::TaskSchemaRequired)?;
        let mut created = Vec::with_capacity(finding.tasks.len());
        for task in &finding.tasks {
            created
                .push(insert_review_task(tx, &owner.ticket_id, stage, &task.title, &task.payload, schema, now).await?);
        }
        tx.execute(
            CREATED_TASKS,
            (finding.id.0.to_string(), serde_json::to_string(&created)?),
        )
        .await?;
        Ok(())
    }

    /// Read the review and every branch handed off to it. An open child has not submitted its findings.
    pub(super) async fn review_branch(
        conn: &Connection,
        root: &Review,
    ) -> Result<(Vec<(Review, Vec<Finding>)>, bool), ReviewError> {
        let mut submitted = true;
        let mut branch = Vec::new();
        let mut pending = vec![root.clone()];
        while let Some(review) = pending.pop() {
            for id in child_ids(conn, review.id).await?.into_iter().rev() {
                let child = load_review(conn, &id).await?;
                if child.result == ReviewResult::DeferredToParent {
                    pending.push(child);
                } else {
                    submitted = false;
                }
            }
            let findings = load_findings(conn, &review.id).await?;
            branch.push((review, findings));
        }
        Ok((branch, submitted))
    }
}

/// Project a review and its current finding states into a summary.
pub(super) fn summary(review: &Review, states: &[EffectiveState]) -> ReviewSummary {
    let (finding_terminal, finding_total) = progress(states.iter().copied());
    ReviewSummary {
        id: review.id,
        child_of: review.child_of,
        stage_number: review.stage_number,
        request: review.request.clone(),
        result: review.result,
        resolved: false,
        requested_at: review.requested_at,
        finalized_at: review.finalized_at,
        finding_total,
        finding_terminal,
    }
}

pub(super) fn resolved<'a>(review: &Review, findings: impl IntoIterator<Item = &'a Finding>) -> bool {
    review.result == ReviewResult::Fail
        && findings
            .into_iter()
            .filter(|finding| finding.effective == EffectiveState::Fix)
            .all(|finding| !finding.verified_by.is_empty())
}
