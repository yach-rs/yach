---
title: Task Domain
description: Task bus domain that owns the catalog, project attachments, pinned stage plans and runtime stage tasks, and how Ticket and Workshop drive it.
type: architecture
updated: 2026-12-01
references:
  - pkg/hades/src/tasks/mod.rs
  - pkg/hades/src/tasks/capture_ingress.rs
  - pkg/hades/src/project/workspace/task_capture.rs
  - pkg/migrations/0128_task_captures.sql
  - pkg/hades/src/tasks/domain.rs
  - pkg/hades/src/tasks/messages.rs
  - pkg/hades/src/tasks/types.rs
  - pkg/hades/src/tasks/actor.rs
  - pkg/hades/src/tasks/handle.rs
  - pkg/hades/src/tasks/catalog.rs
  - pkg/hades/src/tasks/seam.rs
  - pkg/hades/src/tasks/runtime.rs
  - pkg/hades/src/tasks/actor/tests.rs
  - pkg/hades/src/tasks/queries/seam_current_schema.sql
  - pkg/hades/src/tasks/queries/seam_delete_plan.sql
  - pkg/hades/src/tasks/queries/seam_delete_tasks.sql
  - pkg/hades/src/tasks/queries/seam_delete_dependencies.sql
  - pkg/hades/src/tasks/queries/runtime_insert.sql
  - pkg/hades/src/tasks/queries/runtime_update.sql
  - pkg/hades/src/tasks/queries/runtime_plan.sql
  - pkg/migrations/0094_todo_domain.sql
  - pkg/hades/src/ticket/shape.rs
  - pkg/hades/src/ticket/actor.rs
  - pkg/hades/src/ticket/messages.rs
  - pkg/hades/src/ticket/types.rs
  - pkg/hades/src/ticket/queries/delete_unstarted_shape_stage.sql
  - pkg/hades/src/workshop/types.rs
  - pkg/hades/src/workshop/apply.rs
  - pkg/hades/src/workshop/apply_stages.rs
  - pkg/hades/src/workshop/links.rs
  - pkg/zeus/src/workshop/tasks_room.rs
  - pkg/zeus/src/workshop/data.rs
  - pkg/zeus/src/ticket/tasks.rs
  - pkg/zeus/src/chat/tasks_rail.rs
  - pkg/hades/src/labels/tasks.rs
  - pkg/zeus/src/application/theme/mod.rs
  - pkg/hades/src/utils/error.rs
  - pkg/hades/src/utils/events.rs
  - pkg/hades/src/app.rs
  - pkg/hades/src/user/queries/adoption_reset.sql
---

# Task Domain

The `task` bus domain owns four things: the reusable **catalog** (schemas and lists), **project attachments** of schemas, **pinned stage plans**, and **runtime stage tasks**. Ticket and Workshop call it; it never controls stage execution.

## Bus surface

- Bus identity is `ticket_tasks` (`TaskDomain`). Outbound `TaskBroadcast::TasksChanged { ticket_id }` (wrapped as `YachBroadcast::Task`) is emitted after each runtime write.
- Public operations are the generated `dispatch_*` calls. The UI reaches them through `DomainServices.requests`, and agents reach them through local MCP.
- Privileged calls are the user-only `SetTaskSchemaCaptureField` and `ListTaskSchemaCaptureFields`. They are `#[privileged]` and reached only through `TaskSudoService`, never by an agent.
- Local MCP is exposed as `yach tasks` (route slug `ticket_tasks`) via `agent_publications`. `remote_operations` maps `task` to an empty slice, so it is never a remote peer API.

## Tables (migrations 0094 and 0128)

- Catalog: `todo_schemas`, `todo_schema_revisions` (append-only), `todo_lists`, `todo_list_revisions`, `todo_schema_projects`.
- Stage state: `todo_stage_plans` (one per ticket stage, `plan_id` unique, `mode` CHECK), `todo_todos` (`kind`, `progress` CHECK), `todo_dependencies`.
- Capture: `todo_schema_capture_fields` (0128), one designation per exact revision, never inherited.
- The declared foreign keys to `ticket_stages` are integrity only. Every stage-row delete path runs an explicit Task-owned companion delete first (`seam_delete_dependencies`, `seam_delete_tasks`, `seam_delete_plan`). The stage-row delete is `ticket/queries/delete_unstarted_shape_stage.sql`.

## Shared contract

`StageTaskSetup` (`Unconfigured` | `Dynamic` | `Affixed` | `Hybrid`) is one type used directly by:

- Ticket `StageDefinition.task`
- Workshop `StageStep.task`
- the eligibility read `CheckTaskSetupEligibility`
- the seam functions

Both `task` fields carry `#[serde(default)]`, so payloads without them decode as `Unconfigured`.

## Seam helpers

`tasks/seam.rs` exposes helpers that run on Ticket's own transaction (`&turso::Connection`; a transaction derefs to it). There is no bus call inside the transaction, so no actor cycle.

