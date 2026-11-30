//! Validate a stage revision without changing any project or ticket.

use async_trait::async_trait;
use aves::bus::BusRpcContext;

use crate::gate::{GatePolicySelection, ValidatePolicySelectionInput, dispatch_validate_policy_selection};
use crate::project::{ListProjectPermissionSetsInput, dispatch_list_project_permission_sets};
use crate::tasks::{
    CheckTaskSetupEligibilityInput, StageTaskSetup, TaskSetupIssue, dispatch_check_task_setup_eligibility,
};
use crate::ticket::{ChildSource, ProjectId, SequenceDefinition, StageDefinition, WorkshopProvenance};
use crate::user::WorkshopRoom;

use super::actor::Actor;
use super::apply::{AppliedTarget, ApplyContext, ApplyFailure, RoomApplier};
use super::types::{LinkRow, LinkedStageSet, RoomPayload, WorkRevision, WorkshopError};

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
    async fn check_task_setup_eligibility(
        &self,
        project: &str,
        setups: Vec<StageTaskSetup>,
    ) -> Result<Vec<TaskSetupIssue>, ApplyFailure>;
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

    async fn check_task_setup_eligibility(
        &self,
        project: &str,
        setups: Vec<StageTaskSetup>,
    ) -> Result<Vec<TaskSetupIssue>, ApplyFailure> {
        let result = dispatch_check_task_setup_eligibility(
            self,
            CheckTaskSetupEligibilityInput {
                project_id: ProjectId(project.to_owned()),
                setups,
            },
        )
        .await
        .map_err(ApplyFailure::TaskEligibilityReadFailed)?;
        Ok(result.issues)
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
    if payload.stages.is_empty() {
        return Err(ApplyFailure::InvalidStage);
    }
    let sets = reads.permission_ids(&link.project_id).await?;
    for stage in &payload.stages {
        if matches!(stage.gate, GatePolicySelection::Quorum { .. }) {
            reads.validate_gate(&link.project_id, &stage.gate).await?;
        }
        if stage.permission_set_ids.iter().any(|id| !sets.contains(id)) {
            return Err(ApplyFailure::UnknownPermissionSet);
        }
    }
    let setups = payload
        .stages
        .iter()
        .map(|stage| stage.task.clone())
        .collect();
    if !reads
        .check_task_setup_eligibility(&link.project_id, setups)
        .await?
        .is_empty()
    {
        return Err(ApplyFailure::TaskSchemasUnattached);
    }
    Ok(AppliedTarget::Stages {
        revision: revision.revision,
    })
}

impl Actor {
    /// Ticket provenance and its claimed execution ID are the durable stage launch association;
    /// stages do not write workshop_launch_uses.
    pub(super) async fn list_linked_stage_sets(&self, project_id: &str) -> Result<Vec<LinkedStageSet>, WorkshopError> {
        let links = self
            .list_links(Some(project_id), Some(WorkshopRoom::Stages))
            .await?;
        let items = self.list_work(Some(WorkshopRoom::Stages)).await?;
        let mut sets = Vec::new();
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
            let provenance = WorkshopProvenance {
                adoption_id: link.id.parse().map_err(|_| WorkshopError::InvalidInput)?,
                work_item_id: link
                    .work_item_id
                    .parse()
                    .map_err(|_| WorkshopError::InvalidInput)?,
                revision: applied,
            };
            sets.push(LinkedStageSet {
                work_item_id: link.work_item_id.clone(),
                revision: applied,
                name: payload.name,
                stages: payload
                    .stages
                    .into_iter()
                    .map(|stage| StageDefinition {
                        merge_back: stage.merge_back.map(Box::new),
                        commit_preparation: stage.commit_preparation,
                        name: stage.name,
                        child: ChildSource::Pinned {
                            definition: stage.child,
                            provenance: Some(provenance.clone()),
                        },
                        gate: stage.gate,
                        permission_set_ids: stage.permission_set_ids,
                        task: stage.task,
                        workspace: stage.workspace,
                        workbook: stage.workbook.map(Box::new),
                        global_workbooks: stage.global_workbooks,
                        review_schema_id: stage.review_schema_id,
                    })
                    .collect(),
                publication: payload
                    .publication
                    .map(|step| SequenceDefinition::Publication {
                        child: Box::new(ChildSource::Pinned {
                            definition: step.child,
                            provenance: Some(provenance.clone()),
                        }),
                        name: step.name,
                    }),
            });
        }
        Ok(sets)
    }
}
