---
title: Project Routines
description: Scheduled Aves cron flows linked to a project, with standing workspace intents, the attach sequence that orders intent-before-enablement, and the read view that joins scheduler cursors and Parquet landings.
type: architecture
updated: 2026-11-25
references:
  - pkg/hades/src/project/routines.rs
  - pkg/hades/src/project/actor.rs
  - pkg/hades/src/project/types.rs
  - pkg/hades/src/project/queries/insert_project_routine.sql
  - pkg/hades/src/project/queries/list_project_routines.sql
  - pkg/hades/src/project/queries/latest_routine_job.sql
  - pkg/migrations/0029_project_tasks.sql
  - pkg/migrations/0068_system_task_purpose.sql
  - pkg/hades/src/project/my_day_routine.rs
  - pkg/hades/src/project/routine_handoff.rs
  - pkg/hades/src/project/workspace/intent.rs
  - pkg/hades/src/project/workspace/hook.rs
  - pkg/hades/src/ticket/capabilities.rs
---

A routine in Yach is an Aves Flow with a cron trigger, linked to exactly one project. Routines reuse Aves' existing cron machinery (`aves/src/flow/cron.rs` five-field cron, `fire_due_triggers`); no retry is added and a firing is skipped while the flow is still running, both deliberately unchanged.

Create a routine in **Project → Work → Routines** by choosing an existing flow and entering a cron schedule. Project makes a separate scheduled copy; the source flow stays unchanged. Workshop no longer creates or propagates routine revisions. Existing project routines keep their last applied definitions and schedules.

## Storage

`project_tasks` (`pkg/migrations/0029_project_tasks.sql`):

```sql
CREATE TABLE project_tasks (
    flow_id TEXT PRIMARY KEY NOT NULL,
    project_id TEXT NOT NULL REFERENCES projects(id),
    name TEXT NOT NULL,
    schedule TEXT NOT NULL,
    trigger_id TEXT NOT NULL UNIQUE
);
```

The `flow_id` primary key matches the Aves Flow identity; `trigger_id` is the cron trigger row.

Migration `0068_system_task_purpose.sql` adds nullable `purpose` and `provision_state` columns and a partial unique index on `(project_id, purpose) WHERE purpose IS NOT NULL`. Ordinary rows keep a NULL purpose and are unaffected. The My Day briefing routine is the only system purpose; `provision_state = 'provisioned'` marks a finished system provisioning. Applied through the centralized ordered queue in `pkg/hades/src/utils/migrations.rs`.

## Attach sequence

`PlannedProjectTask::run` in `pkg/hades/src/project/routines.rs:41-107` performs the sequence off the Project actor loop so the actor stays responsive:

1. `configure_graph_agents(&store, &project_id, flow_id, &mut self.definition.graph)` resolves any explicitly assigned permission sets through `CapabilityStore`. For each `AgentNode` in the graph, it constructs `CapabilitySubject::Agent(config.agent_name.clone())` and calls `configure_agent_node` with the node's existing `launch_config` (read from the config and deserialized into `SessionLaunchConfig`). The resolved `launch_config` (containing applicable permission sets and tooling) is written back into the node's configuration.
2. `dispatch_create_flow` with `automatic_enabled = false` — the Flow is created disabled.
3. `dispatch_create_flow_trigger` with `enabled: false` — the cron trigger is created disabled.
4. `WorkspaceIntent::save` writes the standing workspace intent keyed by `flow_id` with `source: WorkspaceIntentSource::Project { root }`.
5. INSERT into `project_tasks`.
6. `dispatch_set_enabled(flow_id, enabled = true)` — enables the Flow for execution. The Flow is now eligible to run but has no active scheduler yet.
7. `dispatch_update_flow_trigger` with `trigger.enabled = true` — enables the cron trigger, which activates scheduling. Only after this step does Aves' `fire_due_triggers` pick up the Flow for cron firing.

Because the trigger is not created until step 3 and not enabled until step 7, the intent is guaranteed on disk before any firing — Yach-side sequencing, no Aves seam. A Flow enabled without its trigger enabled would never auto-fire.

