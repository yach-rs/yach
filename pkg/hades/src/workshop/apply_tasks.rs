//! Apply accepted task definitions on their owner machine.
use std::path::Path;

use async_trait::async_trait;
use aves::flow::{FlowId, ListFlowTriggersInput, dispatch_list_flow_triggers};
use aves::utils::database::connect_database;
use chrono::Utc;
use turso::transaction::TransactionBehavior;
use uuid::Uuid;

use super::apply::{AppliedTarget, ApplyContext, ApplyFailure, RoomApplier};
pub(super) use super::types::TaskTarget;
use super::types::{LaunchType, LinkRow, RoomPayload, TaskPayload, WorkRevision};
use crate::project::{
    ApplyTaskRevisionInput, AttachProjectTaskInput, ProjectError, RestoreTaskRevisionInput,
    dispatch_attach_project_routine,
};
use crate::utils::database::open_local_db;

// --- tasks apply (subtask 09) ---
const ANCHOR: &str = include_str!("queries/task_apply_anchor.sql");
const JOURNAL: &str = include_str!("queries/task_apply_journal.sql");
const PREVIOUS: &str = include_str!("queries/task_apply_previous.sql");

pub(super) struct TasksApplier;

#[async_trait]
impl RoomApplier for TasksApplier {
    async fn apply(
        &self,
        ctx: &ApplyContext<'_>,
        link: &LinkRow,
        revision: &WorkRevision,
    ) -> Result<AppliedTarget, ApplyFailure> {
        apply_with(&BusTasks(ctx), ctx.config_dir, link, revision).await
    }
}

#[derive(Debug, PartialEq)]
pub(super) enum TaskError {
    NotOwner,
    Handoff,
    Stale,
    Unavailable,
}

#[async_trait]
pub(super) trait TaskRuntime: Sync {
    async fn attach(&self, project: &str, payload: &TaskPayload) -> Result<(FlowId, Uuid), TaskError>;
    async fn apply(&self, project: &str, target: &TaskTarget, payload: &TaskPayload) -> Result<(), TaskError>;
    async fn restore(&self, project: &str, target: &TaskTarget, schedule: &str) -> Result<(), TaskError>;
}

struct BusTasks<'a, 'b>(&'a ApplyContext<'b>);

fn task_error(error: ProjectError) -> TaskError {
    match error {
        ProjectError::TaskNotOwnerLocal => TaskError::NotOwner,
        ProjectError::TaskHandoffInProgress => TaskError::Handoff,
        ProjectError::StaleTaskRevision => TaskError::Stale,
        _ => TaskError::Unavailable,
    }
}

#[async_trait]
impl TaskRuntime for BusTasks<'_, '_> {
    async fn attach(&self, project: &str, payload: &TaskPayload) -> Result<(FlowId, Uuid), TaskError> {
        let attached = dispatch_attach_project_routine(
            self.0.bus_context,
            AttachProjectTaskInput {
                project_id: project.to_owned(),
                name: payload.name.clone(),
                schedule: payload.schedule.clone(),
                event_selector: None,
                source: None,
                definition: payload.definition.clone(),
            },
        )
        .await
        .map_err(|_| TaskError::Unavailable)?;
        let triggers = dispatch_list_flow_triggers(
            self.0.bus_context,
            ListFlowTriggersInput {
                flow_id: attached.flow_id,
            },
        )
        .await
        .map_err(|_| TaskError::Unavailable)?
        .triggers;
        let trigger = triggers
            .into_iter()
            .find(|trigger| trigger.trigger_id == attached.trigger_id)
            .ok_or(TaskError::Unavailable)?;
        Ok((attached.flow_id, trigger.trigger_id))
    }

    async fn apply(&self, project: &str, target: &TaskTarget, payload: &TaskPayload) -> Result<(), TaskError> {
        let mut definition = payload.definition.clone();
        definition.flow_id = target.task_flow_id;
        let service = self.0.project.get().ok_or(TaskError::Unavailable)?;
        service
            .apply_task_revision(ApplyTaskRevisionInput {
                project_id: project.to_owned(),
                task_flow_id: target.task_flow_id,
                expected_revision: target.flow_revision,
                definition,
                schedule: payload.schedule.clone(),
                event_selector: None,
                source: None,
            })
            .await
            .map_err(task_error)?;
        Ok(())
    }

    async fn restore(&self, project: &str, target: &TaskTarget, schedule: &str) -> Result<(), TaskError> {
        let service = self.0.project.get().ok_or(TaskError::Unavailable)?;
        service
            .restore_task_revision(RestoreTaskRevisionInput {
                project_id: project.to_owned(),
                task_flow_id: target.task_flow_id,
                revision: target.flow_revision,
                schedule: schedule.to_owned(),
                event_selector: None,
                source: None,
            })
            .await
            .map_err(task_error)?;
        Ok(())
    }
}

