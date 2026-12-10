use std::path::{Path, PathBuf};

use aves::bus::BusRpcContext;
use aves::flow::{
    CreateFlowInput, CreateFlowTriggerInput, CronTriggerConfig, DeleteFlowTriggerInput, FlowDefinition, FlowError,
    FlowExecutionId, FlowId, FlowTimestamp, FlowTriggerRecord, GetFlowInput, ListActiveExecutionsInput,
    ListFlowTriggersInput, SetEnabledInput, UpdateFlowInput, UpdateFlowTriggerInput, dispatch_create_flow,
    dispatch_create_flow_trigger, dispatch_delete_flow_trigger, dispatch_get_flow, dispatch_list_active_executions,
    dispatch_list_flow_triggers, dispatch_set_enabled, dispatch_update_flow, dispatch_update_flow_trigger,
};
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use aves::utils::database::connect_database;
use serde_json::{Value, json};
use tokio::sync::Mutex;
use turso::Connection;
use uuid::Uuid;

use super::actor::Actor;
use super::messages::ProjectResponse;
use super::types::{ProjectError, ProjectTaskOutcome, ProjectTaskResult, ProjectTaskView};
use super::workspace::{
    HandedOverProjectRoot, JobRecordStore, WorkspaceCancelMode, WorkspaceError, WorkspaceIntent, WorkspaceIntentSource,
    WorkspaceOwner, WorkspaceOwnerKind,
};
use crate::ticket::{ProjectId, configure_graph_agents};
use crate::utils::broadcast_catalog::is_declared_broadcast;
use crate::utils::broadcast_selector::{BroadcastSelector, ROUTINE_EVENT_ADAPTER_KIND};
use crate::utils::database::open_local_db;

const INSERT_PROJECT_TASK_SQL: &str = include_str!("queries/insert_project_routine.sql");
const BACKFILL_TASK_OWNERS_SQL: &str = include_str!("queries/backfill_routine_owners.sql");
const LIST_PROJECT_TASKS_SQL: &str = include_str!("queries/list_project_routines.sql");
const LATEST_TASK_JOB_SQL: &str = include_str!("queries/latest_routine_job.sql");
const ADOPT_LOAD: &str = include_str!("queries/adopt_routine_load.sql");
const ADOPT_BEGIN: &str = include_str!("queries/adopt_routine_begin.sql");
const ADOPT_FINISH: &str = include_str!("queries/adopt_routine_finish.sql");
const RESERVE_SYSTEM_TASK: &str = include_str!("queries/reserve_system_routine.sql");
const GET_SYSTEM_TASK: &str = include_str!("queries/get_system_routine.sql");
const MARK_SYSTEM_TASK_PROVISIONED: &str = include_str!("queries/mark_system_routine_provisioned.sql");
pub(super) static ADOPT_LOCK: Mutex<()> = Mutex::const_new(());
static SYSTEM_TASK_LOCK: Mutex<()> = Mutex::const_new(());

pub(super) struct EnsureSystemTaskInput {
    pub(super) project_id: ProjectId,
    pub(super) root: HandedOverProjectRoot,
    pub(super) purpose: &'static str,
    pub(super) name: &'static str,
    pub(super) schedule: String,
    pub(super) definition: FlowDefinition,
}

pub(super) enum SystemTaskOutcome {
    Existing,
    Provisioned,
}

struct ReservedSystemTask {
    flow_id: FlowId,
    trigger_id: Uuid,
    provision_state: Option<String>,
}

