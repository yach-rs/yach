use std::path::{Path, PathBuf};

use aves::auth::MachineIssuerId;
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
use aves::utils::uuid::SpectaUuid;
use serde_json::{Value, json};
use tokio::sync::Mutex;
use turso::Connection;
use uuid::Uuid;

use super::actor::Actor;
use super::messages::ProjectResponse;
use super::routine_source_activation::{RoutineSourceActivation, complete_routine_source_activation};
use super::routine_source_announce::RoutineSourceServices;
use super::routine_sources::{
    AnnounceRoutineSourceAction, RoutineSourcePair, RoutineSourceSelector, RoutineSourceSummary,
    RoutineTaskActivationState,
};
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
const ADOPT_PREPARE: &str = include_str!("queries/adopt_routine_prepare.sql");
const RESERVE_SYSTEM_TASK: &str = include_str!("queries/reserve_system_routine.sql");
const GET_SYSTEM_TASK: &str = include_str!("queries/get_system_routine.sql");
const MARK_SYSTEM_TASK_PROVISIONED: &str = include_str!("queries/mark_system_routine_provisioned.sql");
pub(super) static ADOPT_LOCK: Mutex<()> = Mutex::const_new(());
static SYSTEM_TASK_LOCK: Mutex<()> = Mutex::const_new(());

fn activation_json(action: AnnounceRoutineSourceAction) -> String {
    serde_json::to_string(&RoutineTaskActivationState::AwaitingAcknowledgement { action, refusal: None })
        .expect("activation state is serializable")
}

/// Validates a source selector and builds its Tyto trigger configuration.
pub(super) fn source_trigger(selector: &RoutineSourceSelector) -> Result<(String, Value), ProjectError> {
    RoutineSourceSelector::from_config(&selector.to_config()).ok_or(ProjectError::InvalidTaskTrigger)?;
    let (_, _, _, canonical_id) = selector
        .identity()
        .ok_or(ProjectError::InvalidTaskTrigger)?;
    let id = Uuid::parse_str(&canonical_id).map_err(|_| ProjectError::InvalidTaskTrigger)?;
    selector
        .receiving_machine()
        .parse::<MachineIssuerId>()
        .map_err(|_| ProjectError::InvalidTaskTrigger)?;
    let (kind, config) = match selector {
        RoutineSourceSelector::Webhook { .. } => (
            tyto::HOOKS_TRIGGER_ADAPTER_KIND,
            serde_json::to_value(tyto::HookTriggerConfig {
                source_id: SpectaUuid(id),
            }),
        ),
        RoutineSourceSelector::TytoMessage {
            allowed_senders,
            channels,
            ..
        } => (
            tyto::ROUTINE_TRIGGER_ADAPTER_KIND,
            serde_json::to_value(tyto::SubscriptionTriggerConfig {
                connection_id: SpectaUuid(id),
                subscribed_channels: channels.clone(),
                allowed_senders: allowed_senders.clone(),
                persistence: Default::default(),
            }),
        ),
    };
    Ok((kind.to_owned(), config.map_err(|_| ProjectError::InvalidTaskTrigger)?))
}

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
    pub(super) source: Option<RoutineSourceSelector>,
    pub(super) next_fire_at: Option<FlowTimestamp>,
    pub(super) last_fired_at: Option<FlowTimestamp>,
    pub(super) fence_generation: u64,
    pub(super) root: HandedOverProjectRoot,
}

#[async_trait::async_trait]
trait AdoptionFlow: Send + Sync {
    async fn get(&self, id: FlowId) -> Result<FlowDefinition, FlowError>;
    async fn create(&self, flow: FlowDefinition) -> Result<FlowDefinition, FlowError>;
    async fn update(&self, flow: FlowDefinition) -> Result<FlowDefinition, FlowError>;
    async fn triggers(&self, id: FlowId) -> Result<Vec<FlowTriggerRecord>, FlowError>;
    async fn delete_trigger(&self, id: Uuid) -> Result<(), FlowError>;
    async fn create_trigger(&self, trigger: FlowTriggerRecord) -> Result<FlowTriggerRecord, FlowError>;
    async fn enable(&self, id: FlowId) -> Result<(), FlowError>;
    async fn update_trigger(&self, trigger: FlowTriggerRecord) -> Result<(), FlowError>;
    async fn owner(&self) -> Result<MachineIssuerId, ProjectError>;
}

