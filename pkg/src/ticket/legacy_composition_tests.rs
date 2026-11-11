use std::path::PathBuf;

use aves::flow::{
    AgentNodeConfig, CreateFlowInput, FlowDefinition, FlowExecutionId, FlowGraphAst, FlowId, FlowNode, FlowNodeId,
    GraphNode, NodeConstraints, NodeDataSpace, NodeKind, RuntimeConstraints, StartInput, dispatch_create_flow,
    dispatch_start,
};
use serde_json::{Value, json};
use uuid::Uuid;

use super::{ReadinessError, ReadinessService};
use crate::application_ui::labels::ticket as labels;
use crate::application_ui::labels::ticket as ticket_labels;
use crate::project::ProjectError;
use crate::project::workspace::{
    HandedOverProjectRoot, WorkspaceAgentIdentity, WorkspaceCancelMode, WorkspaceIntent, WorkspaceIntentSource,
};
use crate::ticket::CapabilityStore;

/// Inputs for one Yach-composed single-turn agent run.
struct WorkspaceSessionInput {
    /// Project directory explicitly handed over by the caller.
    project_root: PathBuf,
    /// Optional project-relative paths; absolute and parent components are rejected.
    scope: Option<Vec<PathBuf>>,
    sluice_mcp_enabled: bool,
    permission_set_grants: Vec<String>,
    provider_name: String,
    agent_name: String,
    prompt: String,
    max_turns: Option<u64>,
    max_tool_calls: Option<u64>,
    max_duration_secs: Option<u64>,
    max_ticks: Option<u64>,
    max_duration_ms: Option<u64>,
}

/// Flow and execution identities returned after Flow accepts the start.
#[allow(
    dead_code,
    reason = "Legacy test exercises the error path without reading a successful result"
)]
struct WorkspaceSessionStarted {
    flow_id: FlowId,
    execution_id: FlowExecutionId,
}

impl ReadinessService {
    /// Creates a one-agent-node Flow, durably stores its workspace and grants, then starts it.
    ///
    /// Agent-node sessions terminate after one turn; this is not an interactive session.
    async fn create_workspace_session(
        &self,
        input: WorkspaceSessionInput,
    ) -> Result<WorkspaceSessionStarted, ReadinessError> {
        let project_root = HandedOverProjectRoot::new(&input.project_root).map_err(ProjectError::from)?;
        let scope = input.scope.clone();
        let agent_identity = WorkspaceAgentIdentity {
            provider: input.provider_name.clone(),
            agent: input.agent_name.clone(),
        };
        WorkspaceIntent::validate_scope(scope.as_deref()).map_err(ProjectError::from)?;
        let grants = input.permission_set_grants.clone();
        let flow_id = FlowId(Uuid::new_v4());
        let flow = single_agent_flow(flow_id, input);
        let created = dispatch_create_flow(&self.bus_requests, CreateFlowInput { flow }).await?;
        let flow_id = created.flow.flow_id;

        for permission_set_id in grants {
            CapabilityStore {
                config_dir: self.config_dir.as_ref().clone(),
                bus_requests: self.bus_requests.as_ref().clone(),
            }
            .grant_permission_set_to_flow(flow_id, permission_set_id)
            .await?;
        }

        WorkspaceIntent::save(
            &self.config_dir,
            WorkspaceIntent {
                flow_id,
                source: WorkspaceIntentSource::Project { root: project_root },
                scope,
                agent_identity: Some(agent_identity),
                cancel_mode: WorkspaceCancelMode::Discard,
            },
        )
        .await
        .map_err(ProjectError::from)?;

        let started = dispatch_start(
            &self.bus_requests,
            StartInput {
                flow_id,
                pulse: Value::Null,
                automatic: false,
                invocation_kind: Default::default(),
            },
        )
        .await?;
        Ok(WorkspaceSessionStarted {
            flow_id,
            execution_id: started.execution_id,
        })
    }
}

