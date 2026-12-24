//! Durable source-side transfer of a project task's scheduler ownership.

use aves::auth::MachineIssuerId;
use aves::bus::BusRpcContext;
use aves::flow::{
    FlowDefinition, FlowError, FlowExecutionSnapshot, FlowId, FlowTimestamp, FlowTriggerRecord, GetFlowInput,
    ListActiveExecutionsInput, ListFlowTriggersInput, UpdateFlowTriggerInput, dispatch_get_flow,
    dispatch_list_active_executions, dispatch_list_flow_triggers, dispatch_update_flow_trigger,
};
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use aves::utils::database::connect_database;
use serde::Serialize;
use tokio::sync::{Mutex, MutexGuard};
use uuid::Uuid;

use super::my_day_routine::SystemTaskIdentity;
use super::routine_source_activation::{RoutineSourcePublication, publish_routine_source_binding};
use super::routine_source_announce::RoutineSourceServices;
use super::routine_source_fire::lock_routine_admission;
use super::routine_sources::{
    AnnounceRoutineSourceAction, RoutineSourceAnnounceOutcome, RoutineSourceAnnounceRefusal, RoutineSourcePair,
    RoutineSourceSelector, RoutineTaskActivationState,
};
use super::types::{ProjectError, created_at};
use crate::utils::broadcast_selector::BroadcastSelector;
use crate::utils::database::open_local_db;

const LOAD: &str = include_str!("queries/routine_handoff_load.sql");
const BEGIN: &str = include_str!("queries/routine_handoff_begin.sql");
const CANCEL: &str = include_str!("queries/routine_handoff_cancel.sql");
const SENDING: &str = include_str!("queries/routine_handoff_sending.sql");
const FINISH: &str = include_str!("queries/routine_handoff_finish.sql");
const RETRY: &str = include_str!("queries/routine_handoff_retry.sql");
const PENDING: &str = include_str!("queries/routine_handoff_pending.sql");
const PREPARED: &str = include_str!("queries/routine_handoff_prepared.sql");
const FINISHED: &str = include_str!("queries/routine_handoff_finished.sql");
pub(super) static HANDOFF_LOCK: Mutex<()> = Mutex::const_new(());

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AdoptInput {
    controller: MachineIssuerId,
    project_id: String,
    task_id: FlowId,
    definition: FlowDefinition,
    schedule: String,
    next_fire_at: Option<FlowTimestamp>,
    last_fired_at: Option<FlowTimestamp>,
    fence_generation: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    event_selector: Option<BroadcastSelector>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source: Option<RoutineSourceSelector>,
}

struct Intent {
    schedule: String,
    trigger: Uuid,
    target: String,
    generation: i64,
    attempts: i64,
    payload: Option<String>,
    event_selector: Option<BroadcastSelector>,
    source: Option<RoutineSourceSelector>,
}

struct Frozen {
    target: MachineIssuerId,
    generation: i64,
    payload: String,
}

struct HandoffIo<'a> {
    flow: &'a dyn HandoffFlow,
    remote: &'a dyn HandoffRemote,
    connection: &'a turso::Connection,
}

#[async_trait::async_trait]
trait HandoffRemote: Send + Sync {
    async fn adopt(
        &self,
        target: MachineIssuerId,
        payload: serde_json::Value,
    ) -> Result<serde_json::Value, ProjectError>;
    async fn cutover(
        &self,
        routine: FlowId,
        source: &RoutineSourceSelector,
        pair: RoutineSourcePair,
        target: MachineIssuerId,
    ) -> Result<RoutineSourcePublication, ProjectError>;
}

#[async_trait::async_trait]
impl HandoffRemote for RoutineSourceServices {
    async fn adopt(
        &self,
        target: MachineIssuerId,
        payload: serde_json::Value,
    ) -> Result<serde_json::Value, ProjectError> {
        self.peer
            .as_ref()
            .ok_or(ProjectError::RemoteUnavailable)?
            .call(target, "adoptProjectRoutine", payload)
            .await
            .map_err(|error| ProjectError::HandoffRemote(Box::new(error)))
    }

    async fn cutover(
        &self,
        routine: FlowId,
        source: &RoutineSourceSelector,
        pair: RoutineSourcePair,
        target: MachineIssuerId,
    ) -> Result<RoutineSourcePublication, ProjectError> {
        publish_routine_source_binding(
            self,
            routine,
            source,
            pair,
            AnnounceRoutineSourceAction::OwnerChange {
                new_owner: target,
                prepared: pair,
            },
        )
        .await
    }
}

/// Flow operations needed while transferring a scheduled task.
#[async_trait::async_trait]
trait HandoffFlow: Send + Sync {
    async fn triggers(&self, flow: FlowId) -> Result<Vec<FlowTriggerRecord>, FlowError>;
    async fn update_trigger(&self, trigger: FlowTriggerRecord) -> Result<(), FlowError>;
    async fn active(&self) -> Result<Vec<FlowExecutionSnapshot>, FlowError>;
    async fn definition(&self, flow: FlowId) -> Result<FlowDefinition, FlowError>;
}

struct BusHandoffFlow<'a>(&'a BusRpcContext);

#[async_trait::async_trait]
impl HandoffFlow for BusHandoffFlow<'_> {
    async fn triggers(&self, flow: FlowId) -> Result<Vec<FlowTriggerRecord>, FlowError> {
        Ok(
            dispatch_list_flow_triggers(self.0, ListFlowTriggersInput { flow_id: flow })
                .await?
                .triggers,
        )
    }

    async fn update_trigger(&self, trigger: FlowTriggerRecord) -> Result<(), FlowError> {
        dispatch_update_flow_trigger(self.0, UpdateFlowTriggerInput { trigger }).await?;
        Ok(())
    }

    async fn active(&self) -> Result<Vec<FlowExecutionSnapshot>, FlowError> {
        Ok(dispatch_list_active_executions(self.0, ListActiveExecutionsInput {})
            .await?
            .executions)
    }

    async fn definition(&self, flow: FlowId) -> Result<FlowDefinition, FlowError> {
        Ok(dispatch_get_flow(self.0, GetFlowInput { flow_id: flow })
            .await?
            .flow)
    }
}

/// Starts a transfer only on the current owner; pending transfers cannot be replaced.
pub(super) async fn handoff(
    services: &RoutineSourceServices,
    project_id: &str,
    task_id: FlowId,
    target: MachineIssuerId,
) -> Result<(), ProjectError> {
    if services.peer.is_none() {
        return Err(ProjectError::RemoteUnavailable);
    }
    let controller = dispatch_read_machine_status(&services.context, ReadMachineStatusInput {})
        .await
        .map_err(|error| ProjectError::HandoffMachine(Box::new(error)))?
        .status
        .transport_identity;
    if controller == target {
        return Err(ProjectError::TaskDataInvalid);
    }
    let guard = HANDOFF_LOCK.lock().await;
    let db = open_local_db(&services.config_dir).await?;
    let connection = connect_database(&db).await?;
    let task = task_id.to_string();
    let purpose = load_purpose(&connection, project_id, &task).await?;
    if purpose.as_deref() == Some(SystemTaskIdentity::MyDay.purpose()) {
        return Err(ProjectError::SystemTaskHandoffUnavailable);
    }
    require_active_source(&connection, project_id, &task).await?;
    let target_text = target.to_string();
    if connection
        .execute(
            BEGIN,
            (project_id, task.as_str(), target_text.as_str(), controller.to_string()),
        )
        .await?
        != 1
    {
        return Err(ProjectError::TaskDataInvalid);
    }
    let intent = load_intent(&connection, project_id, &task).await?;
    resume_intent(
        guard,
        HandoffIo {
            flow: &BusHandoffFlow(&services.context),
            remote: services,
            connection: &connection,
        },
        project_id,
        task_id,
        &intent,
        controller,
    )
    .await
}