struct BusAdoptionFlow<'a>(&'a BusRpcContext);

#[async_trait::async_trait]
impl AdoptionFlow for BusAdoptionFlow<'_> {
    async fn get(&self, flow_id: FlowId) -> Result<FlowDefinition, FlowError> {
        Ok(dispatch_get_flow(self.0, GetFlowInput { flow_id })
            .await?
            .flow)
    }
    async fn create(&self, flow: FlowDefinition) -> Result<FlowDefinition, FlowError> {
        Ok(dispatch_create_flow(self.0, CreateFlowInput { flow })
            .await?
            .flow)
    }
    async fn update(&self, flow: FlowDefinition) -> Result<FlowDefinition, FlowError> {
        Ok(dispatch_update_flow(self.0, UpdateFlowInput { flow })
            .await?
            .flow)
    }
    async fn triggers(&self, flow_id: FlowId) -> Result<Vec<FlowTriggerRecord>, FlowError> {
        Ok(dispatch_list_flow_triggers(self.0, ListFlowTriggersInput { flow_id })
            .await?
            .triggers)
    }
    async fn delete_trigger(&self, trigger_id: Uuid) -> Result<(), FlowError> {
        dispatch_delete_flow_trigger(self.0, DeleteFlowTriggerInput { trigger_id }).await?;
        Ok(())
    }
    async fn create_trigger(&self, trigger: FlowTriggerRecord) -> Result<FlowTriggerRecord, FlowError> {
        Ok(dispatch_create_flow_trigger(self.0, CreateFlowTriggerInput { trigger })
            .await?
            .trigger)
    }
    async fn enable(&self, flow_id: FlowId) -> Result<(), FlowError> {
        dispatch_set_enabled(self.0, SetEnabledInput { flow_id, enabled: true }).await?;
        Ok(())
    }
    async fn update_trigger(&self, trigger: FlowTriggerRecord) -> Result<(), FlowError> {
        dispatch_update_flow_trigger(self.0, UpdateFlowTriggerInput { trigger }).await?;
        Ok(())
    }
    async fn owner(&self) -> Result<MachineIssuerId, ProjectError> {
        Ok(dispatch_read_machine_status(self.0, ReadMachineStatusInput {})
            .await
            .map_err(|_| ProjectError::RemoteUnavailable)?
            .status
            .transport_identity)
    }
}

/// Restores a fenced task on this machine; retries resume an incomplete adoption.
pub(super) async fn adopt_project_task(
    services: &RoutineSourceServices,
    project_id: &str,
    adoption: Adoption,
) -> Result<ProjectResponse, ProjectError> {
    adopt_project_task_inner(services, &BusAdoptionFlow(&services.context), project_id, adoption).await
}

