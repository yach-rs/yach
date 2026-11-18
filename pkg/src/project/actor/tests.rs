use std::any::TypeId;
use std::time::Duration;

use aves::auth::Jwt;
use aves::bus::BusRpcContext;
use aves::config::{ConfigDomain, ConfigRequest, ConfigRequestPayload, ConfigResponse};
use aves::flow::{
    AgentNodeConfig, FlowDefinition, FlowGraphAst, FlowId, FlowNode, FlowNodeId, GraphNode, NodeConstraints,
    NodeDataSpace, NodeKind,
};
use aves::runtime::ServiceReader;
use aves::utils::database::connect_database;
use aves::utils::test_support::MockBus;
use jj_lib::config::{ConfigLayer, ConfigSource, StackedConfig};
use jj_lib::settings::UserSettings;
use serde_json::json;
use tempfile::TempDir;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinSet;
use tokio::time::timeout;
use uuid::Uuid;

use super::Actor;
use crate::project::ProjectBroadcast;
use crate::project::handle::notify_scheduled_projects;
use crate::project::{ProjectDomain, ProjectRequest, ProjectRequestPayload};
use crate::utils::{database::open_local_db, migrations::apply_all_migrations};

#[test]
fn publication_context_request_is_privileged() {
    let request = ProjectRequestPayload::ReadPublicationContext {
        flow_id: FlowId(Uuid::nil()),
        execution_id: aves::flow::FlowExecutionId(Uuid::nil()),
        execution_root: "/execution".into(),
        project_id: crate::ticket::ProjectId("project-1".into()),
    };
    assert!(serde_json::to_string(&request).is_err());
}

#[tokio::test]
async fn publication_context_checks_owner_project_binding_and_mount() {
    use crate::project::ProjectError;
    use crate::project::workspace::{
        HandedOverProjectRoot, RootStore, WorkspaceCancelMode, WorkspaceIntent, WorkspaceIntentSource, WorkspaceOwner,
        WorkspaceOwnerKind,
    };
    use crate::ticket::ProjectId;
    use aves::flow::FlowExecutionId;

    let temp = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let root = temp.path().join("repository");
    let mount = temp.path().join("execution");
    std::fs::create_dir(&root).unwrap();
    std::fs::create_dir(&mount).unwrap();
    gix::init(&root).unwrap();
    let root = std::fs::canonicalize(root).unwrap();
    let mount = std::fs::canonicalize(mount).unwrap();
    let db = open_local_db(temp.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    connection
        .execute(
            "INSERT INTO projects (id, name, created_at) VALUES ('project-1', 'Project', 1)",
            (),
        )
        .await
        .unwrap();
    connection
        .execute(
            "INSERT INTO project_local_bindings (project_id, root_path) VALUES ('project-1', ?1)",
            (root.to_str().unwrap(),),
        )
        .await
        .unwrap();
    let flow_id = FlowId(Uuid::new_v4());
    let execution_id = FlowExecutionId(Uuid::new_v4());
    let mut intent = WorkspaceIntent {
        flow_id,
        project_id: Some(ProjectId("project-1".into())),
        source: WorkspaceIntentSource::Project {
            root: HandedOverProjectRoot::new(&root).unwrap(),
        },
        scope: None,
        agent_identity: None,
        team: None,
        cancel_mode: WorkspaceCancelMode::Discard,
        owner: Some(WorkspaceOwner {
            kind: WorkspaceOwnerKind::Publication,
            reference: flow_id.to_string(),
        }),
        controller: None,
        review_parent: None,
    };
    WorkspaceIntent::save(temp.path(), intent.clone())
        .await
        .unwrap();
    let record = RootStore::record(flow_id, execution_id, &root, &mount, None, "commit".into(), false).unwrap();
    RootStore::new(temp.path()).save(&record).await.unwrap();
    let (sender, _bus) = MockBus::new(4);
    let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned()));
    let (_request_sender, requests) = mpsc::channel(4);
    let (broadcasts, _events) = mpsc::channel(4);
    let actor = Actor::new(
        temp.path().to_path_buf(),
        fixture_settings(),
        requests,
        broadcasts,
        ServiceReader::from_published_test_service(crate::ticket::unavailable_test_service()),
        context,
    );
    let project = ProjectId("project-1".into());
    let result = actor
        .read_publication_context(flow_id, execution_id, mount.clone(), project.clone())
        .await
        .unwrap();
    assert_eq!(result.repository_path, root);
    assert_eq!(result.project_id, project);
    assert!(matches!(
        actor
            .read_publication_context(flow_id, execution_id, root.clone(), project.clone())
            .await,
        Err(ProjectError::PublicationMountMismatch)
    ));
    assert!(matches!(
        actor
            .read_publication_context(flow_id, execution_id, mount.clone(), ProjectId("other".into()))
            .await,
        Err(ProjectError::PublicationProjectMismatch)
    ));
    intent.owner.as_mut().unwrap().kind = WorkspaceOwnerKind::TicketStage;
    WorkspaceIntent::save(temp.path(), intent).await.unwrap();
    assert!(matches!(
        actor
            .read_publication_context(flow_id, execution_id, mount.clone(), project.clone())
            .await,
        Err(ProjectError::PublicationOwnerMismatch)
    ));
    connection
        .execute("DELETE FROM project_local_bindings WHERE project_id = 'project-1'", ())
        .await
        .unwrap();
    let mut intent = WorkspaceIntent::load(temp.path(), flow_id)
        .await
        .unwrap()
        .unwrap();
    intent.owner.as_mut().unwrap().kind = WorkspaceOwnerKind::Publication;
    WorkspaceIntent::save(temp.path(), intent).await.unwrap();
    assert!(matches!(
        actor
            .read_publication_context(flow_id, execution_id, mount, project)
            .await,
        Err(ProjectError::PublicationBindingMissing)
    ));
}

