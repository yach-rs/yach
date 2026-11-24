//! Stage-set drafts from the Stages researcher, and saving a set straight into the user's Work.

use aves::utils::database::connect_database;
use chrono::Utc;
use turso::Connection;
use turso::transaction::TransactionBehavior;
use uuid::Uuid;

use super::actor::Actor;
use super::messages::WorkshopResponse;
use super::types::{
    Attribution, LinkMode, LinkRow, ROOM_PAYLOAD_VERSION, RoomPayload, StageDraftRow, StagePayload, WorkItemState,
    WorkshopError, WorkshopRoom,
};
use crate::utils::database::open_local_db;

const INSERT_DRAFT: &str = include_str!("queries/insert_stage_draft.sql");
const UPDATE_DRAFT: &str = include_str!("queries/update_stage_draft.sql");
const LIST_DRAFTS: &str = include_str!("queries/list_stage_drafts.sql");
const CLOSE_DRAFT: &str = include_str!("queries/close_stage_draft.sql");
const ITEM: &str = include_str!("queries/accept_item.sql");
const INSERT_ITEM: &str = include_str!("queries/accept_insert_item.sql");
const UPDATE_ITEM: &str = include_str!("queries/accept_update_item.sql");
const INSERT_REVISION: &str = include_str!("queries/accept_insert_revision.sql");
const ACTIVE_LINK: &str = include_str!("queries/links_active.sql");
const SET_STATE: &str = include_str!("queries/set_work_item_state.sql");
const DRAFT_ITEM: &str = include_str!("queries/draft_work_item.sql");
const REACTIVATE_ITEM: &str = include_str!("queries/reactivate_work_item.sql");
const DELETE_DRAFTED_ITEM: &str = include_str!("queries/delete_drafted_work_item.sql");
const CURRENT_REVISION: &str = include_str!("queries/current_stage_revision.sql");
const LINKS_PENDING: &str = include_str!("queries/item_links_pending.sql");
const DETACH_LINKS: &str = include_str!("queries/detach_item_links.sql");

impl Actor {
    /// Create or update an open draft; a ready draft must carry complete shapes.
    pub(super) async fn propose_stage_draft(
        &self,
        draft_id: Option<Uuid>,
        request: String,
        shapes: Vec<StagePayload>,
        ready: bool,
        work_item_id: Option<Uuid>,
        attribution: Attribution,
    ) -> Result<StageDraftRow, WorkshopError> {
        let shapes_valid = !shapes.is_empty()
            && shapes
                .iter()
                .all(|shape| shape.payload_version == ROOM_PAYLOAD_VERSION && (!ready || shape.is_complete()));
        if request.trim().is_empty() || !shapes_valid {
            return Err(WorkshopError::InvalidInput);
        }
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        if let Some(item) = work_item_id {
            let mut rows = connection.query(ITEM, (item.to_string(),)).await?;
            let row = rows.next().await?.ok_or(WorkshopError::NotFound)?;
            if row.get::<String>(0)? != WorkshopRoom::Stages.as_str() {
                return Err(WorkshopError::InvalidInput);
            }
        }
        let id = draft_id.unwrap_or_else(Uuid::new_v4).to_string();
        let shapes_json = serde_json::to_string(&shapes)?;
        let attribution_json = serde_json::to_string(&attribution)?;
        let item = work_item_id.map(|item| item.to_string());
        let now = Utc::now().timestamp();
        let values = (
            id.as_str(),
            request.as_str(),
            shapes_json.as_str(),
            i64::from(ready),
            item.as_deref(),
            attribution_json.as_str(),
            now,
        );
        let changed = if draft_id.is_some() {
            connection.execute(UPDATE_DRAFT, values).await?
        } else {
            connection.execute(INSERT_DRAFT, values).await?
        };
        if changed != 1 {
            return Err(WorkshopError::NotFound);
        }
        let _ = self.broadcasts.send(WorkshopResponse::DraftsChanged).await;
        self.read_stage_drafts(Some(&id))
            .await?
            .into_iter()
            .next()
            .ok_or(WorkshopError::NotFound)
    }

