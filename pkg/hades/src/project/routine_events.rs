use std::collections::HashMap;
use std::future::Future;

use aves::bus::BusRpcContext;
use aves::flow::{
    FireSourceTriggerInput, FlowBroadcast, FlowExecutionId, FlowExecutionSnapshot, FlowExecutionStatus, FlowId,
    FlowTriggerSourceService, ListActiveExecutionsInput, ListSourceTriggersInput, dispatch_list_active_executions,
};
use aves::runtime::ServiceReader;
use serde_json::Value;
use tokio::sync::broadcast;
use uuid::Uuid;

use crate::utils::broadcast_selector::{BroadcastSelector, ROUTINE_EVENT_ADAPTER_KIND};
use crate::utils::events::YachBroadcast;

#[derive(Clone)]
struct Trigger {
    id: Uuid,
    flow: FlowId,
    selector: BroadcastSelector,
}

#[derive(Default)]
struct Projection {
    active: HashMap<FlowExecutionId, FlowId>,
}

impl Projection {
    fn seed(&mut self, executions: Vec<FlowExecutionSnapshot>) {
        self.active = executions
            .into_iter()
            .map(|item| (item.execution_id, item.flow_id))
            .collect();
    }

    fn update(&mut self, snapshot: &FlowExecutionSnapshot) {
        match &snapshot.status {
            FlowExecutionStatus::Active | FlowExecutionStatus::Aborting => {
                self.active.insert(snapshot.execution_id, snapshot.flow_id);
            }
            FlowExecutionStatus::Succeeded | FlowExecutionStatus::Failed | FlowExecutionStatus::Aborted => {
                self.active.remove(&snapshot.execution_id);
            }
        }
    }

    fn busy(&self, flow: FlowId) -> bool {
        self.active.values().any(|id| *id == flow)
    }
}

fn matches_selector(pulse: &Value, selector: &BroadcastSelector) -> bool {
    let Some(root) = pulse.as_object().filter(|root| root.len() == 1) else {
        return false;
    };
    let Some(event) = root.get(&selector.domain) else {
        return false;
    };
    match event {
        Value::String(variant) => variant == &selector.variant,
        Value::Object(variant) => variant.len() == 1 && variant.contains_key(&selector.variant),
        _ => false,
    }
}

trait DriverServices: Send + Sync {
    fn inventory(&self) -> impl Future<Output = Option<Vec<Trigger>>> + Send;
    fn active(&self) -> impl Future<Output = Option<Vec<FlowExecutionSnapshot>>> + Send;
    fn fire(&self, id: Uuid, pulse: Value) -> impl Future<Output = ()> + Send;
}

struct BusServices {
    source: ServiceReader<dyn FlowTriggerSourceService>,
    context: BusRpcContext,
}

impl DriverServices for BusServices {
    async fn inventory(&self) -> Option<Vec<Trigger>> {
        let Some(service) = self.source.get() else {
            tracing::warn!("Flow source service unavailable; preserving routine event inventory");
            return None;
        };
        match service
            .list_source_triggers(ListSourceTriggersInput {
                adapter_kind: ROUTINE_EVENT_ADAPTER_KIND.to_owned(),
            })
            .await
        {
            Ok(output) => Some(
                output
                    .triggers
                    .into_iter()
                    .filter_map(|trigger| {
                        BroadcastSelector::from_config(&trigger.adapter_config).map(|selector| Trigger {
                            id: trigger.trigger_id,
                            flow: trigger.flow_id,
                            selector,
                        })
                    })
                    .collect(),
            ),
            Err(error) => {
                tracing::warn!(%error, "Could not refresh routine event inventory");
                None
            }
        }
    }

    async fn active(&self) -> Option<Vec<FlowExecutionSnapshot>> {
        match dispatch_list_active_executions(&self.context, ListActiveExecutionsInput {}).await {
            Ok(output) => Some(output.executions),
            Err(error) => {
                tracing::warn!(%error, "Could not read routine executions");
                None
            }
        }
    }

