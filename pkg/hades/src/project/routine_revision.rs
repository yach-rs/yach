//! Owner-local, resumable project task revision cutover.

use std::path::Path;

use aves::bus::BusRpcContext;
use aves::flow::{
    CronTriggerConfig, FlowDefinition, FlowError, FlowId, FlowTriggerRecord, GetFlowInput, ListFlowTriggersInput,
    SetEnabledInput, UpdateFlowInput, UpdateFlowTriggerInput, dispatch_get_flow, dispatch_list_flow_triggers,
    dispatch_set_enabled, dispatch_update_flow, dispatch_update_flow_trigger,
};
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use aves::utils::database::connect_database;
use serde_json::{Value, json};
use uuid::Uuid;

use super::routine_handoff::HANDOFF_LOCK;
use super::routines::ADOPT_LOCK;
use super::types::ProjectError;
use crate::utils::broadcast_catalog::is_declared_broadcast;
use crate::utils::broadcast_selector::{BroadcastSelector, ROUTINE_EVENT_ADAPTER_KIND};
use crate::utils::database::open_local_db;

const LOAD: &str = include_str!("queries/routine_revision_load.sql");
const SET_SCHEDULE: &str = include_str!("queries/routine_revision_schedule.sql");

#[async_trait::async_trait]
trait RevisionFlow: Send + Sync {
    async fn definition(&self, flow_id: FlowId) -> Result<FlowDefinition, FlowError>;
    async fn triggers(&self, flow_id: FlowId) -> Result<Vec<FlowTriggerRecord>, FlowError>;
    async fn update_trigger(&self, trigger: FlowTriggerRecord) -> Result<(), FlowError>;
    async fn update(&self, definition: FlowDefinition) -> Result<(), FlowError>;
    async fn enable(&self, flow_id: FlowId) -> Result<(), FlowError>;
}

struct BusRevisionFlow<'a>(&'a BusRpcContext);

#[async_trait::async_trait]
impl RevisionFlow for BusRevisionFlow<'_> {
    async fn definition(&self, flow_id: FlowId) -> Result<FlowDefinition, FlowError> {
        Ok(dispatch_get_flow(self.0, GetFlowInput { flow_id })
            .await?
            .flow)
    }

    async fn triggers(&self, flow_id: FlowId) -> Result<Vec<FlowTriggerRecord>, FlowError> {
        Ok(dispatch_list_flow_triggers(self.0, ListFlowTriggersInput { flow_id })
            .await?
            .triggers)
    }

    async fn update_trigger(&self, trigger: FlowTriggerRecord) -> Result<(), FlowError> {
        dispatch_update_flow_trigger(self.0, UpdateFlowTriggerInput { trigger }).await?;
        Ok(())
    }

    async fn update(&self, flow: FlowDefinition) -> Result<(), FlowError> {
        dispatch_update_flow(self.0, UpdateFlowInput { flow }).await?;
        Ok(())
    }

    async fn enable(&self, flow_id: FlowId) -> Result<(), FlowError> {
        dispatch_set_enabled(self.0, SetEnabledInput { flow_id, enabled: true }).await?;
        Ok(())
    }
}

fn flow_error(error: FlowError) -> ProjectError {
    ProjectError::Flow(Box::new(error))
}

fn cron(schedule: &str) -> Result<CronTriggerConfig, ProjectError> {
    serde_json::from_value(json!({ "cron": schedule })).map_err(ProjectError::InvalidTaskCron)
}

fn trigger_config(schedule: &str, selector: Option<&BroadcastSelector>) -> Result<(&'static str, Value), ProjectError> {
    match selector {
        Some(selector) if is_declared_broadcast(&selector.domain, &selector.variant) => {
            Ok((ROUTINE_EVENT_ADAPTER_KIND, selector.to_config()))
        }
        Some(_) => Err(ProjectError::InvalidTaskTrigger),
        None => Ok(("cron", cron(schedule)?.into())),
    }
}

