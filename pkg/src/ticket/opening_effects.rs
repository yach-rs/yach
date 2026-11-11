use std::path::Path;

use aves::flow::{FlowExecutionId, FlowId};
use aves::utils::database::connect_database;
use uuid::Uuid;

use super::storage_error::TicketStorageError as ReadinessError;
use crate::utils::database::open_local_db;

use super::types::{PendingOpeningEffect, TicketError, TicketId};

const PENDING_OPENING_EFFECTS: &str = include_str!("queries/pending_opening_effects.sql");

/// Read all outstanding effects, including those behind an advanced cursor.
pub(super) async fn pending(config_dir: &Path) -> Result<Vec<PendingOpeningEffect>, TicketError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection.query(PENDING_OPENING_EFFECTS, ()).await?;
    let mut effects = Vec::new();
    while let Some(row) = rows.next().await? {
        let flow_id = Uuid::parse_str(&row.get::<String>(2)?).map_err(|_| ReadinessError::InvalidFlowCompletion)?;
        let execution_id =
            Uuid::parse_str(&row.get::<String>(3)?).map_err(|_| ReadinessError::InvalidFlowCompletion)?;
        effects.push(PendingOpeningEffect {
            ticket_id: TicketId(row.get(0)?),
            stage_number: u32::try_from(row.get::<i64>(1)?).map_err(|_| TicketError::StageNumberInvalid)?,
            flow_id: FlowId(flow_id),
            execution_id: FlowExecutionId(execution_id),
        });
    }
    Ok(effects)
}