async fn require_active_source(
    connection: &turso::Connection,
    project_id: &str,
    task: &str,
) -> Result<(), ProjectError> {
    let mut rows = connection.query(LOAD, (project_id, task)).await?;
    let row = rows.next().await?.ok_or(ProjectError::TaskDataInvalid)?;
    if row.get::<Option<String>>(9)?.is_some() {
        let activation = row
            .get::<Option<String>>(10)?
            .and_then(|v| serde_json::from_str::<RoutineTaskActivationState>(&v).ok());
        if !matches!(activation, Some(RoutineTaskActivationState::Active)) {
            return Err(ProjectError::TaskSourceNotActive);
        }
    }
    Ok(())
}

/// Replays each due intent independently, including an uncertain remote reply.
pub(super) async fn retry_pending(services: &RoutineSourceServices) -> Result<(), ProjectError> {
    if services.peer.is_none() {
        return Ok(());
    }
    let db = open_local_db(&services.config_dir).await?;
    let connection = connect_database(&db).await?;
    let mut rows = connection.query(PENDING, (created_at()?,)).await?;
    let mut tasks = Vec::new();
    while let Some(row) = rows.next().await? {
        let id: String = row.get(1)?;
        tasks.push((
            row.get::<String>(0)?,
            FlowId(Uuid::parse_str(&id).map_err(|_| ProjectError::TaskDataInvalid)?),
            row.get::<String>(2)?,
            row.get::<i64>(3)?,
        ));
    }
    drop(rows);
    for (project, task, target, generation) in tasks {
        if let Err(error) = resume(services, &project, task, &target, generation).await {
            tracing::warn!(%error, "task handoff recovery deferred");
        }
    }
    Ok(())
}

async fn resume(
    services: &RoutineSourceServices,
    project: &str,
    task: FlowId,
    expected_target: &str,
    expected_generation: i64,
) -> Result<(), ProjectError> {
    let db = open_local_db(&services.config_dir).await?;
    let connection = connect_database(&db).await?;
    let id = task.to_string();
    let controller = dispatch_read_machine_status(&services.context, ReadMachineStatusInput {})
        .await
        .map_err(|error| ProjectError::HandoffMachine(Box::new(error)))?
        .status
        .transport_identity;
    let guard = HANDOFF_LOCK.lock().await;
    let Some(intent) = load_listed_intent(&connection, project, &id, expected_target, expected_generation).await?
    else {
        return Ok(());
    };
    resume_intent(
        guard,
        HandoffIo {
            flow: &BusHandoffFlow(&services.context),
            remote: services,
            connection: &connection,
        },
        project,
        task,
        &intent,
        controller,
    )
    .await
}

async fn resume_intent(
    guard: MutexGuard<'_, ()>,
    io: HandoffIo<'_>,
    project: &str,
    task: FlowId,
    intent: &Intent,
    controller: MachineIssuerId,
) -> Result<(), ProjectError> {
    let frozen = freeze(&guard, io.flow, io.connection, project, task, intent, controller).await;
    drop(guard);
    let result = match frozen {
        Ok(frozen) => send_frozen(io.connection, io.remote, project, task, &frozen).await,
        Err(error) => Err(error),
    };
    if result.is_err() && !matches!(result, Err(ProjectError::TaskActive)) {
        let retry = async {
            let attempts = intent.attempts.unsigned_abs().min(8) as u32;
            let next = created_at()?.saturating_add(30_i64.saturating_mul(1_i64 << attempts));
            io.connection
                .execute(
                    RETRY,
                    (
                        project,
                        task.to_string(),
                        intent.target.as_str(),
                        intent.generation,
                        next,
                    ),
                )
                .await?;
            Ok::<(), ProjectError>(())
        }
        .await;
        if let Err(error) = retry {
            tracing::warn!(%error, "task handoff retry scheduling failed");
        }
    }
    result
}

async fn load_listed_intent(
    connection: &turso::Connection,
    project: &str,
    id: &str,
    target: &str,
    generation: i64,
) -> Result<Option<Intent>, ProjectError> {
    match load_intent(connection, project, id).await {
        Ok(intent) if intent.target == target && intent.generation == generation => Ok(Some(intent)),
        Ok(_) => Err(ProjectError::TaskDataInvalid),
        Err(error) => {
            if is_finished(connection, project, id, target, generation).await? {
                return Ok(None);
            }
            let mut rows = connection.query(LOAD, (project, id)).await?;
            if let Some(row) = rows.next().await?
                && row.get::<Option<String>>(3)?.is_none()
            {
                return Ok(None);
            }
            Err(error)
        }
    }
}

async fn load_intent(connection: &turso::Connection, project: &str, id: &str) -> Result<Intent, ProjectError> {
    let mut rows = connection.query(LOAD, (project, id)).await?;
    let row = rows.next().await?.ok_or(ProjectError::TaskDataInvalid)?;
    let intent = Intent {
        schedule: row.get(0)?,
        trigger: Uuid::parse_str(&row.get::<String>(1)?).map_err(|_| ProjectError::TaskDataInvalid)?,
        target: row
            .get::<Option<String>>(3)?
            .ok_or(ProjectError::TaskDataInvalid)?,
        generation: row
            .get::<Option<i64>>(4)?
            .ok_or(ProjectError::TaskDataInvalid)?,
        attempts: row
            .get::<Option<i64>>(5)?
            .ok_or(ProjectError::TaskDataInvalid)?,
        payload: row.get(6)?,
        event_selector: row
            .get::<Option<String>>(8)?
            .map(|value| serde_json::from_str(&value))
            .transpose()?,
        source: row
            .get::<Option<String>>(9)?
            .map(|value| serde_json::from_str(&value))
            .transpose()?,
    };
    Ok(intent)
}

async fn load_purpose(connection: &turso::Connection, project: &str, id: &str) -> Result<Option<String>, ProjectError> {
    let mut rows = connection.query(LOAD, (project, id)).await?;
    let row = rows.next().await?.ok_or(ProjectError::TaskDataInvalid)?;
    Ok(row.get(7)?)
}