async fn adopt_project_task_inner(
    services: &RoutineSourceServices,
    flow_service: &dyn AdoptionFlow,
    project_id: &str,
    adoption: Adoption,
) -> Result<ProjectResponse, ProjectError> {
    let config_dir = &services.config_dir;
    let Adoption {
        task_id,
        mut definition,
        schedule,
        event_selector,
        source,
        next_fire_at,
        last_fired_at,
        fence_generation,
        root,
    } = adoption;
    if let Some(source) = &source {
        source_trigger(source)?;
    }
    let guard = ADOPT_LOCK.lock().await;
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
        let state: Option<String> = row.get(2)?;
        if generation == current && matches!(state.as_deref(), Some("done" | "prepared")) {
            let prepared = if source.is_some() {
                let flow = flow_service
                    .get(task_id)
                    .await
                    .map_err(|error| ProjectError::Flow(Box::new(error)))?;
                Some(RoutineSourcePair {
                    generation: fence_generation,
                    revision: flow.revision,
                })
            } else {
                None
            };
            drop(rows);
            drop(guard);
            if state.as_deref() == Some("prepared")
                && source.is_some()
                && !matches!(
                    complete_routine_source_activation(services, project_id, task_id).await,
                    Ok(RoutineSourceActivation::Active)
                )
            {
                tracing::warn!(routine_id = %task_id, "Routine source activation remains pending");
            }
            return Ok(ProjectResponse::TaskAdopted { prepared });
        }
    }
    drop(rows);
    let (adapter_kind, adapter_config, next_fire_at, last_fired_at) = if let Some(source) = &source {
        if !schedule.is_empty() || event_selector.is_some() {
            return Err(ProjectError::InvalidTaskTrigger);
        }
        let (kind, config) = source_trigger(source)?;
        (kind, config, None, None)
    } else {
        match &event_selector {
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
        }
    };
    let trigger_id = Uuid::new_v4();
    if connection
        .execute(
            ADOPT_BEGIN,
            turso::params![
                task.as_str(),
                project_id,
                definition.name.as_str(),
                schedule.as_str(),
                trigger_id.to_string(),
                generation,
                event_selector
                    .as_ref()
                    .map(|selector| selector.to_config().to_string()),
                source
                    .as_ref()
                    .map(|selector| selector.to_config().to_string()),
                source
                    .as_ref()
                    .map(|_| activation_json(AnnounceRoutineSourceAction::Confirm)),
            ],
        )
        .await?
        != 1
    {
        return Err(ProjectError::StaleTaskGeneration);
    }
    if source.is_some() {
        definition.automatic_enabled = false;
    }
    let flow = match flow_service.get(task_id).await {
        Ok(existing) => {
            definition.revision = existing
                .revision
                .checked_add(1)
                .ok_or(ProjectError::TaskDataInvalid)?;
            flow_service.update(definition).await
        }
        Err(FlowError::DefinitionNotFound) => {
            definition.revision = 1;
            flow_service.create(definition).await
        }
        Err(error) => return Err(ProjectError::Flow(Box::new(error))),
    }
    .map_err(|error| ProjectError::Flow(Box::new(error)))?;
    let triggers = flow_service
        .triggers(task_id)
        .await
        .map_err(|error| ProjectError::Flow(Box::new(error)))?;
    for trigger in triggers {
        flow_service
            .delete_trigger(trigger.trigger_id)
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
    let mut trigger = flow_service
        .create_trigger(trigger)
        .await
        .map_err(|error| ProjectError::Flow(Box::new(error)))?;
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
    if source.is_some() {
        let owner = flow_service.owner().await?.to_string();
        if connection
            .execute(ADOPT_PREPARE, (task_id.to_string(), project_id, owner, generation))
            .await?
            != 1
        {
            return Err(ProjectError::StaleTaskGeneration);
        }
        return Ok(ProjectResponse::TaskAdopted {
            prepared: Some(RoutineSourcePair {
                generation: fence_generation,
                revision: flow.revision,
            }),
        });
    }
    flow_service
        .enable(task_id)
        .await
        .map_err(|error| ProjectError::Flow(Box::new(error)))?;
    trigger.enabled = true;
    flow_service
        .update_trigger(trigger)
        .await
        .map_err(|error| ProjectError::Flow(Box::new(error)))?;
    let owner = flow_service.owner().await?.to_string();
    if connection
        .execute(ADOPT_FINISH, (task_id.to_string(), project_id, owner, generation))
        .await?
        != 1
    {
        return Err(ProjectError::StaleTaskGeneration);
    }
    Ok(ProjectResponse::TaskAdopted { prepared: None })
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
    source: Option<RoutineSourceSelector>,
    root: HandedOverProjectRoot,
    definition: FlowDefinition,
}

