use std::collections::BTreeMap;

use serde_json::Value;
use std::path::Path;

use crate::utils::database::open_local_db;
use aves::utils::database::connect_database;

use super::types::{ArchivedTicketRead, ArchivedTicketSummary, Ticket, TicketError, TicketId};

const PROJECT: &str = include_str!("../project/queries/get_project.sql");
const LIST_ARCHIVED: &str = include_str!("queries/list_archived_tickets.sql");

/// List indexed archives without opening their private artifacts.
pub(super) async fn list(root: &Path, project_id: &str) -> Result<Vec<ArchivedTicketSummary>, TicketError> {
    let database = open_local_db(root).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection.query(LIST_ARCHIVED, (project_id,)).await?;
    let mut tickets = Vec::new();
    while let Some(row) = rows.next().await? {
        tickets.push(ArchivedTicketSummary {
            ticket_id: TicketId(row.get(0)?),
            title: row.get(1)?,
            state: serde_json::from_str(&row.get::<String>(2)?)?,
        });
    }
    Ok(tickets)
}

/// Read a private archive using its retained skeleton and durable index.
pub(super) async fn read(root: &Path, ticket: Ticket) -> Result<ArchivedTicketRead, TicketError> {
    let database = open_local_db(root).await?;
    let connection = connect_database(&database).await?;
    let mut rows = connection
        .query(PROJECT, (ticket.project_id.0.as_str(),))
        .await?;
    let project_name = rows
        .next()
        .await?
        .ok_or(TicketError::ProjectNotFound)?
        .get(1)?;
    super::archive_artifact::read_archived(root, ticket, project_name).await
}

/// Decode a recorded shape without changing the original historical selectors.
pub(super) fn decode(shape: &Value) -> Result<(Ticket, BTreeMap<u32, &'static str>), TicketError> {
    let mut normalized = shape.clone();
    let mut historical_rules = BTreeMap::new();
    if let Some(entries) = normalized.get_mut("entries").and_then(Value::as_array_mut) {
        for entry in entries {
            let number = entry
                .get("stageNumber")
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok());
            if let Some(gate) = entry.pointer_mut("/definition/stage/stage/gate") {
                let rule = match gate.as_str() {
                    Some("flowCompletes") => Some("flow_completes"),
                    Some("flowCompletesWithApproval") => Some("flow_completes_with_approval"),
                    _ => None,
                };
                if let Some(rule) = rule {
                    if let Some(number) = number {
                        historical_rules.insert(number, rule);
                    }
                    *gate = Value::String("userOpen".to_owned());
                }
            }
        }
    }
    let ticket = serde_json::from_value(normalized)?;
    Ok((ticket, historical_rules))
}
