use std::collections::BTreeMap;
use std::path::PathBuf;

use aves::bus::BusRpcContext;
use aves::utils::database::connect_database;
use serde_json::Value;

use super::capture;
use super::types::{TicketError, TicketId};
use crate::project::canvas::CanvasSlotValue;
use crate::project::{
    ListProjectSlotDefinitionsInput, ProjectSlotDefinition, dispatch_list_project_slot_definitions, validate_slot_value,
};
use crate::utils::database::open_local_db;

const UPSERT_VALUE: &str = include_str!("queries/upsert_ticket_value.sql");

/// Assemble only persisted values with their current project schemas.
pub(crate) fn canvas_fields(
    definitions: &[ProjectSlotDefinition],
    values: BTreeMap<String, Value>,
) -> Result<Vec<CanvasSlotValue>, TicketError> {
    values
        .into_iter()
        .map(|(name, value)| {
            let definition = definitions
                .iter()
                .find(|definition| definition.name == name)
                .ok_or(TicketError::UnknownSlot)?;
            Ok(CanvasSlotValue {
                name,
                schema: definition.schema.clone(),
                value,
            })
        })
        .collect()
}

pub(super) async fn upsert(
    config_dir: PathBuf,
    context: BusRpcContext,
    ticket_id: TicketId,
    name: String,
    value: Value,
) -> Result<(), TicketError> {
    if super::archive::hidden(&config_dir, &ticket_id).await? {
        return Err(TicketError::NotFound);
    }
    let project_id = capture::project_id(&config_dir, &ticket_id).await?;
    let definitions = dispatch_list_project_slot_definitions(&context, ListProjectSlotDefinitionsInput { project_id })
        .await
        .map_err(|error| TicketError::ProjectValidation(Box::new(error)))?
        .definitions;
    let definition = definitions
        .into_iter()
        .find(|definition| definition.name == name)
        .ok_or(TicketError::UnknownSlot)?;
    validate_slot_value(&definition.schema, &value).map_err(|error| TicketError::ProjectValidation(Box::new(error)))?;
    let database = open_local_db(&config_dir).await?;
    connect_database(&database)
        .await?
        .execute(UPSERT_VALUE, (ticket_id.0, name, serde_json::to_string(&value)?))
        .await?;
    Ok(())
}