impl PlannedProjectTask {
    /// Composes agents, creates the disabled Flow and trigger, then enables only after durable prerequisites exist.
    pub(super) async fn run(mut self, services: &RoutineSourceServices) -> Result<ProjectResponse, ProjectError> {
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
                turso::params![
                    flow_id.to_string(),
                    self.project_id.as_str(),
                    self.name.as_str(),
                    self.schedule.as_str(),
                    trigger_id.to_string(),
                    owner.as_str(),
                    self.event_selector
                        .as_ref()
                        .map(|selector| selector.to_config().to_string()),
                    self.source
                        .as_ref()
                        .map(|selector| selector.to_config().to_string()),
                    self.source
                        .as_ref()
                        .map(|_| activation_json(AnnounceRoutineSourceAction::Create)),
                ],
            )
            .await?;
        if self.source.is_some() {
            let active = matches!(
                complete_routine_source_activation(services, &self.project_id, flow_id).await,
                Ok(RoutineSourceActivation::Active)
            );
            if !active {
                tracing::warn!(routine_id = %flow_id, "Routine source activation remains pending");
            }
            let activation_state: RoutineTaskActivationState = async {
                let database = open_local_db(&self.config_dir).await?;
                let connection = connect_database(&database).await?;
                let mut rows = connection
                    .query(LIST_PROJECT_TASKS_SQL, (self.project_id.as_str(),))
                    .await?;
                while let Some(row) = rows.next().await? {
                    if row.get::<String>(0)? == flow_id.to_string() {
                        let value = row
                            .get::<Option<String>>(7)?
                            .ok_or(ProjectError::TaskDataInvalid)?;
                        return serde_json::from_str(&value).map_err(|_| ProjectError::TaskDataInvalid);
                    }
                }
                Err(ProjectError::TaskDataInvalid)
            }
            .await?;
            return Ok(ProjectResponse::ProjectTaskAttached {
                flow_id,
                trigger_id,
                activation_state: Some(activation_state),
            });
        }
        dispatch_set_enabled(&self.context, SetEnabledInput { flow_id, enabled: true })
            .await
            .map_err(|error| ProjectError::Flow(Box::new(error)))?;
        trigger.enabled = true;
        dispatch_update_flow_trigger(&self.context, UpdateFlowTriggerInput { trigger })
            .await
            .map_err(|error| ProjectError::Flow(Box::new(error)))?;
        Ok(ProjectResponse::ProjectTaskAttached {
            flow_id,
            trigger_id,
            activation_state: None,
        })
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
            let source = row
                .get::<Option<String>>(6)?
                .map(|stored| {
                    let config = serde_json::from_str(&stored).map_err(|_| ProjectError::TaskDataInvalid)?;
                    RoutineSourceSelector::from_config(&config).ok_or(ProjectError::TaskDataInvalid)
                })
                .transpose()?;
            let activation_state = row
                .get::<Option<String>>(7)?
                .map(|stored| serde_json::from_str(&stored).map_err(|_| ProjectError::TaskDataInvalid))
                .transpose()?;
            let summary = source
                .as_ref()
                .map(|source| {
                    let (kind, _, machine, id) = source.identity().ok_or(ProjectError::TaskDataInvalid)?;
                    Ok::<_, ProjectError>(RoutineSourceSummary {
                        kind,
                        receiving_machine: machine.to_owned(),
                        source_display: id,
                    })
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
                next_fire_at: if event_selector.is_some() || source.is_some() {
                    None
                } else {
                    trigger.next_fire_at
                },
                event_selector,
                source: summary,
                activation_state,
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
        source: Option<RoutineSourceSelector>,
        definition: FlowDefinition,
    ) -> Result<PlannedProjectTask, ProjectError> {
        let name = name.trim().to_owned();
        if name.is_empty() {
            return Err(ProjectError::NameRequired);
        }
        let (adapter_kind, adapter_config) = if let Some(source) = &source {
            if !schedule.is_empty() || event_selector.is_some() {
                return Err(ProjectError::InvalidTaskTrigger);
            }
            source_trigger(source)?
        } else {
            match &event_selector {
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
            source,
            root,
            definition,
        })
    }
}

#[cfg(test)]
mod source_trigger_tests {
    use super::*;
    use crate::utils::migrations::apply_all_migrations;
    use aves::auth::Jwt;
    use aves::runtime::ServiceReader;
    use aves::utils::test_support::MockBus;
    use std::sync::{Arc, Mutex as StdMutex};

