use aves::bus::BusRpcContext;
use aves::flow::{
    AgentNodeConfig, BlackboardBinding, FlowDefinition, FlowGraphAst, FlowId, FlowNode, FlowNodeId, GetFlowInput,
    GraphNode, NodeConstraints, NodeDataSpace, NodeKind, RuntimeConstraints, dispatch_get_flow,
};
use serde_json::{Value, json};
use uuid::Uuid;

use super::storage_error::TicketStorageError;
const WORKSPACE_FLOW_ID: &str = "yach-workspace-agent";

use super::interactive_node::INTERACTIVE_STAGE_IDENTITY_INPUT;
use super::types::{
    AgentConfig, ChildSource, InteractiveConfig, NewChatLaunch, SequenceDefinition, StageDefinition, StageIdentity,
    TicketError,
};

/// The Flow node kind of an interactive session.
const INTERACTIVE_NODE_KIND: &str = "YachInteractiveSession";

/// A reopen starts with one interactive session, including the pinned Just do it flow.
pub(super) fn is_reopen_stage(entry: &SequenceDefinition) -> bool {
    let SequenceDefinition::Stage { stage } = entry else {
        return false;
    };
    match &stage.child {
        ChildSource::Interactive { .. } => true,
        ChildSource::Pinned { definition, .. } => matches!(
            &definition.graph.root,
            GraphNode::Leaf { node } if node.node_kind.as_str() == INTERACTIVE_NODE_KIND
        ),
        _ => false,
    }
}

/// Blackboard key reserved for delivery of a ticket's work instruction.
pub(crate) const WORK_INSTRUCTION_KEY: &str = "work_instruction";

/// Whether a configured flow can receive a work instruction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InstructionEligibility {
    /// Every successful path enters an agent and the reserved key is free.
    Eligible,
    /// The flow cannot safely receive the instruction.
    Ineligible(IneligibleReason),
}

/// Why a configured flow cannot receive a work instruction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IneligibleReason {
    /// The first execution path is not a sequence leading to an agent.
    UnsupportedShape,
    /// An authored default or binding already claims the reserved key.
    ReservedKeyClaimed,
}

/// Check whether composition can safely deliver an instruction to an agent.
pub fn instruction_eligibility(definition: &FlowDefinition) -> InstructionEligibility {
    let mut first = &definition.graph.root;
    loop {
        match first {
            GraphNode::Sequence { children } => match children.first() {
                Some(child) => first = child,
                None => return InstructionEligibility::Ineligible(IneligibleReason::UnsupportedShape),
            },
            // An interactive session receives the instruction as its first message.
            GraphNode::Leaf { node } if is_agent_node(node) || node.node_kind.as_str() == INTERACTIVE_NODE_KIND => {
                break;
            }
            _ => return InstructionEligibility::Ineligible(IneligibleReason::UnsupportedShape),
        }
    }
    let mut claimed = definition
        .blackboard_defaults
        .get(WORK_INSTRUCTION_KEY)
        .is_some();
    definition.graph.root.for_each_leaf(&mut |node| {
        claimed |= node
            .inputs
            .iter()
            .chain(&node.outputs)
            .any(|binding| binding.name == WORK_INSTRUCTION_KEY || binding.key == WORK_INSTRUCTION_KEY);
    });
    if claimed {
        InstructionEligibility::Ineligible(IneligibleReason::ReservedKeyClaimed)
    } else {
        InstructionEligibility::Eligible
    }
}

/// Validate the definitions that can receive a work instruction.
pub(super) fn validate_instruction_definitions(definitions: &[SequenceDefinition]) -> Result<(), TicketError> {
    for definition in definitions {
        let SequenceDefinition::Stage { stage } = definition else {
            continue;
        };
        let generated;
        let flow = match &stage.child {
            ChildSource::Pinned { definition, .. } => definition,
            ChildSource::Agent { config } => {
                generated = agent_child_definition(FlowId(Uuid::nil()), config, "")?;
                &generated
            }
            // The session itself delivers the instruction as its first message.
            ChildSource::Referenced { .. } | ChildSource::Interactive { .. } => continue,
        };
        if matches!(instruction_eligibility(flow), InstructionEligibility::Ineligible(_)) {
            return Err(TicketError::InstructionIneligible);
        }
    }
    Ok(())
}

fn is_agent_node(node: &FlowNode) -> bool {
    node.node_kind == NodeKind::parse("AgentNode").expect("AgentNode is a valid static node kind")
}

