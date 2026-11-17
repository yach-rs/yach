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

use aves::flow::NodeKindRegistration;
use aves::runtime::ServiceReader;
use aves::utils::database::connect_database;
use linkme::distributed_slice;
use serde_json::{Value, json};
use std::sync::Arc;
use tokio::sync::mpsc;

use super::Actor;
use crate::enclave::{CredentialKind, CredentialMetadata, HttpsOrigin, publishing_credentials_test_service};
use crate::publishing::domain::PublishingServices;
use crate::publishing::flow_nodes::PublishingNodeHandle;
use crate::publishing::providers::{FactInputs, PUBLISHING_PROVIDERS, PublishingProvider};
use crate::publishing::types::{CredentialFact, PublishingError, UnavailableReason};
use crate::utils::{database::open_local_db, migrations::apply_all_migrations};

struct FakeProvider;

#[distributed_slice(PUBLISHING_PROVIDERS)]
static TEST_PROVIDER: &dyn PublishingProvider = &FakeProvider;

impl PublishingProvider for FakeProvider {
    fn identity(&self) -> &'static str {
        "TestProfileProvider"
    }
    fn display_name(&self) -> &'static str {
        "Test provider"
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
    fn facts(&self, settings: &Value, inputs: &FactInputs) -> (CredentialFact, Option<UnavailableReason>) {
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
            .then_some(UnavailableReason::ProjectChainUnavailable);
        (fact, unavailable)
    }
    fn registration(&self, _: PublishingNodeHandle) -> NodeKindRegistration {
        unreachable!()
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
    Actor::new(
        directory.path().to_owned(),
        requests,
        broadcasts,
        PublishingServices {
            ticket: ServiceReader::from_published_test_service(crate::ticket::unavailable_test_service()),
            project: ServiceReader::from_published_test_service(crate::project::unavailable_test_service()),
            credentials: ServiceReader::from_published_test_service(publishing_credentials_test_service(credentials)),
        },
        nodes,
        node_sender,
    )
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
    assert_eq!(
        missing_fact.unavailable,
        Some(UnavailableReason::ProjectChainUnavailable)
    );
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
            .active
            .get(&correlation.node_execution_id)
            .unwrap()
            .done
            .as_ref()
            .unwrap()
            .status,
        OperationStatus::Uncertain
    );
    assert!(matches!(
        tick(&mut actor, &correlation).await,
        NodeLifecycleResult::Failed { .. }
    ));
}