fn adoption_definition(flow_id: FlowId) -> FlowDefinition {
    FlowDefinition {
        flow_id,
        name: "task".into(),
        revision: 1,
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

#[test]
fn task_adoption_rejects_a_different_authenticated_controller() {
    use crate::project::domain::authorize_project_request;
    use aves::auth::{AuthProjection, MachineIssuerId};
    let controller = MachineIssuerId::from(iroh::SecretKey::from_bytes(&[1; 32]).public());
    let issuer = MachineIssuerId::from(iroh::SecretKey::from_bytes(&[2; 32]).public());
    let task_id = FlowId(Uuid::from_u128(1));
    let request = ProjectRequestPayload::AdoptProjectTask {
        controller,
        project_id: "project-1".into(),
        task_id,
        definition: adoption_definition(task_id),
        schedule: "* * * * *".into(),
        next_fire_at: None,
        last_fired_at: None,
        fence_generation: 1,
    };
    assert!(matches!(
        authorize_project_request(&request, &AuthProjection::new(issuer, "fixture".into(), Vec::new())),
        Err(crate::project::ProjectError::PeerIdentityMismatch)
    ));
}

#[tokio::test]
async fn task_adoption_rejects_stale_and_replays_completed_generation() {
    use crate::project::ProjectError;
    use crate::project::messages::ProjectResponse;
    use crate::project::workspace::HandedOverProjectRoot;
    let temp = TempDir::new().unwrap();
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
    let task_id = FlowId(Uuid::from_u128(1));
    connection.execute("INSERT INTO project_tasks (flow_id, project_id, name, schedule, trigger_id, fence_generation, adopt_state) VALUES (?1, 'project-1', 'task', '* * * * *', ?2, 3, 'done')",
        (task_id.to_string(), Uuid::new_v4().to_string())).await.unwrap();
    let (sender, _bus) = MockBus::new(4);
    let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned()));
    let root = HandedOverProjectRoot::new(temp.path()).unwrap();
    let stale = super::super::tasks::adopt_project_task(
        temp.path(),
        &context,
        "project-1",
        super::super::tasks::Adoption {
            task_id,
            definition: adoption_definition(task_id),
            schedule: "* * * * *".into(),
            next_fire_at: None,
            last_fired_at: None,
            fence_generation: 2,
            root: root.clone(),
        },
    )
    .await;
    assert!(matches!(stale, Err(ProjectError::StaleTaskGeneration)));
    let replay = super::super::tasks::adopt_project_task(
        temp.path(),
        &context,
        "project-1",
        super::super::tasks::Adoption {
            task_id,
            definition: adoption_definition(task_id),
            schedule: "* * * * *".into(),
            next_fire_at: None,
            last_fired_at: None,
            fence_generation: 3,
            root,
        },
    )
    .await;
    assert!(matches!(replay, Ok(ProjectResponse::TaskAdopted)));
}