/// Build the same configured agent definition used by composition and create validation.
pub(super) fn agent_child_definition(
    flow_id: FlowId,
    config: &AgentConfig,
    session_name: &str,
) -> Result<FlowDefinition, TicketError> {
    let node = AgentNodeConfig {
        session_name: Some(session_name.to_owned()),
        provider_name: config.provider.clone(),
        agent_name: config.agent.clone(),
        prompt: config.prompt.clone(),
        max_turns: config.max_turns,
        max_tool_calls: config.max_tool_calls,
        max_duration_secs: config.timeout_seconds,
        config_overrides: Default::default(),
        launch_config: None,
        application_mcp_enabled: config.sluice_mcp_enabled,
        workspace: None,
    };
    super::review::agent_flow(
        flow_id,
        node,
        RuntimeConstraints {
            max_ticks: config.max_ticks,
            max_duration_ms: config.max_duration_ms,
        },
    )
}

/// The names a composed stage run carries.
pub(super) struct ChildNames<'a> {
    /// The stage's step name, so every surface shows the name the user chose.
    pub(super) step: &'a str,
    /// The `project | ticket | step` name of the session an agent child starts.
    pub(super) session: &'a str,
}

/// Prepare the immutable definition for a unique stage run, without creating it.
#[cfg(test)]
pub(super) async fn compose_child(
    context: &BusRpcContext,
    source: &ChildSource,
    names: ChildNames<'_>,
    flow_id: FlowId,
    stage: &StageIdentity,
) -> Result<FlowDefinition, TicketError> {
    compose_child_with_instruction(context, source, names, flow_id, stage, None).await
}

/// Prepare a child flow with the ticket's optional work instruction.
pub(super) async fn compose_child_with_instruction(
    context: &BusRpcContext,
    source: &ChildSource,
    names: ChildNames<'_>,
    flow_id: FlowId,
    stage: &StageIdentity,
    work_instruction: Option<&str>,
) -> Result<FlowDefinition, TicketError> {
    let identity = serde_json::to_value(stage)?;
    let work_instruction = if matches!(source, ChildSource::Interactive { .. }) {
        None
    } else {
        work_instruction
    };
    let mut flow = match source {
        ChildSource::Referenced { flow_id: source_id } => {
            let mut flow = dispatch_get_flow(context, GetFlowInput { flow_id: *source_id })
                .await
                .map_err(TicketStorageError::from)?
                .flow;
            if work_instruction.is_some()
                && matches!(instruction_eligibility(&flow), InstructionEligibility::Ineligible(_))
            {
                return Err(TicketError::InstructionIneligibleAtComposition);
            }
            flow.flow_id = flow_id;
            flow.revision = 1;
            flow.automatic_enabled = false;
            flow
        }
        ChildSource::Pinned { definition, .. } => {
            let mut flow = definition.clone();
            flow.flow_id = flow_id;
            flow.revision = 1;
            flow.automatic_enabled = false;
            flow
        }
        ChildSource::Agent { config } => agent_child_definition(flow_id, config, names.session)?,
        ChildSource::Interactive { config } => single_node(
            flow_id,
            INTERACTIVE_NODE_KIND,
            serde_json::to_value(config)?,
            RuntimeConstraints::default(),
            true,
        ),
    };
    let defaults = flow
        .blackboard_defaults
        .as_object_mut()
        .ok_or_else(|| TicketError::Shape(Box::new(std::io::Error::other("Stored ticket data is invalid.").into())))?;
    defaults.insert(INTERACTIVE_STAGE_IDENTITY_INPUT.to_owned(), identity);
    if let Some(instruction) = work_instruction {
        defaults.insert(WORK_INSTRUCTION_KEY.to_owned(), Value::String(instruction.to_owned()));
    }
    names.step.clone_into(&mut flow.name);
    configure_graph_agents_with_instruction(&mut flow.graph, work_instruction.is_some()).await?;
    Ok(flow)
}

/// Preserve explicit tooling on every agent node, including nested children.
pub(crate) async fn configure_graph_agents(ast: &mut FlowGraphAst) -> Result<(), TicketError> {
    configure_graph_agents_with_instruction(ast, false).await
}