async fn freeze(
    _guard: &MutexGuard<'_, ()>,
    flow: &dyn HandoffFlow,
    connection: &turso::Connection,
    project: &str,
    task: FlowId,
    intent: &Intent,
    controller: MachineIssuerId,
) -> Result<Frozen, ProjectError> {
    let _admission = lock_routine_admission(task).await;
    let id = task.to_string();
    let target = intent
        .target
        .parse::<MachineIssuerId>()
        .map_err(|_| ProjectError::TaskDataInvalid)?;
    let triggers = flow
        .triggers(task)
        .await
        .map_err(|error| ProjectError::Flow(Box::new(error)))?;
    let mut trigger = triggers
        .into_iter()
        .find(|trigger| trigger.trigger_id == intent.trigger)
        .ok_or(ProjectError::TaskDataInvalid)?;
    if trigger.enabled {
        trigger.enabled = false;
        flow.update_trigger(trigger)
            .await
            .map_err(|error| ProjectError::Flow(Box::new(error)))?;
    }
    if intent.attempts >= 0 {
        let active = flow
            .active()
            .await
            .map_err(|error| ProjectError::Flow(Box::new(error)))?;
        if active.iter().any(|execution| execution.flow_id == task) {
            let mut trigger = flow
                .triggers(task)
                .await
                .map_err(|error| ProjectError::Flow(Box::new(error)))?
                .into_iter()
                .find(|trigger| trigger.trigger_id == intent.trigger)
                .ok_or(ProjectError::TaskDataInvalid)?;
            trigger.enabled = true;
            flow.update_trigger(trigger)
                .await
                .map_err(|error| ProjectError::Flow(Box::new(error)))?;
            connection
                .execute(
                    CANCEL,
                    (project, id.as_str(), intent.target.as_str(), intent.generation),
                )
                .await?;
            return Err(ProjectError::TaskActive);
        }
    }
    let payload = if intent.attempts >= 0 {
        let trigger = flow
            .triggers(task)
            .await
            .map_err(|error| ProjectError::Flow(Box::new(error)))?
            .into_iter()
            .find(|trigger| trigger.trigger_id == intent.trigger)
            .ok_or(ProjectError::TaskDataInvalid)?;
        let definition = flow
            .definition(task)
            .await
            .map_err(|error| ProjectError::Flow(Box::new(error)))?;
        let input = AdoptInput {
            controller,
            project_id: project.to_owned(),
            task_id: task,
            definition,
            schedule: intent.schedule.clone(),
            next_fire_at: trigger.next_fire_at,
            last_fired_at: trigger.last_fired_at,
            fence_generation: intent.generation,
            event_selector: intent.event_selector.clone(),
            source: intent.source.clone(),
        };
        let payload = serde_json::to_string(&input)?;
        if connection
            .execute(
                SENDING,
                (
                    project,
                    id.as_str(),
                    intent.target.as_str(),
                    intent.generation,
                    payload.as_str(),
                ),
            )
            .await?
            != 1
        {
            return Err(ProjectError::TaskDataInvalid);
        }
        payload
    } else {
        intent
            .payload
            .clone()
            .ok_or(ProjectError::TaskDataInvalid)?
    };
    Ok(Frozen {
        target,
        generation: intent.generation,
        payload,
    })
}

async fn is_finished(
    connection: &turso::Connection,
    project: &str,
    id: &str,
    target: &str,
    generation: i64,
) -> Result<bool, ProjectError> {
    let mut rows = connection
        .query(FINISHED, (project, id, target, generation))
        .await?;
    Ok(rows.next().await?.is_some())
}

