use std::path::{Path, PathBuf};

use aves::bus::BusRpcContext;
use aves::flow::{
    CreateFlowInput, CreateFlowTriggerInput, CronTriggerConfig, FlowDefinition, FlowExecutionId, FlowId,
    FlowTriggerRecord, ListActiveExecutionsInput, ListFlowTriggersInput, SetEnabledInput, UpdateFlowTriggerInput,
    dispatch_create_flow, dispatch_create_flow_trigger, dispatch_list_active_executions, dispatch_list_flow_triggers,
    dispatch_set_enabled, dispatch_update_flow_trigger,
};
use aves::utils::database::connect_database;
use serde_json::json;
use uuid::Uuid;

use super::actor::Actor;
use super::messages::ProjectResponse;
use super::types::{ProjectError, ProjectTaskOutcome, ProjectTaskResult, ProjectTaskView};
use super::workspace::{
    HandedOverProjectRoot, JobRecordStore, WorkspaceCancelMode, WorkspaceError, WorkspaceIntent, WorkspaceIntentSource,
};
use crate::ticket::{CapabilityStore, ProjectId, configure_graph_agents};
use crate::utils::database::open_local_db;

const INSERT_PROJECT_TASK_SQL: &str = include_str!("queries/insert_project_task.sql");
const LIST_PROJECT_TASKS_SQL: &str = include_str!("queries/list_project_tasks.sql");
const LATEST_TASK_JOB_SQL: &str = include_str!("queries/latest_task_job.sql");

/// Validated attach inputs; composition and Flow creation run off the Project loop.
pub(super) struct PlannedProjectTask {
    config_dir: PathBuf,
    context: BusRpcContext,
    project_id: String,
    name: String,
    schedule: String,
    cron: CronTriggerConfig,
    root: HandedOverProjectRoot,
    definition: FlowDefinition,
}

impl PlannedProjectTask {
    /// Composes agents, creates the disabled Flow and trigger, then enables only after durable prerequisites exist.
    pub(super) async fn run(mut self) -> Result<ProjectResponse, ProjectError> {
        let flow_id = FlowId(Uuid::new_v4());
        let trigger_id = Uuid::new_v4();
        self.definition.flow_id = flow_id;
        self.definition.name = self.name.clone();
        self.definition.revision = 1;
        self.definition.automatic_enabled = false;
        let store = CapabilityStore {
            config_dir: self.config_dir.clone(),
            bus_requests: self.context.clone(),
        };
        configure_graph_agents(&store, &self.project_id, flow_id, &mut self.definition.graph).await?;
        let flow = dispatch_create_flow(&self.context, CreateFlowInput { flow: self.definition })
            .await
            .map_err(|error| ProjectError::Flow(Box::new(error)))?
            .flow;
        let trigger = FlowTriggerRecord {
            trigger_id,
            flow_id,
            revision: flow.revision,
            adapter_kind: "cron".to_owned(),
            adapter_config: self.cron.into(),
            state: json!({}),
            enabled: false,
            next_fire_at: None,
            last_fired_at: None,
        };
        let mut trigger = dispatch_create_flow_trigger(&self.context, CreateFlowTriggerInput { trigger })
            .await
            .map_err(|error| ProjectError::Flow(Box::new(error)))?
            .trigger;
        WorkspaceIntent::save(
            &self.config_dir,
            WorkspaceIntent {
                flow_id,
                project_id: Some(ProjectId(self.project_id.clone())),
                source: WorkspaceIntentSource::Project { root: self.root },
                scope: None,
                agent_identity: None,
                team: None,
                cancel_mode: WorkspaceCancelMode::Discard,
            },
        )
        .await?;
        let database = open_local_db(&self.config_dir).await?;
        connect_database(&database)
            .await?
            .execute(
                INSERT_PROJECT_TASK_SQL,
                (
                    flow_id.to_string(),
                    self.project_id.as_str(),
                    self.name.as_str(),
                    self.schedule.as_str(),
                    trigger_id.to_string(),
                ),
            )
            .await?;
        dispatch_set_enabled(&self.context, SetEnabledInput { flow_id, enabled: true })
            .await
            .map_err(|error| ProjectError::Flow(Box::new(error)))?;
        trigger.enabled = true;
        dispatch_update_flow_trigger(&self.context, UpdateFlowTriggerInput { trigger })
            .await
            .map_err(|error| ProjectError::Flow(Box::new(error)))?;
        Ok(ProjectResponse::ProjectTaskAttached { flow_id, trigger_id })
    }
}