    pub(super) async fn list_stage_drafts(&self) -> Result<Vec<StageDraftRow>, WorkshopError> {
        self.read_stage_drafts(None).await
    }

    async fn read_stage_drafts(&self, id: Option<&str>) -> Result<Vec<StageDraftRow>, WorkshopError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(LIST_DRAFTS, (id,)).await?;
        let mut drafts = Vec::new();
        while let Some(row) = rows.next().await? {
            drafts.push(StageDraftRow {
                id: row.get(0)?,
                request: row.get(1)?,
                shapes: serde_json::from_str(&row.get::<String>(2)?)?,
                ready: row.get::<i64>(3)? != 0,
                work_item_id: row.get(4)?,
                attribution: serde_json::from_str(&row.get::<String>(5)?)?,
                created_at: row.get(6)?,
                updated_at: row.get(7)?,
            });
        }
        Ok(drafts)
    }

    pub(super) async fn dismiss_stage_draft(&self, draft_id: Uuid) -> Result<(), WorkshopError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let id = draft_id.to_string();
        let deleted = connection
            .execute(DELETE_DRAFTED_ITEM, (id.as_str(),))
            .await?;
        let changed = connection
            .execute(CLOSE_DRAFT, (id.as_str(), "dismissed", Utc::now().timestamp()))
            .await?;
        if changed != 1 {
            return Err(WorkshopError::NotFound);
        }
        let _ = self.broadcasts.send(WorkshopResponse::DraftsChanged).await;
        if deleted > 0 {
            let _ = self.broadcasts.send(WorkshopResponse::WorkChanged).await;
        }
        Ok(())
    }

    /// Take a saved set out of the library into an open draft of its current revision, detaching its links.
    pub(super) async fn move_stage_set_to_drafts(&self, work_item_id: Uuid) -> Result<StageDraftRow, WorkshopError> {
        let item = work_item_id.to_string();
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let mut rows = transaction
            .query(CURRENT_REVISION, (item.as_str(),))
            .await?;
        let row = rows.next().await?.ok_or(WorkshopError::NotFound)?;
        let RoomPayload::Stages(payload) = RoomPayload::decode(&row.get::<String>(0)?)? else {
            return Err(WorkshopError::InvalidInput);
        };
        drop(rows);
        Self::detach_item_links(&transaction, &item).await?;
        if transaction.execute(DRAFT_ITEM, (item.as_str(),)).await? != 1 {
            return Err(WorkshopError::InvalidTransition);
        }
        let draft = Uuid::new_v4().to_string();
        let now = Utc::now().timestamp();
        let shapes = serde_json::to_string(&[&payload])?;
        let attribution = serde_json::to_string(&Attribution {
            session_id: None,
            provider: None,
            agent: None,
        })?;
        transaction
            .execute(
                INSERT_DRAFT,
                (
                    draft.as_str(),
                    payload.name.as_str(),
                    shapes.as_str(),
                    1_i64,
                    Some(item.as_str()),
                    attribution.as_str(),
                    now,
                ),
            )
            .await?;
        transaction.commit().await?;
        let _ = self.broadcasts.send(WorkshopResponse::WorkChanged).await;
        let _ = self.broadcasts.send(WorkshopResponse::LinksChanged).await;
        let _ = self.broadcasts.send(WorkshopResponse::DraftsChanged).await;
        self.read_stage_drafts(Some(&draft))
            .await?
            .into_iter()
            .next()
            .ok_or(WorkshopError::NotFound)
    }

    /// Archive (detaching its links) or restore a saved set; `from` must be its current state.
    pub(super) async fn change_stage_set_state(
        &self,
        work_item_id: Uuid,
        from: WorkItemState,
        to: WorkItemState,
    ) -> Result<(), WorkshopError> {
        let item = work_item_id.to_string();
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        if to == WorkItemState::Archived {
            Self::detach_item_links(&transaction, &item).await?;
        }
        if transaction
            .execute(SET_STATE, (item.as_str(), from.as_str(), to.as_str()))
            .await?
            != 1
        {
            return Err(WorkshopError::InvalidTransition);
        }
        transaction.commit().await?;
        let _ = self.broadcasts.send(WorkshopResponse::WorkChanged).await;
        if to == WorkItemState::Archived {
            let _ = self.broadcasts.send(WorkshopResponse::LinksChanged).await;
        }
        Ok(())
    }

    /// Detach every live project link of `item`; refuses while a link is still applying a revision.
    async fn detach_item_links(connection: &Connection, item: &str) -> Result<(), WorkshopError> {
        let mut rows = connection.query(LINKS_PENDING, (item,)).await?;
        let pending = match rows.next().await? {
            Some(row) => row.get::<i64>(0)?,
            None => 0,
        };
        drop(rows);
        if pending > 0 {
            return Err(WorkshopError::ApplicationPending);
        }
        connection
            .execute(DETACH_LINKS, (item, Utc::now().timestamp()))
            .await?;
        Ok(())
    }

    /// Save a set as a new item or the next revision without a trial, closing its draft and optionally linking it.
    pub(super) async fn save_stage_set(
        &self,
        draft_id: Option<Uuid>,
        work_item_id: Option<Uuid>,
        payload: StagePayload,
        project_id: Option<String>,
    ) -> Result<(Uuid, i64, Option<LinkRow>), WorkshopError> {
        if !payload.is_complete() {
            return Err(WorkshopError::InvalidInput);
        }
        let payload_json = serde_json::to_string(&RoomPayload::Stages(payload))?;
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let now = Utc::now().timestamp();
        let item = work_item_id.unwrap_or_else(Uuid::new_v4);
        let id = item.to_string();
        let revision = if work_item_id.is_some() {
            let mut rows = transaction.query(ITEM, (id.as_str(),)).await?;
            let row = rows.next().await?.ok_or(WorkshopError::NotFound)?;
            if row.get::<String>(0)? != WorkshopRoom::Stages.as_str() {
                return Err(WorkshopError::InvalidInput);
            }
            let previous: i64 = row.get(1)?;
            drop(rows);
            let next = previous.checked_add(1).ok_or(WorkshopError::InvalidInput)?;
            if transaction
                .execute(UPDATE_ITEM, (id.as_str(), next, previous))
                .await?
                != 1
            {
                return Err(WorkshopError::StaleRevision);
            }
            transaction.execute(REACTIVATE_ITEM, (id.as_str(),)).await?;
            next
        } else {
            transaction
                .execute(INSERT_ITEM, (id.as_str(), WorkshopRoom::Stages.as_str(), now))
                .await?;
            1
        };
        transaction
            .execute(
                INSERT_REVISION,
                (
                    Uuid::new_v4().to_string(),
                    id.as_str(),
                    revision,
                    payload_json,
                    i64::from(ROOM_PAYLOAD_VERSION),
                    None::<String>,
                    now,
                ),
            )
            .await?;
        if let Some(draft) = draft_id
            && transaction
                .execute(CLOSE_DRAFT, (draft.to_string(), "saved", now))
                .await?
                != 1
        {
            return Err(WorkshopError::NotFound);
        }
        transaction.commit().await?;
        let _ = self.broadcasts.send(WorkshopResponse::WorkChanged).await;
        let _ = self.broadcasts.send(WorkshopResponse::DraftsChanged).await;
        if work_item_id.is_some() {
            self.mark_links_pending(item, revision).await;
        }
        let link = match project_id {
            None => None,
            Some(project) => Some(self.ensure_stage_link(item, project, revision).await?),
        };
        Ok((item, revision, link))
    }

    /// Link the set to a project, or return the existing link, which already follows new revisions.
    async fn ensure_stage_link(&self, item: Uuid, project: String, revision: i64) -> Result<LinkRow, WorkshopError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(ACTIVE_LINK, (item.to_string(), project.as_str()))
            .await?;
        let existing: Option<String> = match rows.next().await? {
            Some(row) => Some(row.get(0)?),
            None => None,
        };
        drop(rows);
        match existing {
            Some(id) => self
                .list_links(Some(&project), Some(WorkshopRoom::Stages))
                .await?
                .into_iter()
                .find(|link| link.id == id)
                .ok_or(WorkshopError::NotFound),
            None => {
                self.link_work(item, project, revision, LinkMode::Linked)
                    .await
            }
        }
    }
}