async fn configure_graph_agents_with_instruction(
    ast: &mut FlowGraphAst,
    inject_instruction: bool,
) -> Result<(), TicketError> {
    let mut pending = vec![&mut ast.root];
    while let Some(graph) = pending.pop() {
        match graph {
            GraphNode::AlwaysSucceed { child } => pending.push(child),
            GraphNode::Sequence { children }
            | GraphNode::Selector { children }
            | GraphNode::Fallback { children }
            | GraphNode::Parallel { children, .. } => pending.extend(children),
            GraphNode::Leaf { node } if is_agent_node(node) => {
                if inject_instruction {
                    node.inputs.push(BlackboardBinding {
                        name: WORK_INSTRUCTION_KEY.to_owned(),
                        key: WORK_INSTRUCTION_KEY.to_owned(),
                    });
                }
                let mut config: AgentNodeConfig = serde_json::from_value(node.configuration.clone())?;
                let tooling: corv::SessionLaunchConfig = config
                    .launch_config
                    .clone()
                    .map(serde_json::from_value)
                    .transpose()?
                    .unwrap_or_default();
                config.launch_config = None;
                if let Some(launch) = session_tooling(&tooling) {
                    launch.set_on_agent_node(&mut config)?;
                }
                node.configuration = serde_json::to_value(config)?;
            }
            GraphNode::Leaf { .. } => {}
        }
    }
    Ok(())
}

/// Return only explicitly configured session tooling.
pub(super) fn session_tooling(tooling: &corv::SessionLaunchConfig) -> Option<corv::SessionLaunchConfig> {
    if tooling.mcp_servers.is_empty() && tooling.plugin_references.is_empty() && tooling.cli_tools.is_empty() {
        return None;
    }
    Some(corv::SessionLaunchConfig {
        project_id: None,
        mcp_servers: tooling.mcp_servers.clone(),
        plugin_references: tooling.plugin_references.clone(),
        cli_tools: tooling.cli_tools.clone(),
    })
}

/// The child flow of an interactive-session stage: one session node running the given configuration.
pub(super) fn configure_just_do_it_chat(
    stages: &mut [StageDefinition],
    chat: NewChatLaunch,
) -> Result<(), TicketError> {
    let [stage] = stages else {
        return Err(TicketError::JustDoItSetUnavailable);
    };
    let ChildSource::Pinned { definition, .. } = &mut stage.child else {
        return Err(TicketError::JustDoItSetUnavailable);
    };
    let GraphNode::Leaf { node } = &mut definition.graph.root else {
        return Err(TicketError::JustDoItSetUnavailable);
    };
    if node.node_kind.as_str() != INTERACTIVE_NODE_KIND || stage.workspace != super::types::StageWorkspace::User {
        return Err(TicketError::JustDoItSetUnavailable);
    }
    let mut config: InteractiveConfig = serde_json::from_value(node.configuration.clone())?;
    config.provider.clone_from(&chat.provider);
    config.subject = None;
    config.new_chat = Some(chat);
    node.configuration = serde_json::to_value(config)?;
    Ok(())
}

/// The child flow of an interactive-session stage: one session node running the given configuration.
pub fn interactive_child(name: &str, config: &InteractiveConfig) -> Result<FlowDefinition, TicketError> {
    let mut flow = single_node(
        FlowId(Uuid::new_v4()),
        INTERACTIVE_NODE_KIND,
        serde_json::to_value(config)?,
        RuntimeConstraints::default(),
        true,
    );
    name.clone_into(&mut flow.name);
    Ok(flow)
}

