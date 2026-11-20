//! Validate a stage revision without changing any project or ticket.

use async_trait::async_trait;
use aves::bus::BusRpcContext;

use crate::gate::{GatePolicySelection, ValidatePolicySelectionInput, dispatch_validate_policy_selection};
use crate::project::{ListProjectPermissionSetsInput, dispatch_list_project_permission_sets};
use crate::ticket::{ChildSource, StageDefinition, WorkshopProvenance};
use crate::user::WorkshopRoom;

use super::actor::Actor;
use super::apply::{AppliedTarget, ApplyContext, ApplyFailure, RoomApplier};
use super::types::{LinkRow, RoomPayload, WorkRevision, WorkshopError};

// --- stages apply (subtask 08) ---
pub(super) struct StagesApplier;

#[async_trait]
impl RoomApplier for StagesApplier {
    async fn apply(
        &self,
        ctx: &ApplyContext<'_>,
        link: &LinkRow,
        revision: &WorkRevision,
    ) -> Result<AppliedTarget, ApplyFailure> {
        apply_with(ctx.bus_context, link, revision).await
    }
}

#[async_trait]
pub(super) trait StageReads: Sync {
    async fn validate_gate(&self, project: &str, selection: &GatePolicySelection) -> Result<(), ApplyFailure>;
    async fn permission_ids(&self, project: &str) -> Result<Vec<String>, ApplyFailure>;
}

#[async_trait]
impl StageReads for BusRpcContext {
    async fn validate_gate(&self, project: &str, selection: &GatePolicySelection) -> Result<(), ApplyFailure> {
        dispatch_validate_policy_selection(
            self,
            ValidatePolicySelectionInput {
                project_id: project.to_owned(),
                selection: selection.clone(),
            },
        )
        .await
        .map_err(|_| ApplyFailure::InvalidGate)?;
        Ok(())
    }

    async fn permission_ids(&self, project: &str) -> Result<Vec<String>, ApplyFailure> {
        let sets = dispatch_list_project_permission_sets(
            self,
            ListProjectPermissionSetsInput {
                project_id: project.to_owned(),
            },
        )
        .await
        .map_err(|_| ApplyFailure::PermissionReadFailed)?;
        Ok(sets.permission_sets.into_iter().map(|set| set.id).collect())
    }
}

pub(super) async fn apply_with(
    reads: &dyn StageReads,
    link: &LinkRow,
    revision: &WorkRevision,
) -> Result<AppliedTarget, ApplyFailure> {
    let RoomPayload::Stages(payload) = &revision.payload else {
        return Err(ApplyFailure::InvalidStage);
    };
    if matches!(payload.gate, GatePolicySelection::Quorum { .. }) {
        reads.validate_gate(&link.project_id, &payload.gate).await?;
    }
    let sets = reads.permission_ids(&link.project_id).await?;
    if payload
        .permission_set_ids
        .iter()
        .any(|id| !sets.contains(id))
    {
        return Err(ApplyFailure::UnknownPermissionSet);
    }
    Ok(AppliedTarget::Stages {
        revision: revision.revision,
    })
}

impl Actor {
    /// Ticket provenance and its claimed execution ID are the durable stage launch association;
    /// stages do not write workshop_launch_uses.
    pub(super) async fn list_linked_stage_definitions(
        &self,
        project_id: &str,
    ) -> Result<Vec<StageDefinition>, WorkshopError> {
        let links = self
            .list_links(Some(project_id), Some(WorkshopRoom::Stages))
            .await?;
        let items = self.list_work(Some(WorkshopRoom::Stages)).await?;
        let mut definitions = Vec::new();
        for link in links.into_iter().filter(|link| !link.detached) {
            let Some(applied) = link.last_applied_revision else {
                continue;
            };
            let item = items
                .iter()
                .find(|item| item.id == link.work_item_id)
                .ok_or(WorkshopError::NotFound)?;
            let revision = item
                .revisions
                .iter()
                .find(|revision| revision.revision == applied)
                .ok_or(WorkshopError::NotFound)?;
            let RoomPayload::Stages(payload) = revision.payload.clone() else {
                return Err(WorkshopError::InvalidInput);
            };
            definitions.push(StageDefinition {
                name: payload.name,
                child: ChildSource::Pinned {
                    definition: payload.child,
                    provenance: Some(WorkshopProvenance {
                        adoption_id: link.id.parse().map_err(|_| WorkshopError::InvalidInput)?,
                        work_item_id: link
                            .work_item_id
                            .parse()
                            .map_err(|_| WorkshopError::InvalidInput)?,
                        revision: applied,
                    }),
                },
                gate: payload.gate,
                permission_set_ids: payload.permission_set_ids,
            });
        }
        Ok(definitions)
    }
}
