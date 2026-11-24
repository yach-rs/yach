---
title: Gate Quorum Policies
description: Configure reviewer roles, quorum policies and the votes that open a ticket stage's gate.
type: guide
updated: 2026-11-17
references:
  - pkg/hades/src/gate/policy.rs
  - pkg/hades/src/gate/messages.rs
  - pkg/hades/src/gate/actor.rs
  - pkg/hades/src/gate/types.rs
  - pkg/hades/src/gate/mod.rs
  - pkg/hades/src/gate/queries/load_roles.sql
  - pkg/hades/src/gate/queries/upsert_policy.sql
  - pkg/hades/src/gate/queries/is_open.sql
  - pkg/hades/src/gate/queries/user_open_decision.sql
  - pkg/hades/src/gate/queries/latest_user_vote.sql
  - pkg/hades/src/gate/queries/agent_decision_target.sql
  - pkg/hades/src/gate/queries/agent_vote_role.sql
  - pkg/hades/src/gate/queries/role_in_use.sql
  - pkg/hades/src/gate/queries/policy_in_use.sql
  - pkg/migrations/0067_gate_quorum.sql
  - pkg/hades/src/app.rs
---

# Gate Quorum Policies

A stage's gate is a **policy selection**: a configured quorum of reviewer roles, or a gate the user opens. This guide covers the quorum side — roles, membership, the policy, and the votes that open the gate.

## The pieces

- **Scope** — `Global` or `Project { project_id }`. A role and its policy live in exactly one scope.
- **Role** — a named set of agents, plus the built-in human role of the scope. A **rule** is `role_id` plus `required_approvals`: how many live members of that role must vote yes.
- **Policy** — a flat list of rules over the roles of its own scope, combined with `And` or `Or`.

The human role id is `human:global` for the global scope and `human:project:<project_id>` for a project scope — ask `RoleScope::human_role_id()` for a scope's id. It always has exactly one member — the user — and it cannot be created, renamed or deleted.

Roles do not inherit: a project role never picks up global members, and a policy only ever references roles of its own scope.

## 1. Create the roles — typed sudo, not public MCP

Role and policy management is user-only authority. It is served by the generated `GateSudoService` (`UpsertRole`, `DeleteRole`, `AssignRole`, `UnassignRole`, `UpsertPolicy`, `DeletePolicy`) and is **absent from the public operation descriptors**, so no agent can create a role or a policy over MCP — the `yach gate` MCP server carries only the read and vote operations below.

The management input types (`super::messages::UpsertRoleInput` and its siblings) live in the gate module's private `messages` module and are not re-exported from `crate::gate`; no consumer outside `pkg/hades/src/gate` calls these operations today.

```rust
// pkg/hades/src/gate — the management path lives inside the gate module; gate: &dyn GateSudoService.
let scope = RoleScope::Project { project_id: project_id.clone() };
gate.upsert_role(UpsertRoleInput {
    scope: scope.clone(),
    role_id: "reviewers".to_owned(),
    name: "Reviewers".to_owned(),
})
.await?;
gate.assign_role(AssignRoleInput {
    role_id: "reviewers".to_owned(),
    agent_provider: "opencode".to_owned(),
    agent_name: "reviewer".to_owned(),
})
.await?;
gate.upsert_policy(UpsertPolicyInput {
    policy_id: "review-policy".to_owned(),
    scope: scope.clone(),
    mode: CombinationMode::And,
    rules: vec![
        QuorumRule { role_id: "reviewers".to_owned(), required_approvals: 1 },
        QuorumRule { role_id: scope.human_role_id(), required_approvals: 1 },
    ],
})
.await?;
```

`UpsertRole` refuses an empty id, name or project id (`InvalidRoleInput`) and refuses a scope change on an existing role (`ScopeMismatch`); deleting a role or policy that is still referenced is refused with `InUse`.

## 2. Read the roles and policies back — public MCP