impl Actor {
    /// Read the scheduler cursor and the latest indexed landing without inventing empty results.
    pub(super) async fn list_project_tasks(&self, project_id: String) -> Result<ProjectResponse, ProjectError> {
        if self.load_project(&project_id).await?.is_none() {
            return Err(ProjectError::NotFound);
        }
        let active = dispatch_list_active_executions(&self.context, ListActiveExecutionsInput {})
            .await
            .map_err(|error| ProjectError::Flow(Box::new(error)))?
            .executions;
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let mut rows = connection
            .query(LIST_PROJECT_TASKS_SQL, (project_id.as_str(),))
            .await?;
        let mut tasks = Vec::new();
        while let Some(row) = rows.next().await? {
            let flow_id = FlowId(Uuid::parse_str(&row.get::<String>(0)?).map_err(|_| ProjectError::TaskDataInvalid)?);
            let name = row.get(1)?;
            let schedule = row.get(2)?;
            let trigger_id = Uuid::parse_str(&row.get::<String>(3)?).map_err(|_| ProjectError::TaskDataInvalid)?;
            let triggers = dispatch_list_flow_triggers(&self.context, ListFlowTriggersInput { flow_id })
                .await
                .map_err(|error| ProjectError::Flow(Box::new(error)))?
                .triggers;
            let trigger = triggers
                .into_iter()
                .find(|trigger| trigger.trigger_id == trigger_id && trigger.adapter_kind == "cron")
                .ok_or(ProjectError::TaskDataInvalid)?;
            let last_result = self.latest_task_result(flow_id).await?;
            let is_active = active.iter().any(|execution| execution.flow_id == flow_id);
            tasks.push(ProjectTaskView {
                flow_id,
                name,
                schedule,
                next_fire_at: trigger.next_fire_at,
                is_active,
                last_result,
            });
        }
        Ok(ProjectResponse::ProjectTasksListed { tasks })
    }

    async fn latest_task_result(&self, flow_id: FlowId) -> Result<Option<ProjectTaskResult>, ProjectError> {
        let database = open_local_db(&self.config_dir).await?;
        let connection = connect_database(&database).await?;
        let flow = flow_id.to_string();
        let mut rows = connection
            .query(LATEST_TASK_JOB_SQL, (flow.as_str(),))
            .await?;
        let Some(row) = rows.next().await? else { return Ok(None) };
        let execution_id =
            FlowExecutionId(Uuid::parse_str(&row.get::<String>(0)?).map_err(|_| ProjectError::TaskDataInvalid)?);
        let landed_at = row.get(1)?;
        let record = JobRecordStore::new(&self.config_dir)
            .read_columns(flow_id, execution_id)
            .await?
            .ok_or(WorkspaceError::CommitBackRecordInvalid)?;
        let column = |name: &str| {
            if record.column_errors.contains_key(name) {
                return None;
            }
            let values = record.columns.get(name)?;
            if values.len() != 1 {
                return None;
            }
            values[0].as_deref()
        };
        if column("flow_id") != Some(flow.as_str()) || column("execution_id") != Some(execution_id.to_string().as_str())
        {
            return Err(WorkspaceError::JobRecordExecutionMismatch.into());
        }
        let outcome = match column("outcome") {
            Some("Succeeded") => ProjectTaskOutcome::Succeeded,
            Some("Failed") => ProjectTaskOutcome::Failed,
            Some("Aborted") => ProjectTaskOutcome::Aborted,
            _ => return Err(WorkspaceError::CommitBackRecordInvalid.into()),
        };
        Ok(Some(ProjectTaskResult {
            outcome,
            execution_id,
            landed_at,
        }))
    }

    /// Validates attach inputs on the Project loop; the returned run composes and creates the Flow off-loop.
    pub(super) async fn plan_project_task(
        &self,
        project_id: String,
        name: String,
        schedule: String,
        definition: FlowDefinition,
    ) -> Result<PlannedProjectTask, ProjectError> {
        let name = name.trim().to_owned();
        if name.is_empty() {
            return Err(ProjectError::NameRequired);
        }
        let cron: CronTriggerConfig =
            serde_json::from_value(json!({ "cron": schedule })).map_err(ProjectError::InvalidTaskCron)?;
        let project = self
            .load_project(&project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        let root = HandedOverProjectRoot::new(Path::new(&project.root_path))?;
        Ok(PlannedProjectTask {
            config_dir: self.config_dir.clone(),
            context: self.context.clone(),
            project_id,
            name,
            schedule,
            cron,
            root,
            definition,
        })
    }
}