#[cfg(unix)]
#[test]
fn handed_over_root_rejects_a_symlink_to_a_repository() {
    let directory = TempDir::new().unwrap();
    let repository = directory.path().join("repository");
    std::fs::create_dir(&repository).unwrap();
    gix::init(&repository).unwrap();
    let link = directory.path().join("link");
    std::os::unix::fs::symlink(&repository, &link).unwrap();
    assert!(matches!(
        crate::project::types::HandedOverProjectRoot::validate(&link),
        Err(crate::project::ProjectError::InvalidRoot)
    ));
}

#[test]
fn delegated_control_rejects_a_different_authenticated_controller() {
    use crate::project::domain::authorize_project_request;
    use crate::project::messages::LandingOutcome;
    use aves::auth::{AuthProjection, MachineIssuerId};
    let controller = MachineIssuerId::from(iroh::SecretKey::from_bytes(&[1; 32]).public());
    let issuer = MachineIssuerId::from(iroh::SecretKey::from_bytes(&[2; 32]).public());
    let projection = AuthProjection::new(issuer, "fixture".into(), Vec::new());
    let id = Uuid::from_u128(1);
    for request in [
        ProjectRequestPayload::ReadDelegation {
            controller: controller.clone(),
            delegation_id: id,
        },
        ProjectRequestPayload::InterruptDelegation {
            controller: controller.clone(),
            delegation_id: id,
        },
        ProjectRequestPayload::LandDelegation {
            controller: controller.clone(),
            delegation_id: id,
            decision: LandingOutcome::Accepted,
        },
    ] {
        assert!(matches!(
            authorize_project_request(&request, &projection),
            Err(crate::project::ProjectError::PeerIdentityMismatch)
        ));
    }
}

#[test]
fn pairing_bundle_rejects_requester_and_machine_key_mismatches() {
    use crate::project::domain::authorize_project_request;
    use aves::auth::{AuthProjection, MachineIssuerId};
    use aves::coordination::PublicKey;
    let issuer_key = iroh::SecretKey::from_bytes(&[1; 32]).public();
    let other_key = iroh::SecretKey::from_bytes(&[2; 32]).public();
    let issuer = MachineIssuerId::from(issuer_key);
    let other = MachineIssuerId::from(other_key);
    let projection = AuthProjection::new(issuer.clone(), "fixture".into(), Vec::new());
    let key = PublicKey(*issuer_key.as_bytes());
    let other_public = PublicKey(*other_key.as_bytes());
    let mismatch = ProjectRequestPayload::ReadPairingBundle {
        requester: other,
        machine_key: key,
        encryption_key: key,
        sonya_key: key,
    };
    assert!(matches!(
        authorize_project_request(&mismatch, &projection),
        Err(crate::project::ProjectError::PeerIdentityMismatch)
    ));
    let mismatch = ProjectRequestPayload::ReadPairingBundle {
        requester: issuer,
        machine_key: other_public,
        encryption_key: other_public,
        sonya_key: key,
    };
    assert!(matches!(
        authorize_project_request(&mismatch, &projection),
        Err(crate::project::ProjectError::PeerIdentityMismatch)
    ));
}

#[test]
fn shared_project_serialization_omits_machine_local_binding() {
    let project = crate::project::Project {
        id: "project-1".into(),
        name: "Project".into(),
        local_binding: Some(crate::project::types::ProjectLocalBinding {
            root: Some("/private/root".into()),
        }),
        created_at: 1,
        machine_kind: crate::project::ProjectMachineKind::UserRepository,
    };
    let value = serde_json::to_value(&project).unwrap();
    assert!(value.get("localBinding").is_none());
    assert!(!value.to_string().contains("/private/root"));
    let decoded: crate::project::Project = serde_json::from_value(value).unwrap();
    assert!(decoded.local_binding.is_none());
    assert!(matches!(
        decoded.local_root(),
        Err(crate::project::ProjectError::LocalRootMissing)
    ));
}

