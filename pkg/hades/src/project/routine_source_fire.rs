//! Owner-side routine source admission.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use aves::auth::MachineIssuerId;
use aves::bus::BusRpcContext;
use aves::flow::{
    FireSourceTriggerInput, FlowDefinition, FlowError, FlowExecutionId, FlowId, FlowTriggerRecord,
    FlowTriggerSourceService, GetFlowInput, ListFlowTriggersInput, dispatch_get_flow, dispatch_list_flow_triggers,
};
use aves::machine::messages::{ReadMachineStatusInput, dispatch_read_machine_status};
use aves::runtime::ServiceReader;
use aves::utils::database::connect_database;
use serde_json::Value;
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};
use turso::Connection;
use uuid::Uuid;

use super::messages::{FireProjectRoutineSourceInput, RoutineSourceFiredOutput};
use super::remote_build::authorized_machines;
use super::routine_source_announce::RoutineSourceServices;
use super::routine_sources::{
    ROUTINE_SOURCE_IDENTITY_MAX_CHARS, ROUTINE_SOURCE_MESSAGE_BODY_MAX_BYTES, ROUTINE_SOURCE_PULSE_MAX_BYTES,
    ROUTINE_SOURCE_TITLE_MAX_CHARS, ROUTINE_SOURCE_URL_MAX_CHARS, RoutineSourceAdmissionReason as Reason,
    RoutineSourceFireOutcome as Outcome, RoutineSourceKind, RoutineSourcePair, RoutineSourcePulse,
    RoutineSourceSelector,
};
use super::types::ProjectError;
use crate::utils::database::open_local_db;

const LOAD: &str = include_str!("queries/routine_source_fire_load.sql");

static ADMISSION_LOCKS: OnceLock<Mutex<HashMap<FlowId, Weak<AsyncMutex<()>>>>> = OnceLock::new();

fn admission_mutex(routine_id: FlowId) -> Arc<AsyncMutex<()>> {
    let mut locks = ADMISSION_LOCKS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .expect("admission lock map poisoned");
    locks.retain(|_, lock| lock.strong_count() != 0);
    if let Some(lock) = locks.get(&routine_id).and_then(Weak::upgrade) {
        return lock;
    }
    let lock = Arc::new(AsyncMutex::new(()));
    locks.insert(routine_id, Arc::downgrade(&lock));
    lock
}

/// Wait for the routine admission fence. Lock order: HANDOFF_LOCK, ADOPT_LOCK, then this fence.
pub(super) async fn lock_routine_admission(routine_id: FlowId) -> OwnedMutexGuard<()> {
    admission_mutex(routine_id).lock_owned().await
}

#[async_trait::async_trait]
trait AdmissionFlow: Send + Sync {
    async fn definition(&self, id: FlowId) -> Result<FlowDefinition, FlowError>;
    async fn triggers(&self, id: FlowId) -> Result<Vec<FlowTriggerRecord>, FlowError>;
    async fn fire(&self, id: Uuid, pulse: Value) -> Result<FlowExecutionId, ProjectError>;
}

struct BusFlow<'a> {
    context: &'a BusRpcContext,
    source: &'a ServiceReader<dyn FlowTriggerSourceService>,
}

#[async_trait::async_trait]
impl AdmissionFlow for BusFlow<'_> {
    async fn definition(&self, id: FlowId) -> Result<FlowDefinition, FlowError> {
        Ok(dispatch_get_flow(self.context, GetFlowInput { flow_id: id })
            .await?
            .flow)
    }
    async fn triggers(&self, id: FlowId) -> Result<Vec<FlowTriggerRecord>, FlowError> {
        Ok(
            dispatch_list_flow_triggers(self.context, ListFlowTriggersInput { flow_id: id })
                .await?
                .triggers,
        )
    }
    async fn fire(&self, id: Uuid, pulse: Value) -> Result<FlowExecutionId, ProjectError> {
        let service = self.source.get().ok_or(ProjectError::RemoteUnavailable)?;
        Ok(service
            .fire_source_trigger(FireSourceTriggerInput { trigger_id: id, pulse })
            .await
            .map_err(|error| ProjectError::Flow(Box::new(error)))?
            .execution_id)
    }
}

