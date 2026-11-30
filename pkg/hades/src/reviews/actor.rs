use std::path::PathBuf;
use std::sync::Arc;

use aves::utils::database::connect_database;
use chrono::Utc;
use tokio::sync::mpsc;
use turso::Connection;
use turso::transaction::{Transaction, TransactionBehavior};

use super::messages::{ReviewBroadcast, ReviewRequest, ReviewRequestPayload, ReviewResponse};
use super::references::ReferenceLookup;
use super::revise::FindingPatch;
use super::types::{Review, ReviewActor, ReviewBinding, ReviewError};
use crate::ticket::TicketId;
use crate::utils::database::open_local_db;
use crate::utils::session_attribution::UnresolvedSessionClass;

const TICKET_GUARD: &str = include_str!("queries/ticket_guard.sql");

/// Sequential owner of review requests; the identity enum is named ReviewActor.
pub(super) struct ReviewsActor {
    pub(super) config_dir: PathBuf,
    pub(super) lookups: Option<Arc<dyn ReferenceLookup>>,
    broadcasts: mpsc::Sender<ReviewBroadcast>,
}

impl ReviewsActor {
    pub(super) fn new(config_dir: PathBuf, broadcasts: mpsc::Sender<ReviewBroadcast>) -> Self {
        Self {
            config_dir,
            lookups: None,
            broadcasts,
        }
    }

    pub(super) fn with_lookups(mut self, lookups: Arc<dyn ReferenceLookup>) -> Self {
        self.lookups = Some(lookups);
        self
    }

    pub(super) async fn run(self, mut requests: mpsc::Receiver<ReviewRequest>) {
        while let Some(request) = requests.recv().await {
            let result = self.handle_message(request.payload).await;
            let _ = request.reply_to.send(result);
        }
    }

    async fn handle_message(&self, payload: ReviewRequestPayload) -> Result<ReviewResponse, ReviewError> {
        let (payload, binding) = match payload {
            ReviewRequestPayload::AttributedWrite { payload, binding } => (*payload, Some(binding)),
            payload => (payload, None),
        };
        let missing = || ReviewError::SessionUnresolved(UnresolvedSessionClass::Unrecorded);
        match payload {
            ReviewRequestPayload::ListReviewSchemas if binding.is_none() => Ok(ReviewResponse::ReviewSchemasListed {
                schemas: self.list_schemas().await?,
            }),
            ReviewRequestPayload::SaveReviewSchema {
                id,
                name,
                fields,
                task_schema_id,
                allow_parent,
                finalization_message,
            } if binding.is_none() => {
                let schema = self
                    .save_schema(id, name, fields, task_schema_id, allow_parent, finalization_message)
                    .await?;
                Ok(ReviewResponse::ReviewSchemaSaved { schema })
            }
            ReviewRequestPayload::DeleteReviewSchema { schema_id } if binding.is_none() => {
                self.delete_schema(schema_id).await?;
                Ok(ReviewResponse::ReviewSchemaDeleted { schema_id })
            }
            ReviewRequestPayload::CreateReview {
                ticket_id,
                request,
                schema_id,
                child_of,
                tasks,
                workbooks,
                parent_of,
            } => {
                let review = self
                    .create_review_with_schema(
                        ticket_id,
                        request,
                        tasks,
                        workbooks,
                        parent_of,
                        binding.ok_or_else(missing)?,
                        schema_id,
                        child_of,
                    )
                    .await?;
                Ok(ReviewResponse::ReviewCreated { review })
            }
            ReviewRequestPayload::CreateReviewAsUser {
                ticket_id,
                stage_number,
                request,
                schema_id,
            } if binding.is_none() => {
                let binding = ReviewBinding {
                    ticket_id: ticket_id.clone(),
                    stage_number,
                    actor: ReviewActor::User,
                };
                let review = self
                    .create_review_with_schema(
                        ticket_id,
                        request,
                        Vec::new(),
                        Vec::new(),
                        Vec::new(),
                        binding,
                        schema_id,
                        None,
                    )
                    .await?;
                Ok(ReviewResponse::ReviewCreated { review })
            }
            ReviewRequestPayload::UpdateReview {
                review_id,
                request,
                tasks,
                workbooks,
                parent_of,
            } => {
                let review = self
                    .update_review(
                        review_id,
                        request,
                        tasks,
                        workbooks,
                        parent_of,
                        binding.ok_or_else(missing)?,
                    )
                    .await?;
                Ok(ReviewResponse::ReviewUpdated { review })
            }
            ReviewRequestPayload::AddFindings { review_id, findings } => {
                let findings = self
                    .add_findings(review_id, findings, binding.ok_or_else(missing)?)
                    .await?;
                Ok(ReviewResponse::FindingsAdded { findings })
            }
            ReviewRequestPayload::DecideFinding {
                finding_id,
                decision,
                reason,
            } => {
                let finding = self
                    .decide_finding(finding_id, decision, reason, Some(binding.ok_or_else(missing)?))
                    .await?;
                Ok(ReviewResponse::FindingDecided { finding })
            }
            ReviewRequestPayload::ReviseFinding {
                finding_id,
                responds_to,
                title,
                expected,
                actual,
                impact,
                risk,
                evidence,
                fields,
                tasks,
            } => {
                let patch = FindingPatch {
                    title,
                    expected,
                    actual,
                    impact,
                    risk,
                    evidence,
                    fields,
                    tasks,
                };
                let finding = self
                    .revise_finding(finding_id, responds_to, patch, binding.ok_or_else(missing)?)
                    .await?;
                Ok(ReviewResponse::FindingRevised { finding })
            }
            ReviewRequestPayload::LinkRemediationTask { finding_id, task_id } => {
                let finding = self
                    .link_remediation_task(finding_id, task_id, binding.ok_or_else(missing)?)
                    .await?;
                Ok(ReviewResponse::RemediationTaskLinked { finding })
            }
            ReviewRequestPayload::FinalizeReview { review_id } => {
                let review = self
                    .finalize_review(review_id, Some(binding.ok_or_else(missing)?))
                    .await?;
                Ok(ReviewResponse::ReviewFinalized { review })
            }
            ReviewRequestPayload::VerifyFixFinding { review_id, finding_id } => {
                let review = self
                    .verify_fix_finding(review_id, finding_id, binding.ok_or_else(missing)?)
                    .await?;
                Ok(ReviewResponse::ReviewUpdated { review })
            }
            ReviewRequestPayload::AdoptFinding { review_id, finding_id } => {
                let review = self
                    .adopt_finding(review_id, finding_id, binding.ok_or_else(missing)?)
                    .await?;
                Ok(ReviewResponse::ReviewUpdated { review })
            }
            ReviewRequestPayload::AdoptTask {
                review_id,
                source_finding_id,
                source_index,
                target_finding_id,
            } => {
                let review = self
                    .adopt_task(
                        review_id,
                        source_finding_id,
                        source_index,
                        target_finding_id,
                        binding.ok_or_else(missing)?,
                    )
                    .await?;
                Ok(ReviewResponse::ReviewUpdated { review })
            }
            ReviewRequestPayload::DecideFindingAsUser {
                finding_id,
                decision,
                reason,
            } if binding.is_none() => {
                let finding = self
                    .decide_finding(finding_id, decision, reason, None)
                    .await?;
                Ok(ReviewResponse::FindingDecided { finding })
            }
            ReviewRequestPayload::FinalizeReviewAsUser { review_id } if binding.is_none() => {
                let review = self.finalize_review(review_id, None).await?;
                Ok(ReviewResponse::ReviewFinalized { review })
            }
            ReviewRequestPayload::ListReviews { ticket_id } if binding.is_none() => {
                let reviews = self.list_reviews(ticket_id).await?;
                Ok(ReviewResponse::ReviewsListed { reviews })
            }
            ReviewRequestPayload::ReadReview { review_id } if binding.is_none() => {
                let detail = self.read_review(review_id).await?;
                Ok(ReviewResponse::ReviewRead { detail })
            }
            ReviewRequestPayload::AttributedWrite { .. }
            | ReviewRequestPayload::ListReviewSchemas
            | ReviewRequestPayload::SaveReviewSchema { .. }
            | ReviewRequestPayload::DeleteReviewSchema { .. }
            | ReviewRequestPayload::CreateReviewAsUser { .. }
            | ReviewRequestPayload::DecideFindingAsUser { .. }
            | ReviewRequestPayload::FinalizeReviewAsUser { .. }
            | ReviewRequestPayload::ListReviews { .. }
            | ReviewRequestPayload::ReadReview { .. } => Err(missing()),
        }
    }

