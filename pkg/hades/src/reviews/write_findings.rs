use std::collections::{HashMap, HashSet};

use turso::{Connection, Row};
use uuid::Uuid;

use super::actor::ReviewsActor;
use super::state::effective_state;
use super::types::{
    Decision, DecisionKind, Finding, FindingDraft, FindingId, Review, ReviewActor, ReviewBinding, ReviewError,
    ReviewId, ReviewResult,
};
use super::write_review::load_review;
use crate::tasks::TaskId;

const INSERT: &str = include_str!("queries/finding_insert.sql");
const UPDATE_REMEDIATION: &str = include_str!("queries/finding_remediation_update.sql");
const SELECT: &str = include_str!("queries/finding_select.sql");
const NEXT_POSITION: &str = include_str!("queries/finding_next_position.sql");
const DECISIONS: &str = include_str!("queries/decision_list_for_finding.sql");
const FINDINGS_FOR_REVIEW: &str = include_str!("queries/finding_list_for_review.sql");
const DECISIONS_FOR_REVIEW: &str = include_str!("queries/decision_list_for_review.sql");

impl ReviewsActor {
    pub(super) async fn add_findings(
        &self,
        review_id: ReviewId,
        findings: Vec<FindingDraft>,
        binding: ReviewBinding,
    ) -> Result<Vec<Finding>, ReviewError> {
        if findings.is_empty() {
            return Err(ReviewError::FindingFieldEmpty);
        }
        let gallery_ids = Self::gallery_ids(findings.iter().flat_map(|draft| draft.fields.values()));
        self.validate_gallery_refs(&binding.ticket_id, gallery_ids)
            .await?;
        let mut conn = self.connection().await?;
        let tx = Self::begin_write(&mut conn).await?;
        let review = load_review(&tx, &review_id).await?;
        let actor = Self::check_binding(Some(&binding), &review)?;
        require_pending(&review)?;
        Self::guard_ticket(&tx, review.ticket_id.clone()).await?;
        let review_key = review_id.0.to_string();
        let mut rows = tx.query(NEXT_POSITION, (review_key.clone(),)).await?;
        let mut position: i64 = rows
            .next()
            .await?
            .ok_or(ReviewError::ReviewNotFound)?
            .get(0)?;
        drop(rows);
        let (kind, provider, name, session_id) = encode_actor(&actor);
        let mut inserted = HashSet::with_capacity(findings.len());
        for draft in findings {
            if draft.title.trim().is_empty() {
                return Err(ReviewError::FindingFieldEmpty);
            }
            Self::validate_finding_schema(&tx, &review, &draft.fields, &draft.tasks).await?;
            let id = FindingId(Uuid::new_v4());
            tx.execute(
                INSERT,
                turso::params![
                    id.0.to_string(),
                    review_key.as_str(),
                    kind,
                    provider,
                    name,
                    session_id,
                    draft.title.as_str(),
                    draft.expected.as_str(),
                    draft.actual.as_str(),
                    draft.impact.as_str(),
                    draft.risk.as_str(),
                    draft.evidence.as_str(),
                    position,
                    Self::now_millis(),
                    serde_json::to_string(&draft.fields)?,
                    serde_json::to_string(&draft.tasks)?
                ],
            )
            .await?;
            inserted.insert(id);
            position += 1;
        }
        let inserted = load_findings(&tx, &review_id)
            .await?
            .into_iter()
            .filter(|finding| inserted.contains(&finding.id))
            .collect();
        tx.commit().await?;
        self.broadcast_changed(review.ticket_id).await;
        Ok(inserted)
    }

    pub(super) async fn link_remediation_task(
        &self,
        finding_id: FindingId,
        task_id: TaskId,
        binding: ReviewBinding,
    ) -> Result<Finding, ReviewError> {
        let mut conn = self.connection().await?;
        let (_, initial) = load_finding(&conn, &finding_id).await?;
        Self::check_binding(Some(&binding), &initial)?;
        self.validate_tasks(&initial.ticket_id, &[task_id]).await?;
        let tx = Self::begin_write(&mut conn).await?;
        let (_, review) = load_finding(&tx, &finding_id).await?;
        Self::check_binding(Some(&binding), &review)?;
        require_pending(&review)?;
        Self::guard_ticket(&tx, review.ticket_id.clone()).await?;
        tx.execute(UPDATE_REMEDIATION, (finding_id.0.to_string(), task_id.0.to_string()))
            .await?;
        let (finding, _) = load_finding(&tx, &finding_id).await?;
        tx.commit().await?;
        self.broadcast_changed(review.ticket_id).await;
        Ok(finding)
    }
}

pub(super) fn require_pending(review: &Review) -> Result<(), ReviewError> {
    if review.result != ReviewResult::Pending || review.finalized_at.is_some() {
        Err(ReviewError::ReviewNotPending)
    } else {
        Ok(())
    }
}

/// Encode the verified identity in its database columns.
pub(super) fn encode_actor(actor: &ReviewActor) -> (&str, Option<&str>, Option<&str>, Option<&str>) {
    match actor {
        ReviewActor::User => ("user", None, None, None),
        ReviewActor::Agent {
            provider,
            name,
            session_id,
        } => ("agent", Some(provider), Some(name), Some(session_id)),
    }
}

