use std::path::Path;

use aves::bus::BusRpcContext;
use aves::flow::{
    AgentNodeConfig, FlowDefinition, FlowGraphAst, FlowId, FlowNode, FlowNodeId, GraphNode, NodeConstraints,
    NodeDataSpace, NodeKind, RuntimeConstraints,
};
use chrono::{Datelike, Local, TimeZone, Timelike, Utc};
use serde_json::json;
use uuid::Uuid;

use super::tasks::{EnsureSystemTaskInput, SystemTaskOutcome, ensure_system_task};
use super::workspace::HandedOverProjectRoot;
use super::{ProjectError, ensure_sonya_project, project_sonya_provider};
use crate::application_ui::labels::my_day as labels;
use crate::ticket::ProjectId;
use crate::user::{GetUserStateInput, dispatch_get_user_state};
use crate::utils::error::YachError;

/// Ensure the local Sonya project's scheduled My Day briefing task.
pub(crate) async fn ensure_my_day_task(config_dir: &Path, context: &BusRpcContext) -> Result<bool, YachError> {
    let project = ensure_sonya_project(config_dir).await?;
    let provider = match project_sonya_provider(config_dir, &project.id).await? {
        Some(provider) => Some(provider),
        None => {
            dispatch_get_user_state(context, GetUserStateInput {})
                .await?
                .state
                .first_touch
                .selected_provider
        }
    };
    let Some(provider) = provider else {
        return Ok(false);
    };

    let root = HandedOverProjectRoot::new(project.local_root()?).map_err(ProjectError::from)?;
    let project_id = ProjectId(project.id);
    let definition = briefing_definition(provider);
    let outcome = ensure_system_task(
        config_dir,
        context,
        EnsureSystemTaskInput {
            project_id,
            root,
            purpose: labels::MY_DAY_TASK_PURPOSE,
            name: labels::MY_DAY_TASK_NAME,
            schedule: daily_schedule(),
            definition,
        },
    )
    .await?;
    Ok(matches!(outcome, SystemTaskOutcome::Provisioned))
}

fn daily_schedule() -> String {
    let date = Local::now().date_naive();
    let local_time = Local
        .with_ymd_and_hms(date.year(), date.month(), date.day(), 8, 0, 0)
        .earliest()
        .or_else(|| {
            Local
                .with_ymd_and_hms(date.year(), date.month(), date.day(), 9, 0, 0)
                .earliest()
        })
        .expect(labels::LOCAL_SCHEDULE_TIME_UNAVAILABLE);
    let utc_time = local_time.with_timezone(&Utc);
    [
        utc_time.minute().to_string(),
        " ".to_owned(),
        utc_time.hour().to_string(),
        " * * *".to_owned(),
    ]
    .concat()
}

fn briefing_definition(provider: String) -> FlowDefinition {
    let flow_id = FlowId(Uuid::new_v4());
    let config = AgentNodeConfig {
        session_name: None,
        provider_name: provider,
        agent_name: "chief-of-staff".to_owned(),
        prompt: labels::SEED_BRIEFING_PROMPT.to_owned(),
        max_turns: Some(40),
        max_tool_calls: Some(80),
        max_duration_secs: Some(900),
        config_overrides: Default::default(),
        launch_config: None,
        application_mcp_enabled: true,
        workspace: None,
    };
    let runtime = RuntimeConstraints {
        max_ticks: Some(20),
        max_duration_ms: Some(900_000),
    };
    let node = FlowNode {
        id: FlowNodeId(Uuid::new_v4()),
        label: labels::MY_DAY_TASK_NAME.to_owned(),
        constraints: NodeConstraints {
            runtime,
            capabilities: Vec::new(),
        },
        data_space: NodeDataSpace::default(),
        inputs: Vec::new(),
        outputs: Vec::new(),
        node_kind: NodeKind::parse("AgentNode").expect(labels::AGENT_NODE_KIND_INVALID),
        configuration: serde_json::to_value(config).expect(labels::AGENT_CONFIGURATION_SERIALIZATION_FAILED),
    };
    FlowDefinition {
        flow_id,
        name: labels::MY_DAY_TASK_NAME.to_owned(),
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
