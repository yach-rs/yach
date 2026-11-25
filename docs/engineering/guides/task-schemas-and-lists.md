---
title: Task Schemas and Lists
description: Author task schemas and predefined lists, configure a phase's task setup, extend the task domain, and troubleshoot task errors.
type: guide
updated: 2026-11-25
references:
  - pkg/hades/src/tasks/catalog.rs
  - pkg/hades/src/tasks/types.rs
  - pkg/hades/src/tasks/messages.rs
  - pkg/hades/src/tasks/actor.rs
  - pkg/hades/src/tasks/actor/tests.rs
  - pkg/hades/src/tasks/queries/catalog_insert_schema_revision.sql
  - pkg/hades/src/tasks/queries/seam_current_list.sql
  - pkg/hades/src/tasks/queries/runtime_insert.sql
  - pkg/hades/src/tasks/queries/runtime_update.sql
  - pkg/hades/src/tasks/seam.rs
  - pkg/migrations/0094_todo_domain.sql
  - pkg/hades/src/workshop/apply_stages.rs
  - pkg/hades/src/workshop/links.rs
  - pkg/zeus/src/workshop/tasks_room.rs
  - pkg/zeus/src/workshop/data.rs
  - pkg/hades/src/labels/tasks.rs
  - pkg/zeus/src/application/theme/mod.rs
  - pkg/hades/src/utils/error.rs
  - pkg/zeus/src/chat/tasks_rail.rs
---

# Task Schemas and Lists

Schemas define payload fields. Lists define predefined tasks for a schema. Both are authored in Workshop.

## 1. Author a schema

Workshop → Phases → Tasks → Schemas.

- Field types: **Text** (string), **Agent** (string), **File list** (array of strings).
- Mark a field **required** if every task must have it.
- Names must be non-empty and unique within the schema.
- Saving appends a new **revision**. Existing stage plans keep the revision they pinned.
- **Attach to projects** sets which projects may use the schema. Attachments are not revisions; changing them does not create a revision.

## 2. Author a predefined list

Workshop → Phases → Tasks → Task lists.

1. Pick a schema. The list pins the schema's current revision on save.
2. Add entries: title plus payload. Payloads are validated against the schema at authoring time.
3. Add same-list dependencies. They must reference existing entries, cannot be self-loops or duplicates, and must be acyclic. Violations return `dependency_not_allowed`.

Saving a list appends a new list revision.

## 3. Configure a phase

Workshop phase editor → **Tasks** disclosure → None / Dynamic / Affixed / Hybrid.

- Dynamic and Hybrid need a schema. Affixed and Hybrid need a list.
- The Tasks room checks the chosen setups with `checkTaskSetupEligibility`, and Workshop checks them again at link time (`apply_stages.rs`). A project whose required schemas are unattached fails with `TaskSchemasUnattached`.

## 4. Extend the domain

### New field type

1. Add a variant to `TaskFieldKind` (`tasks/types.rs`).
2. Add its JSON Schema fragment in `compose_schema` (`tasks/catalog.rs`).
3. Add editor rendering in `workshop/tasks_room.rs`.
4. Add payload value display in `application/labels/tasks.rs`.

### New progress value

1. Add the variant to `TaskProgress` and its `database_names!` entry (`tasks/types.rs`).
2. Update the `progress` CHECK constraint from `0094_todo_domain.sql` in a new migration. SQLite does not alter CHECK constraints in place, so the table must be rebuilt.
3. Add labels with `progress_label` and `progress_mark` in `labels/tasks.rs`.
4. Add the color in `task_progress_color` (`application/theme/mod.rs`).

### New bus operation

1. Add the variant to `TaskRequestPayload` in `tasks/messages.rs`, with `#[operation(...)]` and a response variant.
2. Route it in `handle_message` in `tasks/actor.rs`.
3. Keep it public. Do not add `#[privileged]`.
4. Use the `TaskPayload` alias (`BTreeMap<String, Value>`) for map fields. The alias is defined in `messages.rs`; keep using it for the `payload` field so the `bus_requests` macro sees a single type rather than a comma-separated generic.

### Where SQL lives

- `tasks/queries/seam_*.sql`: pinning and stage-plan copies.
- `tasks/queries/catalog_*.sql`: schema and list authoring.
- `tasks/queries/runtime_*.sql`: stage task reads and writes.

Bind each file to a module-level `const` with `include_str!`.

### Where tests go

- Domain tests belong in `tasks/actor/tests.rs`.
- Tests outside the module build un-exported types from JSON fixtures, as `chat/tasks_rail.rs` does. Do not add test-only exports.

## Troubleshooting

Errors appear as `YachError::Task`. The `rpc_code` is the first key to match.

| `rpc_code` | Meaning | Fix |
|---|---|---|
| `setup_rejected` | A setup reference is unusable. Each `issues[].code` says why | `unknown_schema`, `unknown_list`: the id does not exist. `unattached_schema`: attach the schema to the project |
| `schema_validation` | Payload does not match the stage schema. Each `issues[].code` says why | `missing`: add the field. `wrong_type`: fix the type. `not_allowed`: remove an unknown field. `invalid`: fix the value |
| `plan_stale` | The stage was replaced; the `planId` is old | Call `listStageTasks` and retry |
| `dynamic_writes_refused` | The stage is affixed | Use `setTaskProgress` only |
| `stage_not_enabled` | No plan, or the ticket is inactive or archived | Check the stage setup and ticket state |
| `dependency_not_allowed` | Dependency is missing, on another stage, or cyclic | Use an existing task on the same stage |

Ticket-path `setup_rejected` responses carry the code only, not the `issues` array. Check the stage's setup in Workshop to see the reason.

## Related

- [Task domain](../architecture/tasks-domain.md)
- [Stage tasks concept](../concepts/stage-tasks.md)
