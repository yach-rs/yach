use async_trait::async_trait;
use aves::flow::NodeKindRegistration;
use aves::runtime::ServiceReader;
use aves::utils::database::connect_database;
use linkme::distributed_slice;
use std::sync::Arc;
use tokio::sync::mpsc;
use uuid::Uuid;

use super::{Actor, ActorParams};
use crate::publishing::domain::PublishingServices;
use crate::publishing::flow_nodes::PublishingNodeHandle;
use crate::publishing::providers::{PUBLISHING_PROVIDERS, PublishingProvider};
use crate::publishing::types::PublishingError;
use crate::utils::{database::open_local_db, migrations::apply_all_migrations};

struct FakeProvider;

#[distributed_slice(PUBLISHING_PROVIDERS)]
static TEST_PROVIDER: &dyn PublishingProvider = &FakeProvider;

#[async_trait]
impl PublishingProvider for FakeProvider {
    fn identity(&self) -> &'static str {
        "TestProfileProvider"
    }
    fn registration(&self, _: PublishingNodeHandle) -> NodeKindRegistration {
        unreachable!()
    }
    async fn resolve_retained_envelope(
        &self,
        _intent: &crate::publishing::providers::FrozenIntent,
        _key: &crate::publishing::operations::SharedWrapKey,
        stored: Option<crate::publishing::operations::SharedWrap>,
    ) -> crate::publishing::messages::SharedEnvelopeLookup {
        match stored {
            Some(slot) => crate::publishing::messages::SharedEnvelopeLookup::Prepared {
                envelope_reference: slot.envelope_reference,
                envelope_digest: slot.envelope_digest,
                envelope_bytes: slot.envelope_bytes,
            },
            None => crate::publishing::messages::SharedEnvelopeLookup::Pending,
        }
    }
}

