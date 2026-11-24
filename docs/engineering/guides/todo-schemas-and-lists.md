---
title: Todo Schemas and Lists
description: Author todo schemas and predefined lists, configure a phase's todo setup, extend the todo domain, and troubleshoot todo errors.
type: guide
updated: 2026-11-23
references:
  - pkg/hades/src/todo/catalog.rs
  - pkg/hades/src/todo/types.rs
  - pkg/hades/src/todo/messages.rs
  - pkg/hades/src/todo/actor.rs
  - pkg/hades/src/todo/actor/tests.rs
  - pkg/hades/src/todo/queries/catalog_insert_schema_revision.sql
  - pkg/hades/src/todo/queries/seam_current_list.sql
  - pkg/hades/src/todo/queries/runtime_insert.sql
  - pkg/hades/src/todo/queries/runtime_update.sql
  - pkg/hades/src/todo/seam.rs
  - pkg/migrations/0094_todo_domain.sql
  - pkg/hades/src/workshop/apply_stages.rs
  - pkg/hades/src/workshop/links.rs
  - pkg/zeus/src/workshop/todos_room.rs
  - pkg/zeus/src/workshop/data.rs
  - pkg/hades/src/labels/todo.rs
  - pkg/zeus/src/application/theme/mod.rs
  - pkg/hades/src/utils/error.rs
  - pkg/zeus/src/chat/todos_rail.rs
---

# Todo Schemas and Lists

Schemas define payload fields. Lists define predefined todos for a schema. Both are authored in Workshop.

## 1. Author a schema

Workshop → Phases → Todos → Schemas.

- Field types: **Text** (string), **Agent** (string), **File list** (array of strings).
- Mark a field **required** if every todo must have it.
- Names must be non-empty and unique within the schema.
- Saving appends a new **revision**. Existing stage plans keep the revision they pinned.
- **Attach to projects** sets which projects may use the schema. Attachments are not revisions; changing them does not create a revision.

## 2. Author a predefined list

Workshop → Phases → Todos → Todo lists.

1. Pick a schema. The list pins the schema's current revision on save.
2. Add entries: title plus payload. Payloads are validated against the schema at authoring time.
3. Add same-list dependencies. They must reference existing entries, cannot be self-loops or duplicates, and must be acyclic. Violations return `dependency_not_allowed`.

Saving a list appends a new list revision.

## 3. Configure a phase

Workshop phase editor → **Todos** disclosure → None / Dynamic / Affixed / Hybrid.

- Dynamic and Hybrid need a schema. Affixed and Hybrid need a list.
- The Todos room checks the chosen setups with `checkTodoSetupEligibility`, and Workshop checks them again at link time (`apply_stages.rs`). A project whose required schemas are unattached fails with `TodoSchemasUnattached`.

## 4. Extend the domain

### New field type

1. Add a variant to `TodoFieldKind` (`todo/types.rs`).
2. Add its JSON Schema fragment in `compose_schema` (`todo/catalog.rs`).
3. Add editor rendering in `workshop/todos_room.rs`.
4. Add payload value display in `application/labels/todo.rs`.

### New progress value

1. Add the variant to `TodoProgress` and its `database_names!` entry (`todo/types.rs`).
2. Update the `progress` CHECK constraint from `0094_todo_domain.sql` in a new migration. SQLite does not alter CHECK constraints in place, so the table must be rebuilt.
3. Add labels with `progress_label` and `progress_mark` in `labels/todo.rs`.
4. Add the color in `todo_progress_color` (`application/theme/mod.rs`).

### New bus operation

1. Add the variant to `TodoRequestPayload` in `todo/messages.rs`, with `#[operation(...)]` and a response variant.
2. Route it in `handle_message` in `todo/actor.rs`.
3. Keep it public. Do not add `#[privileged]`.
4. Use the `TodoPayload` alias (`BTreeMap<String, Value>`) for map fields. The alias is defined in `messages.rs`; keep using it for the `payload` field so the `bus_requests` macro sees a single type rather than a comma-separated generic.

### Where SQL lives

- `todo/queries/seam_*.sql`: pinning and stage-plan copies.
- `todo/queries/catalog_*.sql`: schema and list authoring.
- `todo/queries/runtime_*.sql`: stage todo reads and writes.

Bind each file to a module-level `const` with `include_str!`.

### Where tests go

- Domain tests belong in `todo/actor/tests.rs`.
- Tests outside the module build un-exported types from JSON fixtures, as `chat/todos_rail.rs` does. Do not add test-only exports.

## Troubleshooting

Errors appear as `YachError::Todo`. The `rpc_code` is the first key to match.

| `rpc_code` | Meaning | Fix |
|---|---|---|
| `setup_rejected` | A setup reference is unusable. Each `issues[].code` says why | `unknown_schema`, `unknown_list`: the id does not exist. `unattached_schema`: attach the schema to the project |
| `schema_validation` | Payload does not match the stage schema. Each `issues[].code` says why | `missing`: add the field. `wrong_type`: fix the type. `not_allowed`: remove an unknown field. `invalid`: fix the value |
| `plan_stale` | The stage was replaced; the `planId` is old | Call `listStageTodos` and retry |
| `dynamic_writes_refused` | The stage is affixed | Use `setTodoProgress` only |
| `stage_not_enabled` | No plan, or the ticket is inactive or archived | Check the stage setup and ticket state |
| `dependency_not_allowed` | Dependency is missing, on another stage, or cyclic | Use an existing todo on the same stage |

Ticket-path `setup_rejected` responses carry the code only, not the `issues` array. Check the stage's setup in Workshop to see the reason.

## Related

- [Todo domain](../architecture/todo-domain.md)
- [Stage todos concept](../concepts/stage-todos.md)
