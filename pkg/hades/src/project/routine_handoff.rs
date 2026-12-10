//! Durable source-side transfer of a project task's scheduler ownership.

use std::future::Future;
use std::path::Path;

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
use tokio::sync::Mutex;
use uuid::Uuid;

use super::delegation::client::DelegationPeer;
use super::my_day_routine::SystemTaskIdentity;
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
}

struct Intent {
    schedule: String,
    trigger: Uuid,
    target: String,
    generation: i64,
    attempts: i64,
    payload: Option<String>,
    event_selector: Option<BroadcastSelector>,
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
    config_dir: &Path,
    context: &BusRpcContext,
    peer: &DelegationPeer,
    project_id: &str,
    task_id: FlowId,
    target: MachineIssuerId,
) -> Result<(), ProjectError> {
    let _guard = HANDOFF_LOCK.lock().await;
    let controller = dispatch_read_machine_status(context, ReadMachineStatusInput {})
        .await
        .map_err(|error| ProjectError::HandoffMachine(Box::new(error)))?
        .status
        .transport_identity;
    if controller == target {
        return Err(ProjectError::TaskDataInvalid);
    }
    let db = open_local_db(config_dir).await?;
    let connection = connect_database(&db).await?;
    let task = task_id.to_string();
    let purpose = load_purpose(&connection, project_id, &task).await?;
    if purpose.as_deref() == Some(SystemTaskIdentity::MyDay.purpose()) {
        return Err(ProjectError::SystemTaskHandoffUnavailable);
    }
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
    resume(config_dir, context, peer, project_id, task_id).await
}

/// Replays each due intent independently, including an uncertain remote reply.
pub(super) async fn retry_pending(
    config_dir: &Path,
    context: &BusRpcContext,
    peer: &DelegationPeer,
) -> Result<(), ProjectError> {
    let _guard = HANDOFF_LOCK.lock().await;
    let db = open_local_db(config_dir).await?;
    let connection = connect_database(&db).await?;
    let mut rows = connection.query(PENDING, (created_at()?,)).await?;
    let mut tasks = Vec::new();
    while let Some(row) = rows.next().await? {
        let id: String = row.get(1)?;
        tasks.push((
            row.get::<String>(0)?,
            FlowId(Uuid::parse_str(&id).map_err(|_| ProjectError::TaskDataInvalid)?),
        ));
    }
    drop(rows);
    for (project, task) in tasks {
        if let Err(error) = resume(config_dir, context, peer, &project, task).await {
            tracing::warn!(%error, "task handoff recovery deferred");
        }
    }
    Ok(())
}

async fn resume(
    config: &Path,
    context: &BusRpcContext,
    peer: &DelegationPeer,
    project: &str,
    task: FlowId,
) -> Result<(), ProjectError> {
    let db = open_local_db(config).await?;
    let connection = connect_database(&db).await?;
    let id = task.to_string();
    let intent = load_intent(&connection, project, &id).await?;
    let result = transfer(
        context,
        &BusHandoffFlow(context),
        project,
        task,
        &intent,
        &connection,
        |target, input| async move {
            let _: serde_json::Value = peer
                .call(target, "adoptProjectRoutine", input)
                .await
                .map_err(|error| ProjectError::HandoffRemote(Box::new(error)))?;
            Ok(())
        },
    )
    .await;
    if result.is_err() && !matches!(result, Err(ProjectError::TaskActive)) {
        let attempts = intent.attempts.unsigned_abs().min(8) as u32;
        let next = created_at()?.saturating_add(30_i64.saturating_mul(1_i64 << attempts));
        connection
            .execute(
                RETRY,
                (project, id.as_str(), intent.target.as_str(), intent.generation, next),
            )
            .await?;
    }
    result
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
    };
    Ok(intent)
}

async fn load_purpose(connection: &turso::Connection, project: &str, id: &str) -> Result<Option<String>, ProjectError> {
    let mut rows = connection.query(LOAD, (project, id)).await?;
    let row = rows.next().await?.ok_or(ProjectError::TaskDataInvalid)?;
    Ok(row.get(7)?)
}

