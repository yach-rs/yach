---
title: Ticket canvases
description: Rhai canvases that render a ticket page and flyover from themed blocks, built-in ticket facts, and project-defined slot values.
type: concept
updated: 2026-11-27
references:
  - pkg/zeus/src/project/canvas/mod.rs
  - pkg/zeus/src/project/canvas/render.rs
  - pkg/zeus/src/project/canvas/blocks.rs
  - pkg/zeus/src/project/canvas/session_block.rs
  - pkg/zeus/src/project/canvas/markdown.rs
  - pkg/zeus/src/project/canvas/diagram.rs
  - pkg/hades/src/project/canvas/mod.rs
  - pkg/hades/src/project/canvas/blocks.rs
  - pkg/hades/src/project/canvas/builtins.rs
  - pkg/hades/src/project/canvas/engine.rs
  - pkg/hades/src/project/canvas/version.rs
  - pkg/hades/src/project/canvas/check.rs
  - pkg/hades/src/project/scripts.rs
  - pkg/zeus/src/ticket/page.rs
  - pkg/zeus/src/ticket/flyover.rs
  - pkg/zeus/src/ticket/canvas_host.rs
  - pkg/hades/src/ticket/record_levels.rs
  - pkg/hades/src/ticket/read_model.rs
  - pkg/hades/src/ticket/tags.rs
  - pkg/migrations/0111_ticket_tags.sql
---

Project **Now** and the four project flyover bodies are agent-authored Rhai scripts that produce a tree of themed Yach building blocks. Ticket **Flows** and **Context** are native, as are the project's Changes, Machines, Network and Manage surfaces. Scripts cannot select colours, fonts or pixel sizes. The canvas engine (`project/canvas/engine.rs`) is a raw `rhai::Engine` with no host I/O: only registered block builders (`section_heading`, `text`, `label_value`, `status_line`, `code`, `avatar`, `command_button`, `row`, `column`, `accordion_section`, `accordion`, `canvas`, `live_session`, `ticked_list`, `table`, `proportional_bar`, `commit_list`, `commit_graph`, `markdown`, `graph`, `drawing`) plus Rhai built-ins.

## Script layers

Two layers: **global** (`UploadGlobalCanvasScripts`) and **project** (`UploadProjectCanvasScripts`). Project scripts override global. `UploadTicketCanvasScripts` uses Ticket only for representative context (capturing slot values through `capture_ticket_values`) and writes to the **project layer** — there is no per-ticket script store and no extra database marker. `ReadCurrentScripts` resolves the effective script set for a project.

## Fixed frame and tabs

`TicketPage` renders the frame: toolbar, title, ↑ project link, tabs **Flows · Context**, Continue in ▾, the stage strip, the project Sonya bar (there is no ticket Sonya or ticket Manage tab). Flows is native (`canvas_host.rs` returns no script for it), and Context renders the native slot wall (`ticket/context_wall.rs`). The project canvas tab set is `CanvasTab::Now` only (`project/scripts.rs`); project flyover bodies stay scripted. `CanvasSurface::Flyover` falls back to the page script when the flyover script is absent. Discrepancy: `ticket/canvas_host.rs:219` still maps `Tab::Context` to a `context.page` lookup. `ticket/page.rs` returns the native wall for Context before the canvas draws, so the lookup appears unused on the page, but the mapping and its tests remain. Do not treat the Context canvas as removed from code.

## Script sets and versions

`CanvasScriptSet { version, scripts }` — `CURRENT_CANVAS_VERSION = 4` (`project/canvas/version.rs`), with archived `2` and `3` accepted unchanged. `upgrade_script_set` never rewrites a set; a newer version is refused with `UnknownFutureVersion`, an older unknown one with `InvalidVersion`. An archived capture therefore stays a readable historical script rather than being migrated.

## Builtins and slots

`CanvasBuiltins` carries typed facts as `Option<T>`; absent fields are **omitted from the Rhai map** (verified by `absent_ticket_builtins_are_missing_from_rhai_map`). Available fields: `title`, `project_id`, `project_name`, `stages`, `selected`, `surface`, `width`, `commits`, `display_level`, `fields` (ticket slot values), `raw_files`, `session_available`. The `session` field is **not** projected into the Rhai map; only `session_available` (a boolean) is.

