---
title: Stage Tasks
description: What a ticket stage's tasks are, how agents read and write them over MCP, and where they appear. Tasks communicate progress and never control execution.
type: concept
updated: 2026-11-25
references:
  - pkg/hades/src/tasks/types.rs
  - pkg/hades/src/tasks/messages.rs
  - pkg/hades/src/tasks/runtime.rs
  - pkg/hades/src/tasks/queries/runtime_insert.sql
  - pkg/hades/src/tasks/queries/runtime_update.sql
  - pkg/hades/src/ticket/types.rs
  - pkg/hades/src/ticket/shape.rs
  - pkg/hades/src/workshop/types.rs
  - pkg/hades/src/utils/error.rs
  - pkg/zeus/src/chat/tasks_rail.rs
  - pkg/zeus/src/chat/page.rs
  - pkg/zeus/src/chat/AGENTS.md
  - pkg/zeus/src/ticket/tasks.rs
---

# Stage Tasks

A stage task is a unit of communicated work that belongs to **exactly one ticket stage**. Tasks communicate; they never control. Launching, settling, approving and gating ignore them.

## Setups

Every configured stage has one of three setups:

- **Dynamic**: the agent adds tasks whose payload matches the stage's schema.
- **Affixed**: the stage's tasks are copied from a predefined list. Agents can only change progress.
- **Hybrid**: the list's affixed tasks plus dynamic additions.
- **Unconfigured**: explicit opt-out. There is no default and no schema-less mode.

## Who owns what

- **Yach** owns the id, attachment to the stage, title, progress, and same-stage dependency links.
- **The schema** owns the payload fields.

## Progress

- Exactly five values: `pending`, `claimed`, `submitted`, `approved`, `completed`.
- Set directly with `setTaskProgress`. There are no transition rules and no progress UI.

## Pinning

- A stage's schema and list revisions are pinned when the stage is created.
- Workshop edits apply only to stages created after the edit. Existing stages keep their pinned plan.
- Affixed entries are copied at pin time; later list edits do not change them.

## Writing tasks over MCP

1. Call `listStageTasks` with `ticketId` and `stageNumber`. It returns `plan.planId` and the pinned fields for each origin.
2. Call `addStageTask` with `planId`, a `title`, a `payload` matching the stage schema, and optional `dependsOn` (existing tasks on the same stage).
3. On `schemaValidation`, read each `issues` entry's `guidance` and fix the named field.
4. Call `setTaskProgress` with a `taskId` and a progress value.

```json
{
  "ticketId": "…",
  "stageNumber": 2,
  "planId": "…",
  "title": "Check the migration",
  "payload": { "summary": "Verify indexes" },
  "dependsOn": []
}
```

- `planStale` means the stage was replaced after you read the plan. Call `listStageTasks` again and retry with the new `planId`.
- `dynamicWritesRefused` means the stage is affixed. Only progress changes are allowed.
- `stageNotEnabled` means the ticket is not active, is archived, or the stage has no plan.

## Where tasks appear

- Ticket page task view (`ticket/tasks.rs`).
- Chat: the **TASK** button after Approve opens the supplemental rail accordion (`chat/tasks_rail.rs`). The composer has no Tasks control.
- Harness `TaskSnapshot` utility payloads are not imported as stage tasks.

## Not the same as

- **Context bundles** (PRD 1020) are input material for an agent, not stage work items.
- **Routines** are timers bound to a flow, each firing a job. They are unrelated to stage tasks.

## Related

- [Task domain](../architecture/tasks-domain.md)
- [Task schemas and lists guide](../guides/task-schemas-and-lists.md)