```json
// MCP: yach gate / listRoles
{ "scope": { "project": { "projectId": "<project id>" } } }
```

The reply lists the scope's built-in human role first, then the configured roles with their members. `listPolicies` takes the same scope argument and returns the policies of that scope. A rule may only name a role of the policy's own scope; otherwise `ScopeMismatch`. Naming the scope's human role creates that role automatically if it is missing. `required_approvals` must be at least one, otherwise `InvalidPolicyInput`. Every policy update increments its `revision` and re-evaluates the stages that use it.

## 3. Point a stage at the policy

A stage's gate is a `GatePolicySelection` stored with the stage definition. Check it against its project first:

```json
// MCP: yach gate / validatePolicySelection
{ "projectId": "<project id>",
  "selection": { "quorum": { "policyId": "review-policy" } } }
```

A project-scoped policy may only be used by its own project; a global policy may be used by any project.

## 4. Cast the votes and read the progress

The agent vote is public MCP and carries no identity — Gate resolves the caller itself:

```json
// MCP: yach gate / castAgentVote
{ "ticketId": "<ticket id>", "stageNumber": 2,
  "executionId": "<flow execution uuid>", "decision": "yes" }
```

Gate resolves the caller through Corv's session-identity binding and attributes the vote to the agent that actually ran. A user votes through the sudo service:

```rust
gate.cast_user_vote(CastUserVoteInput {
    ticket_id: ticket_id.to_owned(),
    stage_number: 2,
    execution_id,
    decision: VoteDecision::Yes,
    reason: None,
})
.await?;
```

An agent vote is refused unless the stage is the running stage of an active ticket, its flow reached a terminal completion, the execution matches, the selection is a quorum, and the agent is assigned to a role the policy references.

```json
// MCP: yach gate / readGateProgress
{ "ticketId": "<ticket id>", "stageNumber": 2 }
```

The reply carries the selection, the execution, the evaluation (`open`, `waitingForWork`, `waitingForApproval`, `blocked`), the per-rule evidence, the votes of that execution, and the opening once the gate is open.

## How a vote becomes an opening

- Only the **latest** vote of an identity counts, and identities are session-independent: one agent voting from two sessions is one member with one vote.
- A member that voted `no` withdraws its possible approval — it counts as neither a yes nor an undecided member. Only a policy that can no longer be satisfied holds the stage (`blocked`) for the chief of staff to reconcile; a no never closes the ticket by itself.
- The gate opens when every rule of an `And` policy passes, or one rule of an `Or` policy passes. The opening freezes the policy id, revision, mode and the counted vote ids, and openings are monotonic: the first opening of a stage is the only one, and later votes are refused with `GateAlreadyOpen`.
- A user can open a gate with no quorum at all: with a `UserOpen` selection, a user approval or a user vote of `yes` opens it.
- The user can also overrule at any time: an override opens the gate unconditionally, before the policy is resolved, and is stored separately from the quorum evidence.
- A gate never opens because a check passed. Gate runs no checks; it only consults the policy after Ticket reports the stage's flow completed.

## Known pitfalls

| Issue | Fix |
|---|---|
| `AgentNotAuthorized` on an agent vote | The agent is not assigned to a role the selected policy references, or the stage is not the running stage of an active ticket, or its flow has not reached a terminal completion. |
| `GateAlreadyOpen` | The stage's gate is already open; votes are accepted only before the opening. |
| The gate stays `waitingForWork` | Ticket has not reported the stage's flow as completed. |
| A direct vote never qualifies the first-touch check | Unlock candidates come from the legacy decision ledger — a user approval or an override — not from `gate_votes`. |

## Related

- [Gate domain](../architecture/gate-domain.md) — the domain's rules, evaluation order and persistence.
- [Ticket domain](../architecture/ticket-domain.md) — stage sequencing and review dispatch.
- [Project domain](../architecture/project-domain.md) — the review workspaces Ticket prepares.