pub fn single_node(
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
        label: WORKSPACE_FLOW_ID.to_owned(),
        constraints: NodeConstraints {
            runtime,
            capabilities: Vec::new(),
        },
        data_space: NodeDataSpace::default(),
        inputs,
        outputs: Vec::new(),
        node_kind: NodeKind::parse(kind).expect("AgentNode is a valid static node kind"),
        configuration,
    };
    FlowDefinition {
        flow_id,
        name: WORKSPACE_FLOW_ID.to_owned(),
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
    use aves::bus::BusRpcContext;
    use aves::flow::{AgentNodeConfig, FlowGraphAst, FlowId, GraphNode, RuntimeConstraints};
    use uuid::Uuid;

    use super::{ChildNames, compose_child, configure_graph_agents, session_tooling, single_node};
    use crate::ticket::types::{AgentConfig, ChildSource, StageIdentity, TicketId};

    #[test]
    fn session_tooling_preserves_explicit_inputs_and_omits_empty_config() {
        let empty = corv::SessionLaunchConfig::default();
        assert!(session_tooling(&empty).is_none());
        let tooling = corv::SessionLaunchConfig {
            plugin_references: vec!["plugin".to_owned()],
            ..Default::default()
        };
        let output = session_tooling(&tooling).unwrap();
        assert_eq!(output.plugin_references, tooling.plugin_references);
        assert!(output.mcp_servers.is_empty());
        assert!(output.cli_tools.is_empty());
    }

    fn names() -> ChildNames<'static> {
        ChildNames {
            step: "perform",
            session: "project | ticket | perform",
        }
    }

    #[tokio::test]
    async fn composed_agent_node_preserves_session_name() {
        let requests = BusRpcContext::unavailable();

        let source = ChildSource::Agent {
            config: AgentConfig {
                provider: "provider".to_owned(),
                agent: "leader".to_owned(),
                prompt: "do work".to_owned(),
                max_turns: None,
                max_tool_calls: None,
                timeout_seconds: None,
                max_ticks: None,
                max_duration_ms: None,
                sluice_mcp_enabled: false,
            },
        };
        let stage = StageIdentity {
            ticket_id: TicketId("ticket".to_owned()),
            stage_number: 1,
        };
        let Ok(flow) = compose_child(&requests, &source, names(), FlowId(Uuid::new_v4()), &stage).await else {
            panic!("composing the agent child must succeed");
        };

        assert_eq!(flow.name, "perform");
        let GraphNode::Leaf { node } = flow.graph.root else {
            panic!("composed agent child must be a single leaf node");
        };
        let config: AgentNodeConfig = serde_json::from_value(node.configuration).unwrap();
        assert_eq!(config.session_name.as_deref(), Some("project | ticket | perform"));
    }

    #[tokio::test]
    async fn nested_agent_nodes_preserve_their_configuration() {
        let agent = |name: &str| {
            let node = AgentNodeConfig {
                session_name: None,
                provider_name: "provider".to_owned(),
                agent_name: name.to_owned(),
                prompt: "do work".to_owned(),
                max_turns: None,
                max_tool_calls: None,
                max_duration_secs: None,
                config_overrides: Default::default(),
                launch_config: None,
                application_mcp_enabled: false,
                workspace: None,
            };
            single_node(
                FlowId(Uuid::new_v4()),
                "AgentNode",
                serde_json::to_value(node).unwrap(),
                RuntimeConstraints::default(),
                false,
            )
            .graph
            .root
        };
        let mut ast = FlowGraphAst {
            version: 1,
            root: GraphNode::Sequence {
                children: vec![agent("leader"), agent("other")],
            },
        };
        configure_graph_agents(&mut ast).await.unwrap();

        let GraphNode::Sequence { children } = ast.root else {
            panic!("nested sequence must survive composition");
        };
        let mut configs = children.into_iter().map(|child| {
            let GraphNode::Leaf { node } = child else {
                panic!("agent children must stay leaves");
            };
            serde_json::from_value::<AgentNodeConfig>(node.configuration).unwrap()
        });
        let leader = configs.next().unwrap();
        let other = configs.next().unwrap();
        assert!(leader.launch_config.is_none());
        assert!(other.launch_config.is_none());
    }

    #[tokio::test]
    async fn agent_child_carries_the_sluice_mcp_lever_from_its_source() {
        let requests = BusRpcContext::unavailable();
        for enabled in [true, false] {
            let source = ChildSource::Agent {
                config: AgentConfig {
                    provider: "provider".to_owned(),
                    agent: "leader".to_owned(),
                    prompt: "do work".to_owned(),
                    max_turns: None,
                    max_tool_calls: None,
                    timeout_seconds: None,
                    max_ticks: None,
                    max_duration_ms: None,
                    sluice_mcp_enabled: enabled,
                },
            };
            let stage = StageIdentity {
                ticket_id: TicketId("ticket".to_owned()),
                stage_number: 1,
            };
            let Ok(flow) = compose_child(&requests, &source, names(), FlowId(Uuid::new_v4()), &stage).await else {
                panic!("composing the agent child must succeed");
            };
            let GraphNode::Leaf { node } = flow.graph.root else {
                panic!("composed agent child must be a single leaf node");
            };
            let config: AgentNodeConfig = serde_json::from_value(node.configuration).unwrap();
            assert_eq!(config.application_mcp_enabled, enabled);
        }
    }
}