#[tokio::test]
async fn scheduled_projects_are_notified_once_per_project_with_tasks() {
    let temp = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let database = open_local_db(temp.path()).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    connection
        .execute(
            "INSERT INTO projects (id, name, created_at) VALUES (?1, ?2, ?3)",
            ("project-1", "Project", 1_i64),
        )
        .await
        .unwrap();
    connection
        .execute(
            "INSERT INTO project_local_bindings (project_id, root_path) VALUES (?1, ?2)",
            ("project-1", "/tmp/yach-project-1"),
        )
        .await
        .unwrap();
    connection
        .execute(
            "INSERT INTO project_tasks (flow_id, project_id, name, schedule, trigger_id) VALUES (?1, ?2, ?3, ?4, ?5)",
            (
                Uuid::new_v4().to_string(),
                "project-1",
                "nightly",
                "0 0 * * *",
                Uuid::new_v4().to_string(),
            ),
        )
        .await
        .unwrap();
    let (sender, mut receiver) = mpsc::channel(4);
    assert!(notify_scheduled_projects(temp.path(), &sender).await);
    assert!(
        matches!(receiver.try_recv(), Ok(ProjectBroadcast::ProjectChanged { project_id }) if project_id == "project-1")
    );
    assert!(receiver.try_recv().is_err());
}

fn fixture_settings() -> UserSettings {
    let mut user = ConfigLayer::empty(ConfigSource::User);
    user.set_value("user.name", "Fixture").unwrap();
    user.set_value("user.email", "fixture@example.invalid")
        .unwrap();
    let mut config = StackedConfig::with_defaults();
    config.add_layer(user);
    UserSettings::from_config(config).unwrap()
}

#[tokio::test]
async fn binding_checks_recorded_commit_ancestry_and_preserves_the_candidate() {
    use crate::project::ProjectError;
    let temp = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let root = temp.path().join("candidate");
    std::fs::create_dir(&root).unwrap();
    let repo = gix::init(&root).unwrap();
    let tree = gix::ObjectId::empty_tree(repo.object_hash());
    let signature = gix::actor::SignatureRef {
        name: "Fixture".into(),
        email: "fixture@example.invalid".into(),
        time: "0 +0000",
    };
    let base = repo
        .commit_as(
            signature,
            signature,
            "HEAD",
            "base",
            tree,
            std::iter::empty::<gix::ObjectId>(),
        )
        .unwrap()
        .detach();
    let unrelated = repo
        .commit_as(
            signature,
            signature,
            "refs/heads/unrelated",
            "unrelated",
            tree,
            std::iter::empty::<gix::ObjectId>(),
        )
        .unwrap()
        .detach();
    let head = repo
        .commit_as(signature, signature, "HEAD", "child", tree, std::iter::once(base))
        .unwrap()
        .detach();
    let before_head = std::fs::read(root.join(".git/HEAD")).unwrap();
    let db = open_local_db(temp.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    for id in ["ancestor", "divergent", "null"] {
        connection
            .execute("INSERT INTO projects (id, name, created_at) VALUES (?1, ?1, 1)", (id,))
            .await
            .unwrap();
    }
    for (id, commit) in [("ancestor", base), ("divergent", unrelated)] {
        connection
            .execute(
                "INSERT INTO project_local_bindings (project_id, known_base_commit) VALUES (?1, ?2)",
                (id, commit.to_string()),
            )
            .await
            .unwrap();
    }
    let (sender, _bus) = MockBus::new(4);
    let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned()));
    let (_request_sender, requests) = mpsc::channel(4);
    let (broadcasts, _events) = mpsc::channel(4);
    let actor = Actor::new(
        temp.path().to_path_buf(),
        fixture_settings(),
        requests,
        broadcasts,
        ServiceReader::from_published_test_service(crate::ticket::unavailable_test_service()),
        context,
    );
    assert!(
        actor
            .bind_project_root("ancestor".into(), Some(&root))
            .await
            .is_ok()
    );
    assert!(matches!(
        actor
            .bind_project_root("divergent".into(), Some(&root))
            .await,
        Err(ProjectError::RootDivergent)
    ));
    assert!(
        actor
            .bind_project_root("null".into(), Some(&root))
            .await
            .is_ok()
    );
    assert_eq!(std::fs::read(root.join(".git/HEAD")).unwrap(), before_head);
    assert_eq!(gix::open(&root).unwrap().head_id().unwrap().detach(), head);
    assert!(!root.join(".git/index").exists());
}

