//! Session-scoped plugin contributions and claim precedence.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use super::projection::{ClaimWinner, PluginCommand, PluginSpace, SessionPlugins};
use super::wire::{CommandDescriptor, SpaceNode, WireClaim};

#[derive(Default)]
struct Contribution {
    space: Option<Vec<SpaceNode>>,
    commands: Vec<CommandDescriptor>,
    claims: Vec<WireClaim>,
}

#[derive(Clone, PartialEq, Eq)]
struct BuildInputs {
    order: Vec<String>,
    names: HashMap<String, String>,
    available: Vec<String>,
    usable: HashSet<String>,
}

#[derive(Default)]
struct Revision {
    value: u64,
    inputs: Option<BuildInputs>,
}

/// Contributions keyed by exact session and plugin identities.
#[derive(Default)]
pub(super) struct Contributions {
    sessions: HashMap<String, HashMap<String, Contribution>>,
    revisions: Mutex<HashMap<String, Revision>>,
}

impl Contributions {
    fn bump(&mut self, session: &str) {
        let revisions = self
            .revisions
            .get_mut()
            .unwrap_or_else(|error| error.into_inner());
        let revision = revisions.entry(session.to_owned()).or_default();
        revision.value = revision.value.saturating_add(1);
    }

    pub(super) fn apply_space(&mut self, plugin_id: &str, session: &str, nodes: Option<Vec<SpaceNode>>) {
        let is_new = !self
            .sessions
            .get(session)
            .is_some_and(|entries| entries.contains_key(plugin_id));
        let entry = self
            .sessions
            .entry(session.to_owned())
            .or_default()
            .entry(plugin_id.to_owned())
            .or_default();
        if is_new || entry.space != nodes {
            entry.space = nodes;
            self.bump(session);
        }
    }

    pub(super) fn apply_commands(&mut self, plugin_id: &str, session: &str, commands: Vec<CommandDescriptor>) {
        let is_new = !self
            .sessions
            .get(session)
            .is_some_and(|entries| entries.contains_key(plugin_id));
        let entry = self
            .sessions
            .entry(session.to_owned())
            .or_default()
            .entry(plugin_id.to_owned())
            .or_default();
        if is_new || entry.commands != commands {
            entry.commands = commands;
            self.bump(session);
        }
    }

    pub(super) fn apply_claims(&mut self, plugin_id: &str, session: &str, claims: Vec<WireClaim>) {
        let is_new = !self
            .sessions
            .get(session)
            .is_some_and(|entries| entries.contains_key(plugin_id));
        let entry = self
            .sessions
            .entry(session.to_owned())
            .or_default()
            .entry(plugin_id.to_owned())
            .or_default();
        if is_new || entry.claims != claims {
            entry.claims = claims;
            self.bump(session);
        }
    }

    pub(super) fn withdraw_session(&mut self, plugin_id: &str, session: &str) {
        if let Some(entries) = self.sessions.get_mut(session)
            && entries.remove(plugin_id).is_some()
        {
            self.bump(session);
        }
    }

    pub(super) fn withdraw_plugin(&mut self, plugin_id: &str) {
        let sessions: Vec<_> = self
            .sessions
            .iter()
            .filter(|(_, entries)| entries.contains_key(plugin_id))
            .map(|(session, _)| session.clone())
            .collect();
        for session in sessions {
            self.withdraw_session(plugin_id, &session);
        }
    }

    pub(super) fn claimants_for(&self, session: &str) -> HashMap<String, Vec<(String, String)>> {
        self.sessions
            .get(session)
            .into_iter()
            .flat_map(|entries| entries.iter())
            .map(|(id, entry)| {
                (
                    id.clone(),
                    entry
                        .claims
                        .iter()
                        .map(|claim| (claim.command.clone(), claim.harness_command.clone()))
                        .collect(),
                )
            })
            .collect()
    }

    pub(super) fn build(
        &self,
        session: &str,
        order: &[String],
        names: &HashMap<String, String>,
        available: &[String],
        usable: &HashSet<String>,
    ) -> SessionPlugins {
        let inputs = BuildInputs {
            order: order.to_vec(),
            names: names.clone(),
            available: available.to_vec(),
            usable: usable.clone(),
        };
        let mut revisions = self
            .revisions
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let revision = revisions.entry(session.to_owned()).or_default();
        if revision.inputs.as_ref() != Some(&inputs) {
            revision.value = revision.value.saturating_add(1);
            revision.inputs = Some(inputs);
        }
        let mut result = SessionPlugins {
            revision: revision.value,
            ..SessionPlugins::default()
        };
        drop(revisions);
        if let Some(entries) = self.sessions.get(session) {
            for id in order.iter().filter(|id| usable.contains(*id)) {
                if let Some(entry) = entries.get(id) {
                    if let Some(nodes) = &entry.space {
                        result.spaces.push(PluginSpace {
                            plugin_id: id.clone(),
                            name: names.get(id).cloned().unwrap_or_else(|| id.clone()),
                            nodes: nodes.clone(),
                        });
                    }
                    result
                        .commands
                        .extend(entry.commands.iter().cloned().map(|command| PluginCommand {
                            plugin_id: id.clone(),
                            command,
                        }));
                }
            }
        }
        result.winners = resolve_captured(order, &self.claimants_for(session), available, usable);
        result
    }

