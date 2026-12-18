---
title: Gate Domain
description: Policy-only Yach bus domain that decides whether a ticket stage's gate opens and records its first durable opening, including the verified gate debate behind quorum openings.
type: architecture
updated: 2026-12-18
references:
  - pkg/hades/src/gate/actor.rs
  - pkg/hades/src/gate/debate.rs
  - pkg/hades/src/gate/debate_verify.rs
  - pkg/hades/src/gate/policy.rs
  - pkg/hades/src/gate/types.rs
  - pkg/hades/src/gate/messages.rs
  - pkg/hades/src/gate/domain.rs
  - pkg/hades/src/gate/identity.rs
  - pkg/hades/src/gate/queries/reserve_debate_binding.sql
  - pkg/hades/src/gate/queries/read_debate_binding.sql
  - pkg/hades/src/gate/queries/affected_instances_for_policy.sql
  - pkg/hades/src/ticket/debate.rs
  - pkg/hades/src/ticket/debate_node.rs
  - pkg/hades/src/ticket/debate_outcome.rs
  - pkg/hades/src/ticket/handle.rs
  - pkg/hades/src/ticket/decisions.rs
  - pkg/hades/src/project/workspace/hook.rs
  - pkg/hades/src/workshop/drafts.rs
  - pkg/hades/src/user/actor.rs
  - pkg/hades/src/app.rs
  - pkg/hermes/src/store/debates.rs
  - pkg/migrations/0067_gate_quorum.sql
  - pkg/migrations/0141_gate_debate_bindings.sql
---

# Gate Domain

Gate is a policy-only Yach bus domain. It answers *may this ticket stage's gate open?* and records the **first** durable opening of that stage. Gate runs no flow, prepares no workspace and launches nothing.

## Ownership

- Gate owns roles and memberships, quorum policies and revisions, the stage's debate binding with its frozen roster, the user-open decision and vote ledger, evaluation instances and openings.
- Ticket owns sequencing, registers the `GateDebate` node (`ticket/handle.rs`), launches a quorum stage's gate debate and settles the stage. Project owns workspaces and commit-back.
- Calls run one way: Ticket, Project, the User domain and the shell call Gate's sudo service. Gate calls none of them back.

## Bus surface

Public MCP `yach gate` (`app.rs`): `listRoles`, `listPolicies`, `validatePolicySelection`, `readGateProgress`.

Privileged, through `GateSudoService` (`gate/domain.rs`): `EvaluateGate`, `ListDecisions`, `ListUnlockCandidates`, `Approve`, `OverrideGate`, `CastUserVote`, `RecordReviewVote`, the management operations (`UpsertRole`, `DeleteRole`, `AssignRole`, `UnassignRole`, `UpsertPolicy`, `DeletePolicy`) and the debate operations (`VerifyDebate`, `RecordDebateBinding`, `ReadDebateBinding`, `ReadDebateBindingForRoom`). Management is user-only and not public. No Yach UI calls it in this revision.

`castAgentVote` is generated but filtered out of the published surface (`GATE_OPERATIONS` in `app.rs`). `AttributedAgentVote` is internal.

## Yach debate surfaces

- `yach_debate` publishes eight local tools to debate participants: `listen`, `raiseHand`, `lowerHand`, `speak`, `propose`, `agree`, `disagree`, `getProposal`. Its remote list is empty.
- Operator control is a separate privileged path: `debate_sudo_service()` returns Corv's `DebateOperatorService`, booted with `DebateBootOptions { config_dir: <data root> }`. It is never published.
- Takeoff refuses Corv's standard `DebateNode`, including one nested under Sequence, Selector, Fallback, Parallel or AlwaysSucceed (`refuse_standard_debate`). Only Gate's `GateDebate` kind runs, and only Ticket launches it. Neither kind is in the Workshop stage catalog (`stage_node_kind_allowed`).

## Policy model

- `RoleScope` is `Global` or `Project { project_id }`. A role has one scope and **no inheritance**.
- The human role is built in per scope (`human:global`, `human:project:<project_id>`). Its only member is `User`.
- `QuorumRule { role_id, required_approvals }` is a threshold above zero. `CombinationMode` is `And` or `Or` over a flat rule list.
- `GatePolicySelection` is `Quorum { policy_id, question, policy }` or `UserOpen`. A Workshop save embeds the question and a copy of the policy in the stage selection. Verification compares the stored instance selection with the copy saved in the binding; it never reads the live policy.
- `QuorumPolicy.revision` increments on every update.

## Evaluation

`evaluate_policy` (`gate/policy.rs`) is pure. It folds the latest vote per identity, counts each rule's eligible members and returns `Passed`, `Waiting` or `Impossible`; an empty rule list is `UserOpenOnly`. Debate verification calls it with backer votes over the frozen roster. `evaluate_on` (`gate/actor.rs`) calls it with no votes, only to detect impossibility.

`evaluate_on` decides a stage's evaluation in this order:

1. An existing opening: `Open`.
2. Flow not completed: `WaitingForWork`.
3. `UserOpen`: a user approval bound to the execution, or the latest user `yes` vote, opens the gate with basis `user_open`; otherwise `WaitingForApproval`.
4. Quorum: a binding that is blocked, has a non-consensus outcome, or whose frozen roster makes the policy impossible is `Blocked`. Otherwise `WaitingForApproval`. A quorum never opens here.

