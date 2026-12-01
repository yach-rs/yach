use super::actor::ReviewsActor;
use super::state::can_answer;
use super::types::{
    EffectiveState, Finding, FindingFields, FindingId, ReviewActor, ReviewBinding, ReviewError, ReviewTask,
};
use super::write_findings::load_finding;
use super::write_review::require_adjudication_open;

const REVISE: &str = include_str!("queries/finding_revise.sql");

pub(super) struct FindingPatch {
    pub(super) title: Option<String>,
    pub(super) expected: Option<String>,
    pub(super) actual: Option<String>,
    pub(super) impact: Option<String>,
    pub(super) risk: Option<String>,
    pub(super) evidence: Option<String>,
    pub(super) fields: Option<FindingFields>,
    pub(super) tasks: Option<Vec<ReviewTask>>,
}

impl ReviewsActor {
    /// A superseded existing decision is stale even if the finding is no longer outstanding.
    /// An answered Modify, a current terminal decision, or no decision is not outstanding;
    /// other invalid references on an outstanding finding are stale.
    pub(super) async fn revise_finding(
        &self,
        finding_id: FindingId,
        responds_to: u32,
        patch: FindingPatch,
        binding: ReviewBinding,
    ) -> Result<Finding, ReviewError> {
        let FindingPatch {
            title,
            expected,
            actual,
            impact,
            risk,
            evidence,
            fields,
            tasks,
        } = patch;
        if title
            .as_deref()
            .is_some_and(|value| value.trim().is_empty())
        {
            return Err(ReviewError::FindingFieldEmpty);
        }
        let gallery_ids = Self::gallery_ids(fields.iter().flat_map(|fields| fields.values()));
        self.validate_gallery_refs(&binding.ticket_id, gallery_ids)
            .await?;
        let mut conn = self.connection().await?;
        let tx = Self::begin_write(&mut conn).await?;
        let (finding, review) = load_finding(&tx, &finding_id).await?;
        let actor = Self::check_binding(Some(&binding), &review)?;
        require_adjudication_open(&tx, &review).await?;
        Self::guard_ticket(&tx, review.ticket_id.clone()).await?;
        if !matches!((&finding.actor, &actor),
            (ReviewActor::Agent { provider: author_provider, name: author_name, .. },
             ReviewActor::Agent { provider, name, .. }) if author_provider == provider && author_name == name)
        {
            return Err(ReviewError::NotAuthor);
        }
        let latest = finding
            .decisions
            .iter()
            .max_by_key(|decision| decision.sequence);
        if latest.is_some_and(|decision| decision.sequence != responds_to)
            && finding
                .decisions
                .iter()
                .any(|decision| decision.sequence == responds_to)
        {
            return Err(ReviewError::DecisionStale);
        }
        if finding.effective != EffectiveState::Outstanding {
            return Err(ReviewError::NotOutstanding);
        }
        if !can_answer(&finding.decisions, responds_to) {
            return Err(ReviewError::DecisionStale);
        }
        Self::validate_finding_schema(
            &tx,
            &review,
            fields.as_ref().unwrap_or(&finding.fields),
            tasks.as_deref().unwrap_or(&finding.tasks),
        )
        .await?;
        tx.execute(
            REVISE,
            turso::params![
                finding_id.0.to_string(),
                title.as_deref(),
                expected.as_deref(),
                actual.as_deref(),
                impact.as_deref(),
                risk.as_deref(),
                evidence.as_deref(),
                i64::from(responds_to),
                fields.as_ref().map(serde_json::to_string).transpose()?,
                tasks.as_ref().map(serde_json::to_string).transpose()?
            ],
        )
        .await?;
        let (finding, _) = load_finding(&tx, &finding_id).await?;
        tx.commit().await?;
        self.broadcast_changed(review.ticket_id).await;
        Ok(finding)
    }
}