## System routine handoff

`HandOffProjectTask` refuses a row with the My Day purpose and returns `ProjectError::SystemTaskHandoffUnavailable`. That routine is machine-local, so its schedule and provisioning cannot travel. Each machine provisions its own through `project/my_day_routine.rs`. Ordinary rows hand off as before.

## Standing workspace intent

`WorkspaceIntent` is keyed by `FlowId`. The intent is saved once at attach time with `source: WorkspaceIntentSource::Project { root }`. Each firing calls `takeoff_inner` (in `pkg/hades/src/project/workspace/hook.rs`), which reads the standing intent and calls `git_head(root)` to resolve the parent commit **at takeoff** (per firing, not at attach). This means each firing takes off from the project's current commit, with no per-firing write to the intent record itself. The workspace hook then checkpoints and lands each firing through the Parquet job-record path unchanged.

`takeoff_inner` broadcasts `ProjectBroadcast::ProjectChanged { project_id }` after materializing the intent's caches (hook.rs:253-260), so project routine Running state refreshes when a run begins — not only at landing. This is the F8 fix applied in execution-03.

Workshop routine revisions apply through `ApplyTaskRevision` and `RestoreTaskRevision` (`pkg/hades/src/project/routine_revision.rs`). The trigger is disabled, the flow is updated and enabled, and the trigger is re-enabled at the new revision; a stale expected revision changes nothing. See [Workshop links and adoption](../concepts/workshop-links-and-adoption.md).

## Read view

`Actor::list_project_tasks` joins three sources per routine:

- `dispatch_list_flow_triggers` — returns the cron trigger record with `next_fire_at`.
- `dispatch_list_active_executions` — whether the flow is currently running (`is_active`).
- `latest_routine_job.sql` against the indexed Parquet landing — `ProjectTaskResult { outcome: ProjectTaskOutcome, execution_id: FlowExecutionId, landed_at: i64 }`. The `outcome` field is an enum (`Succeeded`, `Failed`, `Aborted`) read from the Parquet record's `outcome` column.

The view is built on every read; no caching or projection state is retained in the actor.

`queries/list_project_routines.sql` lists a row only when `purpose IS NULL OR provision_state = 'provisioned'`. A pending system routine stays hidden until its prerequisites are durable. Ordinary rows are listed as before, so a broken ordinary row still reaches the existing error path.

## Capability composition

Explicit permission sets attached to a routine's agent flow through `configure_graph_agents` via the shared `CapabilityStore` path (`pkg/hades/src/ticket/capabilities.rs`). Every `AgentNode` receives a `CapabilitySubject::Agent(agent_name)` constructed from its `agent_name` field; an agent with no assigned sets simply resolves to no sets (the subject is never `None` on this path). The node's existing explicit tooling is preserved: `launch_config` stays absent only when there are no sets and no tooling, in which case the agent inherits the provider default. Yach ships no default sets; the user assigns explicitly.

`PlannedProjectTask::run` keeps the attach reply in its worker while `configure_graph_agents` reads explicit assignments through Project's own bus handler (`ListProjectPermissionSets`). This is safe because the generated Aves handler hands each caller's reply channel to the actor and does not wait on it, so the self-read is served while the attach is outstanding (`../aves/crates/aves/macros/src/routing.rs`, `render_forward_request`).

## What a routine is not

- Not a Yach-internal retry loop — Aves' skip-while-running is preserved.
- Not a source of default permission sets — explicit assignments only.
- Not workspace setup — see [Workspace setup](../concepts/workspace-setup.md).

## Related

- [Project domain](project-domain.md) — the owning domain and its privileged surface.
- [Workspace lifecycle](workspace-lifecycle.md) — intent-driven takeoff and landing that each firing reuses.
- [Flow workspace hook](flow-workspace-hook.md) — the Aves trait that drives takeoff and landing.
- [Job records](../concepts/job-records.md) — the Parquet v5 record each firing lands.
- [Permission sets](../concepts/permission-sets.md) — the harness-neutral set definitions routines can attach.
