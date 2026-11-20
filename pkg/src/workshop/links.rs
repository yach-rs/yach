//! Approved links between personal work and projects.

use aves::utils::database::connect_database;
use chrono::Utc;
use turso::transaction::TransactionBehavior;
use uuid::Uuid;

use super::actor::Actor;
use super::apply::{ApplyContext, ApplyFailure, RoomApplier, applier};
use super::messages::WorkshopResponse;
use super::types::{LinkMode, LinkRow, WorkshopError};
use crate::application_ui::labels::workshop as labels;
use crate::utils::database::open_local_db;

const ITEM: &str = include_str!("queries/links_item.sql");
const ACTIVE: &str = include_str!("queries/links_active.sql");
const INSERT: &str = include_str!("queries/links_insert.sql");
const SUCCESS: &str = include_str!("queries/links_success.sql");
const FAILURE: &str = include_str!("queries/links_failure.sql");
const UNLINK: &str = include_str!("queries/links_unlink.sql");
const MARK_PENDING: &str = include_str!("queries/links_mark_pending.sql");
const ITEM_LINKS: &str = include_str!("queries/links_for_item.sql");
const PENDING: &str = include_str!("queries/links_pending.sql");
// --- tasks apply (subtask 09) ---
const CATCH_UP: &str = include_str!("queries/links_catch_up.sql");

// --- links (subtask 07) ---
impl Actor {
    pub(super) async fn link_work(
        &self,
        item: Uuid,
        project: String,
        revision: i64,
        mode: LinkMode,
    ) -> Result<LinkRow, WorkshopError> {
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let item_id = item.to_string();
        let mut rows = transaction.query(ITEM, (item_id.as_str(),)).await?;
        let row = rows.next().await?.ok_or(WorkshopError::NotFound)?;
        if row.get::<i64>(1)? != revision {
            return Err(WorkshopError::StaleRevision);
        }
        drop(rows);
        let mut rows = transaction
            .query(ACTIVE, (item_id.as_str(), project.as_str()))
            .await?;
        if rows.next().await?.is_some() {
            return Err(WorkshopError::AlreadyLinked);
        }
        drop(rows);
        let id = Uuid::new_v4().to_string();
        transaction
            .execute(
                INSERT,
                (
                    id.as_str(),
                    item_id.as_str(),
                    project.as_str(),
                    mode.as_str(),
                    revision,
                    Utc::now().timestamp(),
                ),
            )
            .await?;
        transaction.commit().await?;
        self.apply_link(&id).await?;
        self.link_by_id(&id).await
    }

    async fn link_by_id(&self, id: &str) -> Result<LinkRow, WorkshopError> {
        self.list_links(None, None)
            .await?
            .into_iter()
            .find(|link| link.id == id)
            .ok_or(WorkshopError::NotFound)
    }

    pub(super) async fn apply_link(&self, id: &str) -> Result<(), WorkshopError> {
        // --- tasks apply (subtask 09) ---
        loop {
            let link = self.link_by_id(id).await?;
            let Some(pending) = link.pending_revision else {
                return Ok(());
            };
            let item = self
                .list_work(None)
                .await?
                .into_iter()
                .find(|item| item.id == link.work_item_id)
                .ok_or(WorkshopError::NotFound)?;
            let revision = item
                .revisions
                .iter()
                .find(|revision| revision.revision == pending)
                .ok_or(WorkshopError::NotFound)?;
            #[cfg(test)]
            let room_applier = self
                .link_applier
                .as_deref()
                .unwrap_or_else(|| applier(item.room));
            #[cfg(not(test))]
            let room_applier = applier(item.room);
            if !self.apply_link_with(&link, revision, room_applier).await? {
                return Ok(());
            }
            let database = open_local_db(&self.config_dir).await?;
            let connection = connect_database(&database).await?;
            if connection
                .execute(CATCH_UP, (id, Utc::now().timestamp()))
                .await?
                == 0
            {
                return Ok(());
            }
        }
    }