/// Reserves and repairs a singleton project task without exposing an actor-only path.
pub(super) async fn ensure_system_task(
    config_dir: &Path,
    context: &BusRpcContext,
    input: EnsureSystemTaskInput,
) -> Result<SystemTaskOutcome, ProjectError> {
    let _guard = SYSTEM_TASK_LOCK.lock().await;
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let initial = read_system_task(&connection, &input.project_id, input.purpose).await?;
    let task = match initial {
        Some(task) => task,
        None => {
            let flow_id = FlowId(Uuid::new_v4());
            let trigger_id = Uuid::new_v4();
            let owner = dispatch_read_machine_status(context, ReadMachineStatusInput {})
                .await
                .map_err(|_| ProjectError::RemoteUnavailable)?
                .status
                .transport_identity
                .to_string();
            connection
                .execute(
                    RESERVE_SYSTEM_TASK,
                    (
                        flow_id.to_string(),
                        input.project_id.0.as_str(),
                        input.name,
                        input.schedule.as_str(),
                        trigger_id.to_string(),
                        owner.as_str(),
                        input.purpose,
                    ),
                )
                .await?;
            read_system_task(&connection, &input.project_id, input.purpose)
                .await?
                .ok_or(ProjectError::TaskDataInvalid)?
        }
    };
    if task.provision_state.as_deref() == Some("provisioned") {
        WorkspaceIntent::repair_project_root(
            config_dir,
            system_task_intent(task.flow_id, input.project_id, input.root),
        )
        .await?;
        return Ok(SystemTaskOutcome::Existing);
    }
    let flow = ensure_system_flow(context, task.flow_id, input.name, input.definition).await?;
    let trigger = ensure_system_trigger(context, task.flow_id, task.trigger_id, flow.revision, &input.schedule).await?;
    WorkspaceIntent::ensure(
        config_dir,
        system_task_intent(task.flow_id, input.project_id, input.root),
    )
    .await?;
    dispatch_set_enabled(
        context,
        SetEnabledInput {
            flow_id: task.flow_id,
            enabled: true,
        },
    )
    .await
    .map_err(|error| ProjectError::Flow(Box::new(error)))?;
    let mut trigger = trigger;
    trigger.enabled = true;
    dispatch_update_flow_trigger(context, UpdateFlowTriggerInput { trigger })
        .await
        .map_err(|error| ProjectError::Flow(Box::new(error)))?;
    connection
        .execute(MARK_SYSTEM_TASK_PROVISIONED, (task.flow_id.to_string(), input.purpose))
        .await?;
    Ok(SystemTaskOutcome::Provisioned)
}

fn system_task_intent(flow_id: FlowId, project_id: ProjectId, root: HandedOverProjectRoot) -> WorkspaceIntent {
    WorkspaceIntent {
        flow_id,
        project_id: Some(project_id),
        source: WorkspaceIntentSource::Project { root },
        scope: None,
        agent_identity: None,
        team: None,
        cancel_mode: WorkspaceCancelMode::Discard,
        owner: Some(WorkspaceOwner {
            kind: WorkspaceOwnerKind::ProjectTask,
            reference: flow_id.to_string(),
        }),
        controller: None,
        review_parent: None,
        phase_branch: None,
    }
}

async fn read_system_task(
    connection: &Connection,
    project_id: &ProjectId,
    purpose: &str,
) -> Result<Option<ReservedSystemTask>, ProjectError> {
    let mut rows = connection
        .query(GET_SYSTEM_TASK, (project_id.0.as_str(), purpose))
        .await?;
    let Some(row) = rows.next().await? else {
        return Ok(None);
    };
    let flow_id = FlowId(Uuid::parse_str(&row.get::<String>(0)?).map_err(|_| ProjectError::TaskDataInvalid)?);
    let trigger_id = Uuid::parse_str(&row.get::<String>(1)?).map_err(|_| ProjectError::TaskDataInvalid)?;
    Ok(Some(ReservedSystemTask {
        flow_id,
        trigger_id,
        provision_state: row.get(3)?,
    }))
}

async fn ensure_system_flow(
    context: &BusRpcContext,
    flow_id: FlowId,
    name: &str,
    mut definition: FlowDefinition,
) -> Result<FlowDefinition, ProjectError> {
    match dispatch_get_flow(context, GetFlowInput { flow_id }).await {
        Ok(output) => Ok(output.flow),
        Err(FlowError::DefinitionNotFound) => {
            definition.flow_id = flow_id;
            definition.name = name.to_owned();
            definition.revision = 1;
            definition.automatic_enabled = false;
            configure_graph_agents(&mut definition.graph).await?;
            dispatch_create_flow(context, CreateFlowInput { flow: definition })
                .await
                .map(|output| output.flow)
                .map_err(|error| ProjectError::Flow(Box::new(error)))
        }
        Err(error) => Err(ProjectError::Flow(Box::new(error))),
    }
}

