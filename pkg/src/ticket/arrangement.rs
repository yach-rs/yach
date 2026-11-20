use std::collections::HashSet;

use aves::utils::database::connect_database;

use super::actor::Actor;
use super::messages::TicketBroadcast;
use super::types::{TicketError, TicketGroup, TicketId, TicketOrders};
use crate::utils::database::open_local_db;

const DELETE_TICKET_ORDER: &str = include_str!("queries/delete_ticket_order.sql");
const INSERT_TICKET_ORDER: &str = include_str!("queries/insert_ticket_order.sql");
const LIST_TICKET_ORDER: &str = include_str!("queries/list_ticket_order.sql");

impl Actor {
    /// Replace one group's order atomically; the actor serializes competing writes.
    pub(super) async fn set_ticket_order(
        &self,
        project_id: &str,
        group: TicketGroup,
        ticket_ids: Vec<TicketId>,
    ) -> Result<Vec<TicketId>, TicketError> {
        let mut seen = HashSet::with_capacity(ticket_ids.len());
        if ticket_ids.iter().any(|id| !seen.insert(id)) {
            return Err(TicketError::DuplicateTicketOrder);
        }
        let database = open_local_db(&self.config_dir).await?;
        let mut connection = connect_database(&database).await?;
        let transaction = connection.transaction().await?;
        transaction
            .execute(DELETE_TICKET_ORDER, (project_id, group.database_key()))
            .await?;
        for (position, id) in ticket_ids.iter().enumerate() {
            let position = i64::try_from(position).map_err(|_| TicketError::TicketOrderTooLarge)?;
            transaction
                .execute(
                    INSERT_TICKET_ORDER,
                    (project_id, group.database_key(), id.0.as_str(), position),
                )
                .await?;
        }
        transaction.commit().await?;
        let _ = self
            .broadcasts
            .send(TicketBroadcast::TicketOrderChanged {
                project_id: project_id.to_owned(),
            })
            .await;
        Ok(ticket_ids)
    }

    /// Read both independently ordered groups for a project.
    pub(super) async fn list_ticket_order(&self, project_id: &str) -> Result<TicketOrders, TicketError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut orders = TicketOrders::default();
        for (group, order) in [
            (TicketGroup::NeedsYou, &mut orders.needs_you),
            (TicketGroup::InFlight, &mut orders.in_flight),
        ] {
            let mut rows = connection
                .query(LIST_TICKET_ORDER, (project_id, group.database_key()))
                .await?;
            while let Some(row) = rows.next().await? {
                order.push(TicketId(row.get(0)?));
            }
        }
        Ok(orders)
    }
}