## Opening

The actor upserts the `gate_instances` row, then applies the evaluation above. `gate_openings` is keyed by `(ticket_id, stage_number)` and written with `INSERT OR IGNORE`: the first opening is the only one.

`OverrideGate` is unconditional and separate. It writes its decision and a basis-`override` opening in one transaction, before any policy is resolved. `is_open.sql` also counts an override decision as open.

`OpeningEvidence` variants: `Debate` (current quorum evidence), `UserOpen`, `Override`, `Historical`, and `Quorum` (per-rule counts from the former vote ledger). No current path writes `Quorum`; it is read only for historical openings.

Saving a policy bumps its revision and re-evaluates the stages that reference it (`affected_instances_for_policy.sql`). Verification never reads the live policy, so live edits do not change existing snapshots. Re-saving a Workshop stage changes only later work; an existing blocked run stays blocked until an override opens it.

## Debate-backed quorum

A quorum stage opens only when its gate debate reaches consensus that satisfies the embedded policy. Ticket launches the debate; Gate reserves, records and verifies it.

- **Reservation** (`ticket/debate.rs`, `gate_debate_bindings` in migration `0141`). Gate writes the child flow id, node id and a roster **frozen** from the scope's roles and the human role. The roster is not re-read later.
- **Projection.** `And` needs every rule feasible on the roster; `Or` drops unattainable rules. An empty roster, no rules or no participants is `roster_unsatisfiable`. A selection with no policy or question holds as `no_focusing_question` and never launches.
- **Adapter** (`ticket/debate_node.rs`). It binds the exact child flow and room. Each roster label must map to exactly one participant with the same roles, otherwise the node is cancelled and blocked as `mapping_mismatch`. A room missing on resume is `room_missing`. Transient transport errors retry as running; unparsable stored data fails closed.
- **Outcome.** The adapter records the typed outcome, including failed and cancelled, before the Flow reports terminal.
- **Verification** (`gate/debate_verify.rs`). Runs after the flow completes. It requires the gate instance's stored selection to match the binding's saved policy, a terminal binding with a consensus outcome and present participants. Backers must map to distinct frozen identities, and the policy must pass over the frozen roster. Only then does Gate persist `Open` with `OpeningEvidence::Debate`: policy copy, roster, participants, child correlation, room id, proposal id, answer and backers. A non-consensus or blocked binding is `Blocked` and held for reconciliation; nothing in the debate opens it.
- **Failure.** A failed or aborted flow with no stored evidence, while started or bound, is blocked as `flow_failed_without_evidence` (`ticket/debate_outcome.rs`).
- **Re-drive.** Ticket routes terminal snapshots to `debate_outcome::handle`; reconciliation re-reads progress and recovers a terminal child.

The human seat exists only when the embedded policy references the human role; the user then backs as a `User` backer, not as a participant session. Participant label mapping applies to spawned agents only. A debate opening writes no `gate_votes` row.

## Vote refusal

A user, review or agent vote on a quorum stage returns `QuorumVoteRefused` and writes no row. On `UserOpen` stages a user vote is recorded, and an attributed agent vote is refused with `AgentNotAuthorized`; agents count only as debate participants. Agent requests still resolve through `identity.rs` before refusal; no path counts an agent vote.

`Approve` writes a user-origin approval decision to the legacy ledger. `DecisionSigner` is an origin label, not a signature. On a quorum stage the decision does not open the gate.

## Persistence and broadcasts

Tables: `pkg/migrations/0067_gate_quorum.sql` (`gate_roles`, `gate_role_assignments`, `gate_quorum_policies`, `gate_quorum_policy_rules`, `gate_votes`, `gate_openings`, `gate_instances`) and `0141` (`gate_debate_bindings`). The legacy `gate_decisions` table still holds user approvals and overrides. Production SQL lives in `gate/queries/*.sql`.

`GateBroadcast` carries `DecisionRecorded`, `VoteRecorded` and `EvaluationChanged` globally; Ticket routes them through `decisions.rs`. Debate verification broadcasts `EvaluationChanged` when it blocks or opens. A user-open vote broadcasts `VoteRecorded`. `EvaluateGate` broadcasts nothing.

`ListUnlockCandidates` reads only the legacy ledger (user-origin approvals and overrides). `gate_votes` rows are never unlock candidates (`user/actor.rs`).

Debate room snapshots are read from Hermes (`pkg/hermes/src/store/debates.rs`). The Zeus rules are in the [Chat UI rules](../../../pkg/zeus/src/chat/AGENTS.md#debate-rooms-desktop-only).

## Stage run basis and boundaries

`StageRunBasis` is `Execution` for Flow-backed stages or `Conversation` for Sonya conversation stages. Conversations record no execution id and refuse quorum policies.

Gate is not a Flow node kind, workspace operation or check runner, and not a stage lifecycle owner: Ticket advances stages. There is no live decline; the live equivalent is a user `no` vote.

## Related

- [Gate quorum policies](../guides/gate-quorum-policies.md) — configuring roles, policies, debates and openings.
- [Ticket domain](ticket-domain.md) — stage sequencing, the gate debate launch and settlement.
- [Project domain](project-domain.md) — workspaces and commit-back.
- [Flow completion evidence](../concepts/flow-completion-evidence.md).