#[tokio::test]
async fn shared_intent_compare_and_set_rejects_stale_revision() {
    use crate::publishing::types::SharedIntentPhase;
    use aves::coordination::{DomainId, ScopedPublicationKey, UserId};
    let directory = tempfile::tempdir().unwrap();
    let actor = test_actor(&directory).await;
    let id = Uuid::new_v4();
    let db = open_local_db(directory.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    connection.execute("INSERT INTO publishing_operations (id, flow_id, flow_node_id, flow_execution_id, provider, destination, status, started_at) VALUES (?1, 'flow', 'node', 'execution', 'TestProfileProvider', 'destination', 'running', 0)", (id.to_string(),)).await.unwrap();
    let key = ScopedPublicationKey {
        domain: DomainId([1; 32]),
        origin_owner_user: UserId([2; 32]),
        source_project_id: [3; 16],
        source_ticket_id: [4; 16],
        operation_id: *id.as_bytes(),
    };
    let intent = actor.insert_shared_intent(key, vec![1]).await.unwrap();
    actor
        .advance_shared_intent(
            &id.to_string(),
            intent.revision,
            SharedIntentPhase::Frozen,
            SharedIntentPhase::Persisted,
        )
        .await
        .unwrap();
    assert!(matches!(
        actor
            .advance_shared_intent(
                &id.to_string(),
                intent.revision,
                SharedIntentPhase::Frozen,
                SharedIntentPhase::Persisted
            )
            .await,
        Err(PublishingError::SharedIntentConflict)
    ));
    assert!(matches!(
        actor.insert_shared_intent(key, vec![2]).await,
        Err(PublishingError::SharedIntentConflict)
    ));
}

#[tokio::test]
async fn shared_envelope_lookup_tracks_intent_and_slot() {
    use crate::publishing::messages::{PublishingRequestPayload, PublishingResponse, SharedEnvelopeLookup};
    use crate::publishing::operations::{IntentStore, SharedWrap, SharedWrapKey};
    use crate::publishing::types::SharedIntentPhase;
    use aves::coordination::{CoordinationEventId, DomainId, MachineId, ScopedPublicationKey, UserId};
    let directory = tempfile::tempdir().unwrap();
    let mut actor = test_actor(&directory).await;
    let id = Uuid::new_v4();
    let db = open_local_db(directory.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    connection.execute("INSERT INTO publishing_operations (id, flow_id, flow_node_id, flow_execution_id, provider, destination, status, started_at) VALUES (?1, ?1, 'node', ?1, 'TestProfileProvider', 'destination', 'running', 0)", (id.to_string(),)).await.unwrap();
    let key = ScopedPublicationKey {
        domain: DomainId([1; 32]),
        origin_owner_user: UserId([2; 32]),
        source_project_id: [3; 16],
        source_ticket_id: [4; 16],
        operation_id: *id.as_bytes(),
    };
    let request = || PublishingRequestPayload::ReadSharedEnvelope {
        key,
        record_root: "root".into(),
        target_machine: MachineId([6; 32]),
        certificate_revision: 1,
    };
    assert!(matches!(
        actor.handle_message(request()).await.unwrap(),
        PublishingResponse::SharedEnvelopeRead {
            lookup: SharedEnvelopeLookup::Missing
        }
    ));
    let store = IntentStore::new(NodeExecutionId(id), directory.path())
        .await
        .unwrap();
    store.persist_intent(key, vec![1], &[1; 32]).await.unwrap();
    assert!(matches!(
        actor.handle_message(request()).await.unwrap(),
        PublishingResponse::SharedEnvelopeRead {
            lookup: SharedEnvelopeLookup::Pending
        }
    ));
    store
        .transition(SharedIntentPhase::Frozen, SharedIntentPhase::Persisted)
        .await
        .unwrap();
    let slot = SharedWrapKey {
        publication: key,
        record_root: "root".into(),
        target: MachineId([6; 32]),
        certificate_revision: 1,
    };
    store
        .upsert_wrap(
            &slot,
            SharedWrap {
                envelope_reference: vec![2],
                envelope_digest: vec![3],
                envelope_bytes: vec![4],
            },
        )
        .await
        .unwrap();
    store
        .transition(SharedIntentPhase::Persisted, SharedIntentPhase::WrapsStaged)
        .await
        .unwrap();
    store
        .record_submission(CoordinationEventId::from_bytes([5; 32]), vec![7])
        .await
        .unwrap();
    store
        .transition(SharedIntentPhase::WrapsStaged, SharedIntentPhase::SubmissionStarted)
        .await
        .unwrap();
    store
        .transition(SharedIntentPhase::SubmissionStarted, SharedIntentPhase::Committed)
        .await
        .unwrap();
    assert!(
        matches!(actor.handle_message(request()).await.unwrap(), PublishingResponse::SharedEnvelopeRead { lookup: SharedEnvelopeLookup::Prepared { envelope_reference, envelope_digest, envelope_bytes } } if envelope_reference == vec![2] && envelope_digest == vec![3] && envelope_bytes == vec![4])
    );
}

#[tokio::test]
async fn cancellation_fences_late_intent_insert() {
    use aves::coordination::{DomainId, ScopedPublicationKey, UserId};
    let directory = tempfile::tempdir().unwrap();
    let mut actor = test_actor(&directory).await;
    let correlation = node_correlation();
    let id = correlation.node_execution_id.0;
    let db = open_local_db(directory.path()).await.unwrap();
    connect_database(&db).await.unwrap().execute("INSERT INTO publishing_operations (id, flow_id, flow_node_id, flow_execution_id, provider, destination, status, started_at) VALUES (?1, 'flow', 'node', 'execution', 'TestProfileProvider', 'destination', 'running', 0)", (id.to_string(),)).await.unwrap();
    let (reply, received) = oneshot::channel();
    actor.cancel_node(correlation, reply).await;
    assert!(received.await.unwrap().is_ok());
    let key = ScopedPublicationKey {
        domain: DomainId([1; 32]),
        origin_owner_user: UserId([2; 32]),
        source_project_id: [3; 16],
        source_ticket_id: [4; 16],
        operation_id: *id.as_bytes(),
    };
    assert!(matches!(
        actor.insert_shared_intent(key, vec![1]).await,
        Err(PublishingError::SharedIntentConflict)
    ));
}

#[tokio::test]
async fn shared_cancellation_respects_submission_boundary() {
    use crate::publishing::types::SharedIntentPhase;
    use aves::coordination::{CoordinationEventId, DomainId, ScopedPublicationKey, UserId};
    use aves::flow::NodeExecutionId;
    let directory = tempfile::tempdir().unwrap();
    let actor = test_actor(&directory).await;
    let db = open_local_db(directory.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    for submitted in [false, true] {
        let id = Uuid::new_v4();
        connection.execute("INSERT INTO publishing_operations (id, flow_id, flow_node_id, flow_execution_id, provider, destination, status, started_at) VALUES (?1, 'flow', 'node', 'execution', 'TestProfileProvider', 'destination', 'running', 0)", (id.to_string(),)).await.unwrap();
        let key = ScopedPublicationKey {
            domain: DomainId([1; 32]),
            origin_owner_user: UserId([2; 32]),
            source_project_id: [3; 16],
            source_ticket_id: [4; 16],
            operation_id: *id.as_bytes(),
        };
        actor.insert_shared_intent(key, vec![1]).await.unwrap();
        if submitted {
            actor
                .advance_shared_intent(
                    &id.to_string(),
                    0,
                    SharedIntentPhase::Frozen,
                    SharedIntentPhase::Persisted,
                )
                .await
                .unwrap();
            actor
                .advance_shared_intent(
                    &id.to_string(),
                    1,
                    SharedIntentPhase::Persisted,
                    SharedIntentPhase::WrapsStaged,
                )
                .await
                .unwrap();
            actor
                .set_shared_event(&id.to_string(), 2, CoordinationEventId::from_bytes([5; 32]), vec![7])
                .await
                .unwrap();
            actor
                .advance_shared_intent(
                    &id.to_string(),
                    3,
                    SharedIntentPhase::WrapsStaged,
                    SharedIntentPhase::SubmissionStarted,
                )
                .await
                .unwrap();
        }
        let expected = if submitted {
            SharedIntentPhase::PendingUncertain
        } else {
            SharedIntentPhase::CancelledBeforeSubmission
        };
        assert_eq!(
            actor
                .cancel_shared_intent(NodeExecutionId(id))
                .await
                .unwrap(),
            Some(expected)
        );
    }
}

struct UnusedMachineSigner;

#[async_trait::async_trait]
impl aves::coordination::CoordinationSigningService for UnusedMachineSigner {
    async fn sign_machine_record(
        &self,
        _input: aves::coordination::messages::SignMachineRecordInput,
    ) -> Result<aves::coordination::messages::SignedMachineRecordOutput, aves::coordination::CoordinationError> {
        panic!("publishing actor tests do not sign machine records")
    }
}

async fn test_actor(directory: &tempfile::TempDir) -> Actor {
    apply_all_migrations(directory.path()).await.unwrap();
    let db = open_local_db(directory.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    connection
        .execute(
            "INSERT INTO projects (id, name, created_at) VALUES ('project', 'project', 0)",
            (),
        )
        .await
        .unwrap();
    let (_, requests) = mpsc::channel(1);
    let (broadcasts, _) = mpsc::channel(1);
    let (node_sender, nodes) = mpsc::channel(1);
    let (coverage_sender, coverage_events) = mpsc::channel(1);
    Actor::new(ActorParams {
        config_dir: directory.path().to_owned(),
        requests,
        broadcasts,
        services: PublishingServices {
            bus: aves::bus::BusRpcContext::unavailable(),
            ticket: ServiceReader::from_published_test_service(crate::ticket::unavailable_test_service()),
            project: ServiceReader::from_published_test_service(crate::project::unavailable_test_service()),
            signing: ServiceReader::from_published_test_service(Arc::new(UnusedMachineSigner)),
        },
        nodes,
        node_sender,
        coverage_events,
        coverage_sender,
    })
}
use crate::publishing::flow_nodes::{NodeEvent, NodeStart};
use crate::publishing::providers::{ConfiguredPusher, PushContext, PushOutcome};
use crate::publishing::types::{ItemCategory, ItemResult, OperationResult, OperationStatus};
use aves::flow::{
    FlowExecutionId, FlowId, FlowNodeId, LifecycleCorrelation, NodeExecutionId, NodeKind, NodeLifecycleResult,
};
use tokio::sync::oneshot;

struct FakePusher;

#[async_trait::async_trait]
impl ConfiguredPusher for FakePusher {
    fn provider(&self) -> &'static str {
        "test"
    }
    fn destination(&self) -> String {
        "destination".to_owned()
    }
    async fn push(&self, _: PushContext) -> PushOutcome {
        panic!("unexpected push")
    }
}

fn node_correlation() -> LifecycleCorrelation {
    LifecycleCorrelation {
        node_kind: NodeKind::parse("test").unwrap(),
        flow_id: FlowId(Uuid::new_v4()),
        flow_node_id: FlowNodeId(Uuid::new_v4()),
        flow_execution_id: FlowExecutionId(Uuid::new_v4()),
        node_execution_id: NodeExecutionId(Uuid::new_v4()),
    }
}

fn node_start(correlation: &LifecycleCorrelation) -> NodeStart {
    NodeStart {
        correlation: correlation.clone(),
        execution_root: "/test".into(),
        job: Arc::new(FakePusher),
    }
}

async fn start(actor: &mut Actor, correlation: &LifecycleCorrelation) -> NodeLifecycleResult {
    let (reply, received) = oneshot::channel();
    actor.start_node(node_start(correlation), reply).await;
    received.await.unwrap().unwrap()
}

async fn tick(actor: &mut Actor, correlation: &LifecycleCorrelation) -> NodeLifecycleResult {
    let (reply, received) = oneshot::channel();
    actor.tick_node(correlation.clone(), reply).await;
    received.await.unwrap().unwrap()
}

fn applied_outcome() -> PushOutcome {
    PushOutcome {
        status: OperationStatus::Succeeded,
        result: OperationResult {
            items: vec![ItemResult {
                item: "destination".to_owned(),
                category: ItemCategory::Applied,
                object_id: None,
                summary: None,
            }],
        },
    }
}

#[tokio::test]
async fn repeated_start_reuses_attempt_and_provenance_failure_is_unassociated() {
    let directory = tempfile::tempdir().unwrap();
    let mut actor = test_actor(&directory).await;
    let correlation = node_correlation();
    assert!(matches!(
        start(&mut actor, &correlation).await,
        NodeLifecycleResult::Running
    ));
    assert!(matches!(
        start(&mut actor, &correlation).await,
        NodeLifecycleResult::Running
    ));
    let NodeEvent::Completed {
        node_execution_id,
        outcome,
    } = actor.nodes.recv().await.unwrap()
    else {
        panic!("expected completion")
    };
    assert_eq!(outcome.result.items[0].category, ItemCategory::Denied);
    actor.complete_node(node_execution_id, outcome).await;
    let db = open_local_db(directory.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    let mut rows = connection
        .query(
            "SELECT project_id, ticket_id, status FROM publishing_operations WHERE id = ?1",
            (correlation.node_execution_id.to_string(),),
        )
        .await
        .unwrap();
    let row = rows.next().await.unwrap().unwrap();
    assert_eq!(row.get::<Option<String>>(0).unwrap(), None);
    assert_eq!(row.get::<Option<String>>(1).unwrap(), None);
    assert_eq!(row.get::<String>(2).unwrap(), "failed");
    assert!(matches!(
        tick(&mut actor, &correlation).await,
        NodeLifecycleResult::Failed { .. }
    ));
}

#[tokio::test]
async fn completion_is_persisted_before_successful_tick() {
    let directory = tempfile::tempdir().unwrap();
    let mut actor = test_actor(&directory).await;
    let correlation = node_correlation();
    start(&mut actor, &correlation).await;
    actor
        .complete_node(correlation.node_execution_id, applied_outcome())
        .await;
    let db = open_local_db(directory.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    let mut rows = connection
        .query(
            "SELECT status FROM publishing_operations WHERE id = ?1",
            (correlation.node_execution_id.to_string(),),
        )
        .await
        .unwrap();
    assert_eq!(
        rows.next()
            .await
            .unwrap()
            .unwrap()
            .get::<String>(0)
            .unwrap(),
        "succeeded"
    );
    assert!(matches!(
        tick(&mut actor, &correlation).await,
        NodeLifecycleResult::Succeeded { .. }
    ));
}

#[tokio::test]
async fn cancellation_fences_late_applied_success() {
    let directory = tempfile::tempdir().unwrap();
    let mut actor = test_actor(&directory).await;
    let correlation = node_correlation();
    start(&mut actor, &correlation).await;
    let (reply, received) = oneshot::channel();
    actor.cancel_node(correlation.clone(), reply).await;
    assert!(matches!(
        received.await.unwrap().unwrap(),
        NodeLifecycleResult::Cancelled
    ));
    actor
        .complete_node(correlation.node_execution_id, applied_outcome())
        .await;
    assert_eq!(
        actor
            .load_operation(correlation.node_execution_id)
            .await
            .unwrap()
            .unwrap()
            .status,
        OperationStatus::Uncertain
    );
    assert!(matches!(
        tick(&mut actor, &correlation).await,
        NodeLifecycleResult::Failed { .. }
    ));
}