async fn ensure_system_trigger(
    context: &BusRpcContext,
    flow_id: FlowId,
    trigger_id: Uuid,
    revision: i64,
    schedule: &str,
) -> Result<FlowTriggerRecord, ProjectError> {
    let triggers = dispatch_list_flow_triggers(context, ListFlowTriggersInput { flow_id })
        .await
        .map_err(|error| ProjectError::Flow(Box::new(error)))?
        .triggers;
    if let Some(trigger) = triggers
        .into_iter()
        .find(|trigger| trigger.trigger_id == trigger_id)
    {
        return Ok(trigger);
    }
    let cron: CronTriggerConfig =
        serde_json::from_value(json!({ "cron": schedule })).map_err(ProjectError::InvalidTaskCron)?;
    let trigger = FlowTriggerRecord {
        trigger_id,
        flow_id,
        revision,
        adapter_kind: "cron".to_owned(),
        adapter_config: cron.into(),
        state: json!({}),
        enabled: false,
        next_fire_at: None,
        last_fired_at: None,
    };
    dispatch_create_flow_trigger(context, CreateFlowTriggerInput { trigger })
        .await
        .map(|output| output.trigger)
        .map_err(|error| ProjectError::Flow(Box::new(error)))
}

pub(super) struct Adoption {
    pub(super) task_id: FlowId,
    pub(super) definition: FlowDefinition,
    pub(super) schedule: String,
    pub(super) event_selector: Option<BroadcastSelector>,
    pub(super) next_fire_at: Option<FlowTimestamp>,
    pub(super) last_fired_at: Option<FlowTimestamp>,
    pub(super) fence_generation: u64,
    pub(super) root: HandedOverProjectRoot,
}

