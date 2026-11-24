use super::PublishingRequestPayload;
use crate::ticket::ProjectId;
use uuid::Uuid;

#[test]
fn privileged_grant_operations_are_not_serializable() {
    let id = Uuid::nil();
    let project = ProjectId("project".into());
    for request in [
        PublishingRequestPayload::SetCredentialGrant {
            credential_id: id,
            project_id: project.clone(),
        },
        PublishingRequestPayload::RemoveCredentialGrant {
            credential_id: id,
            project_id: project,
        },
        PublishingRequestPayload::ListCredentialGrants {
            credential_id: None,
            project_id: None,
        },
    ] {
        assert!(serde_json::to_value(request).is_err());
    }
    for json in [
        r#"{"SetCredentialGrant":{"credential_id":"00000000-0000-0000-0000-000000000000","project_id":"project"}}"#,
        r#"{"RemoveCredentialGrant":{"credential_id":"00000000-0000-0000-0000-000000000000","project_id":"project"}}"#,
        r#"{"ListCredentialGrants":{"credential_id":null,"project_id":null}}"#,
    ] {
        assert!(serde_json::from_str::<PublishingRequestPayload>(json).is_err());
    }
}

use async_trait::async_trait;
use aves::flow::NodeKindRegistration;
use aves::runtime::ServiceReader;
use aves::utils::database::connect_database;
use linkme::distributed_slice;
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::sync::mpsc;

use super::{Actor, ActorParams};
use crate::enclave::{CredentialKind, CredentialMetadata, HttpsOrigin, publishing_credentials_test_service};
use crate::publishing::domain::PublishingServices;
use crate::publishing::flow_nodes::PublishingNodeHandle;
use crate::publishing::providers::{FactInputs, PUBLISHING_PROVIDERS, PublishingProvider, QueryContext};
use crate::publishing::types::{CredentialFact, PublishingError, UnavailableReason};
use crate::utils::{database::open_local_db, migrations::apply_all_migrations};

struct FakeProvider;

#[distributed_slice(PUBLISHING_PROVIDERS)]
static TEST_PROVIDER: &dyn PublishingProvider = &FakeProvider;

#[async_trait]
impl PublishingProvider for FakeProvider {
    fn identity(&self) -> &'static str {
        "TestProfileProvider"
    }
    fn display_name(&self) -> crate::publishing::ProviderName {
        crate::publishing::ProviderName::Other("Test provider".to_owned())
    }
    fn schema(&self) -> Value {
        json!({})
    }
    fn validate(&self, settings: &Value) -> Result<Value, PublishingError> {
        let id = settings
            .get("credential")
            .and_then(Value::as_str)
            .ok_or(PublishingError::SettingsInvalid)?;
        Uuid::parse_str(id).map_err(|_| PublishingError::SettingsInvalid)?;
        Ok(
            json!({"credential": id, "unavailable": settings.get("unavailable").and_then(Value::as_bool).unwrap_or(false)}),
        )
    }
    fn materialize(&self, settings: &Value) -> Result<Value, PublishingError> {
        Ok(settings.clone())
    }
    async fn facts(
        &self,
        settings: &Value,
        inputs: &FactInputs,
        _context: &QueryContext,
    ) -> (CredentialFact, Option<UnavailableReason>) {
        let id = Uuid::parse_str(settings["credential"].as_str().unwrap()).unwrap();
        let fact = if inputs
            .credentials
            .iter()
            .any(|credential| credential.id == id)
        {
            CredentialFact::Present {
                granted: inputs.granted.contains(&id),
                origin_matches: true,
            }
        } else {
            CredentialFact::Missing
        };
        let unavailable = settings["unavailable"]
            .as_bool()
            .unwrap()
            .then_some(UnavailableReason::SharingNotEnabled);
        (fact, unavailable)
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
    let actor = profiles_actor(&directory, vec![]).await;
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
    use crate::publishing::messages::{PublishingResponse, SharedEnvelopeLookup};
    use crate::publishing::operations::{IntentStore, SharedWrap, SharedWrapKey};
    use crate::publishing::types::SharedIntentPhase;
    use aves::coordination::{CoordinationEventId, DomainId, MachineId, ScopedPublicationKey, UserId};
    let directory = tempfile::tempdir().unwrap();
    let mut actor = profiles_actor(&directory, vec![]).await;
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
    let mut actor = profiles_actor(&directory, vec![]).await;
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
    let actor = profiles_actor(&directory, vec![]).await;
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
        panic!("publishing profile tests do not sign machine records")
    }
}