#[tokio::test]
async fn empty_folder_checkout_uses_latest_landed_stage() {
    use gix::object::tree::EntryKind;
    let temp = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let store = crate::project::transfer::store_path(temp.path());
    std::fs::create_dir_all(&store).unwrap();
    let repo = gix::init_bare(&store).unwrap();
    let blob = repo.write_blob(b"landed work\n").unwrap().detach();
    let mut tree = repo
        .edit_tree(gix::ObjectId::empty_tree(repo.object_hash()))
        .unwrap();
    tree.upsert("result.txt", EntryKind::Blob, blob).unwrap();
    let tree = tree.write().unwrap().detach();
    let signature = gix::actor::SignatureRef {
        name: "Fixture".into(),
        email: "fixture@example.invalid".into(),
        time: "0 +0000",
    };
    let commit = repo
        .commit_as(
            signature,
            signature,
            "refs/heads/yach/ticket-1/1",
            "landed",
            tree,
            std::iter::empty::<gix::ObjectId>(),
        )
        .unwrap()
        .detach();
    drop(repo);
    let db = open_local_db(temp.path()).await.unwrap();
    let connection = connect_database(&db).await.unwrap();
    connection
        .execute(
            "INSERT INTO projects (id, name, created_at) VALUES ('project-1', 'Project', 1)",
            (),
        )
        .await
        .unwrap();
    let record =
        json!({"capture": {"Captured": {"stage_ref": "yach/ticket-1/1"}}, "work": {"state": commit.to_string()}})
            .to_string();
    connection.execute("INSERT INTO job_records (execution_id, flow_id, record_location, landing_marker, landed_at, landing_decision, landing_phase, captured_project_id, captured_stage_number, landing_record_json) VALUES ('execution', 'flow', '', 1, 1, 'accepted', 'done', 'project-1', 1, ?1)", (record,)).await.unwrap();
    let destination = temp.path().join("destination");
    std::fs::create_dir(&destination).unwrap();
    let (sender, _bus) = MockBus::new(4);
    let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned()));
    let (_request_sender, requests) = mpsc::channel(4);
    let (broadcasts, _events) = mpsc::channel(4);
    let actor = Actor::new(
        temp.path().to_path_buf(),
        fixture_settings(),
        requests,
        broadcasts,
        ServiceReader::from_published_test_service(crate::ticket::unavailable_test_service()),
        context,
    );
    actor
        .bind_project_root("project-1".into(), Some(&destination))
        .await
        .unwrap();
    assert_eq!(std::fs::read(destination.join("result.txt")).unwrap(), b"landed work\n");
    assert_eq!(gix::open(&destination).unwrap().head_id().unwrap().detach(), commit);
    assert_eq!(
        actor
            .load_project("project-1")
            .await
            .unwrap()
            .unwrap()
            .local_root()
            .unwrap(),
        destination.canonicalize().unwrap()
    );
}

#[tokio::test]
async fn empty_folder_without_landed_stage_is_not_modified() {
    use crate::project::ProjectError;
    let temp = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let db = open_local_db(temp.path()).await.unwrap();
    connect_database(&db)
        .await
        .unwrap()
        .execute(
            "INSERT INTO projects (id, name, created_at) VALUES ('project-1', 'Project', 1)",
            (),
        )
        .await
        .unwrap();
    let destination = temp.path().join("destination");
    std::fs::create_dir(&destination).unwrap();
    let (sender, _bus) = MockBus::new(4);
    let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned()));
    let (_request_sender, requests) = mpsc::channel(4);
    let (broadcasts, _events) = mpsc::channel(4);
    let actor = Actor::new(
        temp.path().to_path_buf(),
        fixture_settings(),
        requests,
        broadcasts,
        ServiceReader::from_published_test_service(crate::ticket::unavailable_test_service()),
        context,
    );
    assert!(matches!(
        actor
            .bind_project_root("project-1".into(), Some(&destination))
            .await,
        Err(ProjectError::NothingToCheckOut)
    ));
    assert!(std::fs::read_dir(&destination).unwrap().next().is_none());
}