fn single_agent_flow(flow_id: FlowId, input: WorkspaceSessionInput) -> FlowDefinition {
    let node_config = AgentNodeConfig {
        provider_name: input.provider_name,
        agent_name: input.agent_name,
        prompt: input.prompt,
        max_turns: input.max_turns,
        max_tool_calls: input.max_tool_calls,
        max_duration_secs: input.max_duration_secs,
        config_overrides: Default::default(),
        sluice_mcp_enabled: input.sluice_mcp_enabled,
        workspace: None,
    };
    let configuration = serde_json::to_value(node_config).expect(labels::AGENT_NODE_CONFIG_JSON_COMPATIBLE);
    let node = FlowNode {
        id: FlowNodeId(Uuid::new_v4()),
        label: ticket_labels::WORKSPACE_FLOW_NAME.to_owned(),
        constraints: NodeConstraints {
            runtime: RuntimeConstraints {
                max_ticks: input.max_ticks,
                max_duration_ms: input.max_duration_ms,
            },
            capabilities: Vec::new(),
        },
        data_space: NodeDataSpace::default(),
        inputs: Vec::new(),
        outputs: Vec::new(),
        node_kind: NodeKind::parse("AgentNode").expect(labels::AGENT_NODE_KIND_VALID),
        configuration,
    };
    FlowDefinition {
        flow_id,
        name: ticket_labels::WORKSPACE_FLOW_NAME.to_owned(),
        revision: 1,
        graph: FlowGraphAst {
            version: 1,
            root: GraphNode::Leaf { node: Box::new(node) },
        },
        blackboard_defaults: json!({}),
        editor_metadata: json!({}),
        automatic_enabled: false,
        workspace_mappings: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use aves::bus::BusRpcContext;
    use aves::flow::{AgentNodeConfig, FlowId, GraphNode};
    use tempfile::tempdir;
    use tokio::sync::broadcast;
    use uuid::Uuid;

    use aves::utils::database::connect_database;

    use crate::project::workspace::WorkspaceIntent;
    use crate::utils::database::open_local_db;
    use crate::utils::{database::apply_all_migrations, events::YachBroadcast};

    use super::{ReadinessError, ReadinessService, WorkspaceSessionInput, single_agent_flow};

    fn input(project_root: PathBuf) -> WorkspaceSessionInput {
        WorkspaceSessionInput {
            project_root,
            scope: None,
            sluice_mcp_enabled: true,
            permission_set_grants: Vec::new(),
            provider_name: "test-provider".to_owned(),
            agent_name: "test-agent".to_owned(),
            prompt: "test prompt".to_owned(),
            max_turns: None,
            max_tool_calls: None,
            max_duration_secs: None,
            max_ticks: None,
            max_duration_ms: None,
        }
    }

    fn service(config_dir: PathBuf) -> ReadinessService {
        let (_sender, receiver) = broadcast::channel::<YachBroadcast>(8);
        ReadinessService::new(config_dir, BusRpcContext::unavailable(), receiver)
    }

    #[tokio::test]
    async fn invalid_handed_over_root_is_rejected_before_flow_creation() {
        let directory = tempdir().unwrap();
        apply_all_migrations(directory.path()).await.unwrap();
        let service = service(directory.path().to_path_buf());
        let result = service
            .create_workspace_session(input(directory.path().join("not-handed-over")))
            .await;

        assert!(matches!(
            result,
            Err(ReadinessError::Project(crate::project::ProjectError::Workspace(_)))
        ));
        let database = open_local_db(directory.path()).await.unwrap();
        let connection = connect_database(&database).await.unwrap();
        let mut rows = connection
            .query("SELECT COUNT(*) FROM workspace_intents", ())
            .await
            .unwrap();
        assert_eq!(rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(), 0);
        assert!(
            WorkspaceIntent::load(directory.path(), FlowId(Uuid::nil()))
                .await
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn built_flow_has_one_agent_node_with_the_yach_tool_lever_enabled() {
        let definition = single_agent_flow(FlowId(Uuid::nil()), input(PathBuf::from("unused")));
        let GraphNode::Leaf { node } = definition.graph.root else {
            panic!("workspace flow must contain one leaf node");
        };

        assert_eq!(definition.automatic_enabled, false);
        let config: AgentNodeConfig = serde_json::from_value(node.configuration).unwrap();
        assert!(config.sluice_mcp_enabled);
        assert_eq!(config.provider_name, "test-provider");
        assert_eq!(config.agent_name, "test-agent");

        let disabled = single_agent_flow(
            FlowId(Uuid::nil()),
            WorkspaceSessionInput {
                sluice_mcp_enabled: false,
                ..input(PathBuf::from("unused"))
            },
        );
        let GraphNode::Leaf { node } = disabled.graph.root else {
            panic!("workspace flow must contain one leaf node");
        };
        let config: AgentNodeConfig = serde_json::from_value(node.configuration).unwrap();
        assert!(!config.sluice_mcp_enabled);
    }
}