    async fn apply_link_with(
        &self,
        link: &LinkRow,
        revision: &super::types::WorkRevision,
        room_applier: &dyn RoomApplier,
    ) -> Result<bool, WorkshopError> {
        let context = ApplyContext {
            config_dir: &self.config_dir,
            bus_context: &self.bus_context,
            project: &self._project,
        };
        let result = room_applier.apply(&context, link, revision).await;
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let now = Utc::now().timestamp();
        let succeeded = result.is_ok();
        match result {
            Ok(target) => {
                let target = serde_json::to_string(&target)?;
                // --- publication apply (subtask 10) ---
                connection
                    .execute(
                        SUCCESS,
                        (
                            link.id.as_str(),
                            revision.revision,
                            target.as_str(),
                            now,
                            Utc::now().timestamp_micros(),
                        ),
                    )
                    .await?;
            }
            Err(failure) => {
                // --- stages apply (subtask 08) ---
                let (code, text) = match failure {
                    // --- context delivery (subtask 11) ---
                    ApplyFailure::InvalidContext => ("invalid_context", labels::INVALID_INPUT),
                    ApplyFailure::UnknownKnowledge => ("unknown_knowledge", labels::READINESS_KNOWLEDGE_MISSING),
                    ApplyFailure::KnowledgeUnavailable => {
                        ("knowledge_unavailable", labels::READINESS_KNOWLEDGE_UNAVAILABLE)
                    }
                    ApplyFailure::ContextUnavailable => ("context_unavailable", labels::CONTEXT_DELIVERY_UNAVAILABLE),
                    ApplyFailure::InvalidStage => ("invalid_stage", labels::APPLY_INVALID_STAGE),
                    ApplyFailure::InvalidGate => ("invalid_gate", labels::APPLY_INVALID_GATE),
                    ApplyFailure::PermissionReadFailed => {
                        ("permission_read_failed", labels::APPLY_PERMISSION_READ_FAILED)
                    }
                    ApplyFailure::UnknownPermissionSet => {
                        ("unknown_permission_set", labels::APPLY_UNKNOWN_PERMISSION_SET)
                    }
                    // --- terrain apply (subtask 12) ---
                    ApplyFailure::InvalidTerrain => ("invalid_terrain", labels::INVALID_INPUT),
                    ApplyFailure::MachineNotAdmitted => ("machine_not_admitted", labels::READINESS_MACHINE_MISSING),
                    // --- publication apply (subtask 10) ---
                    ApplyFailure::InvalidPublication => ("invalid_publication", labels::INVALID_INPUT),
                    ApplyFailure::PublicationNameTaken => {
                        ("publication_name_taken", labels::PUBLICATION_PROFILE_NAME_TAKEN)
                    }
                    ApplyFailure::PublicationUnavailable => {
                        ("publication_unavailable", labels::PUBLICATION_APPLY_FAILED)
                    }
                    // --- tasks apply (subtask 09) ---
                    ApplyFailure::InvalidTask => ("invalid_task", labels::INVALID_INPUT),
                    ApplyFailure::TaskUnavailable => ("task_unavailable", labels::TASK_UNAVAILABLE),
                    ApplyFailure::TaskRevisionNotApplied => ("revision_not_applied", labels::TASK_REVISION_NOT_APPLIED),
                    ApplyFailure::TaskNotOwnerLocal => ("task_not_owner_local", labels::TASK_NOT_OWNER_LOCAL),
                    ApplyFailure::TaskHandoffInProgress => {
                        ("task_handoff_in_progress", labels::TASK_HANDOFF_IN_PROGRESS)
                    }
                };
                let reason = serde_json::json!({ "code": code, "text": text }).to_string();
                connection
                    .execute(FAILURE, (link.id.as_str(), revision.revision, reason.as_str(), now))
                    .await?;
            }
        }
        let _ = self.broadcasts.send(WorkshopResponse::LinksChanged).await;
        Ok(succeeded)
    }

