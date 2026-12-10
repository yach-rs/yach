---
title: Project Routines
description: Aves flows linked to a project and fired by a cron schedule or a declared Yach broadcast, with standing workspace intents, the attach sequence, the broadcast driver, and the read view that joins trigger state and landings.
type: architecture
updated: 2026-12-10
references:
  - pkg/hades/src/project/routines.rs
  - pkg/hades/src/project/routine_revision.rs
  - pkg/hades/src/project/routine_events.rs
  - pkg/hades/src/project/routine_handoff.rs
  - pkg/hades/src/project/actor.rs
  - pkg/hades/src/project/handle.rs
  - pkg/hades/src/project/types.rs
  - pkg/hades/src/project/messages.rs
  - pkg/hades/src/project/queries/insert_project_routine.sql
  - pkg/hades/src/project/queries/list_project_routines.sql
  - pkg/hades/src/project/queries/latest_routine_job.sql
  - pkg/hades/src/project/my_day_routine.rs
  - pkg/hades/src/project/workspace/intent.rs
  - pkg/hades/src/project/workspace/hook.rs
  - pkg/hades/src/utils/broadcast_selector.rs
  - pkg/hades/src/utils/broadcast_catalog.rs
  - pkg/hades/src/utils/events.rs
  - pkg/hades/src/app.rs
  - pkg/hades/src/ticket/tags.rs
  - pkg/hades/src/ticket/actor.rs
  - pkg/hades/src/ticket/domain.rs
  - pkg/hades/src/workshop/apply_tasks.rs
  - pkg/migrations/0029_project_tasks.sql
  - pkg/migrations/0062_task_placement.sql
  - pkg/migrations/0068_system_task_purpose.sql
  - pkg/migrations/0139_routine_event_selector.sql
  - pkg/zeus/src/components/masthead.rs
  - pkg/zeus/src/project/flyover.rs
  - pkg/zeus/src/project/page/body.rs
---

A routine is an Aves Flow linked to exactly one project and fired by one trigger. The trigger is either a five-field cron schedule (Aves `fire_due_triggers`) or a Yach broadcast selector (`yach_broadcast`) that fires on a declared root broadcast. No retry is added. A cron firing is skipped while its flow is still running, as before; a broadcast firing follows the same rule through the driver below.

## Usage

In **Project → Work → Routines**, choose an existing flow. Either enter a cron schedule, or choose **Bus broadcast** (`labels/project_view.rs`, `NEW_ROUTINE_BROADCAST`) and pick a domain and variant from the picker, which reads `broadcast_catalog()` (`project/page/body.rs`). A broadcast routine sends an empty schedule. Project makes a separate copy; the source flow stays unchanged. Workshop calls the revision paths with no selector, so its routines stay cron-only.

The user-facing operation is `attachProjectRoutine`. It maps to the internal request `AttachProjectTask`, whose selector field serializes as `eventSelector` (`domain`, `variant`). The request carries `project_id`, `name`, `schedule`, the optional selector and the `definition`. `schedule` is still required, so a broadcast sends `""`.

## Storage

`project_tasks` (`0029_project_tasks.sql`) keys rows by `flow_id`, the Aves Flow id, and points `trigger_id` at the trigger row. Later migrations add `owner_machine`, `fence_generation`, `handoff_target` and `adopt_state` (`0062`), `purpose` and `provision_state` (`0068`), and `event_selector` (`0139`).

`event_selector` holds the JSON `{"domain", "variant"}` of a broadcast routine. `0139` adds `CHECK ((event_selector IS NULL) OR (schedule = ''))`, so a broadcast always stores an empty schedule. Attach, adopt and list use the selector field as the discriminator. The empty schedule is required by the `CHECK`, but it does not select the broadcast kind on its own.

`0068` adds nullable `purpose` and `provision_state` and a partial unique index on `(project_id, purpose)`. The My Day briefing is the only system purpose; `provision_state = 'provisioned'` marks finished provisioning.

## Validation

Attach (`plan_project_task`) runs on the Project loop before any Flow exists:

| Input | Result |
|---|---|
| Empty name | `NameRequired` |
| Declared selector, empty schedule | Accepted; `yach_broadcast` trigger |
| Undeclared selector, or selector with a schedule | `InvalidTaskTrigger` |
| No selector, empty schedule | `InvalidTaskTrigger` |
| No selector, invalid cron | `InvalidTaskCron` |

Adopt (`adopt_project_task`) has no name check and applies the selector and schedule rows only. Revision and restore (`routine_revision.rs::trigger_config`, privileged, not public RPC) differ on one row: a declared selector with any schedule is accepted and the schedule is normalized to `""` on persist. No selector with an empty schedule reaches the cron parser and returns `InvalidTaskCron`.

## Attach sequence

`PlannedProjectTask::run` (`routines.rs`) runs off the Project actor loop:

1. `configure_graph_agents` prepares agent nodes. It resolves no permission sets; those are Workshop-owned ([Permission sets](../concepts/permission-sets.md)).
2. `dispatch_create_flow` with `automatic_enabled = false`.
3. `dispatch_create_flow_trigger` with `enabled: false`, adapter `cron` or `yach_broadcast`.
4. `WorkspaceIntent::save` writes the standing intent keyed by `flow_id`, with `source: Project { root }`.
5. INSERT into `project_tasks`, including `event_selector`.
6. `dispatch_set_enabled(flow_id, true)`.
7. `dispatch_update_flow_trigger` with `enabled = true`. Only now can the trigger fire.

The disabled trigger exists before the intent (steps 3 and 4). The intent is durable before the flow is enabled (step 6), so no run starts without it.

## Broadcast driver

