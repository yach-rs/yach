---
title: Gate Domain
description: Policy-only Yach bus domain that evaluates a ticket stage's gate against a quorum policy and records the first durable opening.
type: architecture
updated: 2026-11-20
references:
  - pkg/hades/src/gate/policy.rs
  - pkg/hades/src/gate/messages.rs
  - pkg/hades/src/gate/domain.rs
  - pkg/hades/src/gate/handle.rs
  - pkg/hades/src/gate/identity.rs
  - pkg/hades/src/gate/actor.rs
  - pkg/hades/src/gate/types.rs
  - pkg/hades/src/gate/mod.rs
  - pkg/hades/src/gate/queries/load_roles.sql
  - pkg/hades/src/gate/queries/load_votes.sql
  - pkg/hades/src/gate/queries/load_policy.sql
  - pkg/hades/src/gate/queries/load_policy_rules.sql
  - pkg/hades/src/gate/queries/upsert_policy.sql
  - pkg/hades/src/gate/queries/is_open.sql
  - pkg/hades/src/gate/queries/insert_opening.sql
  - pkg/hades/src/gate/queries/insert_override_opening.sql
  - pkg/hades/src/gate/queries/user_open_decision.sql
  - pkg/hades/src/gate/queries/latest_user_vote.sql
  - pkg/hades/src/gate/queries/agent_decision_target.sql
  - pkg/hades/src/gate/queries/agent_vote_role.sql
  - pkg/hades/src/gate/queries/load_active_instance.sql
  - pkg/hades/src/gate/queries/affected_instances_for_policy.sql
  - pkg/hades/src/gate/queries/affected_instances_for_role.sql
  - pkg/hades/src/gate/queries/ensure_human_role.sql
  - pkg/hades/src/gate/queries/unlock_candidates.sql
  - pkg/migrations/0067_gate_quorum.sql
  - pkg/hades/src/app.rs
  - pkg/hades/src/ticket/review.rs
  - pkg/hades/src/ticket/archived.rs
  - pkg/hades/src/ticket/engine.rs
  - pkg/hades/src/ticket/decisions.rs
  - pkg/hades/src/user/actor.rs
  - ../aves/crates/corv/src/discuss/identity.rs
  - ../aves/crates/corv/src/discuss/queries/read_identity_binding.sql
---

# Gate Domain

Gate is a policy-only Yach bus domain. It answers one question — *may this ticket stage's gate open?* — by evaluating the stage's policy selection against live role membership and the execution's vote ledger, and it persists the **first** durable opening of that stage. Gate runs no flow, prepares no workspace and checks nothing of its own.

## Ownership and boundaries

- Gate owns roles and their membership, quorum policies and revisions, votes, the legacy decision ledger, per-stage evaluation instances and gate openings.
- Ticket owns stage sequencing, the child Flow dispatch, and the review dispatch that asks agents to vote. Project owns workspaces and commit-back.
- Calls travel one way: Ticket, Project, the User domain and the shell read Gate through its sudo service; Gate calls none of them back.

## Bus surface

Public operations are the MCP server `yach gate` (`pkg/hades/src/app.rs`). Everything else is privileged and reachable only through the generated `GateSudoService` (`pkg/hades/src/gate/domain.rs`).

| Operation | Purpose |
|---|---|
| `castAgentVote` | Record an agent's vote. The caller sends no identity. |
| `listRoles` | Roles of one scope, built-in human role first. |
| `listPolicies` | Policies of one scope. |
| `validatePolicySelection` | Whether a selection is usable for a project. |
| `readGateProgress` | Live or frozen progress of one stage. |

Privileged sudo operations: `EvaluateGate`, `ListDecisions`, `ListUnlockCandidates`, `Approve`, `OverrideGate`, `CastUserVote`, `RecordReviewVote`, `UpsertRole`, `DeleteRole`, `AssignRole`, `UnassignRole`, `UpsertPolicy`, `DeletePolicy`. Role and policy management is user-only authority and is **not** public MCP. `AttributedAgentVote` is internal: the adapter builds it, the actor consumes it.