fn answer(outcome: Outcome) -> RoutineSourceFiredOutput {
    RoutineSourceFiredOutput { outcome }
}
fn refused(reason: Reason) -> RoutineSourceFiredOutput {
    answer(Outcome::NotAdmitted { reason })
}

async fn requester_authorized<F, Fut>(
    local: &MachineIssuerId,
    requester: &MachineIssuerId,
    lookup: F,
) -> Result<bool, ProjectError>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<bool, ProjectError>>,
{
    if local == requester { Ok(true) } else { lookup().await }
}

/// Admit a source receipt on the owner without blocking the Project actor.
pub(super) async fn fire_routine_source(
    services: &RoutineSourceServices,
    input: FireProjectRoutineSourceInput,
) -> Result<RoutineSourceFiredOutput, ProjectError> {
    let local = dispatch_read_machine_status(&services.context, ReadMachineStatusInput {})
        .await
        .map_err(|_| ProjectError::RemoteUnavailable)?
        .status
        .transport_identity;
    let authorized = requester_authorized(&local, &input.requester, || async {
        Ok(authorized_machines(&services.context, &services.config_dir)
            .await?
            .iter()
            .any(|peer| peer.machine_id.parse::<MachineIssuerId>().ok().as_ref() == Some(&input.requester)))
    })
    .await?;
    let db = open_local_db(&services.config_dir).await?;
    let connection = connect_database(&db).await?;
    admit(
        &connection,
        &BusFlow {
            context: &services.context,
            source: &services.flow_triggers,
        },
        &local,
        authorized,
        input,
        Duration::from_secs(2),
    )
    .await
}

async fn admit(
    connection: &Connection,
    flow: &dyn AdmissionFlow,
    local: &MachineIssuerId,
    authorized: bool,
    input: FireProjectRoutineSourceInput,
    wait: Duration,
) -> Result<RoutineSourceFiredOutput, ProjectError> {
    let mutex = admission_mutex(input.routine_id);
    let _guard = match mutex.clone().try_lock_owned() {
        Ok(guard) => guard,
        Err(_) => match tokio::time::timeout(wait, mutex.lock_owned()).await {
            Ok(guard) => guard,
            Err(_) => return Ok(answer(Outcome::Busy)),
        },
    };
    let mut rows = connection
        .query(LOAD, (input.routine_id.to_string(),))
        .await?;
    let Some(row) = rows.next().await? else {
        return Ok(answer(Outcome::NotBound));
    };
    let Some(binding) = row.get::<Option<String>>(0)? else {
        return Ok(answer(Outcome::NotBound));
    };
    let binding: RoutineSourceSelector = serde_json::from_str(&binding).map_err(|_| ProjectError::TaskDataInvalid)?;
    let (kind, _, _, source) = binding.identity().ok_or(ProjectError::TaskDataInvalid)?;
    if source != input.source_id {
        return Ok(answer(Outcome::NotBound));
    }
    let owner: Option<String> = row.get(1)?;
    let handoff: Option<String> = row.get(3)?;
    if owner
        .as_deref()
        .and_then(|s| s.parse::<MachineIssuerId>().ok())
        .as_ref()
        != Some(local)
        || handoff.is_some()
    {
        return Ok(answer(Outcome::NotOwner));
    }
    if !authorized
        || binding
            .receiving_machine()
            .parse::<MachineIssuerId>()
            .ok()
            .as_ref()
            != Some(&input.requester)
    {
        return Ok(refused(Reason::Unauthorized));
    }
    let generation = u64::try_from(row.get::<i64>(2)?).map_err(|_| ProjectError::TaskDataInvalid)?;
    let trigger_id = Uuid::parse_str(&row.get::<String>(4)?).map_err(|_| ProjectError::TaskDataInvalid)?;
    drop(rows);
    let definition = flow
        .definition(input.routine_id)
        .await
        .map_err(|error| ProjectError::Flow(Box::new(error)))?;
    if input.pair
        != (RoutineSourcePair {
            generation,
            revision: definition.revision,
        })
    {
        return Ok(answer(Outcome::StalePair));
    }
    let triggers = flow
        .triggers(input.routine_id)
        .await
        .map_err(|error| ProjectError::Flow(Box::new(error)))?;
    let Some(trigger) = triggers
        .into_iter()
        .find(|trigger| trigger.trigger_id == trigger_id)
    else {
        return Ok(refused(Reason::TriggerMissing));
    };
    if trigger.revision != definition.revision {
        return Ok(answer(Outcome::StalePair));
    }
    if !trigger.enabled {
        return Ok(refused(Reason::TriggerDisabled));
    }
    if !definition.automatic_enabled {
        return Ok(refused(Reason::FlowInactive));
    }
    if !valid_pulse(&input.pulse, kind, &input.source_id, &input.event_id) {
        return Ok(answer(Outcome::Invalid));
    }
    let pulse = serde_json::to_value(&input.pulse).map_err(|_| ProjectError::TaskDataInvalid)?;
    let execution_id = flow.fire(trigger_id, pulse).await?;
    Ok(answer(Outcome::Started { execution_id }))
}