Slots (`CanvasSlotValue { name, schema, value }`) are validated against their JSON Schema by `validate_slot_value` during upload checks and at slot upsert time. Builtins come from `ticket.canvas_builtins(surface, width, selected)`. At `Raw` and `GitOnly` display levels, `fields` are absent from the map (`selected_fields` returns `None` when `historical_stage` returns `None` for non-Full levels). `stages` are present when the Detail's stages and gates align with the display level, not level-gated. `session_available` is only inserted into the Rhai map when `stages` is `Some`; it is `false` when stages are present but the session is `None` for non-Full levels.

## Gate facts in a canvas

Each stage's `gate` map exposes the gate's machine-readable facts, not just a label:

- `policy` — the selected quorum policy id; `rules` — per-role required, eligible and yes counts with `remaining_possible` and `unattainable`.
- `votes` — each vote's id, identity kind, agent provider/name, decision, reason, discuss session id, node execution id and recorded time.
- `reviews` — the durable review attempts: purpose (`agent_review` or `human_request`), member key, status and latest decision.
- `reconciliation` — the status of the stage's Sonya reconciliation brief.
- `overridden` and `opening_basis` — whether the gate was overridden and on what basis it opened.
- `decisions` — each durable decision's id, kind, signer, recorded time and basis.

The v1 display-only `history` array of translated labels is preserved alongside these facts.

## Record display levels

`RecordDisplayLevel` from `ticket/record_levels.rs`:

- **Full** — recognized readable v5/v6 records (no `OLDER_RECORD` badge). Historical stage `captured=Some` ⇒ uses captured scripts, **including** `scripts=None` (known no-layout). Historical `captured=None` ⇒ `Unavailable` capture — this is unknown capture, distinct from known no-script. Current/live Full selection uses the current project scripts regardless of whether the stage is already running.
- **Raw** — older or error-bearing columns; `OLDER_RECORD` badge. `raw_canvas_scripts` matches the selected child `flow_id` + `execution_id` against a readable v5/v6 record whose `capture_status='captured'` with no errors on `capture_status` or `canvas_scripts`. `canvas_scripts` SQL cell null ⇒ known scripts none (no fallback to current). Unusable or no matching capture record ⇒ effective current project scripts.
- **GitOnly** — current project scripts; `GIT_ONLY` badge.

`raw_files` carries `{ schema_version, columns, column_types, column_errors }` with nullable string cells (Rhai `()` for null).

## Command resolution (two owners)

- **UI boundary** (`canvas/blocks.rs`) imports `registered_command` from `application::commands` to validate scope and availability before enabling the button.
- **Pure backend** (`project/canvas/blocks.rs`) returns only `CommandCall { identity, scope }` — no command registry import.

The canvas emits `CanvasEvent::ExecuteCommand(id, context)`; the ticket host forwards it to the shell's registered command dispatch path.

## Live session

`LiveSession { session }` is rendered by the host's `CanvasHost::live_session`. `LiveSessionBuilder` retains a `ChatPage` per `CanvasSession`, read-only when the driver is `Harness`, writable when `Yach`. Harness-driven sessions show `BRING_BACK_TO_YACH`; Yach-driven ones show `OPEN_IN_YACH`.

## Upload checks

`check_script_set` compiles, evaluates with representative builtins (actual values where provided), validates every returned block, and validates each slot value against its schema. A refusal includes the exact representative context. Upload does **not** guarantee the script works against future real user input — it is a bounded structural check against the representative snapshot.

## Rhai engine bounds

- **Source size**: `source.len() > 65_536` bytes → `ScriptTooLarge` (checked before compilation).
- **Runtime limits**: `max_operations(10_000)`, `max_call_levels(32)`, `max_expr_depths(64, 32)`, `max_array_size(1_024)`, `max_map_size(1_024)`, `max_string_size(65_536)`, `max_variables(256)`, `max_functions(128)`, `max_modules(0)`.
- **No imports** — `max_modules = 0` disables module loading.
- **No array membership operator** — Rhai parses `x in array` but lowers it to a `contains` call; the raw engine registers no std array functions, so the AST checker rejects both the lowered `contains` and explicit `contains(array, value)` with `UnknownFunction`.

