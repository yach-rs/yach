//! Validate a Terrain default without changing existing placements.
use super::actor::Actor;
use super::apply::{AppliedTarget, ApplyContext, ApplyFailure, RoomApplier};
use super::types::{LaunchType, LinkRow, LinkedPlacement, RoomPayload, TerrainScope, WorkRevision, WorkshopError};
use crate::ticket::{SetStagePlacementInput, TicketId, dispatch_set_stage_placement};
use crate::utils::database::open_local_db;
use async_trait::async_trait;
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use aves::utils::database::connect_database;
use chrono::Utc;
use serde_json::json;
use uuid::Uuid;

// --- terrain apply (subtask 12) ---
pub(super) struct TerrainApplier;
#[async_trait]
impl RoomApplier for TerrainApplier {
    async fn apply(
        &self,
        ctx: &ApplyContext<'_>,
        _: &LinkRow,
        revision: &WorkRevision,
    ) -> Result<AppliedTarget, ApplyFailure> {
        let RoomPayload::Terrain(payload) = &revision.payload else {
            return Err(ApplyFailure::InvalidTerrain);
        };
        let status = dispatch_read_machine_status(ctx.bus_context, ReadMachineStatusInput {})
            .await
            .map_err(|_| ApplyFailure::MachineNotAdmitted)?
            .status;
        validate_machine(&payload.machine.to_string(), &status.peers.admitted_remote_machines)?;
        Ok(AppliedTarget::Terrain {
            machine: payload.machine.clone(),
            scope: payload.scope,
        })
    }
}

fn validate_machine(machine: &str, admitted: &[String]) -> Result<(), ApplyFailure> {
    if admitted.iter().any(|peer| peer == machine) {
        Ok(())
    } else {
        Err(ApplyFailure::MachineNotAdmitted)
    }
}

// --- terrain apply (subtask 12) ---
#[cfg(test)]
mod tests {
    use super::{ApplyFailure, validate_machine};

    #[test]
    fn non_admitted_machine_is_rejected() {
        assert!(matches!(
            validate_machine("other", &["admitted".to_owned()]),
            Err(ApplyFailure::MachineNotAdmitted)
        ));
    }
}

const LINKED_PLACEMENT: &str = include_str!("queries/linked_placement.sql");
const RECORD_PLACEMENT_USE: &str = include_str!("queries/record_placement_use.sql");

impl Actor {
    pub(super) async fn get_linked_placement(
        &self,
        project_id: &str,
    ) -> Result<Option<LinkedPlacement>, WorkshopError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection.query(LINKED_PLACEMENT, (project_id,)).await?;
        let Some(row) = rows.next().await? else { return Ok(None) };
        let AppliedTarget::Terrain { machine, scope } = serde_json::from_str(&row.get::<String>(3)?)? else {
            return Err(WorkshopError::InvalidInput);
        };
        let placement = LinkedPlacement {
            link_id: row.get(0)?,
            work_item_id: row.get(1)?,
            revision: row.get(2)?,
            machine,
            scope,
        };
        if rows.next().await?.is_some() {
            return Err(WorkshopError::InvalidInput);
        }
        Ok(Some(placement))
    }

    pub(super) async fn apply_linked_placement(
        &self,
        project_id: &str,
        ticket_id: TicketId,
        stage: u32,
    ) -> Result<(), WorkshopError> {
        let placement = self
            .get_linked_placement(project_id)
            .await?
            .ok_or(WorkshopError::NotFound)?;
        if placement.scope == TerrainScope::Tasks {
            return Err(WorkshopError::InvalidInput);
        }
        let target = json!({ "ticket_id": ticket_id, "stage": stage, "machine": placement.machine }).to_string();
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let id = Uuid::new_v4().to_string();
        let changed = connection
            .execute(
                RECORD_PLACEMENT_USE,
                (
                    id.as_str(),
                    placement.link_id.as_str(),
                    placement.work_item_id.as_str(),
                    placement.revision,
                    project_id,
                    target.as_str(),
                    r#"{"kind":"placement"}"#,
                    Utc::now().timestamp(),
                    ticket_id.0.as_str(),
                    i64::from(stage),
                    LaunchType::StageLaunch.as_str(),
                ),
            )
            .await?;
        if changed != 1 {
            return Err(WorkshopError::InvalidTransition);
        }
        dispatch_set_stage_placement(
            &self.bus_context,
            SetStagePlacementInput {
                ticket_id,
                stage_number: stage,
                machine: Some(placement.machine),
            },
        )
        .await?;
        Ok(())
    }
}