async fn task_trigger(
    connection: &turso::Connection,
    project_id: &str,
    flow_id: FlowId,
    owner: &str,
) -> Result<Uuid, ProjectError> {
    let mut rows = connection
        .query(LOAD, (project_id, flow_id.to_string()))
        .await?;
    let row = rows.next().await?.ok_or(ProjectError::TaskDataInvalid)?;
    let purpose: Option<String> = row.get(4)?;
    if purpose.is_some() {
        return Err(ProjectError::TaskDataInvalid);
    }
    let handoff: Option<String> = row.get(2)?;
    let adoption: Option<String> = row.get(3)?;
    if handoff.is_some() || adoption.as_deref() == Some("adopting") {
        return Err(ProjectError::TaskHandoffInProgress);
    }
    if row.get::<Option<String>>(1)?.as_deref() != Some(owner) {
        return Err(ProjectError::TaskNotOwnerLocal);
    }
    Uuid::parse_str(&row.get::<String>(0)?).map_err(|_| ProjectError::TaskDataInvalid)
}

async fn load_trigger(
    flow: &dyn RevisionFlow,
    flow_id: FlowId,
    trigger_id: Uuid,
) -> Result<FlowTriggerRecord, ProjectError> {
    flow.triggers(flow_id)
        .await
        .map_err(flow_error)?
        .into_iter()
        .find(|trigger| trigger.trigger_id == trigger_id)
        .ok_or(ProjectError::TaskDataInvalid)
}

async fn apply(
    flow: &dyn RevisionFlow,
    flow_id: FlowId,
    trigger_id: Uuid,
    expected: i64,
    mut definition: FlowDefinition,
    config: (&str, Value),
) -> Result<i64, ProjectError> {
    let revision = expected
        .checked_add(1)
        .ok_or(ProjectError::StaleTaskRevision)?;
    if definition.flow_id != flow_id {
        return Err(ProjectError::TaskDataInvalid);
    }
    definition.revision = revision;
    definition.automatic_enabled = false;
    let mut current = flow.definition(flow_id).await.map_err(flow_error)?;
    let mut trigger = load_trigger(flow, flow_id, trigger_id).await?;
    if current.revision == expected {
        trigger.enabled = false;
        flow.update_trigger(trigger.clone())
            .await
            .map_err(flow_error)?;
        flow.update(definition).await.map_err(flow_error)?;
    } else {
        current.automatic_enabled = false;
        if current.revision != revision || current != definition {
            return Err(ProjectError::StaleTaskRevision);
        }
    }
    flow.enable(flow_id).await.map_err(flow_error)?;
    trigger.revision = revision;
    trigger.adapter_kind = config.0.into();
    trigger.adapter_config = config.1;
    if trigger.adapter_kind != "cron" {
        trigger.next_fire_at = None;
        trigger.last_fired_at = None;
    }
    trigger.enabled = true;
    flow.update_trigger(trigger).await.map_err(flow_error)?;
    Ok(revision)
}

async fn restore(
    flow: &dyn RevisionFlow,
    flow_id: FlowId,
    trigger_id: Uuid,
    revision: i64,
    config: (&str, Value),
) -> Result<(), ProjectError> {
    let definition = flow.definition(flow_id).await.map_err(flow_error)?;
    if definition.revision != revision {
        return Err(ProjectError::StaleTaskRevision);
    }
    let mut trigger = load_trigger(flow, flow_id, trigger_id).await?;
    if trigger.enabled {
        trigger.enabled = false;
        flow.update_trigger(trigger.clone())
            .await
            .map_err(flow_error)?;
    }
    flow.enable(flow_id).await.map_err(flow_error)?;
    trigger.enabled = true;
    trigger.revision = revision;
    trigger.adapter_kind = config.0.into();
    trigger.adapter_config = config.1;
    if trigger.adapter_kind != "cron" {
        trigger.next_fire_at = None;
        trigger.last_fired_at = None;
    }
    flow.update_trigger(trigger).await.map_err(flow_error)
}

/// Inputs for an owner-local revision cutover.
pub(super) struct RevisionRequest<'a> {
    pub(super) project_id: &'a str,
    pub(super) flow_id: FlowId,
    pub(super) expected: i64,
    pub(super) definition: FlowDefinition,
    pub(super) schedule: &'a str,
    pub(super) event_selector: Option<&'a BroadcastSelector>,
}

/// Applies or resumes a revision while excluding task placement changes.
pub(super) async fn apply_revision(
    config_dir: &Path,
    context: &BusRpcContext,
    revision: RevisionRequest<'_>,
) -> Result<(i64, Uuid), ProjectError> {
    let owner = dispatch_read_machine_status(context, ReadMachineStatusInput {})
        .await
        .map_err(|error| ProjectError::HandoffMachine(Box::new(error)))?
        .status
        .transport_identity
        .to_string();
    let db = open_local_db(config_dir).await?;
    let connection = connect_database(&db).await?;
    apply_owned(
        &connection,
        &BusRevisionFlow(context),
        OwnedRevision {
            owner: &owner,
            revision,
        },
    )
    .await
}

