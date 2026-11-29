//! Saving builds and resolving project availability.

use aves::utils::database::connect_database;
use chrono::Utc;
use turso::transaction::TransactionBehavior;
use uuid::Uuid;

use super::actor::Actor;
use super::apply_builds::validate_build;
use super::messages::WorkshopResponse;
use super::types::{BuildPayload, ProjectBuild, ROOM_PAYLOAD_VERSION, RoomPayload, WorkshopError};
use crate::user::WorkshopRoom;
use crate::utils::database::open_local_db;

const ITEM: &str = include_str!("queries/accept_item.sql");
const INSERT_ITEM: &str = include_str!("queries/accept_insert_item.sql");
const UPDATE_ITEM: &str = include_str!("queries/accept_update_item.sql");
const INSERT_REVISION: &str = include_str!("queries/accept_insert_revision.sql");
const LIST_PROJECT_BUILDS: &str = include_str!("queries/list_project_builds.sql");
const DELETE_BUILD: &str = include_str!("queries/delete_build.sql");

impl Actor {
    pub(super) async fn save_build(
        &self,
        work_item_id: Option<Uuid>,
        payload: BuildPayload,
    ) -> Result<(Uuid, i64), WorkshopError> {
        validate_build(&payload)?;
        if payload.payload_version != ROOM_PAYLOAD_VERSION {
            return Err(WorkshopError::UnknownPayloadVersion);
        }
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let item = work_item_id.unwrap_or_else(Uuid::new_v4);
        let id = item.to_string();
        let now = Utc::now().timestamp();
        let revision = if work_item_id.is_some() {
            let mut rows = transaction.query(ITEM, (id.as_str(),)).await?;
            let row = rows.next().await?.ok_or(WorkshopError::NotFound)?;
            if row.get::<String>(0)? != WorkshopRoom::Build.as_str() {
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
            next
        } else {
            transaction
                .execute(INSERT_ITEM, (id.as_str(), WorkshopRoom::Build.as_str(), now))
                .await?;
            1
        };
        let json = serde_json::to_string(&RoomPayload::Build(payload))?;
        transaction
            .execute(
                INSERT_REVISION,
                (
                    Uuid::new_v4().to_string(),
                    id.as_str(),
                    revision,
                    json,
                    i64::from(ROOM_PAYLOAD_VERSION),
                    None::<String>,
                    now,
                ),
            )
            .await?;
        transaction.commit().await?;
        let _ = self.broadcasts.send(WorkshopResponse::WorkChanged).await;
        if work_item_id.is_some() {
            self.mark_links_pending(item, revision).await;
        }
        Ok((item, revision))
    }

    /// Deletes a build after detaching its project links; refused while a link is still applying a revision.
    pub(super) async fn delete_build(&self, work_item_id: Uuid) -> Result<(), WorkshopError> {
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .await?;
        let id = work_item_id.to_string();
        let mut rows = transaction.query(ITEM, (id.as_str(),)).await?;
        let row = rows.next().await?.ok_or(WorkshopError::NotFound)?;
        if row.get::<String>(0)? != WorkshopRoom::Build.as_str() {
            return Err(WorkshopError::InvalidInput);
        }
        drop(rows);
        Self::detach_item_links(&transaction, &id).await?;
        if transaction.execute(DELETE_BUILD, (id.as_str(),)).await? != 1 {
            return Err(WorkshopError::NotFound);
        }
        transaction.commit().await?;
        let _ = self.broadcasts.send(WorkshopResponse::WorkChanged).await;
        let _ = self.broadcasts.send(WorkshopResponse::LinksChanged).await;
        Ok(())
    }

    /// The builds linked to a project, each at the revision last applied to it.
    pub(super) async fn list_project_builds(&self, project_id: &str) -> Result<Vec<ProjectBuild>, WorkshopError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(LIST_PROJECT_BUILDS, (project_id,)).await?;
        let mut builds = Vec::new();
        while let Some(row) = rows.next().await? {
            let RoomPayload::Build(payload) = RoomPayload::decode(&row.get::<String>(1)?)? else {
                return Err(WorkshopError::InvalidInput);
            };
            builds.push(ProjectBuild {
                work_item_id: row.get(0)?,
                name: payload.name,
                steps: payload.steps,
            });
        }
        Ok(builds)
    }
}
