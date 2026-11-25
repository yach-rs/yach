//! The project's one top-to-bottom ticket order, set on the project page and segmented by every view.

use std::collections::HashSet;

use aves::utils::database::connect_database;

use super::actor::Actor;
use super::messages::{ProjectBroadcast, ProjectResponse};
use super::types::ProjectError;
use crate::ticket::TicketId;
use crate::utils::database::open_local_db;

const DELETE_ORDER_SQL: &str = include_str!("queries/ticket_order_delete.sql");
const INSERT_ORDER_SQL: &str = include_str!("queries/ticket_order_insert.sql");
const LIST_ORDER_SQL: &str = include_str!("queries/ticket_order_list.sql");

impl Actor {
    /// Replaces the project's ticket order in one transaction.
    pub(super) async fn set_project_ticket_order(
        &self,
        project_id: String,
        ticket_ids: Vec<TicketId>,
    ) -> Result<ProjectResponse, ProjectError> {
        let mut seen = HashSet::with_capacity(ticket_ids.len());
        if ticket_ids.iter().any(|id| !seen.insert(id)) {
            return Err(ProjectError::DuplicateTicketOrder);
        }
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection.transaction().await?;
        transaction
            .execute(DELETE_ORDER_SQL, (project_id.as_str(),))
            .await?;
        for (position, id) in (0_i64..).zip(&ticket_ids) {
            transaction
                .execute(INSERT_ORDER_SQL, (project_id.as_str(), id.0.as_str(), position))
                .await?;
        }
        transaction.commit().await?;
        let _ = self
            .broadcasts
            .send(ProjectBroadcast::TicketOrderChanged { project_id })
            .await;
        Ok(ProjectResponse::ProjectTicketOrderSet { ticket_ids })
    }

    /// The project's saved ticket order, archived tickets left out.
    pub(super) async fn list_project_ticket_order(&self, project_id: String) -> Result<ProjectResponse, ProjectError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(LIST_ORDER_SQL, (project_id.as_str(),))
            .await?;
        let mut ticket_ids = Vec::new();
        while let Some(row) = rows.next().await? {
            ticket_ids.push(TicketId(row.get(0)?));
        }
        Ok(ProjectResponse::ProjectTicketOrderListed { ticket_ids })
    }
}