async fn send_frozen(
    connection: &turso::Connection,
    remote: &dyn HandoffRemote,
    project: &str,
    task: FlowId,
    frozen: &Frozen,
) -> Result<(), ProjectError> {
    let id = task.to_string();
    let target = &frozen.target;
    let target_text = target.to_string();
    let input: serde_json::Value = serde_json::from_str(&frozen.payload)?;
    let reply = remote.adopt(target.clone(), input.clone()).await?;
    if let Some(source_value) = input.get("source") {
        let source: RoutineSourceSelector = serde_json::from_value(source_value.clone())?;
        let pair: RoutineSourcePair = serde_json::from_value(
            reply
                .get("prepared")
                .cloned()
                .ok_or(ProjectError::TaskDataInvalid)?,
        )
        .map_err(|_| ProjectError::TaskDataInvalid)?;
        if i64::try_from(pair.generation).ok() != Some(frozen.generation) {
            return Err(ProjectError::TaskDataInvalid);
        }
        let origin: MachineIssuerId = serde_json::from_value(
            input
                .get("controller")
                .cloned()
                .ok_or(ProjectError::TaskDataInvalid)?,
        )
        .map_err(|_| ProjectError::TaskDataInvalid)?;
        let origin = origin.to_string();
        let guard = HANDOFF_LOCK.lock().await;
        let mut rows = connection
            .query(
                PREPARED,
                turso::params![
                    project,
                    id.as_str(),
                    target_text.as_str(),
                    frozen.generation,
                    pair.revision,
                    frozen.payload.as_str(),
                    origin.as_str()
                ],
            )
            .await?;
        let Some(row) = rows.next().await? else {
            return if is_finished(connection, project, &id, &target_text, frozen.generation).await? {
                Ok(())
            } else {
                Err(ProjectError::TaskDataInvalid)
            };
        };
        let prepared_revision: i64 = row.get(0)?;
        rows.next().await?;
        drop(rows);
        if prepared_revision < pair.revision {
            // A later target revision is possible only after its prepared adoption activated.
            if connection
                .execute(FINISH, (project, id.as_str(), target_text.as_str(), frozen.generation))
                .await?
                != 1
                && !is_finished(connection, project, &id, &target_text, frozen.generation).await?
            {
                return Err(ProjectError::TaskDataInvalid);
            }
            return Ok(());
        }
        drop(guard);
        let answer = remote.cutover(task, &source, pair, target.clone()).await;
        let error = match answer {
            Ok(RoutineSourcePublication::Answered(RoutineSourceAnnounceOutcome::CutoverPending {
                new_owner,
                prepared,
            })) if &new_owner == target && prepared == pair => None,
            Ok(RoutineSourcePublication::Answered(RoutineSourceAnnounceOutcome::Refused {
                reason: RoutineSourceAnnounceRefusal::NotBound,
            })) => {
                let _guard = HANDOFF_LOCK.lock().await;
                if is_finished(connection, project, &id, &target_text, frozen.generation).await? {
                    return Ok(());
                }
                connection
                    .execute(CANCEL, (project, id.as_str(), target_text.as_str(), frozen.generation))
                    .await?;
                return Err(ProjectError::TaskDataInvalid);
            }
            Ok(_) => Some(ProjectError::TaskDataInvalid),
            Err(error) => Some(error),
        };
        if let Some(error) = error {
            return if is_finished(connection, project, &id, &target_text, frozen.generation).await? {
                Ok(())
            } else {
                Err(error)
            };
        }
    }
    let _guard = HANDOFF_LOCK.lock().await;
    if connection
        .execute(FINISH, (project, id.as_str(), target_text.as_str(), frozen.generation))
        .await?
        != 1
        && !is_finished(connection, project, &id, &target_text, frozen.generation).await?
    {
        return Err(ProjectError::TaskDataInvalid);
    }
    drop(_guard);
    if input.get("source").is_some()
        && let Err(error) = remote.adopt(target.clone(), input).await
    {
        tracing::warn!(%error, "routine source activation replay deferred");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use aves::flow::{FlowExecutionId, FlowExecutionStatus};
    use serde_json::json;
    use tempfile::TempDir;

    use super::*;
    use crate::utils::migrations::apply_all_migrations;

    fn machine(n: u8) -> MachineIssuerId {
        MachineIssuerId::from(iroh::SecretKey::from_bytes(&[n; 32]).public())
    }

    struct FakeRemote {
        flow: FlowId,
        calls: Mutex<Vec<(&'static str, serde_json::Value)>>,
        replies: Mutex<VecDeque<Result<serde_json::Value, ()>>>,
        cutover: Mutex<Option<RoutineSourcePublication>>,
        finished_db: Option<std::path::PathBuf>,
        finish_on_cutover: Option<(std::path::PathBuf, bool)>,
    }

    impl FakeRemote {
        fn new(flow: FlowId, replies: Vec<Result<serde_json::Value, ()>>) -> Self {
            Self {
                flow,
                calls: Mutex::new(Vec::new()),
                replies: Mutex::new(replies.into()),
                cutover: Mutex::new(None),
                finished_db: None,
                finish_on_cutover: None,
            }
        }

        async fn assert_unlocked(&self) {
            let guard = tokio::time::timeout(std::time::Duration::from_secs(2), HANDOFF_LOCK.lock())
                .await
                .expect("handoff lock held by remote caller");
            let admission = tokio::time::timeout(std::time::Duration::from_secs(2), lock_routine_admission(self.flow))
                .await
                .expect("admission lock held by remote caller");
            drop(admission);
            drop(guard);
        }
    }

    #[async_trait::async_trait]
    impl HandoffRemote for FakeRemote {
        async fn adopt(
            &self,
            _target: MachineIssuerId,
            payload: serde_json::Value,
        ) -> Result<serde_json::Value, ProjectError> {
            self.assert_unlocked().await;
            let second = self
                .calls
                .lock()
                .unwrap()
                .iter()
                .any(|(call, _)| *call == "cutover");
            if second && let Some(path) = &self.finished_db {
                let db = open_local_db(path).await.unwrap();
                let connection = connect_database(&db).await.unwrap();
                assert!(
                    is_finished(&connection, "p", &self.flow.to_string(), &machine(3).to_string(), 1)
                        .await
                        .unwrap()
                );
            }
            self.calls.lock().unwrap().push(("adopt", payload));
            self.replies
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(Ok(json!({})))
                .map_err(|_| ProjectError::RemoteUnavailable)
        }
        async fn cutover(
            &self,
            _routine: FlowId,
            _source: &RoutineSourceSelector,
            pair: RoutineSourcePair,
            target: MachineIssuerId,
        ) -> Result<RoutineSourcePublication, ProjectError> {
            self.assert_unlocked().await;
            self.calls.lock().unwrap().push(("cutover", json!(pair)));
            if let Some((path, fail)) = &self.finish_on_cutover {
                let db = open_local_db(path).await.unwrap();
                let connection = connect_database(&db).await.unwrap();
                assert_eq!(
                    connection
                        .execute(
                            FINISH,
                            (
                                "p",
                                self.flow.to_string(),
                                target.to_string(),
                                i64::try_from(pair.generation).unwrap()
                            )
                        )
                        .await
                        .unwrap(),
                    1
                );
                if *fail {
                    return Err(ProjectError::RemoteUnavailable);
                }
                return Ok(RoutineSourcePublication::Answered(
                    RoutineSourceAnnounceOutcome::Refused {
                        reason: super::super::routine_sources::RoutineSourceAnnounceRefusal::NotOwner,
                    },
                ));
            }
            Ok(self
                .cutover
                .lock()
                .unwrap()
                .take()
                .unwrap_or(RoutineSourcePublication::Answered(
                    RoutineSourceAnnounceOutcome::CutoverPending {
                        new_owner: target,
                        prepared: pair,
                    },
                )))
        }
    }

    async fn freeze_test(
        flow_api: &FakeFlow,
        connection: &turso::Connection,
        flow: FlowId,
        intent: &Intent,
    ) -> Result<Frozen, ProjectError> {
        let guard = HANDOFF_LOCK.lock().await;
        freeze(&guard, flow_api, connection, "p", flow, intent, machine(1)).await
    }

    async fn fixture() -> (TempDir, turso::Connection, FlowId, Intent) {
        let temp = TempDir::new().unwrap();
        apply_all_migrations(temp.path()).await.unwrap();
        let db = open_local_db(temp.path()).await.unwrap();
        let connection = connect_database(&db).await.unwrap();
        let flow = FlowId(Uuid::new_v4());
        let trigger = Uuid::new_v4();
        let target = MachineIssuerId::from(iroh::SecretKey::from_bytes(&[3; 32]).public()).to_string();
        connection
            .execute(
                "INSERT INTO projects (id, name, created_at) VALUES (?1, ?2, ?3)",
                ("p", "project", 1_i64),
            )
            .await
            .unwrap();
        connection.execute("INSERT INTO project_tasks (flow_id, project_id, name, schedule, trigger_id, owner_machine, handoff_target, handoff_generation, handoff_attempts, event_selector) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, NULL)", (flow.to_string(), "p", "task", "0 0 * * *", trigger.to_string(), machine(1).to_string(), target.as_str(), 1_i64, 0_i64)).await.unwrap();
        let intent = Intent {
            schedule: "0 0 * * *".into(),
            trigger,
            target,
            generation: 1,
            attempts: 0,
            payload: None,
            event_selector: None,
            source: None,
        };
        (temp, connection, flow, intent)
    }

    fn trigger(flow: FlowId, id: Uuid, enabled: bool) -> FlowTriggerRecord {
        FlowTriggerRecord {
            trigger_id: id,
            flow_id: flow,
            revision: 1,
            adapter_kind: "cron".into(),
            adapter_config: json!({"cron": "0 0 * * *"}),
            state: json!({}),
            enabled,
            next_fire_at: None,
            last_fired_at: None,
        }
    }

    #[derive(Debug, PartialEq)]
    enum FlowCall {
        List(FlowId),
        Update(FlowId, Uuid, bool),
        Active,
    }

    struct FakeFlow {
        trigger: Mutex<FlowTriggerRecord>,
        active: Vec<FlowExecutionSnapshot>,
        calls: Mutex<Vec<FlowCall>>,
    }

    #[async_trait::async_trait]
    impl HandoffFlow for FakeFlow {
        async fn triggers(&self, flow: FlowId) -> Result<Vec<FlowTriggerRecord>, FlowError> {
            self.calls.lock().unwrap().push(FlowCall::List(flow));
            Ok(vec![self.trigger.lock().unwrap().clone()])
        }

        async fn update_trigger(&self, trigger: FlowTriggerRecord) -> Result<(), FlowError> {
            self.calls
                .lock()
                .unwrap()
                .push(FlowCall::Update(trigger.flow_id, trigger.trigger_id, trigger.enabled));
            *self.trigger.lock().unwrap() = trigger;
            Ok(())
        }

        async fn active(&self) -> Result<Vec<FlowExecutionSnapshot>, FlowError> {
            self.calls.lock().unwrap().push(FlowCall::Active);
            Ok(self.active.clone())
        }

        async fn definition(&self, flow: FlowId) -> Result<FlowDefinition, FlowError> {
            Ok(FlowDefinition { flow_id: flow, name: "task".into(), revision: 1,
                graph: serde_json::from_value(json!({"version": 1, "root": {"type": "Leaf", "node": {
                    "node_kind": "EchoNode", "id": Uuid::from_u128(4), "label": "echo",
                    "constraints": {"runtime": {}, "capabilities": []}, "data_space": {"code_paths": [], "state_paths": []},
                    "configuration": {}, "inputs": [], "outputs": [] }}})).unwrap(),
                blackboard_defaults: json!({}), editor_metadata: json!({}), automatic_enabled: false, workspace_mappings: Vec::new() })
        }
    }

    struct FailingFlow;

    #[async_trait::async_trait]
    impl HandoffFlow for FailingFlow {
        async fn triggers(&self, _flow: FlowId) -> Result<Vec<FlowTriggerRecord>, FlowError> {
            Err(FlowError::DefinitionNotFound)
        }
        async fn update_trigger(&self, _trigger: FlowTriggerRecord) -> Result<(), FlowError> {
            Err(FlowError::DefinitionNotFound)
        }
        async fn active(&self) -> Result<Vec<FlowExecutionSnapshot>, FlowError> {
            Err(FlowError::DefinitionNotFound)
        }
        async fn definition(&self, _flow: FlowId) -> Result<FlowDefinition, FlowError> {
            Err(FlowError::DefinitionNotFound)
        }
    }

    #[tokio::test]
    async fn failed_freeze_schedules_retry_but_active_firing_does_not() {
        let (_temp, connection, flow, intent) = fixture().await;
        let remote = FakeRemote::new(flow, vec![]);
        let guard = HANDOFF_LOCK.lock().await;
        let result = resume_intent(
            guard,
            HandoffIo {
                flow: &FailingFlow,
                remote: &remote,
                connection: &connection,
            },
            "p",
            flow,
            &intent,
            machine(1),
        )
        .await;
        assert!(matches!(result, Err(ProjectError::Flow(_))));
        let mut rows = connection
            .query(LOAD, ("p", flow.to_string()))
            .await
            .unwrap();
        let row = rows.next().await.unwrap().unwrap();
        assert_eq!(row.get::<Option<i64>>(5).unwrap(), Some(1));
        assert!(row.get::<Option<String>>(3).unwrap().is_some());
        drop(rows);
        let mut rows = connection.query(PENDING, (i64::MAX,)).await.unwrap();
        assert!(rows.next().await.unwrap().is_some());
        drop(rows);
        let mut rows = connection
            .query(
                "SELECT handoff_next_at FROM project_tasks WHERE flow_id = ?1",
                (flow.to_string(),),
            )
            .await
            .unwrap();
        assert!(
            rows.next()
                .await
                .unwrap()
                .unwrap()
                .get::<Option<i64>>(0)
                .unwrap()
                .is_some()
        );
        drop(rows);

        let (_temp, connection, flow, intent) = fixture().await;
        let remote = FakeRemote::new(flow, vec![]);
        let flow_api = FakeFlow {
            trigger: Mutex::new(trigger(flow, intent.trigger, true)),
            active: vec![FlowExecutionSnapshot {
                execution_id: FlowExecutionId(Uuid::new_v4()),
                flow_id: flow,
                revision: 1,
                invocation_kind: Default::default(),
                status: FlowExecutionStatus::Active,
                started_at: serde_json::from_value(json!("2026-01-01T00:00:00Z")).unwrap(),
                completed_at: None,
                error: None,
            }],
            calls: Mutex::new(Vec::new()),
        };
        let guard = HANDOFF_LOCK.lock().await;
        let result = resume_intent(
            guard,
            HandoffIo {
                flow: &flow_api,
                remote: &remote,
                connection: &connection,
            },
            "p",
            flow,
            &intent,
            machine(1),
        )
        .await;
        assert!(matches!(result, Err(ProjectError::TaskActive)));
        let mut rows = connection
            .query(LOAD, ("p", flow.to_string()))
            .await
            .unwrap();
        let row = rows.next().await.unwrap().unwrap();
        assert_eq!(row.get::<Option<i64>>(5).unwrap(), None);
        assert!(remote.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn fresh_handoff_adopt_failure_preserves_frozen_payload_and_schedules_retry() {
        let (_temp, connection, flow, intent) = fixture().await;
        let flow_api = FakeFlow {
            trigger: Mutex::new(trigger(flow, intent.trigger, true)),
            active: vec![],
            calls: Mutex::new(vec![]),
        };
        let remote = FakeRemote::new(flow, vec![Err(())]);
        let guard = HANDOFF_LOCK.lock().await;
        let result = resume_intent(
            guard,
            HandoffIo {
                flow: &flow_api,
                remote: &remote,
                connection: &connection,
            },
            "p",
            flow,
            &intent,
            machine(1),
        )
        .await;
        assert!(matches!(result, Err(ProjectError::RemoteUnavailable)));
        let mut rows = connection
            .query(LOAD, ("p", flow.to_string()))
            .await
            .unwrap();
        let row = rows.next().await.unwrap().unwrap();
        assert_eq!(
            row.get::<Option<String>>(3).unwrap().as_deref(),
            Some(intent.target.as_str())
        );
        assert!(row.get::<Option<String>>(6).unwrap().is_some());
        drop(rows);
        let mut rows = connection
            .query(
                "SELECT handoff_next_at FROM project_tasks WHERE flow_id = ?1",
                (flow.to_string(),),
            )
            .await
            .unwrap();
        assert!(
            rows.next()
                .await
                .unwrap()
                .unwrap()
                .get::<Option<i64>>(0)
                .unwrap()
                .is_some()
        );
    }

    #[tokio::test]
    async fn finished_during_cutover_accepts_refusal_or_error() {
        for failure in [false, true] {
            let (dir, db, id, frozen, _) = source_fixture().await;
            let mut remote = FakeRemote::new(id, vec![Ok(pair_reply(1, 7))]);
            remote.finish_on_cutover = Some((dir.path().to_owned(), failure));
            send_frozen(&db, &remote, "p", id, &frozen).await.unwrap();
            assert!(
                is_finished(&db, "p", &id.to_string(), &frozen.target.to_string(), frozen.generation)
                    .await
                    .unwrap()
            );
        }
    }

    #[tokio::test]
    async fn active_firing_reenables_trigger_and_cancels_intent() {
        let (_temp, connection, flow, intent) = fixture().await;
        let trigger_id = intent.trigger;
        let flow_api = FakeFlow {
            trigger: Mutex::new(trigger(flow, trigger_id, true)),
            active: vec![FlowExecutionSnapshot {
                execution_id: FlowExecutionId(Uuid::new_v4()),
                flow_id: flow,
                revision: 1,
                invocation_kind: Default::default(),
                status: FlowExecutionStatus::Active,
                started_at: serde_json::from_value(json!("2026-01-01T00:00:00Z")).unwrap(),
                completed_at: None,
                error: None,
            }],
            calls: Mutex::new(Vec::new()),
        };
        let result = freeze_test(&flow_api, &connection, flow, &intent).await;
        assert!(matches!(result, Err(ProjectError::TaskActive)));
        assert_eq!(
            *flow_api.calls.lock().unwrap(),
            vec![
                FlowCall::List(flow),
                FlowCall::Update(flow, trigger_id, false),
                FlowCall::Active,
                FlowCall::List(flow),
                FlowCall::Update(flow, trigger_id, true),
            ]
        );
        let mut rows = connection
            .query(LOAD, ("p", flow.to_string()))
            .await
            .unwrap();
        assert!(
            rows.next()
                .await
                .unwrap()
                .unwrap()
                .get::<Option<String>>(3)
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn lost_reply_replays_identical_frozen_payload() {
        let (_temp, connection, flow, intent) = fixture().await;
        let payload = json!({"projectId":"p", "taskId":flow, "schedule":"0 0 * * *", "fenceGeneration":1, "nextFireAt":"2026-01-01T00:00:00Z", "lastFiredAt":null, "definition":{"revision":1}});
        let encoded = serde_json::to_string(&payload).unwrap();
        assert_eq!(
            connection
                .execute(
                    SENDING,
                    ("p", flow.to_string(), intent.target.as_str(), 1_i64, encoded.as_str())
                )
                .await
                .unwrap(),
            1
        );
        let intent = load_intent(&connection, "p", &flow.to_string())
            .await
            .unwrap();
        let trigger_id = intent.trigger;
        let flow_api = FakeFlow {
            trigger: Mutex::new(trigger(flow, trigger_id, false)),
            active: Vec::new(),
            calls: Mutex::new(Vec::new()),
        };
        let remote = FakeRemote::new(flow, vec![Err(()), Ok(json!({}))]);
        let frozen = freeze_test(&flow_api, &connection, flow, &intent)
            .await
            .unwrap();
        let result = send_frozen(&connection, &remote, "p", flow, &frozen).await;
        assert!(matches!(result, Err(ProjectError::RemoteUnavailable)));
        let intent = load_intent(&connection, "p", &flow.to_string())
            .await
            .unwrap();
        let frozen = freeze_test(&flow_api, &connection, flow, &intent)
            .await
            .unwrap();
        send_frozen(&connection, &remote, "p", flow, &frozen)
            .await
            .unwrap();
        assert_eq!(
            *flow_api.calls.lock().unwrap(),
            vec![FlowCall::List(flow), FlowCall::List(flow)]
        );
        assert_eq!(
            *remote.calls.lock().unwrap(),
            vec![("adopt", payload.clone()), ("adopt", payload)]
        );
        let mut rows = connection
            .query(LOAD, ("p", flow.to_string()))
            .await
            .unwrap();
        assert!(
            rows.next()
                .await
                .unwrap()
                .unwrap()
                .get::<Option<String>>(6)
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn event_routine_replays_frozen_payload() {
        let (_temp, connection, flow, intent) = fixture().await;
        let selector = json!({"domain": "Ticket", "variant": "TicketChanged"});
        connection
            .execute(
                "UPDATE project_tasks SET schedule = '', event_selector = ?1 WHERE project_id = ?2 AND flow_id = ?3",
                (selector.to_string(), "p", flow.to_string()),
            )
            .await
            .unwrap();
        let payload = json!({"projectId":"p", "taskId":flow, "schedule":"", "fenceGeneration":1, "nextFireAt":null, "lastFiredAt":null, "definition":{"revision":1}, "eventSelector":selector});
        let encoded = serde_json::to_string(&payload).unwrap();
        assert_eq!(
            connection
                .execute(
                    SENDING,
                    ("p", flow.to_string(), intent.target.as_str(), 1_i64, encoded.as_str()),
                )
                .await
                .unwrap(),
            1
        );
        let intent = load_intent(&connection, "p", &flow.to_string())
            .await
            .unwrap();
        assert_eq!(
            intent.event_selector,
            Some(BroadcastSelector {
                domain: "Ticket".into(),
                variant: "TicketChanged".into(),
            })
        );
        let mut event_trigger = trigger(flow, intent.trigger, true);
        event_trigger.adapter_kind = "yach_broadcast".into();
        let flow_api = FakeFlow {
            trigger: Mutex::new(event_trigger),
            active: Vec::new(),
            calls: Mutex::new(Vec::new()),
        };
        let remote = FakeRemote::new(flow, vec![]);
        let frozen = freeze_test(&flow_api, &connection, flow, &intent)
            .await
            .unwrap();
        send_frozen(&connection, &remote, "p", flow, &frozen)
            .await
            .unwrap();
        assert_eq!(*remote.calls.lock().unwrap(), vec![("adopt", payload)]);
        assert_eq!(
            *flow_api.calls.lock().unwrap(),
            vec![FlowCall::List(flow), FlowCall::Update(flow, intent.trigger, false)]
        );
    }

    async fn source_fixture() -> (TempDir, turso::Connection, FlowId, Frozen, RoutineSourceSelector) {
        let (dir, db, id, _) = fixture().await;
        let source = RoutineSourceSelector::Webhook {
            receiving_machine: machine(2).to_string(),
            source_id: Uuid::new_v4().to_string(),
        };
        db.execute(
            "UPDATE project_tasks SET schedule = '', source_binding = ?1, source_activation = ?2 WHERE flow_id = ?3",
            (
                source.to_config().to_string(),
                serde_json::to_string(&RoutineTaskActivationState::Active).unwrap(),
                id.to_string(),
            ),
        )
        .await
        .unwrap();
        let intent = load_intent(&db, "p", &id.to_string()).await.unwrap();
        let api = FakeFlow {
            trigger: Mutex::new(trigger(id, intent.trigger, true)),
            active: vec![],
            calls: Mutex::new(vec![]),
        };
        let frozen = freeze_test(&api, &db, id, &intent).await.unwrap();
        (dir, db, id, frozen, source)
    }

    fn pair_reply(generation: u64, revision: i64) -> serde_json::Value {
        json!({"prepared": {"generation": generation, "revision": revision}})
    }

    #[tokio::test]
    async fn freeze_waits_for_routine_admission_before_flow_calls() {
        let (_dir, db, id, intent) = fixture().await;
        let api = FakeFlow {
            trigger: Mutex::new(trigger(id, intent.trigger, true)),
            active: vec![],
            calls: Mutex::new(vec![]),
        };
        let admission = lock_routine_admission(id).await;
        let guard = HANDOFF_LOCK.lock().await;
        let mut pending = std::pin::pin!(freeze(&guard, &api, &db, "p", id, &intent, machine(1)));
        std::future::poll_fn(|cx| {
            assert!(pending.as_mut().poll(cx).is_pending());
            std::task::Poll::Ready(())
        })
        .await;
        assert!(api.calls.lock().unwrap().is_empty());
        drop(admission);
        let frozen = pending.await.unwrap();
        assert!(!api.calls.lock().unwrap().is_empty());
        let saved = load_intent(&db, "p", &id.to_string()).await.unwrap();
        assert_eq!(saved.payload.as_deref(), Some(frozen.payload.as_str()));
    }

    #[tokio::test]
    async fn prepared_replay_requires_persisted_origin_target_and_pair() {
        let (_dir, db, id, frozen, _) = source_fixture().await;
        let mut rows = db
            .query(
                PREPARED,
                turso::params![
                    "p",
                    id.to_string(),
                    frozen.target.to_string(),
                    1_i64,
                    7_i64,
                    frozen.payload.as_str(),
                    machine(1).to_string()
                ],
            )
            .await
            .unwrap();
        assert_eq!(rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(), 7);
        assert!(rows.next().await.unwrap().is_none());
        drop(rows);
        for (sql, wrong, original) in [
            (
                "UPDATE project_tasks SET owner_machine = ?1 WHERE flow_id = ?2",
                machine(4).to_string(),
                machine(1).to_string(),
            ),
            (
                "UPDATE project_tasks SET handoff_target = ?1 WHERE flow_id = ?2",
                machine(4).to_string(),
                frozen.target.to_string(),
            ),
            (
                "UPDATE project_tasks SET handoff_prepared_revision = ?1 WHERE flow_id = ?2",
                "8".to_owned(),
                "7".to_owned(),
            ),
        ] {
            db.execute(sql, (wrong, id.to_string())).await.unwrap();
            let remote = FakeRemote::new(id, vec![Ok(pair_reply(1, 7))]);
            assert!(send_frozen(&db, &remote, "p", id, &frozen).await.is_err());
            assert!(load_intent(&db, "p", &id.to_string()).await.is_ok());
            assert!(
                !is_finished(&db, "p", &id.to_string(), &frozen.target.to_string(), 1)
                    .await
                    .unwrap()
            );
            assert_eq!(
                remote
                    .calls
                    .lock()
                    .unwrap()
                    .iter()
                    .map(|(name, _)| *name)
                    .collect::<Vec<_>>(),
                ["adopt"]
            );
            db.execute(sql, (original, id.to_string())).await.unwrap();
        }
        let remote = FakeRemote::new(id, vec![Ok(pair_reply(1, 7)), Ok(json!({}))]);
        send_frozen(&db, &remote, "p", id, &frozen).await.unwrap();
        assert!(
            is_finished(&db, "p", &id.to_string(), &frozen.target.to_string(), 1)
                .await
                .unwrap()
        );
        assert_eq!(
            remote
                .calls
                .lock()
                .unwrap()
                .iter()
                .map(|(name, _)| *name)
                .collect::<Vec<_>>(),
            ["adopt", "cutover", "adopt"]
        );
    }

    #[tokio::test]
    async fn source_freeze_lost_reply_and_ordered_cutover() {
        let (dir, db, id, frozen, source) = source_fixture().await;
        let payload: serde_json::Value = serde_json::from_str(&frozen.payload).unwrap();
        assert_eq!(payload["source"], serde_json::to_value(source).unwrap());
        let mut remote = FakeRemote::new(id, vec![Err(()), Ok(pair_reply(1, 7)), Ok(json!({}))]);
        remote.finished_db = Some(dir.path().to_owned());
        assert!(send_frozen(&db, &remote, "p", id, &frozen).await.is_err());
        let intent = load_intent(&db, "p", &id.to_string()).await.unwrap();
        let api = FakeFlow {
            trigger: Mutex::new(trigger(id, intent.trigger, false)),
            active: vec![],
            calls: Mutex::new(vec![]),
        };
        let retry = freeze_test(&api, &db, id, &intent).await.unwrap();
        assert_eq!(retry.payload, frozen.payload);
        send_frozen(&db, &remote, "p", id, &retry).await.unwrap();
        let calls = remote.calls.lock().unwrap();
        assert_eq!(
            calls.iter().map(|(name, _)| *name).collect::<Vec<_>>(),
            vec!["adopt", "adopt", "cutover", "adopt"]
        );
        assert_eq!(calls[0].1, calls[1].1);
        assert_eq!(calls[1].1, calls[3].1);
    }

    #[tokio::test]
    async fn source_bad_proofs_and_cutover_failures_leave_intent() {
        for (reply, prior, refusal) in [
            (json!({}), None, 0),
            (pair_reply(2, 7), None, 0),
            (pair_reply(1, 7), Some(8_i64), 0),
            (pair_reply(1, 7), None, 1),
            (pair_reply(1, 7), None, 2),
        ] {
            let (_dir, db, id, frozen, _) = source_fixture().await;
            if let Some(revision) = prior {
                db.execute(
                    "UPDATE project_tasks SET handoff_prepared_revision = ?1 WHERE flow_id = ?2",
                    (revision, id.to_string()),
                )
                .await
                .unwrap();
            }
            let remote = FakeRemote::new(id, vec![Ok(reply)]);
            if refusal == 1 {
                *remote.cutover.lock().unwrap() = Some(RoutineSourcePublication::Answered(
                    RoutineSourceAnnounceOutcome::Refused {
                        reason: super::super::routine_sources::RoutineSourceAnnounceRefusal::NotOwner,
                    },
                ));
            } else if refusal == 2 {
                *remote.cutover.lock().unwrap() = Some(RoutineSourcePublication::Unreachable);
            }
            assert!(send_frozen(&db, &remote, "p", id, &frozen).await.is_err());
            assert!(load_intent(&db, "p", &id.to_string()).await.is_ok());
            assert!(
                !is_finished(&db, "p", &id.to_string(), &frozen.target.to_string(), 1)
                    .await
                    .unwrap()
            );
        }
    }

    #[tokio::test]
    async fn tombstoned_source_cancels_handoff_without_activating_target() {
        let (_dir, db, id, frozen, _) = source_fixture().await;
        let remote = FakeRemote::new(id, vec![Ok(pair_reply(1, 7))]);
        *remote.cutover.lock().unwrap() = Some(RoutineSourcePublication::Answered(
            RoutineSourceAnnounceOutcome::Refused {
                reason: RoutineSourceAnnounceRefusal::NotBound,
            },
        ));
        assert!(send_frozen(&db, &remote, "p", id, &frozen).await.is_err());
        let mut rows = db.query(LOAD, ("p", id.to_string())).await.unwrap();
        let row = rows.next().await.unwrap().unwrap();
        assert_eq!(row.get::<String>(2).unwrap(), machine(1).to_string());
        assert!(row.get::<Option<String>>(3).unwrap().is_none());
        drop(rows);
        assert_eq!(
            db.execute(
                BEGIN,
                ("p", id.to_string(), machine(4).to_string(), machine(1).to_string())
            )
            .await
            .unwrap(),
            1
        );
        assert_eq!(
            remote
                .calls
                .lock()
                .unwrap()
                .iter()
                .map(|(name, _)| *name)
                .collect::<Vec<_>>(),
            ["adopt", "cutover"]
        );
    }

    #[tokio::test]
    async fn advanced_prepared_revision_finishes_without_another_cutover() {
        let (_dir, db, id, frozen, _) = source_fixture().await;
        db.execute(
            "UPDATE project_tasks SET handoff_prepared_revision = ?1 WHERE flow_id = ?2",
            (7_i64, id.to_string()),
        )
        .await
        .unwrap();
        let remote = FakeRemote::new(id, vec![Ok(pair_reply(1, 8))]);
        send_frozen(&db, &remote, "p", id, &frozen).await.unwrap();
        assert!(
            is_finished(&db, "p", &id.to_string(), &frozen.target.to_string(), 1)
                .await
                .unwrap()
        );
        assert_eq!(
            remote
                .calls
                .lock()
                .unwrap()
                .iter()
                .map(|(name, _)| *name)
                .collect::<Vec<_>>(),
            ["adopt"]
        );
    }

    #[tokio::test]
    async fn replay_rejects_lower_revision_and_different_generation() {
        for reply in [pair_reply(1, 6), pair_reply(2, 8)] {
            let (_dir, db, id, frozen, _) = source_fixture().await;
            db.execute(
                "UPDATE project_tasks SET handoff_prepared_revision = ?1 WHERE flow_id = ?2",
                (7_i64, id.to_string()),
            )
            .await
            .unwrap();
            let remote = FakeRemote::new(id, vec![Ok(reply)]);
            assert!(send_frozen(&db, &remote, "p", id, &frozen).await.is_err());
            assert!(load_intent(&db, "p", &id.to_string()).await.is_ok());
            assert_eq!(remote.calls.lock().unwrap().len(), 1);
        }
    }

    #[tokio::test]
    async fn final_replay_failure_is_success() {
        let (_dir, db, id, frozen, _) = source_fixture().await;
        let remote = FakeRemote::new(id, vec![Ok(pair_reply(1, 7)), Err(())]);
        send_frozen(&db, &remote, "p", id, &frozen).await.unwrap();
        assert!(
            is_finished(&db, "p", &id.to_string(), &frozen.target.to_string(), 1)
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn finished_overlap_and_wrong_identity() {
        let (_dir, db, id, frozen, _) = source_fixture().await;
        let remote = FakeRemote::new(id, vec![Ok(pair_reply(1, 7))]);
        db.execute(FINISH, ("p", id.to_string(), frozen.target.to_string(), 1_i64))
            .await
            .unwrap();
        assert!(send_frozen(&db, &remote, "p", id, &frozen).await.is_ok());
        assert!(
            is_finished(&db, "p", &id.to_string(), &frozen.target.to_string(), 1)
                .await
                .unwrap()
        );
        assert!(
            !is_finished(&db, "p", &id.to_string(), &machine(4).to_string(), 1)
                .await
                .unwrap()
        );
        assert!(
            !is_finished(&db, "p", &id.to_string(), &frozen.target.to_string(), 2)
                .await
                .unwrap()
        );
        let mut wrong = frozen;
        wrong.target = machine(4);
        let remote = FakeRemote::new(id, vec![Ok(pair_reply(1, 7))]);
        assert!(send_frozen(&db, &remote, "p", id, &wrong).await.is_err());
        assert!(
            load_listed_intent(&db, "p", &id.to_string(), &machine(3).to_string(), 1)
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn finish_overlap_for_plain_routine_and_stale_pending_identity() {
        let (_dir, db, id, intent) = fixture().await;
        let api = FakeFlow {
            trigger: Mutex::new(trigger(id, intent.trigger, true)),
            active: vec![],
            calls: Mutex::new(vec![]),
        };
        let frozen = freeze_test(&api, &db, id, &intent).await.unwrap();
        assert!(
            load_listed_intent(&db, "p", &id.to_string(), &machine(4).to_string(), 1)
                .await
                .is_err()
        );
        assert!(
            load_listed_intent(&db, "p", &id.to_string(), &machine(3).to_string(), 2)
                .await
                .is_err()
        );
        db.execute(FINISH, ("p", id.to_string(), frozen.target.to_string(), 1_i64))
            .await
            .unwrap();
        let remote = FakeRemote::new(id, vec![]);
        send_frozen(&db, &remote, "p", id, &frozen).await.unwrap();
        let mut wrong = frozen;
        wrong.generation = 2;
        assert!(send_frozen(&db, &remote, "p", id, &wrong).await.is_err());
    }

    #[tokio::test]
    async fn waiting_source_is_refused_before_begin() {
        let (_dir, db, id, _) = fixture().await;
        let source = RoutineSourceSelector::Webhook {
            receiving_machine: machine(2).to_string(),
            source_id: Uuid::new_v4().to_string(),
        };
        db.execute("UPDATE project_tasks SET schedule = '', source_binding = ?1, source_activation = NULL, handoff_target = NULL, handoff_generation = NULL, handoff_attempts = NULL WHERE flow_id = ?2", (source.to_config().to_string(), id.to_string())).await.unwrap();
        assert!(matches!(
            require_active_source(&db, "p", &id.to_string()).await,
            Err(ProjectError::TaskSourceNotActive)
        ));
        let mut rows = db.query(LOAD, ("p", id.to_string())).await.unwrap();
        assert!(
            rows.next()
                .await
                .unwrap()
                .unwrap()
                .get::<Option<String>>(3)
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn cron_and_broadcast_freeze_without_source_or_cutover() {
        for event in [false, true] {
            let (_dir, db, id, _) = fixture().await;
            if event {
                db.execute(
                    "UPDATE project_tasks SET schedule = '', event_selector = ?1 WHERE flow_id = ?2",
                    (
                        json!({"domain":"Ticket", "variant":"TicketChanged"}).to_string(),
                        id.to_string(),
                    ),
                )
                .await
                .unwrap();
            }
            let intent = load_intent(&db, "p", &id.to_string()).await.unwrap();
            let api = FakeFlow {
                trigger: Mutex::new(trigger(id, intent.trigger, true)),
                active: vec![],
                calls: Mutex::new(vec![]),
            };
            let frozen = freeze_test(&api, &db, id, &intent).await.unwrap();
            let payload: serde_json::Value = serde_json::from_str(&frozen.payload).unwrap();
            assert!(payload.get("source").is_none());
            let remote = FakeRemote::new(id, vec![]);
            send_frozen(&db, &remote, "p", id, &frozen).await.unwrap();
            assert_eq!(remote.calls.lock().unwrap().len(), 1);
        }
    }
}