## Identity of a vote

`handle.rs` starts `identity.rs` beside the actor. Public `CastAgentVote` is intercepted there: the adapter reads the verified `AuthProjection` issuer and subject, asks Corv's `DiscussIdentityService` to resolve them into a session identity, and forwards an internal `AttributedAgentVote`. Every other request keeps its original `AuthProjection` and reaches the actor through the generated handler.

Corv's binding is keyed by `(issuer, subject)` and is flagged ambiguous when the pair points at two sessions; ambiguous bindings are refused. A vote stores `discuss_session_id` and `node_execution_id` for attribution, but counting uses only `GateIdentity` — `User`, or `Agent { provider, name }` — an identity configured independently of any session. The guarantee is therefore *the voter is the identity Corv's binding names*: a binding carries no session incarnation, so a recreated session id resolves to the previously bound identity, and Gate verifies no signature.

## Policy model

- `RoleScope` is `Global` or `Project { project_id }`. A role belongs to exactly one scope and there is **no inheritance**: evaluation loads only the roles of the policy's own scope, so a project role never inherits global members and no membership is filtered per ticket.
- The human role is built in and per scope: `human:global` and `human:project:<project_id>` (`RoleScope::human_role_id`). `listRoles` always returns it first, with the single member `User`; `UpsertRole`/`DeleteRole` refuse ids starting with `human:`.
- `QuorumRule { role_id, required_approvals }` is a threshold over one role's live membership. `required_approvals` must be greater than zero.
- `CombinationMode` is `And` or `Or` over a **flat** rule list — rules are not nested and never inherit one another.
- `GatePolicySelection` is what a stage selects: `Quorum { policy_id }` or `UserOpen`.
- `QuorumPolicy` carries a `revision` that `upsert_policy.sql` increments on every update.

## Evaluation

`evaluate_policy` in `pkg/hades/src/gate/policy.rs` is pure: it reads the policy, the roles of its scope and the execution's votes, and returns an outcome plus evidence.

1. **Latest vote wins.** Votes are folded per identity; the highest `seq` (the `gate_votes` autoincrement) replaces the earlier one. One agent voting twice counts once.
2. **Members.** A rule's eligible members are its role's members in the policy's scope, except the scope's human role, whose members are always exactly `{User}`.
3. **Counts.** `yes` counts members whose latest vote is Yes; `undecided` counts members with no vote; a member whose latest vote is No counts as neither — a no withdraws that reviewer's possible approval.
4. **Pass and impossibility.** A rule passes when `yes >= required_approvals`. A rule is impossible when it is invalid (missing role, role in another scope, zero threshold) or when `yes + undecided < required_approvals` — the remaining members can no longer reach the threshold.
5. **Outcome.** An empty rule list is `UserOpenOnly`; any invalid rule is `Impossible`; otherwise `And` passes only when every rule passes and is impossible when any rule is impossible, `Or` passes when any rule passes and is impossible only when every rule is impossible; the rest is `Waiting`.

`Passed` → `Open`, `Impossible` → `Blocked`, `Waiting`/`UserOpenOnly` → `WaitingForApproval`.

## Opening

The actor upserts the stage's `gate_instances` row, then:

- an existing opening wins: the gate is already open and stays open;
- the flow has not completed → `WaitingForWork` — **a gate never opens because a check passed**; Gate has no check concept, and the policy is consulted only after Ticket reports the stage's flow completed;
- a `UserOpen` selection, or a policy with no rules, takes the user-open path: a user approval bound to the same execution, or the latest user vote of `yes`, opens the gate with basis `user_open`; otherwise `WaitingForApproval`;
- a quorum that passes opens the gate with basis `quorum` and the frozen policy evidence; `Impossible` yields `Blocked`.

