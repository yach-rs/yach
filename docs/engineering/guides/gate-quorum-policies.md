---
title: Gate Quorum Policies
description: Configure reviewer roles and quorum policies, select them for a ticket stage, and understand how the stage's gate debate opens its gate.
type: guide
updated: 2026-12-18
references:
  - pkg/hades/src/gate/policy.rs
  - pkg/hades/src/gate/messages.rs
  - pkg/hades/src/gate/actor.rs
  - pkg/hades/src/gate/types.rs
  - pkg/hades/src/gate/debate.rs
  - pkg/hades/src/gate/debate_verify.rs
  - pkg/hades/src/gate/queries/load_roles.sql
  - pkg/hades/src/gate/queries/upsert_policy.sql
  - pkg/hades/src/gate/queries/is_open.sql
  - pkg/hades/src/ticket/debate.rs
  - pkg/hades/src/ticket/debate_node.rs
  - pkg/hades/src/workshop/drafts.rs
  - pkg/zeus/src/workshop/stages_room.rs
  - pkg/hades/src/app.rs
  - pkg/migrations/0067_gate_quorum.sql
  - pkg/migrations/0141_gate_debate_bindings.sql
---

# Gate Quorum Policies

A stage's gate is a **policy selection**: a configured quorum of reviewer roles, or a gate the user opens. This guide covers the quorum side: roles, membership, the policy, and the gate debate that opens the gate.

## The pieces

- **Scope** — `Global` or `Project { project_id }`. A role and its policy live in exactly one scope.
- **Role** — a named set of agents, plus the built-in human role of the scope. A **rule** is `role_id` plus `required_approvals`, the number of seats the role must back in the debate.
- **Policy** — a flat list of rules over roles of its own scope, combined with `And` or `Or`.

The human role id is `human:global` or `human:project:<project_id>`. It always has one member, the user. The seat exists only when a policy references the human role. The user then takes it as a `User` backer in the room, not as a participant session. The human role cannot be created or deleted.

Roles do not inherit: a project role never picks up global members, and a policy only references roles of its own scope.

## 1. Roles and policies — privileged

Role and policy management is user-only. It is served by the privileged `GateSudoService` (`UpsertRole`, `DeleteRole`, `AssignRole`, `UnassignRole`, `UpsertPolicy`, `DeletePolicy`). It is not public MCP, and no Yach UI edits roles in this revision.

`UpsertPolicy` refuses an empty id or a rule with zero `required_approvals` (`InvalidPolicyInput`), a rule naming a role of another scope (`ScopeMismatch`), an unknown role (`UnknownRole`), and a scope change on an existing policy (`ScopeMismatch`). Every accepted update bumps `revision` and re-evaluates the stages that reference the policy.

## 2. Read the roles and policies — public MCP

```json
// MCP: yach gate / listRoles
{ "scope": { "project": { "projectId": "<project id>" } } }
```

The reply lists the scope's human role first, then configured roles and their members. `listPolicies` takes the same scope argument. `readGateProgress` (`{ "ticketId", "stageNumber" }`) reports the selection, the evaluation, the per-rule evidence, the votes and, once open, the opening.

## 3. Select the policy for a stage — Workshop

Open **Workshop → Phases**, choose a step's gate, pick a quorum policy from the offered list, and enter the question the debate will answer. **Save** embeds the question and a copy of the policy in the stage selection. A blank question, an unknown policy id or a policy with no rules refuses the save (`stages_room.rs`, `drafts.rs`).

Check a selection against its project before saving it when you need to:

```json
// MCP: yach gate / validatePolicySelection
{ "projectId": "<project id>",
  "selection": { "quorum": { "policyId": "review-policy", "question": "Is the change ready?" } } }
```

A project-scoped policy may only be used by its own project; a global policy may be used by any project. Editing a policy changes only later Workshop saves. Existing stage snapshots keep the copy they embedded, and verification never reads the live policy. Re-saving a stage does not repair a run that is already blocked; only an override opens it.

## 4. The gate debate and progress

Agents do not vote on a quorum stage. Once the stage's flow completes, Ticket launches the stage's gate debate. Its roster is frozen at that moment: the user's seat when the policy references the human role, plus each spawned agent participant whose label maps to a frozen member with the same roles. Consensus that Gate verifies against the embedded policy opens the gate.

Direct votes are refused on a quorum stage. `castAgentVote` is not published over MCP. A user or review vote returns `QuorumVoteRefused` and writes nothing. A user approval (`Approve`) records its ledger decision but does not open a quorum gate.

## How a debate becomes an opening

- The roster is **frozen at reservation**. Each roster label maps to exactly one participant with the same roles; a mismatch blocks the stage as `mapping_mismatch`.
- Only a **consensus** can open a quorum. Gate checks the backers against the frozen roster and re-runs the policy: an `And` policy needs every rule satisfied, an `Or` policy any one rule.
- Nothing in the debate opens a blocked stage. A debate without consensus holds the stage as `blocked`, and a run that cannot reach its debate stays blocked; only a user override opens it. A user **override** opens the gate unconditionally and is stored separately from quorum evidence.
- The first opening of a stage is the only one. Later attempts never replace it.

### Worked example

Policy `review-policy` (`And`): role `reviewers` requires 1, and the human role requires 1. `reviewers` has agents `A` and `B`.

1. Reservation freezes the roster: `A` and `B` in `reviewers`, and the user in the human role.
2. The debate seats `A` and `B` and the user. Consensus names the backers `[A, User]`.
3. Gate maps both backers to distinct frozen identities. `reviewers` has one backer and the human role has one, so both rules pass.
4. The gate opens with basis `quorum`. The opening stores the policy copy, roster, participants, room, answer and backers.

If the debate ends without consensus, step 4 does not happen and the stage waits as `blocked`.

## Known pitfalls

| Issue | Fix |
|---|---|
| `QuorumVoteRefused` ("Quorum gates do not accept votes.") | Quorum stages take no votes. Seat the agent in the debate instead. |
| `AgentNotAuthorized` on an agent vote | The stage is `UserOpen`. Agents vote only as debate participants on quorum stages. |
| `no_focusing_question` block | The selection has no question or policy. Save the Workshop stage again so both are embedded. |
| `roster_unsatisfiable` block | The frozen roster cannot satisfy the policy, or the policy has no rules. Adjust the role membership or the policy and re-save the stage. |
| `mapping_mismatch` or `room_missing` block | A roster label did not map to exactly one participant, or the room no longer exists. Reconcile the stage. |
| `GateAlreadyOpen` | The stage's gate is already open. |
| The gate stays `waitingForWork` | Ticket has not reported the stage's flow as completed. |
| A user approval does not open the quorum gate | Approval records the ledger decision only. Use the debate, or an override. |

## Related

- [Gate domain](../architecture/gate-domain.md) — the domain's rules, evaluation order, debate binding and persistence.
- [Ticket domain](../architecture/ticket-domain.md) — stage sequencing and the gate debate launch.
- [Project domain](../architecture/project-domain.md) — the review workspaces Ticket prepares.