async fn transfer<F, Fut>(
    context: &BusRpcContext,
    flow: &dyn HandoffFlow,
    project: &str,
    task: FlowId,
    intent: &Intent,
    connection: &turso::Connection,
    send: F,
) -> Result<(), ProjectError>
where
    F: FnOnce(MachineIssuerId, serde_json::Value) -> Fut,
    Fut: Future<Output = Result<(), ProjectError>>,
{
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
    let input: serde_json::Value = if intent.attempts >= 0 {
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
        let controller = dispatch_read_machine_status(context, ReadMachineStatusInput {})
            .await
            .map_err(|_| ProjectError::RemoteUnavailable)?
            .status
            .transport_identity;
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
        serde_json::from_str(&payload)?
    } else {
        serde_json::from_str(
            intent
                .payload
                .as_deref()
                .ok_or(ProjectError::TaskDataInvalid)?,
        )?
    };
    send(target, input).await?;
    if connection
        .execute(
            FINISH,
            (project, id.as_str(), intent.target.as_str(), intent.generation),
        )
        .await?
        != 1
    {
        return Err(ProjectError::TaskDataInvalid);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use aves::flow::{FlowExecutionId, FlowExecutionStatus};
    use serde_json::json;
    use tempfile::TempDir;

    use super::*;
    use crate::utils::migrations::apply_all_migrations;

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
        connection.execute("INSERT INTO project_tasks (flow_id, project_id, name, schedule, trigger_id, owner_machine, handoff_target, handoff_generation, handoff_attempts, event_selector) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, NULL)", (flow.to_string(), "p", "task", "0 0 * * *", trigger.to_string(), "owner", target.as_str(), 1_i64, 0_i64)).await.unwrap();
        let intent = Intent {
            schedule: "0 0 * * *".into(),
            trigger,
            target,
            generation: 1,
            attempts: 0,
            payload: None,
            event_selector: None,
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

        async fn definition(&self, _flow: FlowId) -> Result<FlowDefinition, FlowError> {
            panic!("unexpected flow definition request")
        }
    }

    #[tokio::test]
    async fn active_firing_reenables_trigger_and_cancels_intent() {
        let (_temp, connection, flow, intent) = fixture().await;
        let context = BusRpcContext::unavailable();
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
        let result = transfer(&context, &flow_api, "p", flow, &intent, &connection, |_, _| async {
            panic!("active task must not be sent")
        })
        .await;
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
        let context = BusRpcContext::unavailable();
        let trigger_id = intent.trigger;
        let flow_api = FakeFlow {
            trigger: Mutex::new(trigger(flow, trigger_id, false)),
            active: Vec::new(),
            calls: Mutex::new(Vec::new()),
        };
        let sent = Arc::new(Mutex::new(Vec::new()));
        let first = sent.clone();
        let result = transfer(
            &context,
            &flow_api,
            "p",
            flow,
            &intent,
            &connection,
            move |_, input| async move {
                first.lock().unwrap().push(input);
                Err(ProjectError::RemoteUnavailable)
            },
        )
        .await;
        assert!(matches!(result, Err(ProjectError::RemoteUnavailable)));
        let intent = load_intent(&connection, "p", &flow.to_string())
            .await
            .unwrap();
        let second = sent.clone();
        transfer(
            &context,
            &flow_api,
            "p",
            flow,
            &intent,
            &connection,
            move |_, input| async move {
                second.lock().unwrap().push(input);
                Ok(())
            },
        )
        .await
        .unwrap();
        assert_eq!(
            *flow_api.calls.lock().unwrap(),
            vec![FlowCall::List(flow), FlowCall::List(flow)]
        );
        assert_eq!(*sent.lock().unwrap(), vec![payload.clone(), payload]);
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
        let sent = Arc::new(Mutex::new(None));
        let captured = sent.clone();
        transfer(
            &BusRpcContext::unavailable(),
            &flow_api,
            "p",
            flow,
            &intent,
            &connection,
            move |_, input| async move {
                *captured.lock().unwrap() = Some(input);
                Ok(())
            },
        )
        .await
        .unwrap();
        assert_eq!(*sent.lock().unwrap(), Some(payload));
        assert_eq!(
            *flow_api.calls.lock().unwrap(),
            vec![FlowCall::List(flow), FlowCall::Update(flow, intent.trigger, false)]
        );
    }
}
