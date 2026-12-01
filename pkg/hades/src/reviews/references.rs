use std::collections::{HashMap, HashSet};

use aves::bus::BusRpcContext;
use turso::transaction::Transaction;
use uuid::Uuid;

use super::actor::ReviewsActor;
use super::types::{ReviewError, ReviewFieldValue, ReviewId, ReviewTaskRef, ReviewWorkbookRef, WorkbookLevel};
use crate::documents::{GetTicketBundleInput, TicketBundle, dispatch_get_ticket_bundle};
use crate::project::{ListWorkbooksInput, Workbook, WorkbookLevel as ProjectWorkbookLevel, dispatch_list_workbooks};
use crate::tasks::{GetStageTaskInput, StageTaskDetail, TaskError, TaskId, dispatch_get_stage_task};
use crate::ticket::{GetTicketInput, Ticket, TicketId, dispatch_get_ticket};

const PARENT: &str = include_str!("queries/reference_parent.sql");
const ANCESTORS: &str = include_str!("queries/reference_ancestors.sql");
const MAX_ANCESTORS: usize = 10_000;

/// Cross-domain reads used to validate and project review references.
#[async_trait::async_trait]
pub(super) trait ReferenceLookup: Send + Sync {
    async fn task(&self, id: TaskId) -> Result<Option<StageTaskDetail>, ReviewError>;
    async fn ticket(&self, id: &TicketId) -> Result<Ticket, ReviewError>;
    async fn workbooks(&self) -> Result<Vec<Workbook>, ReviewError>;
    async fn bundle(&self, id: &TicketId) -> Result<TicketBundle, ReviewError>;
}

