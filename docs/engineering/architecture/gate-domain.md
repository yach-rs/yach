---
title: Gate Domain
description: Policy-only Yach bus domain that records user gate decisions and evaluates whether a stage's gate is open.
type: architecture
updated: 2026-11-11
references:
  - pkg/src/gate/domain.rs
  - pkg/src/gate/handle.rs
  - pkg/src/gate/messages.rs
  - pkg/src/gate/types.rs
  - pkg/src/gate/actor.rs
  - pkg/src/gate/queries/0011_gate_decisions.sql
  - pkg/src/gate/queries/insert_decision.sql
  - pkg/src/gate/queries/list_decisions.sql
  - pkg/src/gate/queries/evaluate_decisions.sql
---

# Gate Domain

Gate is a policy-only Yach bus domain. It records user decisions (approve / decline / override) and answers one question: *is this stage's gate open?* It holds no node kinds, performs no workspace work, and owns no Flow lifecycle. Ticket stages are `(flow, gate)` pairs; Gate only evaluates the `gate` half.

## Bus surface

Every operation on Gate is **privileged** — exposed through the generated sudo service, never through a public RPC request. `GateRequestPayload` variants carry `#[serde(skip)]` and `#[privileged(reason = "...")]`.

| Operation | Purpose | Inputs |
|---|---|---|
| `EvaluateGate` | Internal policy check driven by Ticket. | `rule: GateRule`, `evidence: StageOutcomeEvidence` |
| `ListDecisions` | Read decision history for one stage. | `ticket_id`, `stage_number` |
| `Approve` | Record approval bound to terminal execution evidence. | `ticket_id`, `stage_number`, `basis: ApprovalBasis` |
| `Decline` | Record a user decline decision. | `ticket_id`, `stage_number` |
| `OverrideGate` | Force-open a gate regardless of rule or completion state. | `ticket_id`, `stage_number` |

The name `OverrideGate` (not `Override`) exists because `override` is a Rust reserved word and the generated sudo-service method must remain valid Rust.

## Rules and evaluation

`GateRule` is the only policy switch:

```rust
enum GateRule { FlowCompletes, FlowCompletesWithApproval }
```

`EvaluateGate` receives `StageOutcomeEvidence` owned by Ticket — including the `FlowExecutionId` of the current stage run. Evaluation is pure: it queries the decision history for `(ticket_id, stage_number)`, then walks a match in this order:

1. Any recorded `Override` → `Open`. Override is available **early**, before flow completion and before any approval.
2. `FlowCompletes` + `flow_completed` → `Open`.
3. `FlowCompletes` + `!flow_completed` → `WaitingForWork`.
4. `FlowCompletesWithApproval` + any stored approval with a mismatched basis AND no stored approval with a fully matching basis → `BasisExecutionMismatch` error. This check runs **before** the `flow_completed` test — a mismatch fires regardless of whether work has finished.
5. `FlowCompletesWithApproval` + `!flow_completed` → `WaitingForWork`.
6. `FlowCompletesWithApproval` + a stored approval whose basis fully matches the current evidence → `Open`.
7. `FlowCompletesWithApproval` (no approval, work completed) → `WaitingForApproval`.

A basis "fully matches" when all three fields — `ticket_id`, `stage_number`, `execution_id` — equal the current evidence; a basis is "mismatched" when any stored approval has at least one differing field. One stale approval plus one matching approval does **not** trigger mismatch: `matching_approval` is true, so the `stale_approval && !matching_approval` guard fails. `Decline` decisions are persisted and listed but **do not affect evaluation**. Closing or reopening a stage is Ticket's concern; Gate only records the user's expressed decision.

## Durable decision history

Decisions live in `gate_decisions` (migration `0011_gate_decisions`). One row per decision, ordered by `recorded_at, rowid` so "latest applicable" is stable across ties. Schema enforces that only `approval` rows carry a basis:

```sql
CHECK (
  (kind = 'approval' AND basis_ticket_id IS NOT NULL
   AND basis_stage_number IS NOT NULL AND basis_execution_id IS NOT NULL)
  OR (kind != 'approval' AND basis_ticket_id IS NULL
      AND basis_stage_number IS NULL AND basis_execution_id IS NULL)
)
```

`kind` text values are `'approval'`, `'decline'`, `'override'` — the only values the DDL `CHECK` permits. `DecisionKind::as_str` produces exactly those three; `DecisionKind::parse` rejects anything else with `GateError::StoredDecisionInvalid`.

Each `GateDecision` carries `id`, `ticket_id`, `stage_number`, `kind`, `signer`, optional `basis`, and `recorded_at` (UTC seconds). The current release writes `DecisionSigner::Unsigned` for every decision, including approvals. `DecisionSigner::User` exists as a forward slot in the enum but no code path produces it today; there is no cryptographic commitment behind either variant. No user identity or authentication scheme is invented here.