#[tokio::test]
async fn pack_request_checks_grant_and_wants_before_project_binding() {
    use crate::project::ProjectError;
    use crate::project::delegation::{DelegationManifest, TransferGrant, create};
    use aves::auth::MachineIssuerId;

    let temp = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let recipient = MachineIssuerId::from(iroh::SecretKey::from_bytes(&[3; 32]).public());
    let other = MachineIssuerId::from(iroh::SecretKey::from_bytes(&[4; 32]).public());
    let flow_id = FlowId(Uuid::from_u128(1));
    let delegation_id = Uuid::from_u128(2);
    let transfer_id = Uuid::from_u128(3);
    let definition = FlowDefinition {
        flow_id,
        name: "child".into(),
        revision: 1,
        graph: serde_json::from_value(json!({"version": 1, "root": {"type": "Leaf", "node": {
            "node_kind": "EchoNode", "id": Uuid::from_u128(4), "label": "echo",
            "constraints": {"runtime": {}, "capabilities": []},
            "data_space": {"code_paths": [], "state_paths": []},
            "configuration": {}, "inputs": [], "outputs": []
        }}}))
        .unwrap(),
        blackboard_defaults: json!({}),
        editor_metadata: json!({}),
        automatic_enabled: true,
        workspace_mappings: Vec::new(),
    };
    let manifest = DelegationManifest {
        project_id: "missing-project".into(),
        controller: other.clone(),
        executor: recipient.clone(),
        flow_id,
        base_commit: "a".repeat(40),
        definition,
        interactive_launch: None,
        interactive_subject: None,
        session_name: None,
        transfer_grants: vec![TransferGrant {
            transfer_id,
            requester: recipient.clone(),
            authorized_wants: vec!["b".repeat(40)],
        }],
    };
    create(temp.path(), delegation_id, &manifest).await.unwrap();
    let (sender, _bus) = MockBus::new(4);
    let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned()));
    let (_request_sender, requests) = mpsc::channel(4);
    let (broadcasts, _events) = mpsc::channel(4);
    let actor = Actor::new(
        temp.path().to_path_buf(),
        fixture_settings(),
        requests,
        broadcasts,
        ServiceReader::from_published_test_service(crate::ticket::unavailable_test_service()),
        context,
    );

    assert!(matches!(
        actor
            .fetch_repository_pack(delegation_id, transfer_id, other, vec!["b".repeat(40)], vec![])
            .await,
        Err(ProjectError::TaskDataInvalid)
    ));
    assert!(matches!(
        actor
            .fetch_repository_pack(
                delegation_id,
                transfer_id,
                recipient.clone(),
                vec!["c".repeat(40)],
                vec![]
            )
            .await,
        Err(ProjectError::TaskDataInvalid)
    ));
    assert!(matches!(
        actor
            .fetch_repository_pack(delegation_id, transfer_id, recipient, vec!["b".repeat(40)], vec![])
            .await,
        Err(ProjectError::NotFound)
    ));
}

