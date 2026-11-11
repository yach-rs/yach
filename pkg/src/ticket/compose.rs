use aves::bus::BusRpcContext;
use aves::flow::{
    AgentNodeConfig, BlackboardBinding, FlowDefinition, FlowGraphAst, FlowId, FlowNode, FlowNodeId, GetFlowInput,
    GraphNode, NodeConstraints, NodeDataSpace, NodeKind, RuntimeConstraints, dispatch_get_flow,
};
use serde_json::{Value, json};
use uuid::Uuid;

use super::storage_error::TicketStorageError as ReadinessError;
use crate::application_ui::labels::ticket as labels;

use super::interactive_node::INTERACTIVE_STAGE_IDENTITY_INPUT;
use super::types::{ChildSource, StageIdentity, TicketError};

/// Prepare the immutable definition for a unique stage run, without creating it.
pub(super) async fn compose_child(
    context: &BusRpcContext,
    source: &ChildSource,
    flow_id: FlowId,
    stage: &StageIdentity,
) -> Result<FlowDefinition, TicketError> {
    let identity = serde_json::to_value(stage)?;
    let mut flow = match source {
        ChildSource::Referenced { flow_id: source_id } => {
            let mut flow = dispatch_get_flow(context, GetFlowInput { flow_id: *source_id })
                .await
                .map_err(ReadinessError::from)?
                .flow;
            flow.flow_id = flow_id;
            flow.revision = 1;
            flow.automatic_enabled = false;
            flow
        }
        ChildSource::Agent { config } => {
            let node = AgentNodeConfig {
                provider_name: config.provider.clone(),
                agent_name: config.agent.clone(),
                prompt: config.prompt.clone(),
                max_turns: config.max_turns,
                max_tool_calls: config.max_tool_calls,
                max_duration_secs: config.timeout_seconds,
                config_overrides: Default::default(),
                sluice_mcp_enabled: config.sluice_mcp_enabled,
                workspace: None,
            };
            single_node(
                flow_id,
                "AgentNode",
                serde_json::to_value(node)?,
                RuntimeConstraints {
                    max_ticks: config.max_ticks,
                    max_duration_ms: config.max_duration_ms,
                },
                false,
            )
        }
        ChildSource::Interactive { config } => single_node(
            flow_id,
            "YachInteractiveSession",
            serde_json::to_value(config)?,
            RuntimeConstraints::default(),
            true,
        ),
    };
    let defaults = flow
        .blackboard_defaults
        .as_object_mut()
        .ok_or_else(|| TicketError::Shape(Box::new(std::io::Error::other(labels::STORED_DATA_INVALID).into())))?;
    defaults.insert(INTERACTIVE_STAGE_IDENTITY_INPUT.to_owned(), identity);
    Ok(flow)
}

fn single_node(
    flow_id: FlowId,
    kind: &str,
    configuration: Value,
    runtime: RuntimeConstraints,
    interactive: bool,
) -> FlowDefinition {
    let inputs = if interactive {
        vec![BlackboardBinding {
            name: INTERACTIVE_STAGE_IDENTITY_INPUT.to_owned(),
            key: INTERACTIVE_STAGE_IDENTITY_INPUT.to_owned(),
        }]
    } else {
        Vec::new()
    };
    let node = FlowNode {
        id: FlowNodeId(Uuid::new_v4()),
        label: labels::WORKSPACE_FLOW_NAME.to_owned(),
        constraints: NodeConstraints {
            runtime,
            capabilities: Vec::new(),
        },
        data_space: NodeDataSpace::default(),
        inputs,
        outputs: Vec::new(),
        node_kind: NodeKind::parse(kind).expect(labels::AGENT_NODE_KIND_VALID),
        configuration,
    };
    FlowDefinition {
        flow_id,
        name: labels::WORKSPACE_FLOW_NAME.to_owned(),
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