| Helper | Use |
|---|---|
| `attach_stage_tasks` | Pin a configured setup for a new stage |
| `take_stage_tasks` / `restore_stage_tasks` | Hold a stage's rows, then reinsert them under the new stage row, keeping plan and task ids |
| `detach_stage_tasks` | Delete dependencies, tasks, then plan |
| `reset_stage_tasks` | Detach, then attach fresh identities |

These are the only writers of `todo_stage_plans`.

## Pinning

Pinning happens in the seam, against the transaction:

- The current schema revision and current list revision are read and pinned.
- An affixed list's schema is loaded by `(schema_id, revision)` point lookup, so the list's pinned revision is what applies.
- Affixed entries are copied with fresh ids. Dependencies are re-keyed through a map from source entry id to new id.
- An invalid setup returns `SetupRejected`. The error propagates through Ticket's `?`, so the caller's transaction is not committed. It is never degraded to `Unconfigured`.

Ticket attaches at `insert_ticket` (`ticket/actor.rs`, `attach_stage_tasks` per stage) and in the suffix rewrite for fresh stages.

## Origin-driven suffix replacement

`ticket/shape.rs::replace` handles a suffix rewrite.

- `UpcomingStageEntry` carries `origin: Option<u32>` and a flattened `SequenceDefinition`.
- If any entry has an origin, `expected_revision` is required (`StageOriginRevisionRequired`). It is compared with the stored `next_shape_revision` inside the transaction.
- Each new entry is classified as `Replacement::Noop(n)`, `Preserve(n)`, `Fresh`, or `Reopen(n)`:
  - `Noop`: same definition, same number, still upcoming and unlaunched. Nothing changes.
  - `Preserve`: same definition, moved or retained. Task rows are held and reinserted.
  - `Fresh`: new, or a changed definition. Attach new pinned tasks.
  - `Reopen`: the in-place conversation slot at the reopen point.
- Ordering is take or detach, then delete old stage rows, then create new ones, then restore held rows. Identities are reinserted only after the destination stage row exists, which avoids PK collisions.
- Origin errors are typed `TicketError` variants: `DuplicateStageOrigin`, `UnknownStageOrigin`, `FrozenStageOrigin`, `StageOriginRevisionRequired`.
- Legacy payloads with no origin keep today's behaviour.
- A changed conversation definition at the reopen slot is still rejected by existing validation.

## Runtime guards

Each guard is one SQL statement. The affected-row count is the result.

- `addStageTask` (`runtime_insert.sql`): inserts only when the plan id matches the immutable `plan_id`, the ticket is `active`, it is not archived, and the mode is `dynamic` or `hybrid`. There is no stage-status condition, so adds can target later stages before they run. On zero rows, the code re-reads the plan to return `PlanStale` or `StageNotEnabled`. Dependencies must be existing tasks on the same stage.
- `setTaskProgress` (`runtime_update.sql`): guarded by task id and the same active, unarchived ticket condition. Progress is set to any of the five values; no transition rules exist.
- Both writes emit `TasksChanged` after commit.

## Completion capture edge

Only a real transition to `Completed` fires (`runtime.rs::set_task_progress_attributed`), after the write and broadcast. `capture_ingress.rs` turns the request into `AttributedCompletion` with the session-verified completer, or `None`. Designated paths and Agent owners come from the pinned revision. The actor awaits Project admission only; failures are logged. Delivery: [landing ceremony](landing-ceremony.md#task-capture-landing).

## Never gates anything

No launch, settle, approve, review, archive or gate path reads tasks. Tasks are communicated state only.

## Error projection

- `TaskError::rpc_code()` gives the stable code (`plan_stale`, `stage_not_enabled`, `dynamic_writes_refused`, `schema_validation`, `setup_rejected`, `dependency_not_allowed`, and others). `YachError::Task` maps to domain `task`.
- `utils/error.rs` adds an `issues` array only for `SchemaValidation` (`{field, code, guidance}`) and `SetupRejected` (`{reference, code, guidance}`). Issue codes are `unknown_schema`, `unknown_list`, `unattached_schema`; validation codes are `missing`, `wrong_type`, `not_allowed`, `invalid`.
- Payload values and schema documents are never echoed.
- Ticket-path setup rejections (`TicketError::Task`) project the code only, because the `issues` projection matches `YachError::Task` alone. This is current behaviour.
- Workshop maps eligibility failures to `ApplyFailure::TaskSchemasUnattached` and read failures to `TaskEligibilityReadFailed`.

## Adoption reset

`user/queries/adoption_reset.sql` deletes `todo_dependencies`, `todo_todos` and `todo_stage_plans`. The catalog (schemas, lists, revisions, attachments) is kept.

## Related

- [Stage tasks concept](../concepts/stage-tasks.md)
- [Task schemas and lists guide](../guides/task-schemas-and-lists.md)
- [Gate domain](gate-domain.md)
