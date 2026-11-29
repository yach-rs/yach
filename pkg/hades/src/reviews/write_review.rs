use turso::Connection;
use uuid::Uuid;

use super::actor::ReviewsActor;
use super::types::{FindingId, Review, ReviewBinding, ReviewError, ReviewId, ReviewResult, ReviewSchemaId};
use super::write_findings::require_pending;
use crate::tasks::{TaskId, pin_review_task_schema};
use crate::ticket::{SequenceDefinition, TicketId};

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
const STAGE_DEFINITION: &str = include_str!("queries/stage_definition.sql");
const CHILDREN: &str = include_str!("queries/review_children.sql");

impl ReviewsActor {
    #[cfg(test)]
    pub(super) async fn create_review(
        &self,
        ticket_id: TicketId,
        request: String,
        tasks: Vec<TaskId>,
        workbooks: Vec<Uuid>,
        parent_of: Vec<ReviewId>,
        binding: ReviewBinding,
    ) -> Result<Review, ReviewError> {
        self.create_review_with_schema(ticket_id, request, tasks, workbooks, parent_of, binding, None, None)
            .await
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "The review request carries independent references and a verified binding"
    )]
    pub(super) async fn create_review_with_schema(
        &self,
        ticket_id: TicketId,
        request: String,
        tasks: Vec<TaskId>,
        workbooks: Vec<Uuid>,
        parent_of: Vec<ReviewId>,
        binding: ReviewBinding,
        schema_id: Option<ReviewSchemaId>,
        child_of: Option<ReviewId>,
    ) -> Result<Review, ReviewError> {
        if binding.ticket_id != ticket_id {
            return Err(ReviewError::BindingMismatch);
        }
        check_request(&request)?;
        self.validate_tasks(&ticket_id, &tasks).await?;
        self.validate_workbooks(&ticket_id, &workbooks).await?;
        let mut conn = self.connection().await?;
        let tx = Self::begin_write(&mut conn).await?;
        Self::guard_ticket(&tx, ticket_id.clone()).await?;
        let mut stages = tx
            .query(
                STAGE_DEFINITION,
                (ticket_id.0.as_str(), i64::from(binding.stage_number)),
            )
            .await?;
        let default_schema = match stages.next().await? {
            Some(row) => match serde_json::from_str::<SequenceDefinition>(&row.get::<String>(0)?)? {
                SequenceDefinition::Stage { stage } => stage.review_schema_id,
                SequenceDefinition::Publication { .. } => return Err(ReviewError::BindingMismatch),
            },
            None => return Err(ReviewError::BindingMismatch),
        };
        drop(stages);
        let schema = match (schema_id, default_schema) {
            (Some(id), _) => Some(Self::read_schema(&tx, id).await?),
            // A phase's default that has since been removed opens the review without a schema.
            (None, Some(id)) => match Self::read_schema(&tx, id).await {
                Err(ReviewError::SchemaNotFound) => None,
                read => Some(read?),
            },
            (None, None) => None,
        };
        let task_schema_revision = match schema.as_ref().and_then(|schema| schema.task_schema_id) {
            Some(id) => Some(pin_review_task_schema(&tx, id).await?),
            None => None,
        };
        Self::validate_parents(&tx, &ticket_id, None, &parent_of).await?;
        if let Some(parent_id) = child_of {
            if !schema.as_ref().is_some_and(|schema| schema.allow_parent) {
                return Err(ReviewError::ParentInvalid);
            }
            let parent = load_review(&tx, &parent_id).await?;
            if parent.ticket_id != ticket_id || parent.stage_number != Some(binding.stage_number) {
                return Err(ReviewError::ParentInvalid);
            }
            require_pending(&parent)?;
        }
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
                i64::from(binding.stage_number),
                schema.as_ref().map(serde_json::to_string).transpose()?,
                task_schema_revision,
                child_of.map(|id| id.0.to_string()),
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
        Self::check_binding(Some(&binding), &initial)?;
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
        Self::check_binding(Some(&binding), &current)?;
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

pub(super) async fn child_ids(conn: &Connection, id: ReviewId) -> Result<Vec<ReviewId>, ReviewError> {
    Ok(load_ids(conn, &id, CHILDREN)
        .await?
        .into_iter()
        .map(ReviewId)
        .collect())
}

/// A finding can be adjudicated only in its pending root, after every hop has deferred.
pub(super) async fn require_adjudication_open(conn: &Connection, review: &Review) -> Result<(), ReviewError> {
    let Some(mut parent) = review.child_of else {
        return require_pending(review);
    };
    if review.result != ReviewResult::DeferredToParent {
        return Err(ReviewError::FindingNotAtRoot);
    }
    loop {
        let ancestor = load_review(conn, &parent).await?;
        let Some(next) = ancestor.child_of else {
            return require_pending(&ancestor);
        };
        if ancestor.result != ReviewResult::DeferredToParent {
            return Err(ReviewError::FindingNotAtRoot);
        }
        parent = next;
    }
}

/// Read a complete review from either a connection or a writer transaction.
pub(super) async fn load_review(conn: &Connection, id: &ReviewId) -> Result<Review, ReviewError> {
    let mut rows = conn.query(SELECT, (id.0.to_string(),)).await?;
    let row = rows.next().await?.ok_or(ReviewError::ReviewNotFound)?;
    let ticket_id = TicketId(row.get(0)?);
    let request = row.get(1)?;
    let result_string: String = row.get(2)?;
    let mut result = ReviewResult::from_db(&result_string).ok_or_else(|| ReviewError::UnexpectedResponse {
        expected: "review result".to_owned(),
        actual: result_string,
    })?;
    let requested_at = row.get(3)?;
    let finalized_at = row.get(4)?;
    let stage_number: Option<i64> = row.get(5)?;
    let stage_number = stage_number
        .map(u32::try_from)
        .transpose()
        .map_err(|_| ReviewError::BindingMismatch)?;
    let schema = row
        .get::<Option<String>>(6)?
        .as_deref()
        .map(serde_json::from_str)
        .transpose()?;
    let task_schema_revision = row.get(7)?;
    let child_of = row
        .get::<Option<String>>(8)?
        .as_deref()
        .map(Uuid::parse_str)
        .transpose()
        .map_err(|_| ReviewError::ParentInvalid)?
        .map(ReviewId);
    if row.get::<Option<i64>>(9)?.is_some() {
        result = ReviewResult::DeferredToParent;
    }
    drop(rows);
    Ok(Review {
        id: *id,
        child_of,
        ticket_id,
        stage_number,
        schema,
        task_schema_revision,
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