struct OwnedRevision<'a> {
    owner: &'a str,
    revision: RevisionRequest<'a>,
}

async fn apply_owned(
    connection: &turso::Connection,
    flow: &dyn RevisionFlow,
    revision: OwnedRevision<'_>,
) -> Result<(i64, Uuid), ProjectError> {
    let OwnedRevision { owner, revision } = revision;
    let RevisionRequest {
        project_id,
        flow_id,
        expected,
        definition,
        schedule,
        event_selector,
    } = revision;
    let config = trigger_config(schedule, event_selector)?;
    let stored_selector = event_selector.map(|_| config.1.to_string());
    let stored_schedule = if event_selector.is_some() { "" } else { schedule };
    let _handoff = HANDOFF_LOCK.lock().await;
    let _adopt = ADOPT_LOCK.lock().await;
    let trigger = task_trigger(connection, project_id, flow_id, owner).await?;
    let revision = apply(flow, flow_id, trigger, expected, definition, config).await?;
    connection
        .execute(
            SET_SCHEDULE,
            (project_id, flow_id.to_string(), stored_schedule, stored_selector),
        )
        .await?;
    Ok((revision, trigger))
}

/// Restores the caller's last applied schedule and revision on the owner.
pub(super) async fn restore_revision(
    config_dir: &Path,
    context: &BusRpcContext,
    project_id: &str,
    flow_id: FlowId,
    revision: i64,
    schedule: &str,
    event_selector: Option<&BroadcastSelector>,
) -> Result<(), ProjectError> {
    let config = trigger_config(schedule, event_selector)?;
    let stored_selector = event_selector.map(|_| config.1.to_string());
    let stored_schedule = if event_selector.is_some() { "" } else { schedule };
    let _handoff = HANDOFF_LOCK.lock().await;
    let _adopt = ADOPT_LOCK.lock().await;
    let owner = dispatch_read_machine_status(context, ReadMachineStatusInput {})
        .await
        .map_err(|error| ProjectError::HandoffMachine(Box::new(error)))?
        .status
        .transport_identity
        .to_string();
    let db = open_local_db(config_dir).await?;
    let connection = connect_database(&db).await?;
    let trigger = task_trigger(&connection, project_id, flow_id, &owner).await?;
    restore(&BusRevisionFlow(context), flow_id, trigger, revision, config).await?;
    connection
        .execute(
            SET_SCHEDULE,
            (project_id, flow_id.to_string(), stored_schedule, stored_selector),
        )
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::utils::migrations::apply_all_migrations;
    use tempfile::TempDir;

    fn definition(flow_id: FlowId, revision: i64) -> FlowDefinition {
        FlowDefinition {
            flow_id,
            name: "task".into(),
            revision,
            graph: serde_json::from_value(json!({"version": 1, "root": {"type": "Leaf", "node": {
                "node_kind": "EchoNode", "id": Uuid::from_u128(4), "label": "echo",
                "constraints": {"runtime": {}, "capabilities": []},
                "data_space": {"code_paths": [], "state_paths": []},
                "configuration": {}, "inputs": [], "outputs": []
            }}}))
            .unwrap(),
            blackboard_defaults: json!({}),
            editor_metadata: json!({}),
            automatic_enabled: false,
            workspace_mappings: Vec::new(),
        }
    }

    struct FakeFlow {
        definition: Mutex<FlowDefinition>,
        trigger: Mutex<FlowTriggerRecord>,
        calls: Mutex<Vec<&'static str>>,
        fail_enable: bool,
    }

    #[async_trait::async_trait]
    impl RevisionFlow for FakeFlow {
        async fn definition(&self, _: FlowId) -> Result<FlowDefinition, FlowError> {
            self.calls.lock().unwrap().push("read flow");
            Ok(self.definition.lock().unwrap().clone())
        }
        async fn triggers(&self, _: FlowId) -> Result<Vec<FlowTriggerRecord>, FlowError> {
            self.calls.lock().unwrap().push("read triggers");
            Ok(vec![self.trigger.lock().unwrap().clone()])
        }
        async fn update_trigger(&self, trigger: FlowTriggerRecord) -> Result<(), FlowError> {
            self.calls.lock().unwrap().push(if trigger.enabled {
                "enable trigger"
            } else {
                "disable trigger"
            });
            *self.trigger.lock().unwrap() = trigger;
            Ok(())
        }
        async fn update(&self, definition: FlowDefinition) -> Result<(), FlowError> {
            self.calls.lock().unwrap().push("update flow");
            *self.definition.lock().unwrap() = definition;
            Ok(())
        }
        async fn enable(&self, _: FlowId) -> Result<(), FlowError> {
            self.calls.lock().unwrap().push("enable flow");
            if self.fail_enable {
                return Err(FlowError::DefinitionNotFound);
            }
            Ok(())
        }
    }

    fn fake(revision: i64, fail_enable: bool) -> (FakeFlow, FlowId, Uuid) {
        let flow_id = FlowId(Uuid::new_v4());
        let trigger_id = Uuid::new_v4();
        let trigger = FlowTriggerRecord {
            flow_id,
            trigger_id,
            revision,
            adapter_kind: "cron".into(),
            adapter_config: json!({"cron": "0 0 * * *"}),
            state: json!({}),
            enabled: true,
            next_fire_at: None,
            last_fired_at: None,
        };
        (
            FakeFlow {
                definition: Mutex::new(definition(flow_id, revision)),
                trigger: Mutex::new(trigger),
                calls: Mutex::new(Vec::new()),
                fail_enable,
            },
            flow_id,
            trigger_id,
        )
    }

    #[tokio::test]
    async fn cutover_disables_then_updates_and_enables() {
        let (flow, id, trigger) = fake(1, false);
        assert_eq!(
            apply(
                &flow,
                id,
                trigger,
                1,
                definition(id, 1),
                trigger_config("0 0 * * *", None).unwrap()
            )
            .await
            .unwrap(),
            2
        );
        assert_eq!(
            *flow.calls.lock().unwrap(),
            [
                "read flow",
                "read triggers",
                "disable trigger",
                "update flow",
                "enable flow",
                "enable trigger"
            ]
        );
    }

    #[tokio::test]
    async fn retry_resumes_without_updating_flow() {
        let (flow, id, trigger) = fake(2, false);
        apply(
            &flow,
            id,
            trigger,
            1,
            definition(id, 1),
            trigger_config("0 0 * * *", None).unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(
            *flow.calls.lock().unwrap(),
            ["read flow", "read triggers", "enable flow", "enable trigger"]
        );
    }

    #[tokio::test]
    async fn stale_revision_is_rejected() {
        let (flow, id, trigger) = fake(3, false);
        assert!(matches!(
            apply(
                &flow,
                id,
                trigger,
                1,
                definition(id, 1),
                trigger_config("0 0 * * *", None).unwrap()
            )
            .await,
            Err(ProjectError::StaleTaskRevision)
        ));
        assert_eq!(*flow.calls.lock().unwrap(), ["read flow", "read triggers"]);
    }

    #[tokio::test]
    async fn restore_failure_is_returned() {
        let (flow, id, trigger) = fake(1, true);
        assert!(matches!(
            restore(&flow, id, trigger, 1, trigger_config("0 0 * * *", None).unwrap()).await,
            Err(ProjectError::Flow(_))
        ));
    }

    #[tokio::test]
    async fn owner_handoff_and_system_task_checks_precede_flow_calls() {
        let temp = TempDir::new().unwrap();
        apply_all_migrations(temp.path()).await.unwrap();
        let db = open_local_db(temp.path()).await.unwrap();
        let connection = connect_database(&db).await.unwrap();
        let (flow, id, trigger) = fake(1, false);
        connection
            .execute(
                "INSERT INTO projects (id, name, created_at) VALUES (?1, ?2, ?3)",
                ("p", "project", 1_i64),
            )
            .await
            .unwrap();
        connection.execute("INSERT INTO project_tasks (flow_id, project_id, name, schedule, trigger_id, owner_machine, event_selector) VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL)", (id.to_string(), "p", "task", "0 0 * * *", trigger.to_string(), "other")).await.unwrap();
        assert!(matches!(
            apply_owned(
                &connection,
                &flow,
                OwnedRevision {
                    owner: "local",
                    revision: RevisionRequest {
                        project_id: "p",
                        flow_id: id,
                        expected: 1,
                        definition: definition(id, 1),
                        schedule: "0 0 * * *",
                        event_selector: None,
                    },
                }
            )
            .await,
            Err(ProjectError::TaskNotOwnerLocal)
        ));
        assert!(flow.calls.lock().unwrap().is_empty());
        connection
            .execute(
                "UPDATE project_tasks SET owner_machine = ?1, handoff_target = ?2 WHERE flow_id = ?3",
                ("local", "remote", id.to_string()),
            )
            .await
            .unwrap();
        assert!(matches!(
            apply_owned(
                &connection,
                &flow,
                OwnedRevision {
                    owner: "local",
                    revision: RevisionRequest {
                        project_id: "p",
                        flow_id: id,
                        expected: 1,
                        definition: definition(id, 1),
                        schedule: "0 0 * * *",
                        event_selector: None,
                    },
                }
            )
            .await,
            Err(ProjectError::TaskHandoffInProgress)
        ));
        assert!(flow.calls.lock().unwrap().is_empty());
        connection
            .execute(
                "UPDATE project_tasks SET handoff_target = NULL, purpose = ?1 WHERE flow_id = ?2",
                ("system", id.to_string()),
            )
            .await
            .unwrap();
        assert!(matches!(
            apply_owned(
                &connection,
                &flow,
                OwnedRevision {
                    owner: "local",
                    revision: RevisionRequest {
                        project_id: "p",
                        flow_id: id,
                        expected: 1,
                        definition: definition(id, 1),
                        schedule: "0 0 * * *",
                        event_selector: None,
                    },
                }
            )
            .await,
            Err(ProjectError::TaskDataInvalid)
        ));
        assert!(flow.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn event_revision_validates_and_persists_selector() {
        let temp = TempDir::new().unwrap();
        apply_all_migrations(temp.path()).await.unwrap();
        let db = open_local_db(temp.path()).await.unwrap();
        let connection = connect_database(&db).await.unwrap();
        let (flow, id, trigger) = fake(1, false);
        connection
            .execute(
                "INSERT INTO projects (id, name, created_at) VALUES (?1, ?2, ?3)",
                ("p", "project", 1_i64),
            )
            .await
            .unwrap();
        connection.execute("INSERT INTO project_tasks (flow_id, project_id, name, schedule, trigger_id, owner_machine, event_selector) VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL)", (id.to_string(), "p", "task", "0 0 * * *", trigger.to_string(), "local")).await.unwrap();
        let invalid = BroadcastSelector {
            domain: "Ticket".into(),
            variant: "Unknown".into(),
        };
        assert!(matches!(
            apply_owned(
                &connection,
                &flow,
                OwnedRevision {
                    owner: "local",
                    revision: RevisionRequest {
                        project_id: "p",
                        flow_id: id,
                        expected: 1,
                        definition: definition(id, 1),
                        schedule: "ignored",
                        event_selector: Some(&invalid),
                    },
                }
            )
            .await,
            Err(ProjectError::InvalidTaskTrigger)
        ));
        assert!(flow.calls.lock().unwrap().is_empty());
        let selector = BroadcastSelector {
            domain: "Ticket".into(),
            variant: "TicketChanged".into(),
        };
        apply_owned(
            &connection,
            &flow,
            OwnedRevision {
                owner: "local",
                revision: RevisionRequest {
                    project_id: "p",
                    flow_id: id,
                    expected: 1,
                    definition: definition(id, 1),
                    schedule: "ignored",
                    event_selector: Some(&selector),
                },
            },
        )
        .await
        .unwrap();
        let updated = flow.trigger.lock().unwrap().clone();
        assert_eq!(updated.adapter_kind, ROUTINE_EVENT_ADAPTER_KIND);
        assert_eq!(
            updated.adapter_config,
            json!({"domain": "Ticket", "variant": "TicketChanged"})
        );
        assert!(updated.next_fire_at.is_none() && updated.last_fired_at.is_none());
        let mut rows = connection
            .query(
                "SELECT schedule, event_selector FROM project_tasks WHERE flow_id = ?1",
                (id.to_string(),),
            )
            .await
            .unwrap();
        let row = rows.next().await.unwrap().unwrap();
        assert_eq!(row.get::<String>(0).unwrap(), "");
        let persisted: Value = serde_json::from_str(&row.get::<String>(1).unwrap()).unwrap();
        assert_eq!(persisted, json!({"domain": "Ticket", "variant": "TicketChanged"}));
        assert!(load_trigger(&flow, id, trigger).await.is_ok());
    }
}
