use super::actor::ReviewsActor;
use super::types::{DecisionKind, Finding, FindingId, ReviewBinding, ReviewError};
use super::write_findings::{encode_actor, load_finding};
use super::write_review::require_adjudication_open;

const NEXT_SEQUENCE: &str = include_str!("queries/decision_next_sequence.sql");
const INSERT: &str = include_str!("queries/decision_insert.sql");

impl ReviewsActor {
    pub(super) async fn decide_finding(
        &self,
        finding_id: FindingId,
        decision: DecisionKind,
        reason: Option<String>,
        binding: Option<ReviewBinding>,
    ) -> Result<Finding, ReviewError> {
        if decision == DecisionKind::Modify
            && reason
                .as_deref()
                .is_none_or(|reason| reason.trim().is_empty())
        {
            return Err(ReviewError::ReasonRequired);
        }
        let mut conn = self.connection().await?;
        let tx = Self::begin_write(&mut conn).await?;
        let (_, review) = load_finding(&tx, &finding_id).await?;
        let actor = Self::check_binding(binding.as_ref(), &review)?;
        require_adjudication_open(&tx, &review).await?;
        Self::guard_ticket(&tx, review.ticket_id.clone()).await?;
        let finding_key = finding_id.0.to_string();
        let mut rows = tx.query(NEXT_SEQUENCE, (finding_key.clone(),)).await?;
        let sequence: i64 = rows
            .next()
            .await?
            .ok_or(ReviewError::FindingNotFound)?
            .get(0)?;
        drop(rows);
        let (kind, provider, name, session_id) = encode_actor(&actor);
        tx.execute(
            INSERT,
            turso::params![
                finding_key.as_str(),
                sequence,
                kind,
                provider,
                name,
                session_id,
                decision.as_str(),
                reason.as_deref(),
                Self::now_millis()
            ],
        )
        .await?;
        let (finding, _) = load_finding(&tx, &finding_id).await?;
        tx.commit().await?;
        self.broadcast_changed(review.ticket_id).await;
        Ok(finding)
    }
}
