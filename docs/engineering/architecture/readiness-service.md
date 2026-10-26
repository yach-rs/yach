---
title: Readiness Service
type: architecture
updated: 2026-11-10
references:
  - pkg/src/readiness/mod.rs
  - pkg/src/readiness/service.rs
  - pkg/src/readiness/permission_sets.rs
  - pkg/src/readiness/session_tracker.rs
  - pkg/src/readiness/join_results.rs
  - pkg/src/readiness/flow_completion.rs
  - pkg/src/readiness/workspace_session.rs
  - pkg/src/bridges/discuss/manager.rs
  - pkg/src/bridges/mod.rs
  - pkg/src/backend.rs
  - pkg/src/application_ui/labels/readiness.rs
---

# Readiness Service

Yach-owned backend service that stores readiness data and composes workspace sessions. It is not a bus domain: no MCP publication, no bus identity, no extra runtime. It holds no locks beyond database transactions and is consumed only by the Discuss bridge.

## Composition and lifecycle

`ReadinessService` stores the configuration directory and two runtime services:

```rust
pub(crate) struct ReadinessService {
    pub(super) config_dir: Arc<PathBuf>,
    pub(super) bus_requests: Arc<BusRpcContext>,
    pub(super) broadcasts: broadcast::Receiver<YachBroadcast>,
}
```

Backend construction in `YachBackend::start`:

1. `Runtime::start` completes.
2. `ReadinessService::new(config_dir, runtime.rpc_context(), runtime.subscribe_broadcasts())` wraps the inputs in an `Arc` behind a `OnceLock`.
3. `start_flow_completion_listener()` spawns the Flow completion consumer and reconciles terminal executions.
4. The listener handle is stored on `YachBackend` and stopped during shutdown, before `maintain_database`.

`readiness_service()` is the getter; it panics if called before `start` populates the `OnceLock`. `Bridges::new` takes the `Arc<ReadinessService>` and passes it into `DiscussBridge::new`.

## Database-only serialization

All persistence goes through the shared local database opened per call with `open_local_db(&config_dir)`. The service owns three migration tables:

| Migration | Table | Purpose |
|---|---|---|
| `0002_permission_sets.sql` | `permission_sets`, `flow_permission_grants` | Harness-neutral permission storage |
| `0003_session_tracker.sql` | `session_tracker`, `session_join_outcomes` | Session driver tracking and cached join outcomes |
| `0004_flow_completion.sql` | `flow_completions` | Terminal execution evidence |

The `session_tracker_mark` query uses `ON CONFLICT DO UPDATE`; `flow_completion_record` uses `INSERT OR IGNORE` so each execution is recorded at most once.

## Operations

### Session driver tracking

Best-effort record of who drives a provider-owned session. `session_driver` defaults sessions without a row to `SessionDriver::Yach`. `mark_handed_over` and `mark_taken_back` toggle between `Yach` and `Harness`. The Discuss bridge's `send_user_turn` consults the driver and returns `BridgeError::HarnessDrivenSession` when the session is marked harness-driven. See [Session driver tracking](../concepts/session-driver-tracking.md).

### Permission sets

Harness-neutral permission definitions and per-flow grants. Five stable ids are seeded by migration. `list_permission_sets`, `add_permission_set`, `grant_permission_set_to_flow`, `withhold_permission_set_from_flow`, and `flow_permission_grants` store and assign only — there is no enforcement. See [Permission sets](../concepts/permission-sets.md).

### Join outcomes

Cached, observed join results. `record_join_outcome` persists an actual join attempt; `join_outcome` returns `Option<JoinOutcome>`, with `None` meaning no observation exists. A session is continuable only when the cached outcome recorded a successful same-session join. See [Honest session continuity](../concepts/honest-session-continuity.md).

### Flow completion

A spawned listener records terminal `ExecutionStatusChanged` broadcasts (`Succeeded`, `Failed`, `Aborted`) once per execution via `INSERT OR IGNORE`. On lag or at startup, `reconcile_flow_completions` lists terminal executions and fetches each detail to fill gaps, keeping the record independent of Flow's retention pruning. See [Flow completion evidence](../concepts/flow-completion-evidence.md).

## Workspace session composition

`create_workspace_session` builds a single-agent-node Flow, records its permission grants and workspace intent, and starts it. The order is strict:

1. **Validate the handed-over root.** `HandedOverProjectRoot::new(&input.project_root)` rejects paths that were not explicitly handed over. A rejection returns `ReadinessError::Workspace` before any Flow is created.
2. **Validate scope.** `WorkspaceIntent::validate_scope` rejects absolute paths and parent components.
3. **Create the Flow.** `single_agent_flow` builds a `FlowDefinition` with one `AgentNode`. The only per-flow tool choice is `sluice_mcp_enabled` on `AgentNodeConfig`; there is no per-flow environment or credential management.
4. **Dispatch Flow creation.** `dispatch_create_flow` registers the Flow with the bus.
5. **Record permission grants.** Each granted set id is persisted via `grant_permission_set_to_flow`.
6. **Save workspace intent.** `WorkspaceIntent::save` writes the durable project-root and scope record.
7. **Dispatch start.** `dispatch_start` fires the execution. A takeoff failure returns as a typed `ReadinessError::Flow`.

The resulting execution is single-turn by default (Corv's `DEFAULT_MAX_TURNS = 1`), but `WorkspaceSessionInput.max_turns` can raise it. Interactive multi-turn workspace sessions are not supported by this path.

## Dead-code markers

Backend APIs waiting for PRD 1002 callers carry `#[allow(dead_code)]` with the comment `// TODO: remove during execution of the 1002 session`. This covers most permission-set, session-tracker mutation, join-outcome, flow-completion query, and workspace-session methods.

## Related

- [Session driver tracking](../concepts/session-driver-tracking.md)
- [Permission sets](../concepts/permission-sets.md)
- [Honest session continuity](../concepts/honest-session-continuity.md)
- [Flow completion evidence](../concepts/flow-completion-evidence.md)
- [Chat session lifecycle](chat-session-lifecycle.md)
- [Readiness scope rules](../../../pkg/src/readiness/AGENTS.md)