    /// Open a connection; writes must start an immediate transaction before guarding.
    pub(super) async fn connection(&self) -> Result<Connection, ReviewError> {
        let database = open_local_db(&self.config_dir).await?;
        Ok(connect_database(&database).await?)
    }

    /// Begin the writer transaction after all cross-domain calls have finished.
    pub(super) async fn begin_write(connection: &mut Connection) -> Result<Transaction<'_>, ReviewError> {
        Ok(connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?)
    }

    /// Check ticket status on the caller's immediate writer transaction.
    pub(super) async fn guard_ticket(tx: &Transaction<'_>, ticket_id: TicketId) -> Result<(), ReviewError> {
        let mut rows = tx.query(TICKET_GUARD, (ticket_id.0,)).await?;
        let row = rows.next().await?.ok_or(ReviewError::TicketNotFound)?;
        let state: String = row.get(0)?;
        let archived: i64 = row.get(1)?;
        drop(rows);
        if archived != 0 {
            return Err(ReviewError::TicketArchived);
        }
        if state != "\"active\"" {
            return Err(ReviewError::TicketNotActive);
        }
        Ok(())
    }

    /// Privileged callers use None; agent-only operations require a binding in the router.
    pub(super) fn check_binding(binding: Option<&ReviewBinding>, review: &Review) -> Result<ReviewActor, ReviewError> {
        match binding {
            Some(binding)
                if binding.ticket_id != review.ticket_id || Some(binding.stage_number) != review.stage_number =>
            {
                Err(ReviewError::BindingMismatch)
            }
            Some(binding) => Ok(binding.actor.clone()),
            None => Ok(ReviewActor::User),
        }
    }

    /// Publish only after a successful commit.
    pub(super) async fn broadcast_changed(&self, ticket_id: TicketId) {
        let _ = self
            .broadcasts
            .send(ReviewBroadcast::ReviewsChanged { ticket_id })
            .await;
    }

    pub(super) fn now_millis() -> i64 {
        Utc::now().timestamp_millis()
    }

    pub(super) async fn broadcast_schemas_changed(&self) {
        let _ = self.broadcasts.send(ReviewBroadcast::SchemasChanged).await;
    }
}

#[cfg(test)]
mod tests;
