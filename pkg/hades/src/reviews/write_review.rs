use turso::Connection;
use uuid::Uuid;

use super::actor::ReviewsActor;
use super::types::{FindingId, Review, ReviewBinding, ReviewError, ReviewId, ReviewResult};
use crate::tasks::TaskId;
use crate::ticket::TicketId;

const INSERT: &str = include_str!("queries/review_insert.sql");
const UPDATE: &str = include_str!("queries/review_update.sql");
const SELECT: &str = include_str!("queries/review_select.sql");
const TASK_INSERT: &str = include_str!("queries/review_tasks_insert.sql");
const WORKBOOK_INSERT: &str = include_str!("queries/review_workbooks_insert.sql");
const PARENT_INSERT: &str = include_str!("queries/review_parents_insert.sql");
const TASK_DELETE: &str = include_str!("queries/review_tasks_delete.sql");
const WORKBOOK_DELETE: &str = include_str!("queries/review_workbooks_delete.sql");
const PARENT_DELETE: &str = include_str!("queries/review_parents_delete.sql");
const TASK_SELECT: &str = include_str!("queries/review_tasks_select.sql");
const WORKBOOK_SELECT: &str = include_str!("queries/review_workbooks_select.sql");
const PARENT_SELECT: &str = include_str!("queries/review_parents_select.sql");
const FINDING_SELECT: &str = include_str!("queries/review_findings_select.sql");

impl ReviewsActor {
    pub(super) async fn create_review(
        &self,
        ticket_id: TicketId,
        request: String,
        tasks: Vec<TaskId>,
        workbooks: Vec<Uuid>,
        parent_of: Vec<ReviewId>,
        binding: ReviewBinding,
    ) -> Result<Review, ReviewError> {
        Self::check_binding(Some(&binding), &ticket_id)?;
        check_request(&request)?;
        self.validate_tasks(&ticket_id, &tasks).await?;
        self.validate_workbooks(&ticket_id, &workbooks).await?;
        let mut conn = self.connection().await?;
        let tx = Self::begin_write(&mut conn).await?;
        Self::guard_ticket(&tx, ticket_id.clone()).await?;
        Self::validate_parents(&tx, &ticket_id, None, &parent_of).await?;
        let id = ReviewId(Uuid::new_v4());
        let id_string = id.0.to_string();
        tx.execute(
            INSERT,
            (
                id_string.as_str(),
                ticket_id.0.as_str(),
                request.as_str(),
                ReviewResult::Pending.as_str(),
                Self::now_millis(),
            ),
        )
        .await?;
        replace_references(
            &tx,
            &id,
            TASK_DELETE,
            TASK_INSERT,
            tasks.iter().map(|item| item.0).collect(),
        )
        .await?;
        replace_references(&tx, &id, WORKBOOK_DELETE, WORKBOOK_INSERT, workbooks.clone()).await?;
        replace_references(
            &tx,
            &id,
            PARENT_DELETE,
            PARENT_INSERT,
            parent_of.iter().map(|item| item.0).collect(),
        )
        .await?;
        let review = load_review(&tx, &id).await?;
        tx.commit().await?;
        self.broadcast_changed(ticket_id).await;
        Ok(review)
    }