/// Restores a fenced task on this machine; retries resume an incomplete adoption.
pub(super) async fn adopt_project_task(
    config_dir: &Path,
    context: &BusRpcContext,
    project_id: &str,
    adoption: Adoption,
) -> Result<ProjectResponse, ProjectError> {
    let Adoption {
        task_id,
        mut definition,
        schedule,
        event_selector,
        next_fire_at,
        last_fired_at,
        fence_generation,
        root,
    } = adoption;
    let _guard = ADOPT_LOCK.lock().await;
    let generation = i64::try_from(fence_generation).map_err(|_| ProjectError::TaskDataInvalid)?;
    if definition.flow_id != task_id {
        return Err(ProjectError::TaskDataInvalid);
    }
    let database = open_local_db(config_dir).await?;
    let connection = connect_database(&database).await?;
    let task = task_id.to_string();
    let mut rows = connection.query(ADOPT_LOAD, (task.as_str(),)).await?;
    if let Some(row) = rows.next().await? {
        if row.get::<String>(0)? != project_id {
            return Err(ProjectError::TaskDataInvalid);
        }
        let current: i64 = row.get(1)?;
        if generation < current {
            return Err(ProjectError::StaleTaskGeneration);
        }
        if generation == current && row.get::<Option<String>>(2)?.as_deref() == Some("done") {
            return Ok(ProjectResponse::TaskAdopted);
        }
    }
    drop(rows);
    let (adapter_kind, adapter_config, next_fire_at, last_fired_at) = match &event_selector {
        Some(selector) if schedule.is_empty() && is_declared_broadcast(&selector.domain, &selector.variant) => {
            (ROUTINE_EVENT_ADAPTER_KIND.to_owned(), selector.to_config(), None, None)
        }
        Some(_) => return Err(ProjectError::InvalidTaskTrigger),
        None if schedule.is_empty() => return Err(ProjectError::InvalidTaskTrigger),
        None => {
            let cron: CronTriggerConfig =
                serde_json::from_value(json!({ "cron": schedule })).map_err(ProjectError::InvalidTaskCron)?;
            ("cron".to_owned(), cron.into(), next_fire_at, last_fired_at)
        }
    };
    let trigger_id = Uuid::new_v4();
    if connection
        .execute(
            ADOPT_BEGIN,
            (
                task.as_str(),
                project_id,
                definition.name.as_str(),
                schedule.as_str(),
                trigger_id.to_string(),
                generation,
                event_selector
                    .as_ref()
                    .map(|selector| selector.to_config().to_string()),
            ),
        )
        .await?
        != 1
    {
        return Err(ProjectError::StaleTaskGeneration);
    }
    let flow = match dispatch_get_flow(context, GetFlowInput { flow_id: task_id }).await {
        Ok(existing) => {
            definition.revision = existing
                .flow
                .revision
                .checked_add(1)
                .ok_or(ProjectError::TaskDataInvalid)?;
            dispatch_update_flow(context, UpdateFlowInput { flow: definition })
                .await
                .map(|output| output.flow)
        }
        Err(FlowError::DefinitionNotFound) => {
            definition.revision = 1;
            dispatch_create_flow(context, CreateFlowInput { flow: definition })
                .await
                .map(|output| output.flow)
        }
        Err(error) => return Err(ProjectError::Flow(Box::new(error))),
    }
    .map_err(|error| ProjectError::Flow(Box::new(error)))?;
    let triggers = dispatch_list_flow_triggers(context, ListFlowTriggersInput { flow_id: task_id })
        .await
        .map_err(|error| ProjectError::Flow(Box::new(error)))?
        .triggers;
    for trigger in triggers {
        dispatch_delete_flow_trigger(
            context,
            DeleteFlowTriggerInput {
                trigger_id: trigger.trigger_id,
            },
        )
        .await
        .map_err(|error| ProjectError::Flow(Box::new(error)))?;
    }
    let trigger = FlowTriggerRecord {
        trigger_id,
        flow_id: task_id,
        revision: flow.revision,
        adapter_kind,
        adapter_config,
        state: json!({}),
        enabled: false,
        next_fire_at,
        last_fired_at,
    };
    let mut trigger = dispatch_create_flow_trigger(context, CreateFlowTriggerInput { trigger })
        .await
        .map_err(|error| ProjectError::Flow(Box::new(error)))?
        .trigger;
    WorkspaceIntent::save(
        config_dir,
        WorkspaceIntent {
            flow_id: task_id,
            project_id: Some(ProjectId(project_id.to_owned())),
            source: WorkspaceIntentSource::Project { root },
            scope: None,
            agent_identity: None,
            team: None,
            cancel_mode: WorkspaceCancelMode::Discard,
            owner: Some(WorkspaceOwner {
                kind: WorkspaceOwnerKind::ProjectTask,
                reference: task,
            }),
            controller: None,
            review_parent: None,
            phase_branch: None,
        },
    )
    .await?;
    dispatch_set_enabled(
        context,
        SetEnabledInput {
            flow_id: task_id,
            enabled: true,
        },
    )
    .await
    .map_err(|error| ProjectError::Flow(Box::new(error)))?;
    trigger.enabled = true;
    dispatch_update_flow_trigger(context, UpdateFlowTriggerInput { trigger })
        .await
        .map_err(|error| ProjectError::Flow(Box::new(error)))?;
    let owner = dispatch_read_machine_status(context, ReadMachineStatusInput {})
        .await
        .map_err(|_| ProjectError::RemoteUnavailable)?
        .status
        .transport_identity
        .to_string();
    if connection
        .execute(ADOPT_FINISH, (task_id.to_string(), project_id, owner, generation))
        .await?
        != 1
    {
        return Err(ProjectError::StaleTaskGeneration);
    }
    Ok(ProjectResponse::TaskAdopted)
}

