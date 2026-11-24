---
title: Stage Todos
description: What a ticket stage's todos are, how agents read and write them over MCP, and where they appear. Todos communicate progress and never control execution.
type: concept
updated: 2026-11-23
references:
  - pkg/hades/src/todo/types.rs
  - pkg/hades/src/todo/messages.rs
  - pkg/hades/src/todo/runtime.rs
  - pkg/hades/src/todo/queries/runtime_insert.sql
  - pkg/hades/src/todo/queries/runtime_update.sql
  - pkg/hades/src/ticket/types.rs
  - pkg/hades/src/ticket/shape.rs
  - pkg/hades/src/workshop/types.rs
  - pkg/hades/src/utils/error.rs
  - pkg/zeus/src/chat/todos_rail.rs
  - pkg/zeus/src/chat/page.rs
  - pkg/zeus/src/chat/AGENTS.md
  - pkg/zeus/src/ticket/todos.rs
---

# Stage Todos

A stage todo is a unit of communicated work that belongs to **exactly one ticket stage**. Todos communicate; they never control. Launching, settling, approving and gating ignore them.

## Setups

Every configured stage has one of three setups:

- **Dynamic**: the agent adds todos whose payload matches the stage's schema.
- **Affixed**: the stage's todos are copied from a predefined list. Agents can only change progress.
- **Hybrid**: the list's affixed todos plus dynamic additions.
- **Unconfigured**: explicit opt-out. There is no default and no schema-less mode.

## Who owns what

- **Yach** owns the id, attachment to the stage, title, progress, and same-stage dependency links.
- **The schema** owns the payload fields.

## Progress

- Exactly five values: `pending`, `claimed`, `submitted`, `approved`, `completed`.
- Set directly with `setTodoProgress`. There are no transition rules and no progress UI.

## Pinning

- A stage's schema and list revisions are pinned when the stage is created.
- Workshop edits apply only to stages created after the edit. Existing stages keep their pinned plan.
- Affixed entries are copied at pin time; later list edits do not change them.

## Writing todos over MCP

1. Call `listStageTodos` with `ticketId` and `stageNumber`. It returns `plan.planId` and the pinned fields for each origin.
2. Call `addStageTodo` with `planId`, a `title`, a `payload` matching the stage schema, and optional `dependsOn` (existing todos on the same stage).
3. On `schemaValidation`, read each `issues` entry's `guidance` and fix the named field.
4. Call `setTodoProgress` with a `todoId` and a progress value.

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

- `planStale` means the stage was replaced after you read the plan. Call `listStageTodos` again and retry with the new `planId`.
- `dynamicWritesRefused` means the stage is affixed. Only progress changes are allowed.
- `stageNotEnabled` means the ticket is not active, is archived, or the stage has no plan.

## Where todos appear

- Ticket page todo view (`ticket/todos.rs`).
- Chat: the **TODO** button after Approve opens the supplemental rail accordion (`chat/todos_rail.rs`). The composer has no Todos control.
- Harness `TodoSnapshot` utility payloads are not imported as stage todos.

## Not the same as

- **Context bundles** (PRD 1020) are input material for an agent, not stage work items.
- **Scheduled project tasks** are timers bound to a flow, each firing a job. They are unrelated to stage todos.

## Related

- [Todo domain](../architecture/todo-domain.md)
- [Todo schemas and lists guide](../guides/todo-schemas-and-lists.md)
