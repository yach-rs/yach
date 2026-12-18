use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

/// The policy selected for a stage gate.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum GatePolicySelection {
    Quorum {
        policy_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        question: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        policy: Option<Box<QuorumPolicy>>,
    },
    UserOpen,
}

/// A role belongs to exactly one authority scope.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum RoleScope {
    Global,
    Project { project_id: String },
}

impl RoleScope {
    /// Stable identifier of the permanent human role in this scope.
    pub fn human_role_id(&self) -> String {
        match self {
            Self::Global => String::from("human:global"),
            Self::Project { project_id } => {
                let mut id = String::from("human:project:");
                id.push_str(project_id);
                id
            }
        }
    }
}

/// A configured reviewer identity, independent of its sessions.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum GateIdentity {
    User,
    Agent { provider: String, name: String },
}

impl GateIdentity {
    /// Stable member key shared by review dispatch and the vote ledger.
    pub fn member_key(&self) -> String {
        match self {
            Self::User => String::from("user"),
            Self::Agent { provider, name } => {
                let mut key = String::from("agent:");
                key.push_str(&serde_json::to_string(&(provider, name)).expect("string pairs serialize to JSON"));
                key
            }
        }
    }

    /// Decode a persisted member key into its configured identity.
    pub fn from_member_key(key: &str) -> Option<Self> {
        if key == "user" {
            return Some(Self::User);
        }
        let (provider, name): (String, String) = serde_json::from_str(key.strip_prefix("agent:")?).ok()?;
        Some(Self::Agent { provider, name })
    }
}

/// How the rules of a policy combine.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum CombinationMode {
    And,
    Or,
}

/// A threshold over a single role's live membership.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct QuorumRule {
    pub role_id: String,
    pub required_approvals: u32,
}

/// A revisioned policy whose rules all reference roles in its scope.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct QuorumPolicy {
    pub id: String,
    pub scope: RoleScope,
    pub mode: CombinationMode,
    pub revision: u64,
    pub rules: Vec<QuorumRule>,
}

/// Current members and scope of a known role.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RoleMembership {
    pub role_id: String,
    pub scope: RoleScope,
    pub members: BTreeSet<GateIdentity>,
}

/// An execution-bound ledger vote, identified independently of its sequence.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PolicyVote {
    pub id: String,
    pub seq: i64,
    pub identity: GateIdentity,
    pub yes: bool,
}

/// Pure policy outcome; opening and its persistence are owned by the actor.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PolicyOutcome {
    Passed,
    Waiting,
    Impossible,
    UserOpenOnly,
}

/// Frozen counts and counted vote identifiers for one rule.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RuleEvidence {
    pub role_id: String,
    pub required_approvals: u32,
    pub eligible: u64,
    pub yes: u64,
    #[serde(default)]
    pub undecided: u64,
    pub counted_vote_ids: Vec<String>,
}

/// Evidence to persist unchanged when a quorum opens a gate.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, specta::Type, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PolicyEvidence {
    pub policy_id: String,
    pub revision: u64,
    pub mode: CombinationMode,
    pub rules: Vec<RuleEvidence>,
}

/// Result of evaluating live membership and the execution's vote ledger.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PolicyEvaluation {
    pub outcome: PolicyOutcome,
    pub evidence: PolicyEvidence,
}

/// Evaluate a policy without mutating membership, votes, or durable opening state.
pub fn evaluate_policy(policy: &QuorumPolicy, roles: &[RoleMembership], votes: &[PolicyVote]) -> PolicyEvaluation {
    let mut latest = BTreeMap::<&GateIdentity, &PolicyVote>::new();
    for vote in votes {
        let entry = latest.entry(&vote.identity).or_insert(vote);
        if vote.seq > entry.seq {
            *entry = vote;
        }
    }
    let human_id = policy.scope.human_role_id();
    let mut passed = 0;
    let mut impossible = 0;
    let mut invalid = false;
    let mut rules = Vec::with_capacity(policy.rules.len());
    for rule in &policy.rules {
        let role = roles.iter().find(|role| role.role_id == rule.role_id);
        let valid = rule.required_approvals > 0
            && if rule.role_id == human_id {
                role.is_none_or(|role| role.scope == policy.scope)
            } else {
                role.is_some_and(|role| role.scope == policy.scope)
            };
        let members = if rule.role_id == human_id {
            BTreeSet::from([GateIdentity::User])
        } else {
            role.filter(|role| role.scope == policy.scope)
                .map(|role| role.members.clone())
                .unwrap_or_default()
        };
        let mut counted_vote_ids = Vec::new();
        let mut undecided = 0_u64;
        for identity in &members {
            match latest.get(identity) {
                Some(vote) if vote.yes => counted_vote_ids.push(vote.id.clone()),
                Some(_) => (),
                None => undecided += 1,
            }
        }
        let yes = counted_vote_ids.len() as u64;
        let required = u64::from(rule.required_approvals);
        if valid && yes >= required {
            passed += 1;
        }
        if !valid || yes + undecided < required {
            impossible += 1;
        }
        invalid |= !valid;
        rules.push(RuleEvidence {
            role_id: rule.role_id.clone(),
            required_approvals: rule.required_approvals,
            eligible: members.len() as u64,
            yes,
            undecided,
            counted_vote_ids,
        });
    }
    let outcome = if policy.rules.is_empty() {
        PolicyOutcome::UserOpenOnly
    } else if invalid {
        PolicyOutcome::Impossible
    } else {
        match policy.mode {
            CombinationMode::And if passed == policy.rules.len() => PolicyOutcome::Passed,
            CombinationMode::And if impossible > 0 => PolicyOutcome::Impossible,
            CombinationMode::Or if passed > 0 => PolicyOutcome::Passed,
            CombinationMode::Or if impossible == policy.rules.len() => PolicyOutcome::Impossible,
            _ => PolicyOutcome::Waiting,
        }
    };
    PolicyEvaluation {
        outcome,
        evidence: PolicyEvidence {
            policy_id: policy.id.clone(),
            revision: policy.revision,
            mode: policy.mode,
            rules,
        },
    }
}