`gate_openings` is keyed by `(ticket_id, stage_number)` and inserted with `INSERT OR IGNORE`, so the **first** opening is the only one — later openings never replace it. Quorum evidence freezes the policy id, its revision, the mode and, per rule, the role, threshold, eligible count, yes count, undecided count and the ids of the counted votes. Editing a policy afterwards bumps its revision and leaves the stored evidence untouched.

`OverrideGate` is unconditional and separate: the decision and a `gate_openings` row of basis `override` are written in one transaction, before any policy is resolved, and `is_open.sql` also treats an override decision as open on its own.

## Authorization of agent votes

An agent vote is accepted only for a running stage of an active ticket whose flow reached a terminal completion, whose execution matches the stage and the evaluation instance, whose selection is a quorum, and whose agent is assigned to a role the policy references (`agent_decision_target.sql`, `agent_vote_role.sql`). Otherwise the vote is refused with `AgentNotAuthorized`.

## Persistence and broadcasts

Tables live in `pkg/migrations/0067_gate_quorum.sql`: `gate_roles`, `gate_role_assignments`, `gate_quorum_policies`, `gate_quorum_policy_rules`, `gate_votes`, `gate_openings`, `gate_instances`. The legacy `gate_decisions` table (migration `0011`, signers in `0065`) still holds user approvals and overrides; migration 0067 backfilled votes and openings from it and rewrote the **live** `ticket_stages` selectors — `flowCompletesWithApproval` became a project quorum policy and `flowCompletes` became `userOpen`. The immutable archived Parquet shapes are untouched; `pkg/hades/src/ticket/archived.rs` decodes them read-only, where the old selectors are history labels and the gate reads `userOpen`.

Production SQL lives in `pkg/hades/src/gate/queries/*.sql`, bound to module constants with `include_str!`.

`GateBroadcast` carries `DecisionRecorded`, `VoteRecorded` and `EvaluationChanged` on the global bus with no per-ticket filter; Ticket routes all three into its sequence evaluator (`pkg/hades/src/ticket/decisions.rs`). `EvaluateGate` broadcasts nothing. A recorded vote broadcasts `VoteRecorded` and re-evaluates the instance, which may persist a quorum opening. Role membership changes and policy edits re-evaluate the affected active, currently running, not-yet-opened instances and broadcast `EvaluationChanged` for each.

`ListUnlockCandidates` reads the legacy decision ledger only — User-origin approvals and overrides (`signer = 'user'`, an origin label rather than a signature), bounded to 128 rows per page. Votes in `gate_votes` are never unlock candidates, so a direct user or agent vote does not by itself qualify the user domain's first-touch check (`pkg/hades/src/user/actor.rs`).

## Stage run basis

`StageRunBasis` is `Execution { execution_id, .. }` for a Flow-backed stage or `Conversation` for a Sonya conversation stage. `execution_id()` returns `None` for `Conversation`, so conversation gates record no execution id. A quorum policy is refused on a conversation basis.

## What Gate is not

- Not a Flow node kind, a workspace operation or a check runner.
- Not an authority signer: `DecisionSigner` is an origin label and `GateIdentity` is a provider/name pair.
- Not a stage lifecycle owner: Ticket advances stages.
- No live decline: `DecisionKind::Decline` survives only in the legacy ledger; the live equivalent is a user vote of `no`.
- No Sonya grant: an agent may vote only when it is assigned to a role the selected policy references.

## Related

- [Gate quorum policies](../guides/gate-quorum-policies.md) — configuring roles, policies, votes and openings.
- [Ticket domain](ticket-domain.md) — stage sequencing and the owner of the flow-completion evidence Gate consumes.
- [Project domain](project-domain.md) — workspaces and commit-back; Ticket calls into Project, not Gate.
- [Ticket–Flow integration](ticket-flow-integration.md) — where the stage's `FlowExecutionId` comes from.
- [Flow completion evidence](../concepts/flow-completion-evidence.md).