async fn write_anchor(
    config: &Path,
    link: &LinkRow,
    revision: &WorkRevision,
    target: &TaskTarget,
    journal: bool,
) -> Result<(), ApplyFailure> {
    let db = open_local_db(config)
        .await
        .map_err(|_| ApplyFailure::TaskUnavailable)?;
    let mut connection = connect_database(&db)
        .await
        .map_err(|_| ApplyFailure::TaskUnavailable)?;
    let transaction = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .await
        .map_err(|_| ApplyFailure::TaskUnavailable)?;
    let mut key = link.id.clone();
    key.push(':');
    key.push_str(&target.flow_revision.to_string());
    let target_json =
        serde_json::json!({"task_flow_id": target.task_flow_id, "flow_revision": target.flow_revision}).to_string();
    let id = Uuid::new_v4().to_string();
    transaction
        .execute(
            ANCHOR,
            (
                id.as_str(),
                link.id.as_str(),
                link.work_item_id.as_str(),
                revision.revision,
                link.project_id.as_str(),
                target_json.as_str(),
                key.as_str(),
                Utc::now().timestamp(),
                LaunchType::TaskFiring.as_str(),
            ),
        )
        .await
        .map_err(|_| ApplyFailure::TaskUnavailable)?;
    if journal
        && transaction
            .execute(JOURNAL, (link.id.as_str(), target_json.as_str(), revision.revision))
            .await
            .map_err(|_| ApplyFailure::TaskUnavailable)?
            != 1
    {
        return Err(ApplyFailure::TaskUnavailable);
    }
    transaction
        .commit()
        .await
        .map_err(|_| ApplyFailure::TaskUnavailable)
}

async fn previous_schedule(config: &Path, link: &LinkRow) -> Result<String, ApplyFailure> {
    let db = open_local_db(config)
        .await
        .map_err(|_| ApplyFailure::TaskUnavailable)?;
    let connection = connect_database(&db)
        .await
        .map_err(|_| ApplyFailure::TaskUnavailable)?;
    let mut rows = connection
        .query(
            PREVIOUS,
            (
                link.work_item_id.as_str(),
                link.last_applied_revision
                    .ok_or(ApplyFailure::InvalidTask)?,
            ),
        )
        .await
        .map_err(|_| ApplyFailure::TaskUnavailable)?;
    let row = rows
        .next()
        .await
        .map_err(|_| ApplyFailure::TaskUnavailable)?
        .ok_or(ApplyFailure::InvalidTask)?;
    let json: String = row.get(0).map_err(|_| ApplyFailure::TaskUnavailable)?;
    let RoomPayload::Tasks(payload) = RoomPayload::decode(&json).map_err(|_| ApplyFailure::InvalidTask)? else {
        return Err(ApplyFailure::InvalidTask);
    };
    Ok(payload.schedule)
}

pub(super) async fn apply_with(
    runtime: &dyn TaskRuntime,
    config: &Path,
    link: &LinkRow,
    revision: &WorkRevision,
) -> Result<AppliedTarget, ApplyFailure> {
    let RoomPayload::Tasks(payload) = &revision.payload else {
        return Err(ApplyFailure::InvalidTask);
    };
    let Some(value) = &link.target else {
        let (task_flow_id, trigger_id) = runtime
            .attach(&link.project_id, payload)
            .await
            .map_err(|_| ApplyFailure::TaskUnavailable)?;
        let target = TaskTarget {
            task_flow_id,
            trigger_id,
            flow_revision: 1,
        };
        write_anchor(config, link, revision, &target, false).await?;
        return Ok(AppliedTarget::Tasks(target));
    };
    let AppliedTarget::Tasks(mut target) = value.clone() else {
        return Err(ApplyFailure::InvalidTask);
    };
    let next = target
        .flow_revision
        .checked_add(1)
        .ok_or(ApplyFailure::InvalidTask)?;
    let mut anchor = target.clone();
    anchor.flow_revision = next;
    write_anchor(config, link, revision, &anchor, true).await?;
    match runtime.apply(&link.project_id, &target, payload).await {
        Ok(()) => {}
        Err(TaskError::NotOwner) => return Err(ApplyFailure::TaskNotOwnerLocal),
        Err(TaskError::Handoff) => return Err(ApplyFailure::TaskHandoffInProgress),
        Err(_) => {
            let schedule = previous_schedule(config, link).await?;
            return match runtime.restore(&link.project_id, &target, &schedule).await {
                Ok(()) => Err(ApplyFailure::TaskRevisionNotApplied),
                Err(_) => Err(ApplyFailure::TaskUnavailable),
            };
        }
    }
    target.flow_revision = next;
    Ok(AppliedTarget::Tasks(target))
}
