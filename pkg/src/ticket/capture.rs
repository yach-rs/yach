use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use aves::flow::{FlowExecutionId, FlowId};
use aves::utils::database::connect_database;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::types::{Ticket, TicketError, TicketId};
use crate::utils::database::open_local_db;

const TICKET_PROJECT: &str = include_str!("queries/ticket_project.sql");
const LIST_VALUES: &str = include_str!("queries/list_ticket_values.sql");
const LANDING_ASSOCIATION: &str = include_str!("queries/landing_capture_by_flow.sql");

/// Ticket-owned association and values observed for a child landing.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
pub struct TicketLandingCapture {
    pub ticket_id: TicketId,
    pub project_id: String,
    pub stage_number: u32,
    pub ticket: Ticket,
    pub values: BTreeMap<String, Value>,
}

pub(super) async fn landing_capture(
    config_dir: &Path,
    flow_id: FlowId,
    execution_id: FlowExecutionId,
) -> Result<Option<TicketLandingCapture>, TicketError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(LANDING_ASSOCIATION, (flow_id.to_string(), execution_id.to_string()))
        .await?;
    let Some(row) = rows.next().await? else { return Ok(None) };
    let ticket_id = TicketId(row.get(0)?);
    let project_id = row.get(1)?;
    let stage_number = u32::try_from(row.get::<i64>(2)?).map_err(|_| TicketError::LaunchAmbiguous)?;
    if rows.next().await?.is_some() {
        return Err(TicketError::LaunchAmbiguous);
    }
    let values = capture(config_dir, &ticket_id).await?;
    let mut ticket = super::shape::read_ticket(config_dir, &ticket_id, &HashSet::new()).await?;
    if ticket.project_id.0 != project_id
        || !ticket.entries.iter().any(|entry| {
            entry.stage_number == stage_number
                && entry.child_flow_id == Some(flow_id)
                && entry.execution_id.is_none_or(|id| id == execution_id)
        })
    {
        return Err(TicketError::LaunchAmbiguous);
    }
    if let Some(entry) = ticket
        .entries
        .iter_mut()
        .find(|entry| entry.stage_number == stage_number)
    {
        entry.execution_id = Some(execution_id);
    }
    Ok(Some(TicketLandingCapture {
        ticket_id,
        project_id,
        stage_number,
        ticket,
        values,
    }))
}

pub(super) async fn project_id(config_dir: &Path, ticket_id: &TicketId) -> Result<String, TicketError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(TICKET_PROJECT, (ticket_id.0.as_str(),))
        .await?;
    let row = rows.next().await?.ok_or(TicketError::NotFound)?;
    Ok(row.get(0)?)
}

pub(super) async fn capture(config_dir: &Path, ticket_id: &TicketId) -> Result<BTreeMap<String, Value>, TicketError> {
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let mut tickets = connection
        .query(TICKET_PROJECT, (ticket_id.0.as_str(),))
        .await?;
    if tickets.next().await?.is_none() {
        return Err(TicketError::NotFound);
    }
    let mut rows = connection
        .query(LIST_VALUES, (ticket_id.0.as_str(),))
        .await?;
    let mut values = BTreeMap::new();
    while let Some(row) = rows.next().await? {
        values.insert(row.get(0)?, serde_json::from_str(&row.get::<String>(1)?)?);
    }
    Ok(values)
}
