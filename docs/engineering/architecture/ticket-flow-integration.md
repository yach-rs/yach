---
title: Ticket–Flow Integration
description: How Yach's Ticket domain drives Aves Flow child executions, the three archive-intent cases, and the actual reconcile path.
type: architecture
updated: 2026-11-17
references:
  - pkg/hades/src/ticket/launch.rs
  - pkg/hades/src/ticket/interactive_node.rs
  - pkg/hades/src/ticket/compose.rs
  - pkg/hades/src/ticket/completion.rs
  - pkg/hades/src/ticket/reconcile.rs
  - pkg/hades/src/ticket/handle.rs
  - pkg/hades/src/project/workspace/hook.rs
  - pkg/hades/src/project/workspace/intent.rs
  - pkg/hades/src/app.rs
  - ../aves/crates/aves/src/flow/mod.rs
  - ../aves/crates/aves/src/flow/messages.rs
  - ../aves/crates/aves/src/flow/actor.rs
  - docs/engineering/architecture/flow-workspace-hook.md
---

The Ticket domain owns a durable ordered sequence of stages. Each stage is a fixed (flow, gate) pair; the ticket itself is **not** an Aves Flow and carries no wrapper node kinds. Per run, Ticket dispatches a fresh Aves child Flow and lets Flow's runtime own the execution. This page records how the public Aves surface composes with Yach's workspace hook — it is not a Flow manual.

## Child execution identity

Ticket persists the child's `FlowId(Uuid::new_v4())` in `prepare_child` (`pkg/hades/src/ticket/launch.rs`) before calling `dispatch_create_flow` and `dispatch_start`. Flow issues the `FlowExecutionId` in the `dispatch_start` reply. Ticket adopts it via `adopt_child` (`pkg/hades/src/ticket/launch.rs`), which writes the execution id into the stage and launch rows. The durable identity is the child Flow ID, not the execution ID.

`start_child` (`pkg/hades/src/ticket/launch.rs`) reconciles before start: if `recover_child` finds an active or terminal execution for the flow id, it returns the existing execution id without dispatching start again. If start succeeds, the reply's execution id is adopted. If start fails, it reconciles again — a concurrent start may have succeeded out of band. Adoption persists the execution id after any of those paths identifies the run.

## Registration supply

`pkg/hades/src/app.rs` creates one `NodeRegistrationSupply::default()`, clones it into `FlowBootOptions`, and also registers it as a facade input via `.with(node_registration_supply)`. `pkg/hades/src/ticket/handle.rs` pushes the interactive node registration into the shared supply. Flow drains the supply into its `FlowNodeRegistry` once at actor construction (`../aves/crates/aves/src/flow/actor.rs`). Ticket does not pass boot options to Flow — it contributes registrations to the shared supply that Flow consumes at construction. The interactive node kind (`YachInteractiveSession`) is registered via `pkg/hades/src/ticket/interactive_node.rs`. There is no approved mechanism to add registrations after boot.

## Interactive node vs AgentNode

`pkg/hades/src/ticket/compose.rs` composes a single-node Flow with kind `YachInteractiveSession` for interactive chat. `AgentNode` is a different node kind used for bounded task-style executions (`pkg/hades/src/ticket/compose.rs`). The interactive node's start dispatch calls `TicketSudoService::start_interactive_session`, which persists the session id and execution root, then dispatches `send_new_session` to Corv Discuss with `session_cwd: Some(execution_root)`.

## Terminal persistence proves outcome, not preservation

`pkg/hades/src/ticket/completion.rs` shows `record_snapshot` persists only terminal snapshots (`Succeeded`, `Failed`, `Aborted`) before sending `SequenceEvent::Terminal` into the Ticket actor. This proves the terminal outcome. The workspace hook's `landing` is best-effort — it may fail. A terminal `Aborted` with `Archive` intent that fails to checkpoint still records the terminal status; the work preservation is not guaranteed.

## Where the workspace ceremony runs

`landing_inner` in `pkg/hades/src/project/workspace/hook.rs` only records the first terminal evidence, begins the durable landing row, and — for a delegated execution — adopts the terminal result and hands it to the delegated-result channel. It never archives, discards, or writes a job record.

The archive-or-discard decision belongs to the ceremony, in `decide_landing`: for a **Discarded** decision the execution workspace and checkpoint are removed; for an **Accepted** decision the jj work identity is frozen, the workspace and its caches are archived under `<config_dir>/work/<execution_id>/`, and the Parquet record is written with that identity. A gate-review intent is excluded from both: a reviewer is not landing the stage's work.

## Dispatch spawns outside Ticket mailbox

`actor::start_launch` is the call site that takes the launch off the actor's mailbox. It inserts the ticket id into `work.launching`, then spawns `launch_current` (`pkg/hades/src/ticket/launch.rs`) into a `JoinSet<LaunchCompletion>` so the actor loop is free while the cross-domain prepare, start and reconcile run. This is intentional: the workspace hook's `landing` callback may need to call back into Ticket (via `capture_landing`), and doing this inside the Ticket mailbox would deadlock.

## Reconcile by per-run FlowId

`pkg/hades/src/ticket/reconcile.rs` shows Ticket reconciles each active ticket by querying Flow's execution lists for the child's unique `flow_id`. `recover_child` (`pkg/hades/src/ticket/launch.rs`) lists active and terminal executions, filters by `flow_id`, and deduplicates. If it finds an active execution with the expected `execution_id`, it adopts it. If it finds a terminal execution, it records the snapshot. If it finds nothing (Absent), the stage's own status decides: an **Upcoming** stage is re-read and, while the ticket is still Active, launched again; a **Running** stage first requires a settle claim and otherwise falls through to the guarded missing-stage recovery, which rechecks Flow under the actor lease and a compare-and-set before reset and can adopt a discovered execution instead of relaunching.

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
