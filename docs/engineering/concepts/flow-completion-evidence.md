---
title: Flow Completion Evidence
description: Durable terminal execution outcomes retained for stage evaluation after Flow prunes its own execution history.
type: concept
updated: 2026-11-17
references:
  - pkg/hades/src/ticket/completion.rs
  - pkg/hades/src/ticket/queries/record_completion.sql
  - pkg/hades/src/ticket/queries/completion_for_execution.sql
  - pkg/hades/src/ticket/handle.rs
  - pkg/migrations/0004_flow_completion.sql
---

Durable terminal outcomes that outlive Flow's retention pruning, so a stage can be settled from evidence instead of from live Flow state.

## What is stored

`flow_completions` is keyed by `execution_id` and holds `flow_id`, `status` and `completed_at`:

```sql
CREATE TABLE flow_completions (
    execution_id TEXT PRIMARY KEY NOT NULL,
    flow_id TEXT NOT NULL,
    status TEXT NOT NULL,
    completed_at INTEGER NOT NULL
);
```

Only terminal outcomes are stored. `record_snapshot` ignores `Active` and `Aborting`; `record_terminal_completion` accepts `Succeeded`, `Failed`, and `Aborted` and refuses anything else. The write is `INSERT OR IGNORE`, so each execution is persisted at most once and the **first** terminal outcome wins — a later contradicting broadcast does not overwrite it.

The in-memory view of one row is `FlowCompletion { flow_id, status }`; `flow_completion(execution_id)` returns `None` when the execution has not completed or has no durable row.

## The listener

`completion::listen` runs as an independent Tokio task, spawned by the Ticket domain's `handle::new`, not by the actor:

1. Receives `YachBroadcast::Flow(FlowBroadcast::ExecutionStatusChanged { snapshot, .. })` events.
2. For each terminal snapshot, calls `record_snapshot` to persist the outcome, then sends `SequenceEvent::Terminal` into the Ticket actor.
3. On `RecvError::Lagged`, sends `SequenceEvent::SessionsUnknown` and calls `reconcile_terminals` to recover missed broadcasts.
4. Also forwards `DiscussBroadcast::SessionReady` as `SequenceEvent::SessionReady`.
5. Exits on `RecvError::Closed`.

## Startup reconciliation

`reconcile_terminals` lists terminal executions via `dispatch_list_terminal_executions`, fetches each execution's detail via `dispatch_get_execution_detail`, and records the snapshot. This fills gaps from earlier runs and from lagged broadcasts, keeping the durable record consistent with Flow's terminal state.

## Who reads it

Stage evaluation, settlement, and the record read path all consult the durable row rather than Flow's in-memory retention:

- `engine::process` requires a completion before it evaluates the gate or freezes a disposition.
- `settle::cancel_run` waits for the completion before discarding work.
- `approve::approve` verifies a non-interactive stage's completion before recording an approval.
- `record_levels` skips a running stage that has no completion yet.

For a stage that ran on another machine, the controller records the returned execution's terminal status through the same `record_terminal_completion` path, so the evidence is identical whether the work ran locally or remotely.

## Related

- [Ticket domain](../architecture/ticket-domain.md)
- [Ticket–Flow integration](../architecture/ticket-flow-integration.md)
- [Job records](job-records.md)