/// Decode four consecutive actor columns from a stored row.
pub(super) fn decode_actor(row: &Row, offset: usize) -> Result<ReviewActor, ReviewError> {
    let kind: String = row.get(offset)?;
    match kind.as_str() {
        "user" => Ok(ReviewActor::User),
        "agent" => Ok(ReviewActor::Agent {
            provider: row.get(offset + 1)?,
            name: row.get(offset + 2)?,
            session_id: row.get(offset + 3)?,
        }),
        _ => Err(ReviewError::UnexpectedResponse {
            expected: "review actor".to_owned(),
            actual: kind,
        }),
    }
}

pub(super) fn parse_uuid(value: String) -> Result<Uuid, ReviewError> {
    Uuid::parse_str(&value).map_err(|_| ReviewError::UnexpectedResponse {
        expected: "UUID".to_owned(),
        actual: value,
    })
}

fn sequence(value: i64) -> Result<u32, ReviewError> {
    u32::try_from(value).map_err(|_| ReviewError::UnexpectedResponse {
        expected: "decision sequence".to_owned(),
        actual: value.to_string(),
    })
}

/// Read a finding, its ordered history and its owning review.
pub(super) async fn load_finding(conn: &Connection, id: &FindingId) -> Result<(Finding, Review), ReviewError> {
    let mut rows = conn.query(SELECT, (id.0.to_string(),)).await?;
    let row = rows.next().await?.ok_or(ReviewError::FindingNotFound)?;
    let mut finding = decode_finding(&row, *id, 0)?;
    drop(rows);
    let mut rows = conn.query(DECISIONS, (id.0.to_string(),)).await?;
    while let Some(row) = rows.next().await? {
        finding.decisions.push(decode_decision(&row, 0)?);
    }
    drop(rows);
    finding.effective = effective_state(&finding.decisions, finding.revision_marker);
    let review = load_review(conn, &finding.review_id).await?;
    Ok((finding, review))
}

/// Read all findings and their ordered histories for a review.
pub(super) async fn load_findings(conn: &Connection, review_id: &ReviewId) -> Result<Vec<Finding>, ReviewError> {
    let mut rows = conn
        .query(FINDINGS_FOR_REVIEW, (review_id.0.to_string(),))
        .await?;
    let mut findings = Vec::new();
    let mut indices = HashMap::new();
    while let Some(row) = rows.next().await? {
        let id = FindingId(parse_uuid(row.get(0)?)?);
        indices.insert(id, findings.len());
        findings.push(decode_finding(&row, id, 1)?);
    }
    drop(rows);
    let mut rows = conn
        .query(DECISIONS_FOR_REVIEW, (review_id.0.to_string(),))
        .await?;
    while let Some(row) = rows.next().await? {
        let id = FindingId(parse_uuid(row.get(0)?)?);
        if let Some(&index) = indices.get(&id) {
            findings[index].decisions.push(decode_decision(&row, 1)?);
        }
    }
    for finding in &mut findings {
        finding.effective = effective_state(&finding.decisions, finding.revision_marker);
    }
    Ok(findings)
}

fn decode_finding(row: &Row, id: FindingId, offset: usize) -> Result<Finding, ReviewError> {
    let review_id = ReviewId(parse_uuid(row.get(offset)?)?);
    let actor = decode_actor(row, offset + 1)?;
    let task: Option<String> = row.get(offset + 11)?;
    let marker: Option<i64> = row.get(offset + 12)?;
    let mut verified_by: Vec<ReviewId> = serde_json::from_str(&row.get::<String>(offset + 18)?)?;
    verified_by.sort_unstable_by_key(|id| id.0);
    Ok(Finding {
        id,
        review_id,
        actor,
        title: row.get(offset + 5)?,
        expected: row.get(offset + 6)?,
        actual: row.get(offset + 7)?,
        impact: row.get(offset + 8)?,
        risk: row.get(offset + 9)?,
        evidence: row.get(offset + 10)?,
        fields: serde_json::from_str(&row.get::<String>(offset + 15)?)?,
        tasks: serde_json::from_str(&row.get::<String>(offset + 16)?)?,
        created_tasks: serde_json::from_str(&row.get::<String>(offset + 17)?)?,
        verified_by,
        decisions: Vec::new(),
        remediation_task: task.map(parse_uuid).transpose()?.map(TaskId),
        revision_marker: marker.map(sequence).transpose()?,
        effective: effective_state(&[], None),
        requested_at: row.get(offset + 13)?,
        finalized_at: row.get(offset + 14)?,
    })
}

fn decode_decision(row: &Row, offset: usize) -> Result<Decision, ReviewError> {
    let kind: String = row.get(offset + 1)?;
    let parsed = DecisionKind::from_db(&kind).ok_or_else(|| ReviewError::UnexpectedResponse {
        expected: "decision kind".to_owned(),
        actual: kind,
    })?;
    Ok(Decision {
        sequence: sequence(row.get(offset)?)?,
        kind: parsed,
        actor: decode_actor(row, offset + 2)?,
        reason: row.get(offset + 6)?,
        decided_at: row.get(offset + 7)?,
    })
}