    pub(super) fn attached_count(&self, plugin_id: &str) -> usize {
        self.sessions
            .values()
            .filter(|entries| entries.contains_key(plugin_id))
            .count()
    }

    pub(super) fn winning_sessions(
        &self,
        plugin_id: &str,
        command_id: &str,
        available_by_session: &HashMap<String, Vec<String>>,
        order: &[String],
        usable: &HashSet<String>,
    ) -> usize {
        available_by_session
            .iter()
            .filter(|(session, available)| {
                resolve_captured(order, &self.claimants_for(session), available, usable)
                    .iter()
                    .any(|winner| winner.plugin_id == plugin_id && winner.command_id == command_id)
            })
            .count()
    }
}

/// Resolve each advertised identity to its first usable claimant in list order.
pub(super) fn resolve_captured(
    order: &[String],
    claimants: &HashMap<String, Vec<(String, String)>>,
    available: &[String],
    usable: &HashSet<String>,
) -> Vec<ClaimWinner> {
    let mut won = HashSet::new();
    let mut winners = Vec::new();
    for id in order.iter().filter(|id| usable.contains(*id)) {
        if let Some(claims) = claimants.get(id) {
            for (command, harness_command) in claims {
                if available.contains(harness_command) && won.insert(harness_command.clone()) {
                    winners.push(ClaimWinner {
                        harness_command: harness_command.clone(),
                        plugin_id: id.clone(),
                        command_id: command.clone(),
                    });
                }
            }
        }
    }
    winners
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(id: &str) -> CommandDescriptor {
        CommandDescriptor {
            id: id.into(),
            label: id.into(),
            slash: "/same".into(),
            choice: None,
            icon_color: None,
        }
    }

    #[test]
    fn session_isolation_and_withdrawal() {
        let mut state = Contributions::default();
        state.apply_commands("p", "one", vec![command("one")]);
        state.apply_space(
            "p",
            "one",
            Some(vec![SpaceNode::Row {
                label: "one".into(),
                detail: None,
                color: None,
                detail_color: None,
            }]),
        );
        state.apply_commands("p", "two", vec![command("two")]);
        let order = vec!["p".into()];
        let usable = HashSet::from(["p".into()]);
        let build = |state: &Contributions, session| state.build(session, &order, &HashMap::new(), &[], &usable);
        assert_eq!(build(&state, "one").commands[0].command.id, "one");
        assert_eq!(build(&state, "two").commands[0].command.id, "two");
        assert_eq!(state.attached_count("p"), 2);
        let revision = build(&state, "one").revision;
        state.withdraw_session("p", "one");
        let withdrawn = build(&state, "one");
        assert!(withdrawn.spaces.is_empty() && withdrawn.commands.is_empty());
        assert!(withdrawn.revision > revision);
        assert_eq!(build(&state, "two").commands.len(), 1);
    }

    #[test]
    fn claims_follow_order_availability_and_explicit_identity() {
        let mut state = Contributions::default();
        for id in ["first", "second", "third"] {
            state.apply_commands(id, "s", vec![command(id)]);
        }
        for id in ["second", "third"] {
            state.apply_claims(
                id,
                "s",
                vec![WireClaim {
                    command: id.into(),
                    harness_command: "/same".into(),
                }],
            );
        }
        let mut order: Vec<String> = ["first", "second", "third"]
            .into_iter()
            .map(String::from)
            .collect();
        let mut usable: HashSet<String> = order.iter().cloned().collect();
        let available = vec!["/same".into()];
        let names = HashMap::new();
        let first = state.build("s", &order, &names, &available, &usable);
        assert_eq!(first.winners[0].plugin_id, "second");
        assert_eq!(first.winners[0].command_id, "second");
        order.reverse();
        let reordered = state.build("s", &order, &names, &available, &usable);
        assert_eq!(reordered.winners[0].plugin_id, "third");
        assert!(reordered.revision > first.revision);
        order.reverse();
        usable.remove("second");
        let fallback = state.build("s", &order, &names, &available, &usable);
        assert_eq!(fallback.winners[0].plugin_id, "third");
        assert!(fallback.revision > reordered.revision);
        let absent = state.build("s", &order, &names, &[], &usable);
        assert!(absent.winners.is_empty());
        assert_eq!(absent.commands.len(), 2);
        assert!(absent.revision > fallback.revision);
        order.reverse();
        assert!(state.build("s", &order, &names, &[], &usable).revision > absent.revision);
    }
}
