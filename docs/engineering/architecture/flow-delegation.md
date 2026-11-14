---
title: Flow Delegation
description: Placement, authorization, execution, and result recovery for delegated flows and scheduled task handoff.
type: architecture
updated: 2026-11-14
references:
  - pkg/src/project/domain.rs
  - pkg/src/project/messages.rs
  - pkg/src/project/delegation/mod.rs
  - pkg/src/project/delegation/store.rs
  - pkg/src/project/delegation/control.rs
  - pkg/src/project/delegation/client.rs
  - pkg/src/project/delegation/launch.rs
  - pkg/src/project/delegation/results.rs
  - pkg/src/project/delegation/queries/create.sql
  - pkg/src/project/delegation/queries/result_prepare.sql
  - pkg/src/project/delegation_ops.rs
  - pkg/src/project/task_handoff.rs
  - pkg/src/project/workspace/hook.rs
  - pkg/src/project/workspace/queries/record_recipient_insert.sql
  - pkg/src/ticket/placement.rs
  - pkg/src/ticket/launch.rs
  - pkg/src/ticket/engine.rs
  - pkg/src/ticket/settle.rs
  - pkg/src/ticket/reconcile.rs
  - pkg/src/ticket/interactive_node.rs
  - pkg/src/application_ui/commands/ticket.rs
  - pkg/migrations/0044_stage_placement.sql
  - pkg/migrations/0051_delegations.sql
  - pkg/migrations/0057_delegation_results.sql
  - pkg/migrations/0058_ticket_stage_delegation.sql
  - pkg/migrations/0062_task_placement.sql
  - pkg/migrations/0064_delegated_sessions.sql
---

Delegation places an individual child Flow on an executor; it does not move the ticket sequencer. Ticket and gate decisions remain on the controller. The executor runs the Flow and never evaluates the ticket's gate. Scheduled task ownership handoff is a separate operation.

## Placement and launch

An unstarted stage has `placement_machine = NULL` for the controller's local default. Choosing the local machine normalizes to NULL; a non-null placement must be an admitted remote machine and cannot fall back to local execution. The ticket-scoped **Move to…** command opens the placement chooser. Placement changes are rejected while launch is in flight or after the stage is claimed.

Remote placement records the project's committed HEAD as its known base. Refresh updates that base without changing the selected machine. At launch, Ticket reads HEAD again and atomically claims the stage with its Flow ID, placement and parent; retries use that frozen parent, not a later HEAD. Ticket composes the child definition and, for an interactive child, its launch configuration on the controller.

Ticket calls the privileged Project operation `LaunchDelegatedStage`. Project persists the immutable manifest and grant, publishes a pack containing the frozen parent, then calls remote `DelegateFlow` through `DelegationPeer`, using Aves's existing authenticated remote public-operation transport. The Project authorization hook binds the payload's controller or requester to `AuthProjection.issuer` before actor dispatch; the actor does not receive the peer identity as a separate credential.

## Receiver and recovery

The receiver validates the manifest, including graph structure, workspace paths, provider availability and typed `SessionLaunchConfig` and MCP inputs. Stdio MCP with an empty environment is allowed; environment entries are not. The recursive safety heuristic applies to untyped node configuration, not to the typed launch configuration. There is no separate node-registration allowlist in this validation: Aves Flow rejects unregistered kinds at its create/start boundary.

The durable journal makes the manifest and adopted execution immutable. After fetching the authorized parent into Yach's transfer store, the receiver saves a workspace intent and atomically claims `Prepared → StartAttempted` before `createFlow` and `Start`. That compare-and-set is single-use: a retry cannot authorize another start. A lost or uncertain reply is reconciled against active and terminal executions by Flow ID; no unique match leaves the outcome unknown. Definite graph, node-kind or applicable workspace rejections are persisted as `Failed` rather than retried as a new start.

For interactive delegation, the receiver uses the manifest's controller-composed launch configuration and stores the session in `delegated_sessions`, which has no ticket foreign key. Delegated ticks wait without querying Gate; failure remains reportable. There is currently no remote live-session view.

## Results and settlement

The executor freezes the terminal checkpoint commit and transfer ID, pins the result and publishes its pack from `TransferStore`. Only then does its journal advance `Running → Finished`. The controller's recovery loop polls every 30 seconds, verifies the remote manifest and execution, records the same result and fetches it into its transfer store under `yach/<project>/delegation/<id>`. Fetch and acknowledgment are durable retryable effects; executor artifact release waits for controller acknowledgment.

This transfer ref is not itself the ticket's `yach/<ticket>/<stage>` project ref. Workspace landing captures that stage-ref identity when ticket capture is available; do not assume the result fetch directly creates it. Ticket evaluates the gate on the controller, freezes the landing disposition, and sends land or interrupt to the executor through privileged Project operations. Failed handoffs remain pending for ticket-side retry; an abort receipt is not terminal evidence, and advancement waits for successful landing handoff.

## Scheduled tasks and removed machines

Task handoff disables the actual cron trigger before checking for an active firing. A running task cannot move: the trigger is re-enabled and the handoff intent cancelled. Otherwise the frozen adoption payload carries the Flow definition, schedule, next/last fire cursor and fence generation; retries replay it. Adoption requires a local project binding. The workspace takeoff hook checks task ownership as a fence against execution on the wrong owner.

Machine removal is persisted and dependent record-reader grants are revoked. Atomic SQL guards also refuse new delegation journal creation and record-recipient issuance for removed issuers, closing the race between an earlier active-machine check and the write.

## Related

- [Ticket–Flow integration](ticket-flow-integration.md)
- [Project domain](project-domain.md)
- [Flow workspace hook](flow-workspace-hook.md)