#[async_trait::async_trait]
impl ReferenceLookup for BusRpcContext {
    async fn task(&self, id: TaskId) -> Result<Option<StageTaskDetail>, ReviewError> {
        match dispatch_get_stage_task(self, GetStageTaskInput { task_id: id }).await {
            Ok(output) => Ok(Some(output.detail)),
            Err(TaskError::NotFound) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    async fn ticket(&self, id: &TicketId) -> Result<Ticket, ReviewError> {
        Ok(dispatch_get_ticket(self, GetTicketInput { ticket_id: id.clone() })
            .await?
            .ticket)
    }

    async fn workbooks(&self) -> Result<Vec<Workbook>, ReviewError> {
        Ok(dispatch_list_workbooks(
            self,
            ListWorkbooksInput {
                level: None,
                project_id: None,
            },
        )
        .await?
        .workbooks)
    }

    async fn bundle(&self, id: &TicketId) -> Result<TicketBundle, ReviewError> {
        Ok(
            dispatch_get_ticket_bundle(self, GetTicketBundleInput { ticket_id: id.clone() })
                .await?
                .bundle,
        )
    }
}

impl ReviewsActor {
    pub(super) fn gallery_ids<'a>(fields: impl Iterator<Item = &'a ReviewFieldValue>) -> HashSet<Uuid> {
        fields
            .flat_map(|field| match field {
                ReviewFieldValue::GalleryImages(ids) => ids.as_slice(),
                _ => &[],
            })
            .copied()
            .collect()
    }

    /// Check authored image references against the verified caller's ticket before opening a writer.
    pub(super) async fn validate_gallery_refs(
        &self,
        ticket_id: &TicketId,
        ids: HashSet<Uuid>,
    ) -> Result<(), ReviewError> {
        if ids.is_empty() {
            return Ok(());
        }
        let bundle = self
            .lookups
            .as_ref()
            .ok_or(ReviewError::ChannelSend)?
            .bundle(ticket_id)
            .await?;
        if !ids
            .into_iter()
            .all(|id| bundle.gallery.iter().any(|image| image.id == id))
        {
            return Err(ReviewError::FindingSchemaMismatch);
        }
        Ok(())
    }

    async fn task_reference(&self, id: TaskId) -> Result<Option<StageTaskDetail>, ReviewError> {
        self.lookups
            .as_ref()
            .ok_or(ReviewError::ChannelSend)?
            .task(id)
            .await
    }

    /// Validate each distinct task against the review's ticket before opening a writer.
    pub(super) async fn validate_tasks(&self, ticket_id: &TicketId, tasks: &[TaskId]) -> Result<(), ReviewError> {
        let mut seen = HashSet::new();
        for &id in tasks {
            if seen.insert(id) {
                let detail = self
                    .task_reference(id)
                    .await?
                    .ok_or(ReviewError::TaskUnavailable)?;
                if &detail.ticket_id != ticket_id {
                    return Err(ReviewError::TaskWrongTicket);
                }
            }
        }
        Ok(())
    }

    /// Validate workbook links before opening a writer.
    pub(super) async fn validate_workbooks(&self, ticket_id: &TicketId, workbooks: &[Uuid]) -> Result<(), ReviewError> {
        if self
            .resolve_workbooks(ticket_id, workbooks)
            .await?
            .iter()
            .any(|item| matches!(item, ReviewWorkbookRef::Unavailable { .. }))
        {
            return Err(ReviewError::WorkbookUnavailable);
        }
        Ok(())
    }

    /// Validate same-ticket links and reject cycles inside the caller's writer transaction.
    pub(super) async fn validate_parents(
        tx: &Transaction<'_>,
        ticket_id: &TicketId,
        review_id: Option<&ReviewId>,
        parents: &[ReviewId],
    ) -> Result<(), ReviewError> {
        for parent in parents {
            if Some(parent) == review_id {
                return Err(ReviewError::ParentInvalid);
            }
            let mut rows = tx.query(PARENT, (parent.0.to_string(),)).await?;
            let Some(row) = rows.next().await? else {
                return Err(ReviewError::ParentInvalid);
            };
            let owner: String = row.get(0)?;
            drop(rows);
            if owner != ticket_id.0 {
                return Err(ReviewError::ParentInvalid);
            }
            if let Some(target) = review_id {
                let mut pending = vec![parent.0.to_string()];
                let mut visited = HashSet::new();
                let target = target.0.to_string();
                while let Some(current) = pending.pop() {
                    if current == target {
                        return Err(ReviewError::ParentInvalid);
                    }
                    if !visited.insert(current.clone()) {
                        continue;
                    }
                    if visited.len() > MAX_ANCESTORS {
                        return Err(ReviewError::ParentInvalid);
                    }
                    let mut rows = tx.query(ANCESTORS, (current,)).await?;
                    while let Some(row) = rows.next().await? {
                        pending.push(row.get::<String>(0)?);
                        if pending.len() > MAX_ANCESTORS {
                            return Err(ReviewError::ParentInvalid);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Resolve a union of reviewed and remediation task ids with one read per id.
    pub(super) async fn resolve_tasks(&self, ids: Vec<TaskId>) -> Result<HashMap<TaskId, ReviewTaskRef>, ReviewError> {
        let mut resolved = HashMap::new();
        for id in ids {
            if resolved.contains_key(&id) {
                continue;
            }
            let value = match self.task_reference(id).await? {
                Some(detail) => ReviewTaskRef::Resolved {
                    id,
                    title: detail.task.title,
                    stage_number: detail.stage_number,
                },
                None => ReviewTaskRef::Unavailable { id },
            };
            resolved.insert(id, value);
        }
        Ok(resolved)
    }

    /// Resolve workbook links in their stored order, retaining unavailable ids.
    pub(super) async fn resolve_workbooks(
        &self,
        ticket_id: &TicketId,
        ids: &[Uuid],
    ) -> Result<Vec<ReviewWorkbookRef>, ReviewError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let lookups = self.lookups.as_ref().ok_or(ReviewError::ChannelSend)?;
        let ticket = lookups.ticket(ticket_id).await?;
        let workbooks = lookups.workbooks().await?;
        let bundle = lookups.bundle(ticket_id).await?;
        let mut catalog = HashMap::new();
        for workbook in workbooks {
            let level = match workbook.level {
                ProjectWorkbookLevel::Global => WorkbookLevel::Global,
                ProjectWorkbookLevel::Project
                    if workbook.project_id.as_deref() == Some(ticket.project_id.0.as_str()) =>
                {
                    WorkbookLevel::Project
                }
                ProjectWorkbookLevel::Project => continue,
            };
            catalog.insert(
                workbook.id,
                ReviewWorkbookRef::Resolved {
                    id: workbook.id,
                    name: workbook.name,
                    level,
                },
            );
        }
        if let Some(id) = bundle.workbook_id {
            catalog.insert(
                id,
                ReviewWorkbookRef::Resolved {
                    id,
                    name: ticket.title,
                    level: WorkbookLevel::Ticket,
                },
            );
        }
        Ok(ids
            .iter()
            .map(|id| {
                catalog
                    .get(id)
                    .cloned()
                    .unwrap_or(ReviewWorkbookRef::Unavailable { id: *id })
            })
            .collect())
    }
}