fn bounded(value: &str, limit: usize) -> bool {
    !value.is_empty() && value.chars().count() <= limit
}
fn optional_identity(value: &Option<String>) -> bool {
    value
        .as_ref()
        .is_none_or(|s| bounded(s, ROUTINE_SOURCE_IDENTITY_MAX_CHARS))
}
fn valid_pulse(pulse: &RoutineSourcePulse, kind: RoutineSourceKind, source: &str, event: &str) -> bool {
    if pulse.kind != kind
        || pulse.source_id != source
        || pulse.event_id != event
        || !bounded(source, ROUTINE_SOURCE_IDENTITY_MAX_CHARS)
        || !bounded(event, ROUTINE_SOURCE_IDENTITY_MAX_CHARS)
        || !optional_identity(&pulse.repository_identity)
        || serde_json::to_vec(pulse).map_or(true, |v| v.len() > ROUTINE_SOURCE_PULSE_MAX_BYTES)
    {
        return false;
    }
    match kind {
        RoutineSourceKind::Webhook => {
            pulse.message.is_none()
                && pulse.repository_identity.is_some()
                && pulse.pull_request.as_ref().is_some_and(|pr| {
                    bounded(&pr.title, ROUTINE_SOURCE_TITLE_MAX_CHARS) && bounded(&pr.url, ROUTINE_SOURCE_URL_MAX_CHARS)
                })
        }
        RoutineSourceKind::TytoMessage => {
            pulse.repository_identity.is_none()
                && pulse.pull_request.is_none()
                && pulse.message.as_ref().is_some_and(|message| {
                    optional_identity(&message.channel)
                        && optional_identity(&message.message_id)
                        && bounded(&message.sender, ROUTINE_SOURCE_IDENTITY_MAX_CHARS)
                        && message.body.len() <= ROUTINE_SOURCE_MESSAGE_BODY_MAX_BYTES
                })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::routine_sources::RoutinePullRequestSummary;
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    struct FakeFlow {
        definition: FlowDefinition,
        triggers: Mutex<Vec<FlowTriggerRecord>>,
        starts: AtomicUsize,
        active: Mutex<Vec<FlowExecutionId>>,
        active_at_start: Mutex<Vec<Vec<FlowExecutionId>>>,
        fail: AtomicBool,
    }

    #[async_trait::async_trait]
    impl AdmissionFlow for FakeFlow {
        async fn definition(&self, _: FlowId) -> Result<FlowDefinition, FlowError> {
            Ok(self.definition.clone())
        }
        async fn triggers(&self, _: FlowId) -> Result<Vec<FlowTriggerRecord>, FlowError> {
            Ok(self.triggers.lock().unwrap().clone())
        }
        async fn fire(&self, _: Uuid, _: Value) -> Result<FlowExecutionId, ProjectError> {
            self.starts.fetch_add(1, Ordering::SeqCst);
            if self.fail.load(Ordering::SeqCst) {
                return Err(ProjectError::Flow(Box::new(FlowError::NodeCancellationTimedOut)));
            }
            let id = FlowExecutionId(Uuid::new_v4());
            let mut active = self.active.lock().unwrap();
            self.active_at_start.lock().unwrap().push(active.clone());
            active.push(id.clone());
            Ok(id)
        }
    }

    fn machine(byte: u8) -> MachineIssuerId {
        MachineIssuerId::from(iroh::SecretKey::from_bytes(&[byte; 32]).public())
    }

    async fn setup() -> (
        tempfile::TempDir,
        Connection,
        MachineIssuerId,
        FireProjectRoutineSourceInput,
        FakeFlow,
    ) {
        let dir = tempfile::tempdir().unwrap();
        crate::utils::migrations::apply_all_migrations(dir.path())
            .await
            .unwrap();
        let db = open_local_db(dir.path()).await.unwrap();
        let connection = connect_database(&db).await.unwrap();
        connection
            .execute(
                "INSERT INTO projects (id, name, created_at) VALUES ('p', 'project', 0)",
                (),
            )
            .await
            .unwrap();
        let id = FlowId(Uuid::new_v4());
        let trigger_id = Uuid::new_v4();
        let owner = machine(1);
        let receiver = machine(2);
        let selector = RoutineSourceSelector::Webhook {
            receiving_machine: receiver.to_string(),
            source_id: Uuid::from_u128(17).to_string(),
        };
        connection
            .execute(
                "INSERT INTO project_tasks (flow_id, source_binding, owner_machine, fence_generation, handoff_target, trigger_id, project_id, name, schedule) VALUES (?1, ?2, ?3, 1, NULL, ?4, 'p', 'routine', '')",
                (
                    id.to_string(),
                    serde_json::to_string(&selector).unwrap(),
                    owner.to_string(),
                    trigger_id.to_string(),
                ),
            )
            .await
            .unwrap();
        let definition = FlowDefinition {
            flow_id: id,
            name: "routine".into(),
            revision: 3,
            graph: serde_json::from_value(json!({"version":1,"root":{"type":"Leaf","node":{
                "node_kind":"EchoNode","id":Uuid::from_u128(4),"label":"echo",
                "constraints":{"runtime":{},"capabilities":[]},"data_space":{"code_paths":[],"state_paths":[]},
                "configuration":{},"inputs":[],"outputs":[]}}}))
            .unwrap(),
            blackboard_defaults: json!({}),
            editor_metadata: json!({}),
            automatic_enabled: true,
            workspace_mappings: vec![],
        };
        let trigger = FlowTriggerRecord {
            trigger_id,
            flow_id: id,
            revision: 3,
            adapter_kind: "source".into(),
            adapter_config: json!({}),
            state: json!({}),
            enabled: true,
            next_fire_at: None,
            last_fired_at: None,
        };
        let input = FireProjectRoutineSourceInput {
            requester: receiver,
            routine_id: id,
            source_id: Uuid::from_u128(17).to_string(),
            event_id: "event".into(),
            pair: RoutineSourcePair {
                generation: 1,
                revision: 3,
            },
            pulse: RoutineSourcePulse {
                kind: RoutineSourceKind::Webhook,
                source_id: Uuid::from_u128(17).to_string(),
                event_id: "event".into(),
                repository_identity: Some("repository".into()),
                pull_request: Some(RoutinePullRequestSummary {
                    number: 1,
                    title: "title".into(),
                    url: "url".into(),
                }),
                message: None,
            },
        };
        (
            dir,
            connection,
            owner,
            input,
            FakeFlow {
                definition,
                triggers: Mutex::new(vec![trigger]),
                starts: 0.into(),
                active: Mutex::new(Vec::new()),
                active_at_start: Mutex::new(Vec::new()),
                fail: false.into(),
            },
        )
    }

    async fn run(
        db: &Connection,
        flow: &FakeFlow,
        owner: &MachineIssuerId,
        input: FireProjectRoutineSourceInput,
        authorized: bool,
    ) -> Outcome {
        admit(db, flow, owner, authorized, input, Duration::from_millis(1))
            .await
            .unwrap()
            .outcome
    }

    #[tokio::test]
    async fn tyto_message_from_receiver_starts_once() {
        let (_dir, db, owner, mut input, flow) = setup().await;
        let selector = RoutineSourceSelector::TytoMessage {
            receiving_machine: machine(2).to_string(),
            connection_id: input.source_id.clone(),
            allowed_senders: vec!["sender".into()],
            channels: Some(vec!["channel".into()]),
        };
        db.execute(
            "UPDATE project_tasks SET source_binding = ?1",
            (serde_json::to_string(&selector).unwrap(),),
        )
        .await
        .unwrap();
        input.pulse.kind = RoutineSourceKind::TytoMessage;
        let event = "i".repeat(240);
        input.event_id = event.clone();
        input.pulse.event_id = event.clone();
        input.pulse.repository_identity = None;
        input.pulse.pull_request = None;
        input.pulse.message = Some(super::super::routine_sources::RoutineMessageSummary {
            channel: Some("c".repeat(240)),
            sender: "sender".into(),
            message_id: Some(event),
            body: "hello".into(),
        });
        assert!(matches!(
            run(&db, &flow, &owner, input, true).await,
            Outcome::Started { .. }
        ));
        assert_eq!(flow.starts.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn distinct_events_start_while_first_execution_remains_active() {
        let (_dir, db, owner, input, flow) = setup().await;
        let Outcome::Started { execution_id: first } = run(&db, &flow, &owner, input.clone(), true).await else {
            panic!("first event did not start")
        };
        let mut second_input = input;
        second_input.event_id = "second".into();
        second_input.pulse.event_id = "second".into();
        let Outcome::Started { execution_id: second } = run(&db, &flow, &owner, second_input, true).await else {
            panic!("second event did not start")
        };
        assert_ne!(first, second);
        assert_eq!(flow.active_at_start.lock().unwrap()[1], vec![first.clone()]);
        assert_eq!(*flow.active.lock().unwrap(), vec![first, second]);
        assert_eq!(flow.starts.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn waiting_fire_observes_revision_cutover_and_handoff() {
        use std::task::{Context, Poll, Waker};

        let (_dir, db, owner, input, flow) = setup().await;
        for (update, expected) in [
            ("UPDATE project_tasks SET fence_generation = 2", Outcome::StalePair),
            (
                "UPDATE project_tasks SET fence_generation = 1, handoff_target = 'target'",
                Outcome::NotOwner,
            ),
        ] {
            let guard = lock_routine_admission(input.routine_id).await;
            let future = admit(&db, &flow, &owner, true, input.clone(), Duration::from_secs(10));
            tokio::pin!(future);
            let mut context = Context::from_waker(Waker::noop());
            assert!(matches!(future.as_mut().poll(&mut context), Poll::Pending));
            assert_eq!(flow.starts.load(Ordering::SeqCst), 0);
            db.execute(update, ()).await.unwrap();
            drop(guard);
            assert_eq!(future.await.unwrap().outcome, expected);
            assert_eq!(flow.starts.load(Ordering::SeqCst), 0);
        }
    }

    #[tokio::test]
    async fn refusals_and_starts() {
        let (_dir, db, owner, input, mut flow) = setup().await;
        let mut changed = input.clone();
        changed.source_id = "different".into();
        assert_eq!(run(&db, &flow, &owner, changed, true).await, Outcome::NotBound);
        assert_eq!(
            run(&db, &flow, &machine(3), input.clone(), true).await,
            Outcome::NotOwner
        );
        assert_eq!(
            run(&db, &flow, &owner, input.clone(), false).await,
            Outcome::NotAdmitted {
                reason: Reason::Unauthorized
            }
        );
        let mut changed = input.clone();
        changed.requester = machine(3);
        assert_eq!(
            run(&db, &flow, &owner, changed, true).await,
            Outcome::NotAdmitted {
                reason: Reason::Unauthorized
            }
        );
        let mut changed = input.clone();
        changed.pair.revision += 1;
        assert_eq!(run(&db, &flow, &owner, changed, true).await, Outcome::StalePair);
        let trigger = flow.triggers.lock().unwrap().pop().unwrap();
        assert_eq!(
            run(&db, &flow, &owner, input.clone(), true).await,
            Outcome::NotAdmitted {
                reason: Reason::TriggerMissing
            }
        );
        let mut stale = trigger.clone();
        stale.revision += 1;
        flow.triggers.lock().unwrap().push(stale);
        assert_eq!(run(&db, &flow, &owner, input.clone(), true).await, Outcome::StalePair);
        flow.triggers.lock().unwrap()[0] = FlowTriggerRecord {
            enabled: false,
            ..trigger.clone()
        };
        assert_eq!(
            run(&db, &flow, &owner, input.clone(), true).await,
            Outcome::NotAdmitted {
                reason: Reason::TriggerDisabled
            }
        );
        flow.triggers.lock().unwrap()[0] = trigger;
        flow.definition.automatic_enabled = false;
        assert_eq!(
            run(&db, &flow, &owner, input.clone(), true).await,
            Outcome::NotAdmitted {
                reason: Reason::FlowInactive
            }
        );
        flow.definition.automatic_enabled = true;
        let mut changed = input.clone();
        changed.pulse.event_id = "different".into();
        assert_eq!(run(&db, &flow, &owner, changed, true).await, Outcome::Invalid);
        assert!(matches!(
            run(&db, &flow, &owner, input.clone(), true).await,
            Outcome::Started { .. }
        ));
        let mut changed = input.clone();
        changed.event_id = "other".into();
        changed.pulse.event_id = "other".into();
        assert!(matches!(
            run(&db, &flow, &owner, changed, true).await,
            Outcome::Started { .. }
        ));
        assert_eq!(flow.starts.load(Ordering::SeqCst), 2);
        flow.fail.store(true, Ordering::SeqCst);
        assert!(
            admit(&db, &flow, &owner, true, input.clone(), Duration::from_millis(1))
                .await
                .is_err()
        );
        let _guard = lock_routine_admission(input.routine_id).await;
        assert_eq!(run(&db, &flow, &owner, input, true).await, Outcome::Busy);
    }

    #[tokio::test]
    async fn row_binding_and_handoff_refusals() {
        let (_dir, db, owner, input, flow) = setup().await;
        db.execute("UPDATE project_tasks SET handoff_target = 'target'", ())
            .await
            .unwrap();
        assert_eq!(run(&db, &flow, &owner, input.clone(), true).await, Outcome::NotOwner);
        db.execute(
            "UPDATE project_tasks SET handoff_target = NULL, source_binding = NULL",
            (),
        )
        .await
        .unwrap();
        assert_eq!(run(&db, &flow, &owner, input.clone(), true).await, Outcome::NotBound);
        db.execute("DELETE FROM project_tasks", ()).await.unwrap();
        assert_eq!(run(&db, &flow, &owner, input, true).await, Outcome::NotBound);
    }

    #[tokio::test]
    async fn local_requester_skips_pairing_lookup() {
        let local = machine(1);
        assert!(
            requester_authorized(&local, &local, || async {
                panic!("local requester must not consult pairing")
            })
            .await
            .unwrap()
        );
        let (_dir, db, owner, mut input, flow) = setup().await;
        let binding = RoutineSourceSelector::Webhook {
            receiving_machine: owner.to_string(),
            source_id: input.source_id.clone(),
        };
        db.execute(
            "UPDATE project_tasks SET source_binding = ?1",
            (serde_json::to_string(&binding).unwrap(),),
        )
        .await
        .unwrap();
        input.requester = owner.clone();
        assert!(matches!(
            run(&db, &flow, &owner, input, true).await,
            Outcome::Started { .. }
        ));
    }

    #[test]
    fn pulse_bounds_and_kind_are_checked() {
        let mut pulse = RoutineSourcePulse {
            kind: RoutineSourceKind::Webhook,
            source_id: "s".into(),
            event_id: "e".into(),
            repository_identity: Some("repo".into()),
            pull_request: Some(RoutinePullRequestSummary {
                number: 1,
                title: "title".into(),
                url: "url".into(),
            }),
            message: None,
        };
        assert!(valid_pulse(&pulse, RoutineSourceKind::Webhook, "s", "e"));
        pulse.message = Some(super::super::routine_sources::RoutineMessageSummary {
            channel: None,
            sender: "s".into(),
            message_id: None,
            body: "body".into(),
        });
        assert!(!valid_pulse(&pulse, RoutineSourceKind::Webhook, "s", "e"));
        pulse.message = None;
        assert!(!valid_pulse(&pulse, RoutineSourceKind::TytoMessage, "s", "e"));
        assert!(!valid_pulse(&pulse, RoutineSourceKind::Webhook, "other", "e"));
        pulse.pull_request.as_mut().unwrap().title = "x".repeat(ROUTINE_SOURCE_TITLE_MAX_CHARS + 1);
        assert!(!valid_pulse(&pulse, RoutineSourceKind::Webhook, "s", "e"));
        pulse.kind = RoutineSourceKind::TytoMessage;
        pulse.message = Some(super::super::routine_sources::RoutineMessageSummary {
            channel: None,
            sender: "s".into(),
            message_id: None,
            body: "body".into(),
        });
        assert!(!valid_pulse(&pulse, RoutineSourceKind::TytoMessage, "s", "e"));
        pulse.pull_request = None;
        pulse.repository_identity = None;
        assert!(valid_pulse(&pulse, RoutineSourceKind::TytoMessage, "s", "e"));
        pulse.event_id = "x".repeat(ROUTINE_SOURCE_IDENTITY_MAX_CHARS + 1);
        assert!(!valid_pulse(
            &pulse,
            RoutineSourceKind::TytoMessage,
            "s",
            &pulse.event_id
        ));
        pulse.event_id = "e".into();
        pulse.message.as_mut().unwrap().body = "x".repeat(ROUTINE_SOURCE_MESSAGE_BODY_MAX_BYTES + 1);
        assert!(!valid_pulse(&pulse, RoutineSourceKind::TytoMessage, "s", "e"));
    }

    #[test]
    fn unknown_fields_in_pulse_and_summaries_fail_to_decode() {
        let webhook = json!({"kind":"webhook", "sourceId":"s", "eventId":"e", "repositoryIdentity":"r",
            "pullRequest":{"number":1,"title":"t","url":"u"}, "message":null});
        let message = json!({"kind":"tytoMessage", "sourceId":"s", "eventId":"e", "repositoryIdentity":null,
            "pullRequest":null, "message":{"channel":null,"sender":"s","messageId":null,"body":"b"}});
        let mut extra = webhook.clone();
        extra["extra"] = json!("metadata");
        assert!(serde_json::from_value::<RoutineSourcePulse>(extra).is_err());
        let mut extra = webhook;
        extra["pullRequest"]["extra"] = json!("metadata");
        assert!(serde_json::from_value::<RoutineSourcePulse>(extra).is_err());
        let mut extra = message;
        extra["message"]["extra"] = json!("metadata");
        assert!(serde_json::from_value::<RoutineSourcePulse>(extra).is_err());
    }
}