    async fn fire(&self, id: Uuid, pulse: Value) {
        let Some(service) = self.source.get() else {
            tracing::warn!("Flow source service unavailable; dropping routine event");
            return;
        };
        if let Err(error) = service
            .fire_source_trigger(FireSourceTriggerInput { trigger_id: id, pulse })
            .await
        {
            tracing::warn!(trigger_id = %id, %error, "Routine event start rejected");
        }
    }
}

async fn refresh(services: &impl DriverServices, inventory: &mut Vec<Trigger>) {
    if let Some(updated) = services.inventory().await {
        *inventory = updated;
    }
}

async fn seed(services: &impl DriverServices, projection: &mut Projection) -> bool {
    if let Some(active) = services.active().await {
        projection.seed(active);
        true
    } else {
        false
    }
}

/// Consumes ordered broadcasts without retaining or replaying missed events.
pub(super) async fn run(
    events: broadcast::Receiver<YachBroadcast>,
    source: ServiceReader<dyn FlowTriggerSourceService>,
    context: BusRpcContext,
) {
    drive(events, BusServices { source, context }).await;
}

async fn drive(mut events: broadcast::Receiver<YachBroadcast>, services: impl DriverServices) {
    let mut inventory = Vec::new();
    let mut projection = Projection::default();
    refresh(&services, &mut inventory).await;
    let mut seeded = seed(&services, &mut projection).await;
    loop {
        let event = match events.recv().await {
            Ok(event) => event,
            Err(broadcast::error::RecvError::Closed) => break,
            Err(broadcast::error::RecvError::Lagged(skipped)) => {
                tracing::warn!(skipped, "Routine event listener lagged; dropping buffered events");
                while events.try_recv().is_ok() {}
                refresh(&services, &mut inventory).await;
                seeded = seed(&services, &mut projection).await;
                continue;
            }
        };
        if let YachBroadcast::Flow(FlowBroadcast::ExecutionStatusChanged { snapshot, .. }) = &event {
            projection.update(snapshot);
        }
        if matches!(&event, YachBroadcast::Flow(FlowBroadcast::TriggersChanged)) {
            refresh(&services, &mut inventory).await;
        }
        if !seeded {
            seeded = seed(&services, &mut projection).await;
            if !seeded {
                continue;
            }
        }
        let pulse = match serde_json::to_value(&event) {
            Ok(pulse) => pulse,
            Err(error) => {
                tracing::warn!(%error, "Could not serialize routine event");
                continue;
            }
        };
        for trigger in &inventory {
            if projection.busy(trigger.flow) || !matches_selector(&pulse, &trigger.selector) {
                continue;
            }
            match services.active().await {
                Some(active)
                    if active
                        .iter()
                        .any(|execution| execution.flow_id == trigger.flow) =>
                {
                    continue;
                }
                Some(_) => {}
                None => continue,
            }
            services.fire(trigger.id, pulse.clone()).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    use aves::flow::FlowInvocationKind;
    use serde_json::json;
    use tokio::sync::{Semaphore, mpsc};

    use super::*;

    #[derive(Clone)]
    struct Fake {
        state: Arc<Mutex<FakeState>>,
        signal: mpsc::UnboundedSender<&'static str>,
        block: Arc<AtomicBool>,
        release: Arc<Semaphore>,
    }

    struct FakeState {
        triggers: Option<Vec<Trigger>>,
        active: Vec<FlowExecutionSnapshot>,
        reads: usize,
        failures: usize,
        fires: Vec<Value>,
    }

    impl DriverServices for Fake {
        async fn inventory(&self) -> Option<Vec<Trigger>> {
            let result = self.state.lock().unwrap().triggers.clone();
            let _ = self.signal.send("inventory");
            result
        }

        async fn active(&self) -> Option<Vec<FlowExecutionSnapshot>> {
            let mut state = self.state.lock().unwrap();
            state.reads += 1;
            if state.failures > 0 {
                state.failures -= 1;
                let _ = self.signal.send("read");
                return None;
            }
            let result = state.active.clone();
            let _ = self.signal.send("read");
            Some(result)
        }

        async fn fire(&self, _id: Uuid, pulse: Value) {
            self.state.lock().unwrap().fires.push(pulse);
            let _ = self.signal.send("fire");
            if self.block.swap(false, Ordering::SeqCst) {
                self.release.acquire().await.unwrap().forget();
            }
        }
    }

    fn fake(flow: FlowId, domain: &str, variant: &str) -> (Fake, mpsc::UnboundedReceiver<&'static str>) {
        let (signal, rx) = mpsc::unbounded_channel();
        (
            Fake {
                state: Arc::new(Mutex::new(FakeState {
                    triggers: Some(vec![Trigger {
                        id: Uuid::new_v4(),
                        flow,
                        selector: BroadcastSelector {
                            domain: domain.into(),
                            variant: variant.into(),
                        },
                    }]),
                    active: Vec::new(),
                    reads: 0,
                    failures: 0,
                    fires: Vec::new(),
                })),
                signal,
                block: Arc::new(AtomicBool::new(false)),
                release: Arc::new(Semaphore::new(0)),
            },
            rx,
        )
    }

    async fn expect_signal(rx: &mut mpsc::UnboundedReceiver<&'static str>, expected: &str) {
        assert_eq!(rx.recv().await, Some(expected));
    }

    fn changed() -> YachBroadcast {
        YachBroadcast::User(crate::user::UserBroadcast::StateChanged)
    }

    #[tokio::test]
    async fn failed_boot_seed_recovers_on_later_event() {
        let flow = FlowId(Uuid::new_v4());
        let (fake, mut signals) = fake(flow, "User", "StateChanged");
        fake.state.lock().unwrap().failures = 2;
        let (tx, rx) = broadcast::channel(16);
        let task = tokio::spawn(drive(rx, fake.clone()));
        expect_signal(&mut signals, "inventory").await;
        expect_signal(&mut signals, "read").await;
        tx.send(changed()).unwrap();
        expect_signal(&mut signals, "read").await;
        tx.send(changed()).unwrap();
        expect_signal(&mut signals, "read").await;
        expect_signal(&mut signals, "read").await;
        expect_signal(&mut signals, "fire").await;
        drop(tx);
        task.await.unwrap();
        let state = fake.state.lock().unwrap();
        assert_eq!(state.reads, 4);
        assert_eq!(state.fires.len(), 1);
    }

    fn status(snapshot: FlowExecutionSnapshot) -> YachBroadcast {
        YachBroadcast::Flow(FlowBroadcast::ExecutionStatusChanged {
            flow_name: "routine".into(),
            snapshot,
        })
    }

    #[tokio::test]
    async fn delayed_busy_event_is_discarded_then_idle_event_fires() {
        let flow = FlowId(Uuid::new_v4());
        let id = FlowExecutionId(Uuid::new_v4());
        let (fake, mut signals) = fake(flow, "User", "StateChanged");
        fake.block.store(true, Ordering::SeqCst);
        let (tx, rx) = broadcast::channel(32);
        let task = tokio::spawn(drive(rx, fake.clone()));
        expect_signal(&mut signals, "inventory").await;
        expect_signal(&mut signals, "read").await;
        tx.send(changed()).unwrap();
        expect_signal(&mut signals, "read").await;
        expect_signal(&mut signals, "fire").await;
        tx.send(status(snapshot(flow, id, FlowExecutionStatus::Active)))
            .unwrap();
        tx.send(changed()).unwrap();
        tx.send(status(snapshot(flow, id, FlowExecutionStatus::Succeeded)))
            .unwrap();
        tx.send(changed()).unwrap();
        fake.release.add_permits(1);
        expect_signal(&mut signals, "read").await;
        expect_signal(&mut signals, "fire").await;
        drop(tx);
        task.await.unwrap();
        let state = fake.state.lock().unwrap();
        assert_eq!(state.reads, 3);
        assert_eq!(
            state.fires,
            vec![json!({"User":"StateChanged"}), json!({"User":"StateChanged"})]
        );
    }

    #[tokio::test]
    async fn terminal_broadcast_restarts_after_its_snapshot() {
        let flow = FlowId(Uuid::new_v4());
        let id = FlowExecutionId(Uuid::new_v4());
        let (fake, mut signals) = fake(flow, "Flow", "Aborted");
        fake.state
            .lock()
            .unwrap()
            .active
            .push(snapshot(flow, id, FlowExecutionStatus::Active));
        let (tx, rx) = broadcast::channel(16);
        let task = tokio::spawn(drive(rx, fake.clone()));
        expect_signal(&mut signals, "inventory").await;
        expect_signal(&mut signals, "read").await;
        fake.state.lock().unwrap().active.clear();
        tx.send(status(snapshot(flow, id, FlowExecutionStatus::Aborted)))
            .unwrap();
        tx.send(YachBroadcast::Flow(FlowBroadcast::Aborted { execution_id: id }))
            .unwrap();
        expect_signal(&mut signals, "read").await;
        expect_signal(&mut signals, "fire").await;
        drop(tx);
        task.await.unwrap();
        assert_eq!(
            fake.state.lock().unwrap().fires[0],
            json!({"Flow":{"Aborted":{"execution_id":id}}})
        );
    }

    #[tokio::test]
    async fn boot_seed_and_inventory_refresh_preserve_busy_projection() {
        let flow = FlowId(Uuid::new_v4());
        let id = FlowExecutionId(Uuid::new_v4());
        let (fake, mut signals) = fake(flow, "User", "StateChanged");
        fake.state
            .lock()
            .unwrap()
            .active
            .push(snapshot(flow, id, FlowExecutionStatus::Active));
        let (tx, rx) = broadcast::channel(16);
        let task = tokio::spawn(drive(rx, fake.clone()));
        expect_signal(&mut signals, "inventory").await;
        expect_signal(&mut signals, "read").await;
        fake.state.lock().unwrap().active.clear();
        fake.state.lock().unwrap().triggers = None;
        tx.send(YachBroadcast::Flow(FlowBroadcast::TriggersChanged))
            .unwrap();
        expect_signal(&mut signals, "inventory").await;
        tx.send(changed()).unwrap();
        tx.send(status(snapshot(flow, id, FlowExecutionStatus::Succeeded)))
            .unwrap();
        tx.send(changed()).unwrap();
        expect_signal(&mut signals, "read").await;
        expect_signal(&mut signals, "fire").await;
        drop(tx);
        task.await.unwrap();
        let state = fake.state.lock().unwrap();
        assert_eq!(state.reads, 2);
        assert_eq!(state.fires.len(), 1);
    }

    #[tokio::test]
    async fn lag_drops_batch_and_reseeds_busy_projection() {
        let flow = FlowId(Uuid::new_v4());
        let id = FlowExecutionId(Uuid::new_v4());
        let (fake, mut signals) = fake(flow, "User", "StateChanged");
        fake.block.store(true, Ordering::SeqCst);
        let (tx, rx) = broadcast::channel(4);
        let task = tokio::spawn(drive(rx, fake.clone()));
        expect_signal(&mut signals, "inventory").await;
        expect_signal(&mut signals, "read").await;
        tx.send(changed()).unwrap();
        expect_signal(&mut signals, "read").await;
        expect_signal(&mut signals, "fire").await;
        fake.state
            .lock()
            .unwrap()
            .active
            .push(snapshot(flow, id, FlowExecutionStatus::Active));
        for _ in 0..10 {
            tx.send(changed()).unwrap();
        }
        fake.release.add_permits(1);
        expect_signal(&mut signals, "inventory").await;
        expect_signal(&mut signals, "read").await;
        fake.state.lock().unwrap().active.clear();
        tx.send(changed()).unwrap();
        tx.send(status(snapshot(flow, id, FlowExecutionStatus::Succeeded)))
            .unwrap();
        tx.send(changed()).unwrap();
        expect_signal(&mut signals, "read").await;
        expect_signal(&mut signals, "fire").await;
        drop(tx);
        task.await.unwrap();
        let state = fake.state.lock().unwrap();
        assert_eq!(state.reads, 4);
        assert_eq!(state.fires.len(), 2);
    }

    #[tokio::test]
    async fn lag_recovers_inventory_when_trigger_change_was_dropped() {
        let flow = FlowId(Uuid::new_v4());
        let (fake, mut signals) = fake(flow, "User", "StateChanged");
        fake.block.store(true, Ordering::SeqCst);
        let (tx, rx) = broadcast::channel(4);
        let task = tokio::spawn(drive(rx, fake.clone()));
        expect_signal(&mut signals, "inventory").await;
        expect_signal(&mut signals, "read").await;
        tx.send(changed()).unwrap();
        expect_signal(&mut signals, "read").await;
        expect_signal(&mut signals, "fire").await;

        let new_flow = FlowId(Uuid::new_v4());
        fake.state
            .lock()
            .unwrap()
            .triggers
            .as_mut()
            .unwrap()
            .push(Trigger {
                id: Uuid::new_v4(),
                flow: new_flow,
                selector: BroadcastSelector {
                    domain: "Flow".into(),
                    variant: "Aborted".into(),
                },
            });
        tx.send(YachBroadcast::Flow(FlowBroadcast::TriggersChanged))
            .unwrap();
        for _ in 0..10 {
            tx.send(changed()).unwrap();
        }
        fake.release.add_permits(1);
        expect_signal(&mut signals, "inventory").await;
        expect_signal(&mut signals, "read").await;

        let execution_id = FlowExecutionId(Uuid::new_v4());
        tx.send(YachBroadcast::Flow(FlowBroadcast::Aborted { execution_id }))
            .unwrap();
        expect_signal(&mut signals, "read").await;
        expect_signal(&mut signals, "fire").await;
        drop(tx);
        task.await.unwrap();
        assert_eq!(
            fake.state.lock().unwrap().fires,
            vec![
                json!({"User":"StateChanged"}),
                json!({"Flow":{"Aborted":{"execution_id":execution_id}}}),
            ]
        );
    }

    fn snapshot(flow: FlowId, id: FlowExecutionId, status: FlowExecutionStatus) -> FlowExecutionSnapshot {
        FlowExecutionSnapshot {
            execution_id: id,
            flow_id: flow,
            revision: 1,
            invocation_kind: FlowInvocationKind::Event,
            status,
            started_at: serde_json::from_value(json!("2024-01-01T00:00:00Z")).unwrap(),
            completed_at: None,
            error: None,
        }
    }

    #[test]
    fn selector_matches_both_wire_shapes_only() {
        let selector = BroadcastSelector {
            domain: "Flow".into(),
            variant: "TriggersChanged".into(),
        };
        assert!(matches_selector(&json!({"Flow": "TriggersChanged"}), &selector));
        assert!(matches_selector(
            &json!({"Flow": {"TriggersChanged": {"payload": 3}}}),
            &selector
        ));
        assert!(!matches_selector(&json!({"Task": "TriggersChanged"}), &selector));
        assert!(!matches_selector(&json!({"Flow": "Started"}), &selector));
    }

    #[test]
    fn projection_seeds_and_applies_ordered_snapshots() {
        let flow = FlowId(Uuid::new_v4());
        let id = FlowExecutionId(Uuid::new_v4());
        let mut projection = Projection::default();
        projection.seed(vec![snapshot(flow, id, FlowExecutionStatus::Active)]);
        assert!(projection.busy(flow));
        projection.update(&snapshot(flow, id, FlowExecutionStatus::Active));
        assert!(projection.busy(flow));
        projection.update(&snapshot(flow, id, FlowExecutionStatus::Succeeded));
        assert!(!projection.busy(flow));
        projection.seed(vec![snapshot(flow, id, FlowExecutionStatus::Aborting)]);
        assert!(projection.busy(flow));
        projection.seed(Vec::new());
        assert!(!projection.busy(flow));
    }
}