On read, `DecisionKind::parse` returns `GateError::StoredDecisionInvalid` for unknown `kind` text and `DecisionSigner::parse` returns `GateError::StoredSignerInvalid` for unknown `signer` text. Malformed basis rows (mixed null/non-null triple) surface as `BasisMismatch`; non-UUID `execution_id` text surfaces as `StoredDecisionInvalid`.

## Approval is evidence, not a landing precondition

Ticket composes `ApprovalBasis` from its own terminal verification of the stage's execution, then sends it to Gate. Gate stores it verbatim — it does not verify `flow_completed` at write time. At evaluation time, a stored approval participates in two checks in this order: first the mismatch check (independent of `flow_completed`), then the completion check. A single stale approval against a different execution, with no matching approval present, produces `BasisExecutionMismatch` even if the current flow has not yet completed. Gate never observes Flow completion directly; it trusts Ticket's `StageOutcomeEvidence`.

## Persistence, broadcast, and replay

`record_decision` runs in this order:

1. Persist the row via `INSERT_DECISION_SQL`.
2. Call `let _ = broadcasts.send(...).await` — the `await` only waits for mpsc buffer capacity, not for any listener (including Ticket) to process the event. The `let _ =` drops send errors silently; failure does not roll back the stored row.
3. Return `GateDecisionRecorded { decision }` to the caller.

The durable row is the source of truth. Consumers that need decisions reconcile by rereading via `ListDecisions`; there is no guaranteed delivery or per-listener ack. Ticket subscribes to `GateBroadcast` for timely notification, but the durable history is what both sides can always re-read.

`GateBroadcast::DecisionRecorded` is published on the global aves `EventBus` — there is no per-ticket filter. Ticket does its own routing on receipt.

The request direction is one-way: Ticket calls Gate; Gate never calls Ticket.

## SQL text boundary

Production SQL lives in `pkg/src/gate/queries/*.sql` and is bound to module-level constants with `include_str!`:

- `INSERT_DECISION_SQL` — single-row insert, 9 positional parameters.
- `LIST_DECISIONS_SQL` — returns every decision for `(ticket_id, stage_number)` ordered by `recorded_at, rowid`.
- `EVALUATE_DECISIONS_SQL` — returns only `(kind, basis_*)` columns, same order, for the policy loop.
- `GATE_DECISIONS_SQL` — the migration DDL, registered in the shared migration queue.

## Protocol usage

Callers interact with Gate through the generated sudo service (`GateSudoService`), never through a public RPC procedure. Schematic, not a runnable transcript:

```
# Stage has terminal evidence execution_id=E1; rule is FlowCompletesWithApproval.
gate.EvaluateGate(rule=FlowCompletesWithApproval, evidence={..., stage_number=2, execution_id=E1, flow_completed=true})
# → GateEvaluation::WaitingForApproval

gate.Approve(ticket_id, stage_number=2, basis={..., stage_number=2, execution_id=E1})
# → GateDecisionRecorded { decision: GateDecision { kind: Approval, signer: Unsigned, basis: Some(...) } }

gate.EvaluateGate(rule=FlowCompletesWithApproval, evidence={..., stage_number=2, execution_id=E1, flow_completed=true})
# → GateEvaluation::Open

# A single Override row, even before completion, makes the gate Open immediately.
```

## What Gate is not

- Not a Flow node kind and not a workspace operation.
- Not an observer of Aves Flow completion — that signal comes from Ticket.
- Not an authentication boundary — `DecisionSigner` has no cryptographic backing.
- Not a state machine for stage lifecycle — stage advancement is Ticket's.

## Related

- [Ticket domain](ticket-domain.md) — stage sequencing, terminal verification, and the owner of `StageOutcomeEvidence` and `ApprovalBasis`.
- [Project domain](project-domain.md) — workspace and commit-back; Ticket calls into Project, not Gate.
- [Ticket–Flow integration](ticket-flow-integration.md) — how Ticket observes the `FlowExecutionId` that Gate uses as approval basis.
- [Ticket–Discuss integration](ticket-discuss-integration.md) — the interactive session that produces the work a gate eventually evaluates.
- Gate's display text lives in [`pkg/src/application_ui/labels/gate.rs`](../../../pkg/src/application_ui/labels/gate.rs); the bus request types (`GateRequestPayload`) live in [`pkg/src/gate/messages.rs`](../../../pkg/src/gate/messages.rs); shared policy types (`GateRule`, `GateEvaluation`, `GateError`, `ApprovalBasis`, `StageOutcomeEvidence`) live in [`pkg/src/gate/types.rs`](../../../pkg/src/gate/types.rs).