#[tokio::test]
async fn execution_listing_keeps_discarded_incomplete_and_expired_rows_scoped_to_project() {
    let temp = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let database = open_local_db(temp.path()).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    for (id, root) in [("project-1", "/fixture/project-1"), ("project-2", "/fixture/project-2")] {
        connection
            .execute("INSERT INTO projects (id, name, created_at) VALUES (?1, ?1, 1)", (id,))
            .await
            .unwrap();
        connection
            .execute(
                "INSERT INTO project_local_bindings (project_id, root_path) VALUES (?1, ?2)",
                (id, root),
            )
            .await
            .unwrap();
    }
    let flow = Uuid::new_v4().to_string();
    let other_flow = Uuid::new_v4().to_string();
    for (id, project) in [(&flow, "project-1"), (&other_flow, "project-2")] {
        connection
            .execute(
                "INSERT INTO workspace_intents (flow_id, project_root, project_id) VALUES (?1, '/fixture', ?2)",
                (id.as_str(), project),
            )
            .await
            .unwrap();
    }
    let discarded = Uuid::new_v4().to_string();
    let incomplete = Uuid::new_v4().to_string();
    let other = Uuid::new_v4().to_string();
    connection.execute(
        "INSERT INTO job_records (execution_id, flow_id, record_location, landing_marker, landing_decision, discard_retention_deadline, captured_project_id, captured_ticket_id, captured_stage_number) VALUES (?1, ?2, '', 1, 'discarded', 1, 'project-1', 'ticket-1', 1)",
        (discarded.as_str(), flow.as_str()),
    ).await.unwrap();
    connection
        .execute(
            "INSERT INTO job_records (execution_id, flow_id, record_location, landing_marker) VALUES (?1, ?2, '', 0)",
            (incomplete.as_str(), flow.as_str()),
        )
        .await
        .unwrap();
    connection
        .execute(
            "INSERT INTO job_records (execution_id, flow_id, record_location, landing_marker) VALUES (?1, ?2, '', 1)",
            (other.as_str(), other_flow.as_str()),
        )
        .await
        .unwrap();
    connection
        .execute("DELETE FROM project_local_bindings WHERE project_id = 'project-1'", ())
        .await
        .unwrap();
    let (sender, mut bus) = MockBus::new(4);
    let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned()));
    let (_request_sender, requests) = mpsc::channel(4);
    let (broadcasts, _broadcast_events) = mpsc::channel(4);
    let actor = Actor::new(
        temp.path().to_path_buf(),
        fixture_settings(),
        requests,
        broadcasts,
        ServiceReader::from_published_test_service(crate::ticket::unavailable_test_service()),
        context,
    );
    let (listed, ()) = tokio::join!(
        actor.list_execution_records("project-1".into()),
        respond_record_machine_status(&mut bus)
    );
    let super::ProjectResponse::ExecutionRecordsListed { records, .. } = listed.unwrap() else {
        panic!("wrong response");
    };
    assert_eq!(records.len(), 2);
    let discarded = records
        .iter()
        .find(|record| record.execution_id.to_string() == discarded)
        .unwrap();
    assert!(discarded.complete);
    assert!(matches!(
        discarded.disposition,
        Some(crate::project::ExecutionDisposition::Discarded)
    ));
    assert_eq!(discarded.retention_deadline, Some(1));
    assert!(
        records
            .iter()
            .any(|record| record.execution_id.to_string() == incomplete && !record.complete)
    );
    let flow_id = discarded.flow_id;
    let execution_id = discarded.execution_id;
    assert!(matches!(
        actor.open_execution_record("project-1".into(), flow_id, execution_id).await,
        Err(crate::project::ProjectError::Workspace(error))
            if matches!(*error, crate::project::workspace::WorkspaceError::RecordExpired)
    ));
    assert!(matches!(
        actor.open_execution_record("project-2".into(), flow_id, execution_id).await,
        Err(crate::project::ProjectError::Workspace(error))
            if matches!(*error, crate::project::workspace::WorkspaceError::RecordUnavailable(_))
    ));
    connection
        .execute("DELETE FROM workspace_intents WHERE flow_id = ?1", (flow.as_str(),))
        .await
        .unwrap();
    let (listed, ()) = tokio::join!(
        actor.list_execution_records("project-1".into()),
        respond_record_machine_status(&mut bus)
    );
    let super::ProjectResponse::ExecutionRecordsListed { records, .. } = listed.unwrap() else {
        panic!("wrong response");
    };
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].execution_id, execution_id);
    assert!(matches!(
        actor.list_execution_records("missing".into()).await,
        Err(crate::project::ProjectError::NotFound)
    ));
}

async fn respond_record_machine_status(bus: &mut MockBus) {
    use aves::auth::MachineIssuerId;
    use aves::machine::messages::{MachineRequest, MachineRequestPayload, MachineResponse};
    use aves::machine::{MachineDomain, MachineInventory, MachineRecord, MachineStatus, OnlineState, PeerAvailability};
    let machine = MachineIssuerId::from(iroh::SecretKey::from_bytes(&[7; 32]).public());
    let request = bus
        .expect_request::<MachineDomain, MachineRequest>(std::time::Duration::from_secs(5))
        .await;
    assert!(matches!(request.payload, MachineRequestPayload::ReadMachineStatus {}));
    request
        .reply_to
        .send(Ok(MachineResponse::MachineStatus {
            status: MachineStatus {
                inventory: MachineInventory {
                    local: MachineRecord {
                        machine_key: machine.to_string(),
                        name: "fixture".into(),
                    },
                },
                transport_identity: machine,
                peers: PeerAvailability {
                    admitted_remote_machines: Vec::new(),
                    online: OnlineState::Unavailable,
                },
            },
        }))
        .unwrap();
}