## Block types

`CanvasBlock` enum: `SectionHeading`, `Text`, `Code`, `LabelValue`, `TickedList`, `StatusLine` (Passed/Failed/Running/Waiting), `Table`, `ProportionalBar`, `CommandButton`, `Avatar`, `CommitList`, `LiveSession`, `Row`, `Column`, `Accordion`, `Markdown`, `Graph`, `Drawing`, `CommitGraph`. Each block is decoded from a strict Rhai map and validated structurally.

## Diagram blocks

Three composable block types, each typed on its own, so one script can mix them: `markdown(text)` (theme-rendered Markdown, with fenced `mermaid` blocks), `graph(direction, nodes, edges)` (nodes and edges laid out by Yach; a node may carry a registered command), and `drawing(width, height, elements)` (author-placed text, line, box and circle primitives with no styling or commands). Decoding and validation (`project/canvas/blocks.rs`) refuse, rather than trim, empty or duplicate node ids, duplicate edge pairs, unknown endpoints, an empty node set, an unknown direction, non-positive dimensions, non-finite coordinates and empty text.

Renderers are in `pkg/zeus/src/project/canvas/`: `markdown.rs` (Kit `TextView::markdown` with fence and image/link hooks), `diagram.rs` (graph and drawing).

### Mermaid pipeline

- Supported: `flowchart` and `graph` diagrams, at most 256 nodes and 512 edges. Other types, author `%%{…}%%` directives or frontmatter configuration, and forbidden constructs render a named diagnostic in place.
- The parse, vet, layout, SVG, screening and raster stages run on a background executor. The Rhai script evaluation itself still runs synchronously during render.
- Cache per view (`render.rs`): at most 32 entries and 32 MiB of raster bytes, with one job in flight. When the slot is busy, a lookup returns pending and a later lookup starts the next job. There is no explicit block-path queue, so completion order is not guaranteed. Eviction is least-recently-used among entries the current evaluation did not use. The cache clears when the script changes.
- Raster limits: at most 4096 pixels per side and 2,097,152 pixels in total. Overflow shows a named oversize or budget failure.
- Fonts: measurement uses the renderer's vendored metrics; rasterization uses an in-memory font database built from the bundled font bytes. No system fonts are loaded.
- Links draw as plain text. Images are never loaded, and SVG resource references are refused.
- Environment and disk: the raster path reads no font files from disk, and Yach itself does not set or clear environment variables. The `merman` and `merman-render` 0.7.0 dependencies are a user-accepted exception. Their environment and debug-trace behaviour is not audited here, so do not claim that they read no environment variables or write no traces.

## Ticket tags

- Backend-only. The Ticket domain's `addTicketTag { ticket_id, tag }` operation (`pkg/hades/src/ticket/tags.rs`) runs in one immediate transaction: archive guard, read, merge, then write through `queries/update_ticket_tags.sql`. Tags are stored in `tickets.tags_json` (migration `0111_ticket_tags.sql`).
- Rules: trimmed, 1–64 characters, no control characters, case-sensitive, at most 32 per ticket. Adding an existing tag is a no-op. Archived or unknown tickets return not found. Tags never affect lifecycle, gates or landing.
- Only an actual change emits `TicketChanged`. The project canvas snapshot carries tags as `project.tickets[i].ticket.tags`, so a script sees them on its next evaluation. Authoring guidance is in the bundled `canvas-builder` skill.
- Command context: the project Now canvas carries project context, so ticket-scoped commands do not resolve there.

## Related

- [Ticket initial setup](ticket-initial-setup.md)
- [Project domain](../architecture/project-domain.md)
- [Ticket domain](../architecture/ticket-domain.md)
- [Gate domain](../architecture/gate-domain.md)
- [Gate quorum policies](../guides/gate-quorum-policies.md)