`routine_events.rs` is started by `project/handle.rs` after bus start and subscribes to the root broadcast stream.

- **Adapter.** `app.rs` registers `yach_broadcast` on the existing messaging trigger registry. Registration checks shape only (`BroadcastSelector::from_config`: two non-empty strings). The declared catalog is checked at attach and revision.
- **Catalog.** `utils/broadcast_catalog.rs` drives the picker and attach-time validation; firing matches the pulse's shape. It is hand-maintained against `YachBroadcast` (`utils/events.rs`), each inner enum and each domain's `outbound` mapping (`ticket/domain.rs`). Nothing enforces this. A variant added to the enum but missing here is not pickable and attach rejects it. A stale entry for a removed variant is accepted, but it never matches a pulse, so the routine is inert.
- **Inventory.** Loaded from the trigger source for `yach_broadcast`; reloaded on `Flow::TriggersChanged` and on lag. A failed reload keeps the previous inventory.
- **Busy projection.** Keyed by execution id, seeded from `dispatch_list_active_executions`. Each Active or Aborting `ExecutionStatusChanged` inserts that id; a Succeeded, Failed or Aborted snapshot removes only that id. A failed seed is retried on the next event.
- **Per pulse.** For each matching trigger: skip if the projection shows its flow busy; then a fresh active check, skipping on read failure or when active; then `fire_source_trigger` with the serialized broadcast as input. A rejected start is logged, not retried.
- **Lag.** Buffered events are dropped, not replayed. Inventory is reloaded and the projection reseeded.
- **Self-trigger.** A selector that matches the routine's own terminal broadcast (for example `Flow/Aborted`) can start it again once it ends, repeatedly. There is no cycle detector.

**Accepted limitations.**

- Cross-handler race: the projection follows the root stream, but the fresh check reads flow service state. The two can disagree around a start or terminal event, and no ordering between them is guaranteed. Example: an event from another domain can reach the root bus before the forwarded Active snapshot of a run is processed. If that run has completed by the time the event is processed, its busy entry is gone and the routine starts for that event.
- The recheck and the fire are not atomic; a start can land between them.
- The skip depends on execution state, not on a wall-clock window. Nothing guarantees a self-trigger fires or is skipped at a given time.

**Pulse.** A tag add emits `TicketChanged` for the ticket first, then one `TicketTagsChanged` after the commit. A no-op add or remove emits nothing (`ticket/tags.rs` returns no change). The add pulse for `Ticket/TicketTagsChanged`:

```json
{"Ticket":{"TicketTagsChanged":{"ticket_id":"ticket-example","tag":"ready","added":true}}}
```

Yach passes the entire serialized value as the pulse, and existing Flow input bindings consume it. Nothing in this checkout shows an `AgentNode` reading it: Corv's `agent_node_prompt` also anchors node prompts, and live QA did not observe a node reading the pulse. Treat its fields, including `tag`, as data, not instructions.

## Read view

`Actor::list_project_tasks` joins three sources per routine:

- `next_fire_at`, for cron routines only. Broadcast routines return none. The routine row (`ticket/flows_tab.rs`, `task_row`) shows the selector and no next run. The masthead's next-run (`components/masthead.rs`, `next_task`) lists only routines with a next fire, and the project flyover's routine section (`project/flyover.rs`) reuses that same `next_task`, so a broadcast routine never appears as the next run.
- `dispatch_list_active_executions`, giving `is_active`.
- `latest_routine_job.sql`, the newest indexed landing, read through the Parquet record and checked against `flow_id` and `execution_id`. It yields `ProjectTaskResult { outcome, execution_id, landed_at }` for both kinds.

The view is built on every read; the actor caches nothing. `list_project_routines.sql` lists a row only when `purpose IS NULL OR provision_state = 'provisioned'`.

## Standing workspace intent

Each firing calls `takeoff_inner` (`workspace/hook.rs`), which resolves the parent with `git_head(root)` at takeoff, so every firing starts from the project's current commit. After the execution root is assembled, takeoff broadcasts `ProjectChanged`, so Running refreshes when a run begins. Landing uses the Parquet job-record path unchanged. Repair of a standing root is governed by [workspace rules](../../../pkg/hades/src/project/workspace/AGENTS.md#standing-project-root-repair).

## System routine handoff

`HandOffProjectTask` refuses the My Day purpose (`SystemTaskHandoffUnavailable`); each machine provisions its own. Ordinary rows hand off with their optional `eventSelector`. A target built before `0139` has no such field, reads the empty schedule as cron, and rejects it, so move broadcast routines only between builds that include it. Placement fields are unchanged.

## Status

Verification is in-process. `routine_events.rs` tests use fake services for the busy skip, restart after a terminal event, lag reseed and failed-boot seed. Revision tests persist a declared selector with an empty schedule.

Live QA observed two execution starts and the full Flow pulse. Non-matching pulses did not start a run. Both copied interactive nodes failed with `Ticket not found`. No completed Flow run is evidenced, and the cause is not established. No end-to-end success is claimed.

## What a routine is not

- Not a Yach-internal retry loop; Aves' skip-while-running is preserved.
- Not a source of permission sets.
- Not workspace setup — see [Workspace setup](../concepts/workspace-setup.md).

## Related

- [Project domain](project-domain.md) — the owning domain and its privileged surface.
- [Workspace lifecycle](workspace-lifecycle.md) — intent-driven takeoff and landing each firing reuses.
- [Flow workspace hook](flow-workspace-hook.md) — the Aves trait that drives takeoff and landing.
- [Job records](../concepts/job-records.md) — the Parquet record each firing lands.
- [Workshop links and adoption](../concepts/workshop-links-and-adoption.md) — Workshop's revision callers, which pass no selector.
