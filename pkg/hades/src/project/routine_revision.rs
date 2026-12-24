//! Owner-local, resumable project task revision cutover.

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
use super::routine_source_activation::{
    RoutineSourceActivation, complete_routine_source_activation, settle_routine_source_retirements,
};
use super::routine_source_announce::RoutineSourceServices;
use super::routine_source_fire::lock_routine_admission;
use super::routine_sources::{AnnounceRoutineSourceAction, RoutineSourceSelector, RoutineTaskActivationState};
use super::routines::{ADOPT_LOCK, source_trigger};
use super::types::ProjectError;
use crate::utils::broadcast_catalog::is_declared_broadcast;
use crate::utils::broadcast_selector::{BroadcastSelector, ROUTINE_EVENT_ADAPTER_KIND};
use crate::utils::database::open_local_db;

const LOAD: &str = include_str!("queries/routine_revision_load.sql");
const SET_SCHEDULE: &str = include_str!("queries/routine_revision_schedule.sql");
const SAVE_RETIREMENT: &str = include_str!("queries/routine_source_retirement_save.sql");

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

fn trigger_config(
    schedule: &str,
    selector: Option<&BroadcastSelector>,
    source: Option<&RoutineSourceSelector>,
) -> Result<(String, Value), ProjectError> {
    if let Some(source) = source {
        if !schedule.is_empty() || selector.is_some() {
            return Err(ProjectError::InvalidTaskTrigger);
        }
        return source_trigger(source);
    }
    match selector {
        Some(selector) if is_declared_broadcast(&selector.domain, &selector.variant) => {
            Ok((ROUTINE_EVENT_ADAPTER_KIND.to_owned(), selector.to_config()))
        }
        Some(_) => Err(ProjectError::InvalidTaskTrigger),
        None => Ok(("cron".to_owned(), cron(schedule)?.into())),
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
    if handoff.is_some() || matches!(adoption.as_deref(), Some("adopting" | "prepared")) {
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
    config: (String, Value),
    source: bool,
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
        if source && trigger.enabled {
            trigger.enabled = false;
            flow.update_trigger(trigger.clone())
                .await
                .map_err(flow_error)?;
        }
    }
    if !source {
        flow.enable(flow_id).await.map_err(flow_error)?;
    }
    trigger.revision = revision;
    trigger.adapter_kind = config.0;
    trigger.adapter_config = config.1;
    if trigger.adapter_kind != "cron" {
        trigger.next_fire_at = None;
        trigger.last_fired_at = None;
    }
    trigger.enabled = !source;
    flow.update_trigger(trigger).await.map_err(flow_error)?;
    Ok(revision)
}

async fn restore(
    flow: &dyn RevisionFlow,
    flow_id: FlowId,
    trigger_id: Uuid,
    revision: i64,
    config: (String, Value),
    source: bool,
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
    if !source {
        flow.enable(flow_id).await.map_err(flow_error)?;
    }
    trigger.enabled = !source;
    trigger.revision = revision;
    trigger.adapter_kind = config.0;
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
    pub(super) source: Option<&'a RoutineSourceSelector>,
}

/// Applies or resumes a revision while excluding task placement changes.
pub(super) async fn apply_revision(
    services: &RoutineSourceServices,
    revision: RevisionRequest<'_>,
) -> Result<(i64, Uuid), ProjectError> {
    let owner = dispatch_read_machine_status(&services.context, ReadMachineStatusInput {})
        .await
        .map_err(|error| ProjectError::HandoffMachine(Box::new(error)))?
        .status
        .transport_identity
        .to_string();
    let project_id = revision.project_id;
    let flow_id = revision.flow_id;
    let has_source = revision.source.is_some();
    let db = open_local_db(&services.config_dir).await?;
    let mut connection = connect_database(&db).await?;
    let (revision, trigger, retired) = apply_owned(
        &mut connection,
        &BusRevisionFlow(&services.context),
        OwnedRevision {
            owner: &owner,
            revision,
        },
    )
    .await?;
    finish_cutover(services, project_id, flow_id, has_source, retired).await;
    Ok((revision, trigger))
}

struct OwnedRevision<'a> {
    owner: &'a str,
    revision: RevisionRequest<'a>,
}

