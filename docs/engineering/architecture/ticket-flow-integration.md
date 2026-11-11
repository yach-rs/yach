---
title: Ticket–Flow Integration
description: How Yach's Ticket domain drives Aves Flow child executions, the three archive-intent cases, and the actual reconcile path.
type: architecture
updated: 2026-11-11
references:
  - pkg/src/ticket/launch.rs
  - pkg/src/ticket/interactive_node.rs
  - pkg/src/ticket/compose.rs
  - pkg/src/ticket/completion.rs
  - pkg/src/ticket/reconcile.rs
  - pkg/src/ticket/handle.rs
  - pkg/src/project/workspace/hook.rs
  - pkg/src/project/workspace/intent.rs
  - pkg/src/backend.rs
  - ../aves/crates/aves/src/flow/mod.rs
  - ../aves/crates/aves/src/flow/messages.rs
  - ../aves/crates/aves/src/flow/actor.rs
  - docs/engineering/architecture/flow-workspace-hook.md
---

The Ticket domain owns a durable ordered sequence of stages. Each stage is a fixed (flow, gate) pair; the ticket itself is **not** an Aves Flow and carries no wrapper node kinds. Per run, Ticket dispatches a fresh Aves child Flow and lets Flow's runtime own the execution. This page records how the public Aves surface composes with Yach's workspace hook — it is not a Flow manual.

## Child execution identity

Ticket persists the child's `FlowId(Uuid::new_v4())` in `prepare_child` (`pkg/src/ticket/launch.rs:121`) before calling `dispatch_create_flow` and `dispatch_start`. Flow issues the `FlowExecutionId` in the `dispatch_start` reply. Ticket adopts it via `adopt_child` (`pkg/src/ticket/launch.rs:252-277`), which writes the execution id into the stage and launch rows. The durable identity is the child Flow ID, not the execution ID.

`start_child` (`pkg/src/ticket/launch.rs:197-219`) reconciles before start: if `recover_child` finds an active or terminal execution for the flow id, it returns the existing execution id without dispatching start again. If start succeeds, the reply's execution id is adopted. If start fails, it reconciles again — a concurrent start may have succeeded out of band. Adoption persists the execution id after any of those paths identifies the run.

## Registration supply

`pkg/src/backend.rs:147-150` creates one `NodeRegistrationSupply::default()`, clones it into `FlowBootOptions`, and also registers it as a facade input via `.with(node_registration_supply)` at line 168. `pkg/src/ticket/handle.rs:47` pushes the interactive node registration into the shared supply. Flow drains the supply into its `FlowNodeRegistry` once at actor construction (`../aves/crates/aves/src/flow/actor.rs:178-183`). Ticket does not pass boot options to Flow — it contributes registrations to the shared supply that Flow consumes at construction. The interactive node kind (`YachInteractiveSession`) is registered via `pkg/src/ticket/interactive_node.rs:32-119`. There is no approved mechanism to add registrations after boot.

## Interactive node vs AgentNode

`pkg/src/ticket/compose.rs:57-63` composes a single-node Flow with kind `YachInteractiveSession` for interactive chat. `AgentNode` is a different node kind used for bounded task-style executions (`pkg/src/ticket/compose.rs:34-56`). The interactive node's start dispatch calls `TicketSudoService::start_interactive_session`, which persists the session id and execution root, then dispatches `send_new_session` to Corv Discuss with `session_cwd: Some(execution_root)`.

## Four archive-intent cases

`pkg/src/project/workspace/hook.rs:170-216` handles `landing_inner`:

1. **No workspace intent** (line 172-174): `WorkspaceIntent::load` returns `None`. The hook returns `Ok(())` early — no archive, no job record, no checkpoint.
2. **Aborted + Archive** (line 179-205): First tries `recover_landing()` to reuse an existing archived identity. If `Some(identity)`, reuses it. If `None`, performs a fresh `checkpoint_jj` and saves it via `SAVE_CHECKPOINT_SQL`. `archive_landing` (`pkg/src/project/workspace/jj.rs:137-157`) then archives the JJ workspace state under `<config_dir>/work/<execution_id>/` — it does **not** write Parquet. `JobRecordStore::new(&config_dir).land(...)` (`pkg/src/project/workspace/hook.rs:239-256`) writes the Parquet job record afterwards, with the full `WorkIdentity` when archive succeeded.
3. **Aborted + Discard** (line 206-208): Calls `discard_workspace` and sets `landed = None`. The job record is written with `work: None`.
4. **Non-aborted** (line 210-216): Ignores `cancel_mode`. Loads the saved app checkpoint via `load_checkpoint`, then calls `archive_landing`. The `cancel_mode` field only applies to abort.

All paths keep the `FlowAppCheckpoint::App` vs `Flow` checkpoint-ownership contract described in [flow-workspace-hook](flow-workspace-hook.md).

## Terminal persistence proves outcome, not preservation

`pkg/src/ticket/completion.rs:70-106` shows `record_snapshot` persists only terminal snapshots (`Succeeded`, `Failed`, `Aborted`) before sending `SequenceEvent::Terminal` into the Ticket actor. This proves the terminal outcome. The workspace hook's `landing` is best-effort — it may fail. A terminal `Aborted` with `Archive` intent that fails to checkpoint still records the terminal status; the work preservation is not guaranteed.

## Dispatch spawns outside Ticket mailbox

`actor::start_launch` (`pkg/src/ticket/actor.rs:657-…`) is the call site that takes the launch off the actor's mailbox. It inserts the ticket id into `work.launching`, then spawns `launch_current` (`pkg/src/ticket/launch.rs:381-…`) into a `JoinSet<LaunchCompletion>` so the actor loop is free while the cross-domain prepare, start and reconcile run. This is intentional: the workspace hook's `landing` callback may need to call back into Ticket (via `capture_landing` at `pkg/src/project/workspace/hook.rs:47-81`), and doing this inside the Ticket mailbox would deadlock.

## Reconcile by per-run FlowId

`pkg/src/ticket/reconcile.rs:30-269` shows Ticket reconciles each active ticket by querying Flow's execution lists for the child's unique `flow_id`. `recover_child` (`pkg/src/ticket/launch.rs:53-91`) lists active and terminal executions, filters by `flow_id`, and deduplicates. If it finds an active execution with the expected `execution_id`, it adopts it. If it finds a terminal execution, it records the snapshot. If it finds nothing (Absent), and the stage is Upcoming with no execution_id, it may decline the unstarted stage or launch it.

There is no automatic Flow document recovery or hook `restore` call from Ticket. Flow's own recovery path calls the hook's `restore` step; Ticket only reconciles by querying Flow's execution lists.

## Related

- [Flow workspace hook](flow-workspace-hook.md)
- [Workspace lifecycle](workspace-lifecycle.md)
- [Workspace commit-back](workspace-commit-back.md)
- [Ticket domain](ticket-domain.md)
- [Project domain](project-domain.md)
- [Gate domain](gate-domain.md)
- [Ticket initial setup](../concepts/ticket-initial-setup.md)
- [Ticket canvases](../concepts/ticket-canvases.md)