/// Validated attach inputs; composition and Flow creation run off the Project loop.
pub(super) struct PlannedProjectTask {
    config_dir: PathBuf,
    context: BusRpcContext,
    project_id: String,
    name: String,
    schedule: String,
    adapter_kind: String,
    adapter_config: Value,
    event_selector: Option<BroadcastSelector>,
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
        configure_graph_agents(&mut self.definition.graph).await?;
        let flow = dispatch_create_flow(&self.context, CreateFlowInput { flow: self.definition })
            .await
            .map_err(|error| ProjectError::Flow(Box::new(error)))?
            .flow;
        let trigger = FlowTriggerRecord {
            trigger_id,
            flow_id,
            revision: flow.revision,
            adapter_kind: self.adapter_kind,
            adapter_config: self.adapter_config,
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
                owner: Some(WorkspaceOwner {
                    kind: WorkspaceOwnerKind::ProjectTask,
                    reference: flow_id.to_string(),
                }),
                controller: None,
                review_parent: None,
                phase_branch: None,
            },
        )
        .await?;
        let owner = dispatch_read_machine_status(&self.context, ReadMachineStatusInput {})
            .await
            .map_err(|_| ProjectError::RemoteUnavailable)?
            .status
            .transport_identity
            .to_string();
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
                    owner.as_str(),
                    self.event_selector
                        .as_ref()
                        .map(|selector| selector.to_config().to_string()),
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
        let owner = dispatch_read_machine_status(&self.context, ReadMachineStatusInput {})
            .await
            .map_err(|_| ProjectError::RemoteUnavailable)?
            .status
            .transport_identity
            .to_string();
        connection
            .execute(BACKFILL_TASK_OWNERS_SQL, (owner.as_str(), project_id.as_str()))
            .await?;
        let mut rows = connection
            .query(LIST_PROJECT_TASKS_SQL, (project_id.as_str(),))
            .await?;
        let mut tasks = Vec::new();
        while let Some(row) = rows.next().await? {
            let flow_id = FlowId(Uuid::parse_str(&row.get::<String>(0)?).map_err(|_| ProjectError::TaskDataInvalid)?);
            let name = row.get(1)?;
            let schedule = row.get(2)?;
            let event_selector = row
                .get::<Option<String>>(5)?
                .map(|stored| {
                    let config = serde_json::from_str(&stored).map_err(|_| ProjectError::TaskDataInvalid)?;
                    BroadcastSelector::from_config(&config).ok_or(ProjectError::TaskDataInvalid)
                })
                .transpose()?;
            let trigger_id = Uuid::parse_str(&row.get::<String>(3)?).map_err(|_| ProjectError::TaskDataInvalid)?;
            let triggers = dispatch_list_flow_triggers(&self.context, ListFlowTriggersInput { flow_id })
                .await
                .map_err(|error| ProjectError::Flow(Box::new(error)))?
                .triggers;
            let trigger = triggers
                .into_iter()
                .find(|trigger| trigger.trigger_id == trigger_id)
                .ok_or(ProjectError::TaskDataInvalid)?;
            let last_result = self.latest_task_result(flow_id).await?;
            let is_active = active.iter().any(|execution| execution.flow_id == flow_id);
            tasks.push(ProjectTaskView {
                flow_id,
                name,
                schedule,
                next_fire_at: if event_selector.is_some() {
                    None
                } else {
                    trigger.next_fire_at
                },
                event_selector,
                is_active,
                last_result,
                // --- project patch (subtask 13) ---
                owner_machine: row.get(4)?,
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
            .read_columns(&self.context, flow_id, execution_id)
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
        event_selector: Option<BroadcastSelector>,
        definition: FlowDefinition,
    ) -> Result<PlannedProjectTask, ProjectError> {
        let name = name.trim().to_owned();
        if name.is_empty() {
            return Err(ProjectError::NameRequired);
        }
        let (adapter_kind, adapter_config) = match &event_selector {
            Some(selector) if schedule.is_empty() && is_declared_broadcast(&selector.domain, &selector.variant) => {
                (ROUTINE_EVENT_ADAPTER_KIND.to_owned(), selector.to_config())
            }
            Some(_) => return Err(ProjectError::InvalidTaskTrigger),
            None if schedule.is_empty() => return Err(ProjectError::InvalidTaskTrigger),
            None => {
                let cron: CronTriggerConfig =
                    serde_json::from_value(json!({ "cron": schedule })).map_err(ProjectError::InvalidTaskCron)?;
                ("cron".to_owned(), cron.into())
            }
        };
        let project = self
            .load_project(&project_id)
            .await?
            .ok_or(ProjectError::NotFound)?;
        let root = HandedOverProjectRoot::new(project.local_root()?)?;
        Ok(PlannedProjectTask {
            config_dir: self.config_dir.clone(),
            context: self.context.clone(),
            project_id,
            name,
            schedule,
            adapter_kind,
            adapter_config,
            event_selector,
            root,
            definition,
        })
    }
}