async fn profiles_actor(directory: &tempfile::TempDir, credentials: Vec<CredentialMetadata>) -> Actor {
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
            credentials: ServiceReader::from_published_test_service(publishing_credentials_test_service(credentials)),
            signing: ServiceReader::from_published_test_service(Arc::new(UnusedMachineSigner)),
        },
        nodes,
        node_sender,
        coverage_events,
        coverage_sender,
    })
}

#[tokio::test]
async fn profiles_validate_names_and_assignment_lifecycle() {
    let directory = tempfile::tempdir().unwrap();
    let actor = profiles_actor(&directory, vec![]).await;
    let id = Uuid::new_v4();
    let settings = json!({"credential": id.to_string()});
    assert!(matches!(
        actor
            .create_profile("a".into(), "unknown".into(), settings.clone())
            .await,
        Err(PublishingError::ProviderUnknown)
    ));
    assert!(matches!(
        actor
            .create_profile("a".into(), "TestProfileProvider".into(), json!({}))
            .await,
        Err(PublishingError::SettingsInvalid)
    ));
    let profile = actor
        .create_profile("a".into(), "TestProfileProvider".into(), settings.clone())
        .await
        .unwrap();
    assert!(matches!(
        actor
            .create_profile("a".into(), "TestProfileProvider".into(), settings)
            .await,
        Err(PublishingError::ProfileNameTaken)
    ));
    let project = ProjectId("project".into());
    assert!(matches!(
        actor.materialize(profile.id, project.clone()).await,
        Err(PublishingError::AssignmentMissing)
    ));
    actor
        .set_profile_projects(profile.id, vec![project.clone()])
        .await
        .unwrap();
    assert_eq!(
        actor
            .materialize(profile.id, project.clone())
            .await
            .unwrap()
            .node_kind,
        "TestProfileProvider"
    );
    actor.delete_profile(profile.id).await.unwrap();
    let db = open_local_db(directory.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    let mut rows = connection
        .query("SELECT count(*) FROM publishing_profile_projects", ())
        .await
        .unwrap();
    assert_eq!(rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(), 0);
}

#[tokio::test]
async fn grants_and_assignments_are_independent_and_facts_use_metadata() {
    let directory = tempfile::tempdir().unwrap();
    let credential = Uuid::new_v4();
    let missing = Uuid::new_v4();
    let metadata = CredentialMetadata {
        id: credential,
        display_name: "credential".into(),
        kind: CredentialKind::Https,
        origin: HttpsOrigin::parse("https://example.com").unwrap(),
        created_at: 1,
        updated_at: 2,
    };
    let actor = profiles_actor(&directory, vec![metadata]).await;
    let project = ProjectId("project".into());
    let profile = actor
        .create_profile(
            "present".into(),
            "TestProfileProvider".into(),
            json!({"credential": credential.to_string()}),
        )
        .await
        .unwrap();
    let absent = actor
        .create_profile(
            "missing".into(),
            "TestProfileProvider".into(),
            json!({"credential": missing.to_string(), "unavailable": true}),
        )
        .await
        .unwrap();
    actor
        .set_credential_grant(missing, project.clone())
        .await
        .unwrap();
    actor
        .set_credential_grant(missing, project.clone())
        .await
        .unwrap();
    assert!(
        actor
            .list_profile_projects(profile.id)
            .await
            .unwrap()
            .is_empty()
    );
    let grants = actor
        .list_credential_grants(None, Some(project.clone()))
        .await
        .unwrap();
    assert_eq!(grants.len(), 1);
    assert!(!grants[0].credential_present);
    actor
        .set_profile_projects(profile.id, vec![project.clone()])
        .await
        .unwrap();
    actor
        .set_profile_projects(absent.id, vec![project.clone()])
        .await
        .unwrap();
    let (_, facts) = actor.list_profiles(Some(project.clone())).await.unwrap();
    assert_eq!(
        facts
            .iter()
            .find(|fact| fact.profile_id == profile.id)
            .unwrap()
            .credential,
        CredentialFact::Present {
            granted: false,
            origin_matches: true
        }
    );
    let missing_fact = facts
        .iter()
        .find(|fact| fact.profile_id == absent.id)
        .unwrap();
    assert_eq!(missing_fact.credential, CredentialFact::Missing);
    assert_eq!(missing_fact.unavailable, Some(UnavailableReason::SharingNotEnabled));
    actor
        .set_credential_grant(credential, project.clone())
        .await
        .unwrap();
    let (_, facts) = actor.list_profiles(Some(project.clone())).await.unwrap();
    assert_eq!(
        facts
            .iter()
            .find(|fact| fact.profile_id == profile.id)
            .unwrap()
            .credential,
        CredentialFact::Present {
            granted: true,
            origin_matches: true
        }
    );
    actor
        .remove_credential_grant(missing, project.clone())
        .await
        .unwrap();
    assert!(
        actor
            .list_credential_grants(Some(missing), None)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(actor.list_profile_projects(absent.id).await.unwrap(), vec![project]);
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
    fn credential(&self) -> Option<(Uuid, HttpsOrigin)> {
        None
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
        node_configuration: json!({}),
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
    let mut actor = profiles_actor(&directory, vec![]).await;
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
    let mut actor = profiles_actor(&directory, vec![]).await;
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
    let mut actor = profiles_actor(&directory, vec![]).await;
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

// Workshop publication pin coverage.
#[tokio::test]
async fn outcome_records_only_exact_trusted_pin_matches() {
    use crate::publishing::operations::record_workshop_pin;
    use crate::ticket::{PublicationPin, TicketId};

    let directory = tempfile::tempdir().unwrap();
    let mut actor = profiles_actor(&directory, vec![]).await;
    let database = open_local_db(directory.path()).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    let pin = PublicationPin {
        adoption_id: Uuid::new_v4(),
        work_item_id: Uuid::new_v4(),
        revision: 1,
        destination: "destination".into(),
        node_kind: "test".into(),
        node_configuration: json!({}),
    };
    for (case, expected) in [
        (0, Some(true)),
        (1, Some(false)),
        (2, None),
        (3, Some(false)),
        (4, Some(false)),
    ] {
        let correlation = node_correlation();
        let mut start = node_start(&correlation);
        if case == 1 {
            start.node_configuration = json!({"changed": true});
        }
        let mut candidate = pin.clone();
        if case == 3 {
            candidate.node_kind = "other".into();
        }
        if case == 4 {
            candidate.destination = "other".into();
        }
        connection.execute(
            "INSERT INTO publishing_operations (id, flow_id, flow_node_id, flow_execution_id, ticket_id, provider, destination, status, started_at) VALUES (?1, ?2, ?3, ?4, 'ticket', 'test', 'destination', 'running', 0)",
            (correlation.node_execution_id.to_string(), correlation.flow_id.to_string(), correlation.flow_node_id.to_string(), correlation.flow_execution_id.to_string()),
        ).await.unwrap();
        record_workshop_pin(directory.path(), &start, (case != 2).then_some(&candidate))
            .await
            .unwrap();
        let records = actor
            .list_outcomes(TicketId("ticket".into()))
            .await
            .unwrap();
        let record = records
            .iter()
            .find(|record| record.id == correlation.node_execution_id.0)
            .unwrap();
        assert_eq!(record.workshop_pin_matched, expected);
        assert_eq!(record.workshop_pin_json.as_ref(), (case != 2).then_some(&candidate));
    }
}