    pub(super) async fn update_review(
        &self,
        review_id: ReviewId,
        request: Option<String>,
        tasks: Option<Vec<TaskId>>,
        workbooks: Option<Vec<Uuid>>,
        parent_of: Option<Vec<ReviewId>>,
        binding: ReviewBinding,
    ) -> Result<Review, ReviewError> {
        let mut conn = self.connection().await?;
        let initial = load_review(&conn, &review_id).await?;
        Self::check_binding(Some(&binding), &initial.ticket_id)?;
        if let Some(request) = &request {
            check_request(request)?;
        }
        if let Some(tasks) = &tasks {
            self.validate_tasks(&initial.ticket_id, tasks).await?;
        }
        if let Some(workbooks) = &workbooks {
            self.validate_workbooks(&initial.ticket_id, workbooks)
                .await?;
        }
        let tx = Self::begin_write(&mut conn).await?;
        let current = load_review(&tx, &review_id).await?;
        Self::check_binding(Some(&binding), &current.ticket_id)?;
        if current.result != ReviewResult::Pending || current.finalized_at.is_some() {
            return Err(ReviewError::ReviewNotPending);
        }
        Self::guard_ticket(&tx, current.ticket_id.clone()).await?;
        if let Some(parents) = &parent_of {
            Self::validate_parents(&tx, &current.ticket_id, Some(&review_id), parents).await?;
        }
        if let Some(request) = &request {
            tx.execute(UPDATE, (review_id.0.to_string(), request.as_str()))
                .await?;
        }
        if let Some(tasks) = &tasks {
            replace_references(
                &tx,
                &review_id,
                TASK_DELETE,
                TASK_INSERT,
                tasks.iter().map(|item| item.0).collect(),
            )
            .await?;
        }
        if let Some(workbooks) = &workbooks {
            replace_references(&tx, &review_id, WORKBOOK_DELETE, WORKBOOK_INSERT, workbooks.clone()).await?;
        }
        if let Some(parents) = &parent_of {
            replace_references(
                &tx,
                &review_id,
                PARENT_DELETE,
                PARENT_INSERT,
                parents.iter().map(|item| item.0).collect(),
            )
            .await?;
        }
        let review = load_review(&tx, &review_id).await?;
        tx.commit().await?;
        self.broadcast_changed(current.ticket_id).await;
        Ok(review)
    }
}

fn check_request(request: &str) -> Result<(), ReviewError> {
    if request.trim().is_empty() {
        Err(ReviewError::RequestEmpty)
    } else {
        Ok(())
    }
}

async fn replace_references(
    conn: &Connection,
    id: &ReviewId,
    delete: &'static str,
    insert: &'static str,
    values: Vec<Uuid>,
) -> Result<(), ReviewError> {
    let id = id.0.to_string();
    conn.execute(delete, (id.clone(),)).await?;
    for (position, value) in values.into_iter().enumerate() {
        conn.execute(insert, (id.clone(), position as i64, value.to_string()))
            .await?;
    }
    Ok(())
}

async fn load_ids(conn: &Connection, id: &ReviewId, sql: &'static str) -> Result<Vec<Uuid>, ReviewError> {
    let mut rows = conn.query(sql, (id.0.to_string(),)).await?;
    let mut ids = Vec::new();
    while let Some(row) = rows.next().await? {
        let value: String = row.get(0)?;
        ids.push(Uuid::parse_str(&value).map_err(|_| ReviewError::UnexpectedResponse {
            expected: "UUID".to_owned(),
            actual: value,
        })?);
    }
    Ok(ids)
}

/// Read a complete review from either a connection or a writer transaction.
pub(super) async fn load_review(conn: &Connection, id: &ReviewId) -> Result<Review, ReviewError> {
    let mut rows = conn.query(SELECT, (id.0.to_string(),)).await?;
    let row = rows.next().await?.ok_or(ReviewError::ReviewNotFound)?;
    let ticket_id = TicketId(row.get(0)?);
    let request = row.get(1)?;
    let result_string: String = row.get(2)?;
    let result = ReviewResult::from_db(&result_string).ok_or_else(|| ReviewError::UnexpectedResponse {
        expected: "review result".to_owned(),
        actual: result_string,
    })?;
    let requested_at = row.get(3)?;
    let finalized_at = row.get(4)?;
    drop(rows);
    Ok(Review {
        id: *id,
        ticket_id,
        request,
        result,
        requested_at,
        finalized_at,
        tasks: load_ids(conn, id, TASK_SELECT)
            .await?
            .into_iter()
            .map(TaskId)
            .collect(),
        workbooks: load_ids(conn, id, WORKBOOK_SELECT).await?,
        parent_of: load_ids(conn, id, PARENT_SELECT)
            .await?
            .into_iter()
            .map(ReviewId)
            .collect(),
        findings: load_ids(conn, id, FINDING_SELECT)
            .await?
            .into_iter()
            .map(FindingId)
            .collect(),
    })
}
