---
title: Flow Completion Evidence
description: Durable terminal execution outcomes retained for gate evaluation after Flow prunes its own execution history.
type: concept
updated: 2026-11-10
references:
  - pkg/src/ticket/completion.rs
  - pkg/src/ticket/queries/record_completion.sql
  - pkg/src/ticket/queries/completion_for_execution.sql
---

Durable terminal outcomes that outlive Flow's retention pruning, available to gate evaluation.

## What is stored

A `FlowCompletion` records one terminal execution:

```rust
pub(crate) struct FlowCompletion {
    execution_id: FlowExecutionId,
    flow_id: FlowId,
    status: FlowExecutionStatus,  // Succeeded | Failed | Aborted
    completed_at: i64,
}
```

Active and Aborting executions are not recorded. The `flow_completions` table is keyed by `execution_id` with `INSERT OR IGNORE`, so each execution is persisted at most once regardless of how many broadcasts arrive.

## The listener

`start_flow_completion_listener` spawns a Tokio task that:

1. Calls `reconcile_flow_completions` before entering the receive loop, filling gaps from prior runs.
2. Receives `YachBroadcast::Flow(FlowBroadcast::ExecutionStatusChanged { snapshot, .. })` events.
3. For each terminal snapshot, calls `record_snapshot` to persist the outcome.
4. On `RecvError::Lagged`, calls `reconcile_flow_completions` again to recover missed broadcasts.
5. Exits on `RecvError::Closed` or a shutdown signal from a `watch` channel.

The listener handle is a `FlowCompletionListener` that signals shutdown via the watch channel and aborts the task on drop. `YachBackend` stores the handle and calls `listener.stop().await` during shutdown.

## Startup reconciliation

`reconcile_flow_completions` lists terminal executions via `dispatch_list_terminal_executions`, then fetches each execution's detail via `dispatch_get_execution_detail`, and records the snapshot. This runs once at listener start and again on any broadcast lag, ensuring the durable record matches Flow's terminal state even when broadcasts are missed.

## Gate knowledge

Flow completion evidence is available to gate evaluation without depending on Flow's in-memory retention. The `flow_completion(execution_id)` query has no caller yet and carries the PRD 1002 dead-code marker (`flow_completion.rs:72-74`). When a caller exists, it will receive the terminal outcome, or `None` if the execution has not yet completed or is not in the durable record.

## Related

- [Readiness service](../architecture/readiness-service.md)
- [Honest session continuity](honest-session-continuity.md)
