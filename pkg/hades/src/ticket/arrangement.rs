use std::path::Path;

use aves::utils::database::connect_database;

use super::actor::Actor;
use super::messages::TicketBroadcast;
use super::types::{SequenceDefinition, Ticket, TicketError, TicketId, TicketState};
use crate::utils::database::open_local_db;

const RENAME_TICKET: &str = include_str!("queries/rename_ticket.sql");
const RENAME_STAGE: &str = include_str!("queries/rename_stage.sql");
const LIST_STAGE_DISPLAY_NAMES: &str = include_str!("queries/list_stage_display_names.sql");

/// Apply display names only to the detail view; execution transitions compare the stored definition.
pub(super) async fn apply_stage_display_names(config_dir: &Path, ticket: &mut Ticket) -> Result<(), TicketError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(LIST_STAGE_DISPLAY_NAMES, (ticket.id.0.as_str(),))
        .await?;
    while let Some(row) = rows.next().await? {
        let number: i64 = row.get(0)?;
        if let Some(entry) = ticket
            .entries
            .iter_mut()
            .find(|entry| i64::from(entry.stage_number) == number)
            && let SequenceDefinition::Stage { stage } = &mut entry.definition
        {
            stage.name = Some(row.get(1)?);
        }
    }
    Ok(())
}

impl Actor {
    /// Replace a ticket's title; surrounding whitespace is dropped and an empty title is refused.
    pub(super) async fn rename_ticket(&self, ticket_id: &TicketId, title: &str) -> Result<Ticket, TicketError> {
        let title = title.trim();
        if title.is_empty() {
            return Err(TicketError::TitleRequired);
        }
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        if connection
            .execute(RENAME_TICKET, (ticket_id.0.as_str(), title))
            .await?
            == 0
        {
            return Err(TicketError::NotFound);
        }
        let _ = self
            .broadcasts
            .send(TicketBroadcast::TicketChanged {
                ticket_id: ticket_id.clone(),
            })
            .await;
        self.get_ticket(ticket_id).await
    }

    /// Rename a stage on an active ticket without changing its execution or gate.
    pub(super) async fn rename_stage(
        &self,
        ticket_id: &TicketId,
        stage_number: u32,
        name: &str,
    ) -> Result<(), TicketError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(TicketError::StageNameRequired);
        }
        let ticket = self.get_ticket(ticket_id).await?;
        if ticket.state != TicketState::Active {
            return Err(TicketError::StageFrozen);
        }
        if !ticket.entries.iter().any(|entry| {
            entry.stage_number == stage_number && matches!(entry.definition, SequenceDefinition::Stage { .. })
        }) {
            return Err(TicketError::StageNumberInvalid);
        }
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        if connection
            .execute(RENAME_STAGE, (ticket_id.0.as_str(), i64::from(stage_number), name))
            .await?
            == 0
        {
            return Err(TicketError::StageNumberInvalid);
        }
        let _ = self
            .broadcasts
            .send(TicketBroadcast::TicketChanged {
                ticket_id: ticket_id.clone(),
            })
            .await;
        Ok(())
    }
}