async fn apply_owned(
    connection: &mut turso::Connection,
    flow: &dyn RevisionFlow,
    revision: OwnedRevision<'_>,
) -> Result<(i64, Uuid, bool), ProjectError> {
    let OwnedRevision { owner, revision } = revision;
    let RevisionRequest {
        project_id,
        flow_id,
        expected,
        definition,
        schedule,
        event_selector,
        source,
    } = revision;
    let config = trigger_config(schedule, event_selector, source)?;
    let _handoff = HANDOFF_LOCK.lock().await;
    let _adopt = ADOPT_LOCK.lock().await;
    let _admission = lock_routine_admission(flow_id).await;
    let trigger = task_trigger(connection, project_id, flow_id, owner).await?;
    let old = load_binding(connection, project_id, flow_id).await?;
    let revision = apply(flow, flow_id, trigger, expected, definition, config, source.is_some()).await?;
    let retired = persist_binding(
        connection,
        project_id,
        flow_id,
        NextBinding {
            schedule,
            event: event_selector,
            source,
        },
        old,
        expected,
    )
    .await?;
    Ok((revision, trigger, retired))
}

/// Restores the caller's last applied schedule and revision on the owner.
pub(super) async fn restore_revision(
    services: &RoutineSourceServices,
    project_id: &str,
    flow_id: FlowId,
    revision: i64,
    schedule: &str,
    event_selector: Option<&BroadcastSelector>,
    source: Option<&RoutineSourceSelector>,
) -> Result<(), ProjectError> {
    let owner = dispatch_read_machine_status(&services.context, ReadMachineStatusInput {})
        .await
        .map_err(|error| ProjectError::HandoffMachine(Box::new(error)))?
        .status
        .transport_identity
        .to_string();
    let db = open_local_db(&services.config_dir).await?;
    let mut connection = connect_database(&db).await?;
    let retired = restore_owned(
        &mut connection,
        &BusRevisionFlow(&services.context),
        &owner,
        project_id,
        flow_id,
        revision,
        NextBinding {
            schedule,
            event: event_selector,
            source,
        },
    )
    .await?;
    finish_cutover(services, project_id, flow_id, source.is_some(), retired).await;
    Ok(())
}

async fn finish_cutover(
    services: &RoutineSourceServices,
    project_id: &str,
    flow_id: FlowId,
    source: bool,
    retired: bool,
) {
    if source {
        if !matches!(
            complete_routine_source_activation(services, project_id, flow_id).await,
            Ok(RoutineSourceActivation::Active)
        ) {
            tracing::warn!(routine_id = %flow_id, "Routine source activation remains pending");
        }
    } else if retired && !matches!(settle_routine_source_retirements(services, flow_id).await, Ok(true)) {
        tracing::warn!(routine_id = %flow_id, "Routine source retirement remains pending");
    }
}

struct PreviousBinding {
    encoded: Option<String>,
    source: Option<RoutineSourceSelector>,
    generation: i64,
}

#[derive(Clone, Copy)]
struct NextBinding<'a> {
    schedule: &'a str,
    event: Option<&'a BroadcastSelector>,
    source: Option<&'a RoutineSourceSelector>,
}

async fn load_binding(
    connection: &turso::Connection,
    project: &str,
    id: FlowId,
) -> Result<PreviousBinding, ProjectError> {
    let mut rows = connection.query(LOAD, (project, id.to_string())).await?;
    let row = rows.next().await?.ok_or(ProjectError::TaskDataInvalid)?;
    let encoded: Option<String> = row.get(5)?;
    let source = encoded
        .as_deref()
        .map(|value| serde_json::from_str(value).map_err(|_| ProjectError::TaskDataInvalid))
        .transpose()?;
    Ok(PreviousBinding {
        encoded,
        source,
        generation: row.get(6)?,
    })
}

async fn persist_binding(
    connection: &mut turso::Connection,
    project: &str,
    id: FlowId,
    next: NextBinding<'_>,
    old: PreviousBinding,
    previous_revision: i64,
) -> Result<bool, ProjectError> {
    let NextBinding {
        schedule,
        event,
        source,
    } = next;
    let same = old
        .source
        .as_ref()
        .zip(source)
        .is_some_and(|(a, b)| a.identity().is_some() && a.identity() == b.identity());
    let retired = old.source.is_some() && !same;
    let binding = source.map(|value| value.to_config().to_string());
    let state = source
        .map(|_| {
            serde_json::to_string(&RoutineTaskActivationState::AwaitingAcknowledgement {
                action: if same {
                    AnnounceRoutineSourceAction::Change
                } else {
                    AnnounceRoutineSourceAction::Create
                },
                refusal: None,
            })
            .map_err(|_| ProjectError::TaskDataInvalid)
        })
        .transpose()?;
    let selector = event.map(|value| value.to_config().to_string());
    let schedule = if source.is_some() || event.is_some() {
        ""
    } else {
        schedule
    };
    let tx = connection.transaction().await?;
    if let Some(previous) = old.source.as_ref().filter(|_| retired) {
        let (_, kind, receiver, source_id) = previous.identity().ok_or(ProjectError::TaskDataInvalid)?;
        tx.execute(
            SAVE_RETIREMENT,
            turso::params![
                project,
                id.to_string(),
                kind,
                receiver,
                source_id,
                old.encoded.as_deref(),
                old.generation,
                previous_revision
            ],
        )
        .await?;
    }
    if tx
        .execute(
            SET_SCHEDULE,
            turso::params![project, id.to_string(), schedule, selector, binding, state],
        )
        .await?
        != 1
    {
        return Err(ProjectError::TaskDataInvalid);
    }
    tx.commit().await?;
    Ok(retired)
}