    #[test]
    fn source_trigger_requires_canonical_uuid_spelling() {
        let machine = MachineIssuerId::from(iroh::SecretKey::from_bytes(&[7; 32]).public()).to_string();
        let id = "abcdef12-3456-4789-abcd-ef1234567890";
        for selector in [
            RoutineSourceSelector::Webhook {
                receiving_machine: machine.clone(),
                source_id: id.into(),
            },
            RoutineSourceSelector::TytoMessage {
                receiving_machine: machine.clone(),
                connection_id: id.into(),
                allowed_senders: vec!["sender".into()],
                channels: None,
            },
        ] {
            assert!(source_trigger(&selector).is_ok());
            let mut uppercase = selector;
            match &mut uppercase {
                RoutineSourceSelector::Webhook { source_id, .. } => *source_id = id.to_uppercase(),
                RoutineSourceSelector::TytoMessage { connection_id, .. } => *connection_id = id.to_uppercase(),
            }
            assert!(matches!(
                source_trigger(&uppercase),
                Err(ProjectError::InvalidTaskTrigger)
            ));
        }
    }

    type TestFuture<'a, T, E> = std::pin::Pin<Box<dyn std::future::Future<Output = Result<T, E>> + Send + 'a>>;
    macro_rules! unavailable {
        ($method:ident, $input:ty, $output:ty, $error:expr, $error_type:ty) => {
            fn $method<'a, 'b>(&'a self, _: $input) -> TestFuture<'b, $output, $error_type>
            where
                'a: 'b,
                Self: 'b,
            {
                Box::pin(async { Err($error) })
            }
        };
    }
    struct Hooks;
    impl tyto::HooksManagementService for Hooks {
        unavailable!(
            list_sources,
            tyto::HooksListSourcesInput,
            tyto::HooksSourcesOutput,
            tyto::HooksError::ServerStopped,
            tyto::HooksError
        );
        unavailable!(
            create_source,
            tyto::HooksCreateSourceInput,
            tyto::HooksSourceOutput,
            tyto::HooksError::ServerStopped,
            tyto::HooksError
        );
        unavailable!(
            edit_source,
            tyto::HooksEditSourceInput,
            tyto::HooksSourceOutput,
            tyto::HooksError::ServerStopped,
            tyto::HooksError
        );
        unavailable!(
            enable_source,
            tyto::HooksEnableSourceInput,
            tyto::HooksSuccessOutput,
            tyto::HooksError::ServerStopped,
            tyto::HooksError
        );
        unavailable!(
            disable_source,
            tyto::HooksDisableSourceInput,
            tyto::HooksSuccessOutput,
            tyto::HooksError::ServerStopped,
            tyto::HooksError
        );
        unavailable!(
            delete_source,
            tyto::HooksDeleteSourceInput,
            tyto::HooksSuccessOutput,
            tyto::HooksError::ServerStopped,
            tyto::HooksError
        );
        unavailable!(
            read_endpoint,
            tyto::HooksReadEndpointInput,
            tyto::HooksEndpointOutput,
            tyto::HooksError::ServerStopped,
            tyto::HooksError
        );
        unavailable!(
            set_endpoint,
            tyto::HooksSetEndpointInput,
            tyto::HooksSuccessOutput,
            tyto::HooksError::ServerStopped,
            tyto::HooksError
        );
        unavailable!(
            clear_endpoint,
            tyto::HooksClearEndpointInput,
            tyto::HooksSuccessOutput,
            tyto::HooksError::ServerStopped,
            tyto::HooksError
        );
        unavailable!(
            discover_sources,
            tyto::HooksDiscoverSourcesInput,
            tyto::HooksDiscoveryOutput,
            tyto::HooksError::ServerStopped,
            tyto::HooksError
        );
        unavailable!(
            lookup_source,
            tyto::HooksLookupSourceInput,
            tyto::HooksLookupOutput,
            tyto::HooksError::ServerStopped,
            tyto::HooksError
        );
        unavailable!(
            take_receipts,
            tyto::HooksTakeReceiptsInput,
            tyto::HooksReceiptsOutput,
            tyto::HooksError::ServerStopped,
            tyto::HooksError
        );
    }
    struct Messaging;
    impl tyto::MessagingRoutineService for Messaging {
        unavailable!(
            add_routine_registration,
            tyto::AddRoutineRegistrationInput,
            tyto::RoutineRegistrationAddedOutput,
            tyto::MessagingError::BusDispatch {
                message: "unavailable".into()
            },
            tyto::MessagingError
        );
        unavailable!(
            update_routine_registration,
            tyto::UpdateRoutineRegistrationInput,
            tyto::RoutineRegistrationUpdatedOutput,
            tyto::MessagingError::BusDispatch {
                message: "unavailable".into()
            },
            tyto::MessagingError
        );
        unavailable!(
            remove_routine_registration,
            tyto::RemoveRoutineRegistrationInput,
            tyto::RoutineRegistrationRemovedOutput,
            tyto::MessagingError::BusDispatch {
                message: "unavailable".into()
            },
            tyto::MessagingError
        );
        unavailable!(
            refresh_routine_registrations,
            tyto::RefreshRoutineRegistrationsInput,
            tyto::RoutineRegistrationsRefreshedOutput,
            tyto::MessagingError::BusDispatch {
                message: "unavailable".into()
            },
            tyto::MessagingError
        );
        unavailable!(
            take_routine_receipts,
            tyto::TakeRoutineReceiptsInput,
            tyto::RoutineReceiptsTakenOutput,
            tyto::MessagingError::BusDispatch {
                message: "unavailable".into()
            },
            tyto::MessagingError
        );
    }
    struct Triggers;
    #[async_trait::async_trait]
    impl aves::flow::FlowTriggerSourceService for Triggers {
        async fn list_source_triggers(
            &self,
            _: aves::flow::ListSourceTriggersInput,
        ) -> Result<aves::flow::SourceTriggersListedOutput, FlowError> {
            Err(FlowError::TriggerNotFound)
        }
        async fn fire_source_trigger(
            &self,
            _: aves::flow::FireSourceTriggerInput,
        ) -> Result<aves::flow::StartedOutput, FlowError> {
            Err(FlowError::TriggerNotFound)
        }
    }

    fn services(path: &Path) -> RoutineSourceServices {
        let (sender, _bus) = MockBus::new(4);
        RoutineSourceServices {
            config_dir: path.to_path_buf(),
            context: BusRpcContext::authenticated(sender, Jwt::from_opaque("fixture".into())),
            peer: None,
            hooks: ServiceReader::from_published_test_service(Arc::new(Hooks) as Arc<dyn tyto::HooksManagementService>),
            messaging: ServiceReader::from_published_test_service(
                Arc::new(Messaging) as Arc<dyn tyto::MessagingRoutineService>
            ),
            flow_triggers: ServiceReader::from_published_test_service(
                Arc::new(Triggers) as Arc<dyn aves::flow::FlowTriggerSourceService>
            ),
        }
    }

    #[derive(Default)]
    struct RecordingFlow {
        calls: StdMutex<Vec<&'static str>>,
        definition: StdMutex<Option<FlowDefinition>>,
        trigger: StdMutex<Option<FlowTriggerRecord>>,
    }
    #[async_trait::async_trait]
    impl AdoptionFlow for RecordingFlow {
        async fn get(&self, _: FlowId) -> Result<FlowDefinition, FlowError> {
            self.calls.lock().unwrap().push("get");
            Err(FlowError::DefinitionNotFound)
        }
        async fn create(&self, flow: FlowDefinition) -> Result<FlowDefinition, FlowError> {
            self.calls.lock().unwrap().push("create");
            *self.definition.lock().unwrap() = Some(flow.clone());
            Ok(flow)
        }
        async fn update(&self, _: FlowDefinition) -> Result<FlowDefinition, FlowError> {
            panic!("unexpected update")
        }
        async fn triggers(&self, _: FlowId) -> Result<Vec<FlowTriggerRecord>, FlowError> {
            self.calls.lock().unwrap().push("list");
            Ok(vec![])
        }
        async fn delete_trigger(&self, _: Uuid) -> Result<(), FlowError> {
            panic!("unexpected delete")
        }
        async fn create_trigger(&self, trigger: FlowTriggerRecord) -> Result<FlowTriggerRecord, FlowError> {
            self.calls.lock().unwrap().push("create_trigger");
            *self.trigger.lock().unwrap() = Some(trigger.clone());
            Ok(trigger)
        }
        async fn enable(&self, _: FlowId) -> Result<(), FlowError> {
            self.calls.lock().unwrap().push("enable");
            Ok(())
        }
        async fn update_trigger(&self, trigger: FlowTriggerRecord) -> Result<(), FlowError> {
            assert!(trigger.enabled);
            self.calls.lock().unwrap().push("update_trigger");
            Ok(())
        }
        async fn owner(&self) -> Result<MachineIssuerId, ProjectError> {
            self.calls.lock().unwrap().push("owner");
            Ok(MachineIssuerId::from(iroh::SecretKey::from_bytes(&[1; 32]).public()))
        }
    }

    fn definition(flow_id: FlowId) -> FlowDefinition {
        FlowDefinition {
            flow_id,
            name: "task".into(),
            revision: 1,
            graph: serde_json::from_value(json!({"version": 1, "root": {"type": "Leaf", "node": {
                "node_kind": "EchoNode", "id": Uuid::from_u128(4), "label": "echo",
                "constraints": {"runtime": {}, "capabilities": []}, "data_space": {"code_paths": [], "state_paths": []},
                "configuration": {}, "inputs": [], "outputs": []
            }}}))
            .unwrap(),
            blackboard_defaults: json!({}),
            editor_metadata: json!({}),
            automatic_enabled: true,
            workspace_mappings: Vec::new(),
        }
    }

    async fn adopt_fixture(
        source: Option<RoutineSourceSelector>,
    ) -> (ProjectResponse, RecordingFlow, String, Option<String>, Option<String>) {
        let temp = tempfile::tempdir().unwrap();
        apply_all_migrations(temp.path()).await.unwrap();
        let db = open_local_db(temp.path()).await.unwrap();
        let connection = connect_database(&db).await.unwrap();
        connection
            .execute(
                "INSERT INTO projects (id, name, created_at) VALUES ('project-1', 'Project', 1)",
                (),
            )
            .await
            .unwrap();
        let id = FlowId(Uuid::new_v4());
        let adoption = Adoption {
            task_id: id,
            definition: definition(id),
            schedule: if source.is_some() { "" } else { "* * * * *" }.into(),
            event_selector: None,
            source,
            next_fire_at: None,
            last_fired_at: None,
            fence_generation: 7,
            root: HandedOverProjectRoot::new(temp.path()).unwrap(),
        };
        let flow = RecordingFlow::default();
        let response = adopt_project_task_inner(&services(temp.path()), &flow, "project-1", adoption)
            .await
            .unwrap();
        let mut rows = connection
            .query(
                "SELECT adopt_state, source_binding, source_activation FROM project_tasks WHERE flow_id = ?1",
                (id.to_string(),),
            )
            .await
            .unwrap();
        let row = rows.next().await.unwrap().unwrap();
        let state = row.get::<String>(0).unwrap();
        let binding = row.get::<Option<String>>(1).unwrap();
        let activation = row.get::<Option<String>>(2).unwrap();
        (response, flow, state, binding, activation)
    }

    #[tokio::test]
    async fn source_adoption_stops_prepared_with_binding_and_disabled_flow() {
        let source = RoutineSourceSelector::Webhook {
            receiving_machine: machine(),
            source_id: Uuid::new_v4().to_string(),
        };
        let (response, flow, state, binding, activation) = adopt_fixture(Some(source.clone())).await;
        assert!(matches!(
            response,
            ProjectResponse::TaskAdopted {
                prepared: Some(RoutineSourcePair {
                    generation: 7,
                    revision: 1
                })
            }
        ));
        assert!(
            !flow
                .definition
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .automatic_enabled
        );
        assert!(!flow.trigger.lock().unwrap().as_ref().unwrap().enabled);
        assert_eq!(
            *flow.calls.lock().unwrap(),
            ["get", "create", "list", "create_trigger", "owner"]
        );
        assert_eq!(state, "prepared");
        let binding: Value = serde_json::from_str(&binding.unwrap()).unwrap();
        assert_eq!(RoutineSourceSelector::from_config(&binding), Some(source));
        let activation: RoutineTaskActivationState = serde_json::from_str(&activation.unwrap()).unwrap();
        assert_eq!(
            activation,
            RoutineTaskActivationState::AwaitingAcknowledgement {
                action: AnnounceRoutineSourceAction::Confirm,
                refusal: None,
            }
        );
    }

    #[tokio::test]
    async fn cron_adoption_enables_flow_then_trigger_and_finishes() {
        let (response, flow, state, binding, activation) = adopt_fixture(None).await;
        assert!(matches!(response, ProjectResponse::TaskAdopted { prepared: None }));
        assert!(!flow.trigger.lock().unwrap().as_ref().unwrap().enabled);
        assert_eq!(
            *flow.calls.lock().unwrap(),
            [
                "get",
                "create",
                "list",
                "create_trigger",
                "enable",
                "update_trigger",
                "owner"
            ]
        );
        assert_eq!(state, "done");
        assert_eq!(binding, None);
        assert_eq!(activation, None);
    }

    fn machine() -> String {
        MachineIssuerId::from(iroh::SecretKey::from_bytes(&[1; 32]).public()).to_string()
    }

    #[test]
    fn validates_sources_and_builds_typed_configurations() {
        let id = Uuid::new_v4().to_string();
        let hook = RoutineSourceSelector::Webhook {
            receiving_machine: machine(),
            source_id: id.clone(),
        };
        let (kind, config) = source_trigger(&hook).unwrap();
        assert_eq!(kind, tyto::HOOKS_TRIGGER_ADAPTER_KIND);
        assert!(serde_json::from_value::<tyto::HookTriggerConfig>(config).is_ok());
        let mut message = RoutineSourceSelector::TytoMessage {
            receiving_machine: machine(),
            connection_id: id,
            allowed_senders: vec!["sender".into()],
            channels: None,
        };
        let (kind, config) = source_trigger(&message).unwrap();
        assert_eq!(kind, tyto::ROUTINE_TRIGGER_ADAPTER_KIND);
        assert!(serde_json::from_value::<tyto::SubscriptionTriggerConfig>(config).is_ok());
        if let RoutineSourceSelector::TytoMessage { allowed_senders, .. } = &mut message {
            allowed_senders.clear();
        }
        assert!(source_trigger(&message).is_err());
        if let RoutineSourceSelector::TytoMessage {
            allowed_senders,
            channels,
            ..
        } = &mut message
        {
            allowed_senders.push("sender".into());
            *channels = Some(vec![]);
        }
        assert!(source_trigger(&message).is_err());
        assert!(
            source_trigger(&RoutineSourceSelector::Webhook {
                receiving_machine: machine(),
                source_id: Uuid::nil().to_string()
            })
            .is_err()
        );
        assert!(
            source_trigger(&RoutineSourceSelector::Webhook {
                receiving_machine: "invalid".into(),
                source_id: Uuid::new_v4().to_string()
            })
            .is_err()
        );
    }
}