    pub(super) async fn mark_links_pending(&self, item: Uuid, revision: i64) {
        if let Err(error) = self.mark_links_pending_inner(item, revision).await {
            tracing::warn!(%error, "Workshop link propagation failed");
        }
    }

    async fn mark_links_pending_inner(&self, item: Uuid, revision: i64) -> Result<(), WorkshopError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let item = item.to_string();
        connection
            .execute(MARK_PENDING, (item.as_str(), revision, Utc::now().timestamp()))
            .await?;
        let mut rows = connection.query(ITEM_LINKS, (item.as_str(),)).await?;
        let mut ids = Vec::new();
        while let Some(row) = rows.next().await? {
            ids.push(row.get::<String>(0)?);
        }
        drop(rows);
        for id in ids {
            if let Err(error) = self.apply_link(&id).await {
                tracing::warn!(%error, "Workshop link application failed");
            }
        }
        Ok(())
    }

    pub(super) async fn resume_links(&self) -> Result<(), WorkshopError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(PENDING, ()).await?;
        let mut ids = Vec::new();
        while let Some(row) = rows.next().await? {
            ids.push(row.get::<String>(0)?);
        }
        drop(rows);
        for id in ids {
            if let Err(error) = self.apply_link(&id).await {
                tracing::warn!(%error, "Workshop link recovery failed");
            }
        }
        Ok(())
    }

    pub(super) async fn unlink_work(&self, id: Uuid) -> Result<LinkRow, WorkshopError> {
        let id = id.to_string();
        let link = self.link_by_id(&id).await?;
        if link.pending_revision.is_some() {
            return Err(WorkshopError::ApplicationPending);
        }
        if link.detached {
            return Err(WorkshopError::InvalidTransition);
        }
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        if connection
            .execute(UNLINK, (id.as_str(), Utc::now().timestamp()))
            .await?
            != 1
        {
            return Err(WorkshopError::ApplicationPending);
        }
        let _ = self.broadcasts.send(WorkshopResponse::LinksChanged).await;
        self.link_by_id(&id).await
    }

    pub(super) async fn switch_work(&self, link_id: Uuid, item: Uuid, revision: i64) -> Result<LinkRow, WorkshopError> {
        let old_id = link_id.to_string();
        let old = self.link_by_id(&old_id).await?;
        if old.detached || old.mode != LinkMode::Linked {
            return Err(WorkshopError::InvalidTransition);
        }
        if old.pending_revision.is_some() {
            return Err(WorkshopError::ApplicationPending);
        }
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let item_id = item.to_string();
        let mut rows = transaction.query(ITEM, (item_id.as_str(),)).await?;
        let row = rows.next().await?.ok_or(WorkshopError::NotFound)?;
        if row.get::<i64>(1)? != revision {
            return Err(WorkshopError::StaleRevision);
        }
        drop(rows);
        let mut rows = transaction
            .query(ACTIVE, (item_id.as_str(), old.project_id.as_str()))
            .await?;
        if let Some(row) = rows.next().await?
            && row.get::<String>(0)? != old_id
        {
            return Err(WorkshopError::AlreadyLinked);
        }
        drop(rows);
        let now = Utc::now().timestamp();
        if transaction.execute(UNLINK, (old_id.as_str(), now)).await? != 1 {
            return Err(WorkshopError::ApplicationPending);
        }
        let id = Uuid::new_v4().to_string();
        transaction
            .execute(
                INSERT,
                (
                    id.as_str(),
                    item_id.as_str(),
                    old.project_id.as_str(),
                    old.mode.as_str(),
                    revision,
                    now,
                ),
            )
            .await?;
        transaction.commit().await?;
        self.apply_link(&id).await?;
        self.link_by_id(&id).await
    }
}
