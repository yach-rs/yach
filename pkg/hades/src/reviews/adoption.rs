use turso::Connection;
use turso::transaction::Transaction;

use super::actor::ReviewsActor;
use super::types::{AdoptedReviewTask, FindingId, Review, ReviewBinding, ReviewError, ReviewId, ReviewResult};
use super::write_findings::{load_finding, parse_uuid, require_pending};
use super::write_review::load_review;

const ADOPT_FINDING: &str = include_str!("queries/adopt_finding.sql");
const ADOPT_TASK: &str = include_str!("queries/adopt_task.sql");
const FINDINGS: &str = include_str!("queries/adopted_findings.sql");
const TASKS: &str = include_str!("queries/adopted_tasks.sql");

impl ReviewsActor {
    pub(super) async fn adopt_finding(
        &self,
        id: ReviewId,
        finding_id: FindingId,
        binding: ReviewBinding,
    ) -> Result<Review, ReviewError> {
        let mut conn = self.connection().await?;
        let tx = Self::begin_write(&mut conn).await?;
        let root = Self::adoption_root(&tx, id, &binding).await?;
        let (_, source) = load_finding(&tx, &finding_id).await?;
        require_deferred_descendant(&tx, source, id).await?;
        let changed = tx
            .execute(ADOPT_FINDING, (id.0.to_string(), finding_id.0.to_string()))
            .await?;
        tx.commit().await?;
        if changed != 0 {
            self.broadcast_changed(root.ticket_id.clone()).await;
        }
        Ok(root)
    }

    pub(super) async fn adopt_task(
        &self,
        id: ReviewId,
        source_id: FindingId,
        index: u32,
        target_id: FindingId,
        binding: ReviewBinding,
    ) -> Result<Review, ReviewError> {
        let mut conn = self.connection().await?;
        let tx = Self::begin_write(&mut conn).await?;
        let root = Self::adoption_root(&tx, id, &binding).await?;
        let (source_finding, source) = load_finding(&tx, &source_id).await?;
        require_deferred_descendant(&tx, source, id).await?;
        let (_, target) = load_finding(&tx, &target_id).await?;
        if target.id != id && !adopted_findings(&tx, id).await?.contains(&target_id) {
            return Err(ReviewError::InvalidAdoption);
        }
        if let Some(existing) = adopted_tasks(&tx, id)
            .await?
            .into_iter()
            .find(|task| task.source_finding_id == source_id && task.source_index == index)
        {
            return if existing.target_finding_id == target_id {
                Ok(root)
            } else {
                Err(ReviewError::InvalidAdoption)
            };
        }
        let task = source_finding
            .tasks
            .get(index as usize)
            .ok_or(ReviewError::InvalidAdoption)?;
        let schema = root
            .schema
            .as_ref()
            .and_then(|schema| schema.task_schema_id)
            .zip(root.task_schema_revision)
            .ok_or(ReviewError::TaskSchemaRequired)?;
        crate::tasks::validate_review_task(&tx, schema.0, schema.1, &task.title, &task.payload).await?;
        tx.execute(
            ADOPT_TASK,
            (
                id.0.to_string(),
                source_id.0.to_string(),
                i64::from(index),
                target_id.0.to_string(),
                serde_json::to_string(task)?,
            ),
        )
        .await?;
        tx.commit().await?;
        self.broadcast_changed(root.ticket_id.clone()).await;
        Ok(root)
    }

    async fn adoption_root(
        conn: &Transaction<'_>,
        id: ReviewId,
        binding: &ReviewBinding,
    ) -> Result<Review, ReviewError> {
        let root = load_review(conn, &id).await?;
        Self::check_binding(Some(binding), &root)?;
        require_pending(&root)?;
        Self::guard_ticket(conn, root.ticket_id.clone()).await?;
        if root.child_of.is_some() {
            return Err(ReviewError::InvalidAdoption);
        }
        Ok(root)
    }
}

async fn require_deferred_descendant(conn: &Connection, mut review: Review, root: ReviewId) -> Result<(), ReviewError> {
    while review.result == ReviewResult::DeferredToParent {
        let parent = review.child_of.ok_or(ReviewError::InvalidAdoption)?;
        if parent == root {
            return Ok(());
        }
        review = load_review(conn, &parent).await?;
    }
    Err(ReviewError::InvalidAdoption)
}

pub(super) async fn adopted_findings(conn: &Connection, id: ReviewId) -> Result<Vec<FindingId>, ReviewError> {
    let mut rows = conn.query(FINDINGS, (id.0.to_string(),)).await?;
    let mut findings = Vec::new();
    while let Some(row) = rows.next().await? {
        findings.push(FindingId(parse_uuid(row.get(0)?)?));
    }
    Ok(findings)
}

pub(super) async fn adopted_tasks(conn: &Connection, id: ReviewId) -> Result<Vec<AdoptedReviewTask>, ReviewError> {
    let mut rows = conn.query(TASKS, (id.0.to_string(),)).await?;
    let mut tasks = Vec::new();
    while let Some(row) = rows.next().await? {
        tasks.push(AdoptedReviewTask {
            source_finding_id: FindingId(parse_uuid(row.get(0)?)?),
            source_index: u32::try_from(row.get::<i64>(1)?).map_err(|_| ReviewError::InvalidAdoption)?,
            target_finding_id: FindingId(parse_uuid(row.get(2)?)?),
            task: serde_json::from_str(&row.get::<String>(3)?)?,
        });
    }
    Ok(tasks)
}
