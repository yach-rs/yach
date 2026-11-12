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

#[tokio::test]
async fn scheduled_projects_are_notified_once_per_project_with_tasks() {
    let temp = TempDir::new().unwrap();
    apply_all_migrations(temp.path()).await.unwrap();
    let database = open_local_db(temp.path()).await.unwrap();
    let connection = connect_database(&database).await.unwrap();
    connection
        .execute(
            "INSERT INTO projects (id, name, root_path, created_at) VALUES (?1, ?2, ?3, ?4)",
            ("project-1", "Project", "/tmp/yach-project-1", 1_i64),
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
                "INSERT INTO projects (id, name, root_path, created_at) VALUES (?1, ?2, ?3, ?4)",
                ("project-1", "Project", project_root.to_str().unwrap(), 1_i64),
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
