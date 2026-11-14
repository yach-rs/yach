---
name: canvas-builder
description: Author and upload Yach ticket and project canvas layouts.
---

# Canvas builder

Use this skill to write Rhai canvas layouts for ticket tabs (Flows, River, Context), project tabs (Now, River, Context) and the four project flyover bodies (readiness, changes, actors, tasks). During first touch, author the defaults at runtime and upload them; no default script files ship with Yach. When asked, author a complete project override. Report validation or upload failures honestly and retry only with the user's agreement.

## Native surfaces

These are native and not scriptable. Do not write scripts for them:

- ticket Terrain and project Terrain
- Machines and Network
- the six-section project flyover frame (Readiness, Changes, Machines, Actors, Network, Tasks)
- the ticket and project headers
- Sonya's bar

Only the four flyover bodies (readiness, changes, actors, tasks) are script-supplied; the frame around them is native. Project Flows has no canvas script.

## Layout and inputs

Return `canvas([...])`. Scripts arrange themed blocks; never select colors, fonts or sizes. A `command_button` invokes a registered application command only; it is not a script action or a way to bypass user decisions. Use the current command identity and matching scope, and expect unavailable commands to remain unavailable.

Ticket scripts receive `ticket`: `title`, `project_id`, `project_name`, `stages`, `selected`, `surface`, `width`, `commits`, `display_level`, `fields`, `raw_files`, and `session_available` where supplied. Optional facts may be absent; `selected` can be unit. `fields` maps project-defined slot names to their schema-validated values. Do not assume every ticket has a session, slot, commit, or selected stage. `live_session()` requires an available session, including during upload validation.

Project scripts receive `project`, not `ticket`. Fields include `project_id`, `project_name`, `tickets`, `tasks`, `history`, `user_copy`, `dirty_count`, `fields`, `knowledge`, `ownership`, `ownership_status`, `readiness`, `actors`, `ticket_refs`, and `ticket_refs_truncated`. `fields` contains project slot values. Check `knowledge.status` before using `documents`: `available` means a successful read; `unavailable` means the list could not be read and `error_kind` identifies `operation_unavailable`, `dispatch`, or `invalid_response`. An unavailable empty `documents` array is not an empty vault. Available results are bounded and vault-wide, not project-filtered; `possibly_truncated` warns that the limit was reached. Ownership status distinguishes missing, read failure, and present. Do not claim absent or truncated data is complete.

Machine facts include `machine_status`, `root_status`, `peers`, `stage_placements`, `delivery`, and `known_user_key`. Optional values serialize as `()` when unavailable. `peers` lists admitted machine keys and `liveness` is `unavailable`, not an online claim. A stage placement's `machine_key` is `()` for its local default; an unavailable placement list is `()`, not empty. `delivery.network` and `delivery.pusher` repeat readiness evidence, not configured ports. `known_user_key` is only the user's root public key when known. Inspect `root_status.state` to distinguish `rootless` from `locked`; an unavailable `root_status` is neither. Task placement, Sonya keys and peer working directories are not supplied.

The restricted engine starts with `Engine::new_raw`: use registered functions below, Rhai language constructs and functions you define yourself. Do not assume standard-library helpers, modules, filesystem access, or network access. Calls to unregistered functions are refused. Scripts are bounded by source, operation, nesting and collection limits.

## Registered constructors

- `canvas(children)`, `row(children)`, `column(children)`; rows and columns must not be empty.
- `section_heading(text)`, `text(text)`, `code(text)`, `label_value(label, value)`, `avatar(name, identity)`.
- `status_line(status, reason)`, with status `passed`, `failed`, `running`, or `waiting`.
- `ticked_list(items)`, where items are maps such as `#{ text: "Checked", ticked: true }`.
- `table(columns, rows)`, arrays of strings; each row must match the nonempty column list.
- `proportional_bar(passed, failed, running, waiting)`, nonnegative integers.
- `commit_list(commits)`, maps with string `id` and optional string `summary` and boolean `has_record`.
- `live_session()` uses the supplied ticket session; it takes no arguments.
- `accordion(sections)` and `accordion_section(title, children)`; sections and their children must be nonempty and titles nonblank. These build content inside a script body. They do not build the native flyover frame.
- `command_button(label, command, scope, scope_id)`: scope is `global`, `project`, or `ticket`; project and ticket scopes need nonempty target IDs. Global still takes a string scope ID.

Text, code and headings must be nonblank; label/value labels and command labels and identities must be nonblank. Use only values of the constructor's expected type.

Ticket tab example, usable with the representative ticket input:

```rhai
canvas([
    section_heading("Ticket"),
    label_value("Project", ticket.project_name),
    text("Review the work and its current stage.")
])
```

Project flyover body example (for readiness, changes, actors or tasks). The body is the content only; the native frame supplies the section:

```rhai
canvas([
    label_value("Name", project.project_name),
    command_button("Show everything", "yach.show-everything", "project", project.project_id)
])
```

`yach.show-everything` is a registered project-scoped command; it is subject to the active workspace and command availability. Use it only when appropriate to the user's request.

## Upload

Upload a whole `ProjectCanvasScripts` set, version `3`:

- Ticket `flows`, `river`, and `context`: each a `CanvasTabScripts` with a required nonempty `page` and optional `flyover` string. A missing ticket flyover falls back to its page. Ticket Terrain is native and absent from the set.
- Optional `projectNow`, `projectRiver`, and `projectContext`: project tab page strings.
- Optional `projectFlyoverBodies`: an object with optional string `readiness`, `changes`, `actors`, and `tasks`. A missing body shows the existing no-layout state; do not write a replacement layout to fill it.

There is no `projectFlyover`, `projectTerrain`, or ticket `terrain` field. Project Terrain is native.

Version 2 is retired. Do not upload it, and do not map its fields onto version 3. Uploads replace the whole set, not individual tabs; retain other desired scripts when changing one.

Use public Project `uploadGlobalCanvasScripts` with `scripts` and an explicit representative `project_context` whenever project scripts are included. Supply a real, appropriate `ProjectCanvasContext` with all its required fields; do not fabricate project facts. The global ticket check uses empty representative ticket facts, not an arbitrary real ticket. For a requested project override, use `uploadProjectCanvasScripts` with `project_id` and `scripts`; the service assembles the project check context and uses project slot defaults for the ticket check. The complete project set overrides the global set. `uploadTicketCanvasScripts` takes `project_id`, `ticket_id`, and `scripts` to check against that ticket's actual slot values; it also writes the project override, not a separate ticket layer.

Validation evaluates every supplied script against its representative input and validates slot schemas and block trees before storage. Passing representative checks does not prove every later input will succeed. Confirm the upload result before saying a layout is ready; preserve actionable refusal details.