async fn restore_owned(
    connection: &mut turso::Connection,
    flow: &dyn RevisionFlow,
    owner: &str,
    project: &str,
    id: FlowId,
    revision: i64,
    next: NextBinding<'_>,
) -> Result<bool, ProjectError> {
    let NextBinding {
        schedule,
        event,
        source,
    } = next;
    let config = trigger_config(schedule, event, source)?;
    let _handoff = HANDOFF_LOCK.lock().await;
    let _adopt = ADOPT_LOCK.lock().await;
    let _admission = lock_routine_admission(id).await;
    let trigger = task_trigger(connection, project, id, owner).await?;
    let old = load_binding(connection, project, id).await?;
    if let (Some(previous), Some(next)) = (&old.source, source)
        && previous.identity().is_some()
        && previous.identity() == next.identity()
        && previous != next
    {
        return Err(ProjectError::StaleTaskRevision);
    }
    restore(flow, id, trigger, revision, config, source.is_some()).await?;
    persist_binding(connection, project, id, next, old, revision).await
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
                trigger_config("0 0 * * *", None, None).unwrap(),
                false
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
            trigger_config("0 0 * * *", None, None).unwrap(),
            false,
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
                trigger_config("0 0 * * *", None, None).unwrap(),
                false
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
            restore(
                &flow,
                id,
                trigger,
                1,
                trigger_config("0 0 * * *", None, None).unwrap(),
                false
            )
            .await,
            Err(ProjectError::Flow(_))
        ));
    }

    #[tokio::test]
    async fn owner_handoff_and_system_task_checks_precede_flow_calls() {
        let temp = TempDir::new().unwrap();
        apply_all_migrations(temp.path()).await.unwrap();
        let db = open_local_db(temp.path()).await.unwrap();
        let mut connection = connect_database(&db).await.unwrap();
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
                &mut connection,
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
                        source: None,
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
                &mut connection,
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
                        source: None,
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
                &mut connection,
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
                        source: None,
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
        let mut connection = connect_database(&db).await.unwrap();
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
                &mut connection,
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
                        source: None,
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
            &mut connection,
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
                    source: None,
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

    fn message_source(channel: &str) -> RoutineSourceSelector {
        RoutineSourceSelector::TytoMessage {
            receiving_machine: aves::auth::MachineIssuerId::from(iroh::SecretKey::from_bytes(&[7; 32]).public())
                .to_string(),
            connection_id: Uuid::from_u128(17).to_string(),
            allowed_senders: vec!["sender".into()],
            channels: Some(vec![channel.into()]),
        }
    }

    #[test]
    fn source_trigger_validates_exclusive_input_and_filters() {
        let mut source = message_source("channel");
        assert!(trigger_config("", None, Some(&source)).is_ok());
        assert!(matches!(
            trigger_config("0 0 * * *", None, Some(&source)),
            Err(ProjectError::InvalidTaskTrigger)
        ));
        let event = BroadcastSelector {
            domain: "Ticket".into(),
            variant: "TicketChanged".into(),
        };
        assert!(matches!(
            trigger_config("", Some(&event), Some(&source)),
            Err(ProjectError::InvalidTaskTrigger)
        ));
        if let RoutineSourceSelector::TytoMessage { channels, .. } = &mut source {
            *channels = None;
        }
        assert!(trigger_config("", None, Some(&source)).is_ok());
        if let RoutineSourceSelector::TytoMessage { channels, .. } = &mut source {
            *channels = Some(vec![]);
        }
        assert!(matches!(
            trigger_config("", None, Some(&source)),
            Err(ProjectError::InvalidTaskTrigger)
        ));
    }

    async fn source_fixture(
        source: Option<&RoutineSourceSelector>,
        revision: i64,
    ) -> (TempDir, turso::Connection, FakeFlow, FlowId) {
        let temp = TempDir::new().unwrap();
        apply_all_migrations(temp.path()).await.unwrap();
        let db = open_local_db(temp.path()).await.unwrap();
        let connection = connect_database(&db).await.unwrap();
        let (flow, id, trigger) = fake(revision, false);
        connection
            .execute(
                "INSERT INTO projects (id, name, created_at) VALUES ('p', 'project', 1)",
                (),
            )
            .await
            .unwrap();
        connection.execute("INSERT INTO project_tasks (flow_id, project_id, name, schedule, trigger_id, owner_machine, source_binding, source_activation) VALUES (?1, 'p', 'task', ?2, ?3, 'local', ?4, NULL)", turso::params![id.to_string(), if source.is_some() { "" } else { "0 0 * * *" }, trigger.to_string(), source.map(|s| s.to_config().to_string())]).await.unwrap();
        (temp, connection, flow, id)
    }

    async fn revise_source(
        connection: &mut turso::Connection,
        flow: &FakeFlow,
        id: FlowId,
        source: Option<&RoutineSourceSelector>,
    ) -> Result<(i64, Uuid, bool), ProjectError> {
        apply_owned(
            connection,
            flow,
            OwnedRevision {
                owner: "local",
                revision: RevisionRequest {
                    project_id: "p",
                    flow_id: id,
                    expected: 1,
                    definition: definition(id, 1),
                    schedule: if source.is_some() { "" } else { "0 0 * * *" },
                    event_selector: None,
                    source,
                },
            },
        )
        .await
    }

    type StoredBinding = (
        String,
        Option<RoutineSourceSelector>,
        Option<RoutineTaskActivationState>,
    );

    async fn stored(connection: &turso::Connection, id: FlowId) -> StoredBinding {
        let mut rows = connection
            .query(
                "SELECT schedule, source_binding, source_activation FROM project_tasks WHERE flow_id = ?1",
                (id.to_string(),),
            )
            .await
            .unwrap();
        let row = rows.next().await.unwrap().unwrap();
        (
            row.get(0).unwrap(),
            row.get::<Option<String>>(1)
                .unwrap()
                .map(|v| serde_json::from_str(&v).unwrap()),
            row.get::<Option<String>>(2)
                .unwrap()
                .map(|v| serde_json::from_str(&v).unwrap()),
        )
    }

    async fn retirement_count(connection: &turso::Connection, id: FlowId) -> i64 {
        let mut rows = connection
            .query(
                "SELECT count(*) FROM routine_source_retirements WHERE routine_id = ?1",
                (id.to_string(),),
            )
            .await
            .unwrap();
        rows.next().await.unwrap().unwrap().get(0).unwrap()
    }

    #[tokio::test]
    async fn source_revision_waits_for_routine_admission() {
        let old = message_source("old");
        let next = message_source("new");
        let (temp, mut connection, flow, id) = source_fixture(Some(&old), 1).await;
        let db = open_local_db(temp.path()).await.unwrap();
        let observer = connect_database(&db).await.unwrap();
        let before = stored(&observer, id).await;
        let admission = lock_routine_admission(id).await;
        let mut pending = std::pin::pin!(revise_source(&mut connection, &flow, id, Some(&next)));
        std::future::poll_fn(|cx| {
            assert!(pending.as_mut().poll(cx).is_pending());
            std::task::Poll::Ready(())
        })
        .await;
        assert!(flow.calls.lock().unwrap().is_empty());
        assert_eq!(stored(&observer, id).await, before);
        assert_eq!(retirement_count(&observer, id).await, 0);
        drop(admission);
        assert_eq!(pending.await.unwrap().0, 2);
        assert!(!flow.calls.lock().unwrap().is_empty());
        assert_eq!(stored(&observer, id).await.1, Some(next.clone()));
    }

    #[tokio::test]
    async fn source_cutovers_persist_and_retire_by_identity() {
        let old = message_source("old");
        let same = message_source("new");
        let mut changed = same.clone();
        if let RoutineSourceSelector::TytoMessage { connection_id, .. } = &mut changed {
            *connection_id = Uuid::new_v4().to_string();
        }
        for (previous, next, action, retired) in [
            (
                Some(&old),
                Some(&same),
                Some(AnnounceRoutineSourceAction::Change),
                false,
            ),
            (
                Some(&old),
                Some(&changed),
                Some(AnnounceRoutineSourceAction::Create),
                true,
            ),
            (Some(&old), None, None, true),
            (None, Some(&same), Some(AnnounceRoutineSourceAction::Create), false),
        ] {
            let (_temp, mut connection, flow, id) = source_fixture(previous, 1).await;
            assert_eq!(
                revise_source(&mut connection, &flow, id, next)
                    .await
                    .unwrap()
                    .2,
                retired
            );
            let (schedule, binding, state) = stored(&connection, id).await;
            assert_eq!(binding.as_ref(), next);
            assert_eq!(
                state,
                action.map(|action| RoutineTaskActivationState::AwaitingAcknowledgement { action, refusal: None })
            );
            assert_eq!(schedule, if next.is_some() { "" } else { "0 0 * * *" });
            assert_eq!(retirement_count(&connection, id).await, i64::from(retired));
            assert_eq!(flow.trigger.lock().unwrap().enabled, next.is_none());
            let calls = flow.calls.lock().unwrap();
            if next.is_some() {
                assert_eq!(
                    *calls,
                    [
                        "read flow",
                        "read triggers",
                        "disable trigger",
                        "update flow",
                        "disable trigger"
                    ]
                );
            } else {
                assert_eq!(
                    *calls,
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
        }
    }

    #[tokio::test]
    async fn resumed_cutover_records_old_binding() {
        let old = message_source("old");
        let mut next = old.clone();
        if let RoutineSourceSelector::TytoMessage { connection_id, .. } = &mut next {
            *connection_id = Uuid::new_v4().to_string();
        }
        let (_temp, mut connection, flow, id) = source_fixture(Some(&old), 2).await;
        assert!(
            revise_source(&mut connection, &flow, id, Some(&next))
                .await
                .unwrap()
                .2
        );
        assert_eq!(retirement_count(&connection, id).await, 1);
        assert!(!flow.trigger.lock().unwrap().enabled);
    }

    #[tokio::test]
    async fn retirement_conflict_keeps_the_higher_pair_and_binding() {
        let old = message_source("old");
        let newer = message_source("newer");
        let (_temp, mut connection, _flow, id) = source_fixture(Some(&old), 1).await;
        let high = PreviousBinding {
            encoded: Some(newer.to_config().to_string()),
            source: Some(newer.clone()),
            generation: 3,
        };
        let next = NextBinding {
            schedule: "0 0 * * *",
            event: None,
            source: None,
        };
        persist_binding(&mut connection, "p", id, next, high, 8)
            .await
            .unwrap();
        let low = PreviousBinding {
            encoded: Some(old.to_config().to_string()),
            source: Some(old),
            generation: 2,
        };
        persist_binding(&mut connection, "p", id, next, low, 20)
            .await
            .unwrap();
        let mut rows = connection
            .query(
                "SELECT source_binding, generation, revision FROM routine_source_retirements WHERE routine_id = ?1",
                (id.to_string(),),
            )
            .await
            .unwrap();
        let row = rows.next().await.unwrap().unwrap();
        assert_eq!(row.get::<String>(0).unwrap(), newer.to_config().to_string());
        assert_eq!((row.get::<i64>(1).unwrap(), row.get::<i64>(2).unwrap()), (3, 8));
    }

    #[tokio::test]
    async fn restore_replays_same_filter_and_rejects_changed_filter() {
        let source = message_source("old");
        let (_temp, mut connection, flow, id) = source_fixture(Some(&source), 1).await;
        assert!(matches!(
            restore_owned(
                &mut connection,
                &flow,
                "local",
                "p",
                id,
                1,
                NextBinding {
                    schedule: "",
                    event: None,
                    source: Some(&message_source("new"))
                }
            )
            .await,
            Err(ProjectError::StaleTaskRevision)
        ));
        restore_owned(
            &mut connection,
            &flow,
            "local",
            "p",
            id,
            1,
            NextBinding {
                schedule: "",
                event: None,
                source: Some(&source),
            },
        )
        .await
        .unwrap();
        assert_eq!(
            stored(&connection, id).await.2,
            Some(RoutineTaskActivationState::AwaitingAcknowledgement {
                action: AnnounceRoutineSourceAction::Change,
                refusal: None,
            })
        );
        assert!(!flow.trigger.lock().unwrap().enabled);
    }

    #[tokio::test]
    async fn prepared_adoption_refuses_revision() {
        let (_temp, mut connection, flow, id) = source_fixture(None, 1).await;
        connection
            .execute(
                "UPDATE project_tasks SET adopt_state = 'prepared' WHERE flow_id = ?1",
                (id.to_string(),),
            )
            .await
            .unwrap();
        assert!(matches!(
            revise_source(&mut connection, &flow, id, None).await,
            Err(ProjectError::TaskHandoffInProgress)
        ));
        assert!(flow.calls.lock().unwrap().is_empty());
    }
}
