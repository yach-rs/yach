use aves::bus::BusRpcContext;
use aves::flow::{AgentNodeConfig, FlowId};
use corv::{Effect, Operation, Rule, RuleSet, SessionLaunchConfig};
use std::path::Path;

use super::capabilities::{CapabilityStore, CapabilitySubject, PermissionEffect, PermissionOperation, PermissionSet};
use super::types::TicketError;

/// Resolve only explicit assignments and flow grants into Corv's per-session contract.
pub(super) async fn compose(
    store: &CapabilityStore,
    project_id: &str,
    flow_id: FlowId,
    subject: Option<&CapabilitySubject>,
    tooling: &SessionLaunchConfig,
) -> Result<Option<SessionLaunchConfig>, TicketError> {
    compose_for_scope(store, project_id, Some(flow_id), subject, tooling).await
}

/// Compose explicit project-chat tooling without inventing a Flow identity.
pub(crate) async fn compose_project_chat_tooling(
    config_dir: &Path,
    context: &BusRpcContext,
    project_id: &str,
    subject: Option<&CapabilitySubject>,
    tooling: &SessionLaunchConfig,
) -> Result<Option<SessionLaunchConfig>, TicketError> {
    let store = CapabilityStore {
        config_dir: config_dir.to_owned(),
        bus_requests: context.clone(),
    };
    compose_for_scope(&store, project_id, None, subject, tooling).await
}

async fn compose_for_scope(
    store: &CapabilityStore,
    project_id: &str,
    flow_id: Option<FlowId>,
    subject: Option<&CapabilitySubject>,
    tooling: &SessionLaunchConfig,
) -> Result<Option<SessionLaunchConfig>, TicketError> {
    let mut sets = if let Some(subject) = subject {
        store
            .resolve_assignment(project_id.to_owned(), subject.clone())
            .await?
    } else {
        Vec::new()
    };
    let grants = if let Some(flow_id) = flow_id {
        store.flow_permission_grants(flow_id).await?
    } else {
        Vec::new()
    };
    if grants.iter().any(|grant| grant.granted) {
        let ids: Vec<String> = grants
            .iter()
            .filter(|grant| grant.granted)
            .map(|grant| grant.permission_set_id.clone())
            .collect();
        for set in store.resolve_roots(project_id.to_owned(), &ids).await? {
            if !sets.iter().any(|existing| existing.id == set.id) {
                sets.push(set);
            }
        }
    }
    Ok(launch_config(sets, tooling))
}

/// Build the session config from explicitly applicable sets; a Flow withhold never removes an applied set, and no sets with no tooling means no config.
fn launch_config(sets: Vec<PermissionSet>, tooling: &SessionLaunchConfig) -> Option<SessionLaunchConfig> {
    if sets.is_empty()
        && tooling.rule_sources.is_empty()
        && tooling.mcp_servers.is_empty()
        && tooling.plugin_references.is_empty()
        && tooling.cli_tools.is_empty()
    {
        return None;
    }
    let mut rule_sources = tooling.rule_sources.clone();
    rule_sources.extend(sets.iter().map(to_rule_set));
    Some(SessionLaunchConfig {
        rule_sources,
        mcp_servers: tooling.mcp_servers.clone(),
        plugin_references: tooling.plugin_references.clone(),
        cli_tools: tooling.cli_tools.clone(),
    })
}

fn to_rule_set(set: &PermissionSet) -> RuleSet {
    RuleSet {
        rules: set
            .rules
            .iter()
            .map(|rule| Rule {
                operation: match rule.operation {
                    PermissionOperation::Read => Operation::Read,
                    PermissionOperation::Write => Operation::Write,
                    PermissionOperation::Execute => Operation::Execute,
                },
                effect: match rule.effect {
                    PermissionEffect::Allow => Effect::Allow,
                    PermissionEffect::Ask => Effect::Ask,
                    PermissionEffect::Deny => Effect::Deny,
                },
            })
            .collect(),
    }
}

/// Preserve the node's existing configuration while applying explicit session tooling.
pub(super) async fn configure_agent_node(
    store: &CapabilityStore,
    project_id: &str,
    flow_id: FlowId,
    subject: Option<&CapabilitySubject>,
    tooling: &SessionLaunchConfig,
    node: &mut AgentNodeConfig,
) -> Result<(), TicketError> {
    if let Some(config) = compose(store, project_id, flow_id, subject, tooling).await? {
        config.set_on_agent_node(node)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use corv::{Effect, Operation, SessionLaunchConfig};

    use super::launch_config;
    use crate::ticket::capabilities::{PermissionEffect, PermissionOperation, PermissionRule, PermissionSet};

    fn deny_writes(id: &str) -> PermissionSet {
        PermissionSet {
            id: id.to_owned(),
            name: id.to_owned(),
            is_platform_default: false,
            created_at: 0,
            rules: vec![PermissionRule {
                operation: PermissionOperation::Write,
                effect: PermissionEffect::Deny,
            }],
        }
    }

    #[test]
    fn explicit_assignment_is_the_only_source_and_is_never_withheld() {
        let tooling = SessionLaunchConfig::default();
        assert!(launch_config(Vec::new(), &tooling).is_none());

        let config = launch_config(vec![deny_writes("writer")], &tooling).unwrap();
        assert_eq!(config.rule_sources.len(), 1);
        let rule = &config.rule_sources[0].rules[0];
        assert!(matches!(rule.operation, Operation::Write));
        assert!(matches!(rule.effect, Effect::Deny));

        assert!(launch_config(vec![deny_writes("writer")], &tooling).is_some());
    }
}