/// Regression: AttachProjectTask must return from handle_message while its composed
/// permission self-read is pending on the Project loop, and the loop must still serve it.
#[tokio::test]
async fn attach_returns_while_self_read_is_pending_and_loop_keeps_serving() {
    let temp = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let project_root = temp.path().join("project");
    std::fs::create_dir(&project_root).unwrap();
    {
        let database = open_local_db(temp.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        connection
            .execute(
                "INSERT INTO projects (id, name, created_at) VALUES (?1, ?2, ?3)",
                ("project-1", "Project", 1_i64),
            )
            .await
            .unwrap();
        connection
            .execute(
                "INSERT INTO project_local_bindings (project_id, root_path) VALUES (?1, ?2)",
                ("project-1", project_root.to_str().unwrap()),
            )
            .await
            .unwrap();
        connection
            .execute("INSERT INTO permission_sets VALUES ('writer', 'writer', 0, 0)", ())
            .await
            .unwrap();
        connection
            .execute(
                "INSERT INTO capability_assignments VALUES ('project-1', 'agent', 'fixture-agent', 'writer')",
                (),
            )
            .await
            .unwrap();
    }

    let (sender, mut bus) = MockBus::new(8);
    let context = BusRpcContext::authenticated(sender, Jwt::from_opaque("test-jwt".to_owned()));
    let (_request_sender, requests) = mpsc::channel(8);
    let (broadcasts, _broadcast_events) = mpsc::channel(8);
    let mut actor = Actor::new(
        temp.path().to_path_buf(),
        fixture_settings(),
        requests,
        broadcasts,
        ServiceReader::from_published_test_service(crate::ticket::unavailable_test_service()),
        context,
    );

    let agent = AgentNodeConfig {
        session_name: None,
        provider_name: "fixture-provider".to_owned(),
        agent_name: "fixture-agent".to_owned(),
        prompt: "Summarize the repository".to_owned(),
        max_turns: Some(1),
        max_tool_calls: Some(0),
        max_duration_secs: Some(60),
        config_overrides: Default::default(),
        launch_config: None,
        application_mcp_enabled: false,
        workspace: None,
    };
    let node = FlowNode {
        id: FlowNodeId(Uuid::new_v4()),
        label: "Agent".to_owned(),
        constraints: NodeConstraints::default(),
        data_space: NodeDataSpace::default(),
        inputs: Vec::new(),
        outputs: Vec::new(),
        node_kind: NodeKind::parse("AgentNode").unwrap(),
        configuration: serde_json::to_value(agent).unwrap(),
    };
    let definition = FlowDefinition {
        flow_id: FlowId(Uuid::new_v4()),
        name: "nightly".to_owned(),
        revision: 1,
        graph: FlowGraphAst {
            version: 1,
            root: GraphNode::Leaf { node: Box::new(node) },
        },
        blackboard_defaults: json!({}),
        editor_metadata: json!({}),
        automatic_enabled: false,
        workspace_mappings: Vec::new(),
    };

    let (attach_reply, _attach_result) = oneshot::channel();
    let attach = ProjectRequest {
        payload: ProjectRequestPayload::AttachProjectTask {
            project_id: "project-1".to_owned(),
            name: "nightly".to_owned(),
            schedule: "0 0 * * *".to_owned(),
            definition,
        },
        reply_to: attach_reply,
    };
    let mut captures = JoinSet::new();
    let mut reads = JoinSet::new();
    let mut attaches = JoinSet::new();
    timeout(
        Duration::from_secs(5),
        actor.handle_message(attach, &mut captures, &mut reads, &mut attaches),
    )
    .await
    .expect("attach must return before its self-read is served by the loop");
    assert_eq!(attaches.len(), 1);

    let self_request = timeout(Duration::from_secs(5), async {
        loop {
            let envelope = bus
                .recv_request()
                .await
                .expect("bus stays open while the attach runs");
            if envelope.test_target() == TypeId::of::<ProjectDomain>() {
                break envelope;
            }
            assert!(
                envelope.test_target() == TypeId::of::<ConfigDomain>(),
                "unexpected bus target"
            );
            let request = envelope
                .test_downcast::<ConfigRequest>()
                .unwrap_or_else(|_| panic!("unexpected config request body"));
            assert!(matches!(request.payload, ConfigRequestPayload::GetConfigSection { .. }));
            let _ = request.reply_to.send(Ok(ConfigResponse::ConfigSection {
                value: json!({
                    "definitions": [{
                        "id": "writer",
                        "name": "writer",
                        "is_platform_default": false,
                        "created_at": 0,
                        "rules": [{ "operation": "write", "effect": "deny" }]
                    }]
                }),
            }));
        }
    })
    .await
    .expect("attach must issue its permission self-read");

    let request = self_request
        .test_downcast::<ProjectRequest>()
        .unwrap_or_else(|_| panic!("unexpected project request body"));
    assert!(matches!(
        request.payload,
        ProjectRequestPayload::ListProjectPermissionSets { .. }
    ));
    timeout(
        Duration::from_secs(5),
        actor.handle_message(request, &mut captures, &mut reads, &mut attaches),
    )
    .await
    .expect("loop must serve the self-read while the attach is pending");

    attaches.abort_all();
    while attaches.join_next().await.is_some() {}
}
