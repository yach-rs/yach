---
title: Ticket canvases
description: Rhai canvases that render project Now and flyover bodies from themed blocks, built-in ticket facts, and project-defined slot values.
type: concept
updated: 2026-11-27
references:
  - pkg/zeus/src/project/canvas/mod.rs
  - pkg/zeus/src/project/canvas/render.rs
  - pkg/zeus/src/project/canvas/blocks.rs
  - pkg/zeus/src/project/canvas/session_block.rs
  - pkg/zeus/src/project/canvas/markdown.rs
  - pkg/zeus/src/project/canvas/diagram.rs
  - pkg/zeus/src/components/diagram_layout.rs
  - pkg/zeus/src/ticket/tasks.rs
  - pkg/zeus/src/project/canvas/host.rs
  - pkg/hades/src/project/canvas/mod.rs
  - pkg/hades/src/project/canvas/blocks.rs
  - pkg/hades/src/project/canvas/builtins.rs
  - pkg/hades/src/project/canvas/engine.rs
  - pkg/hades/src/project/canvas/version.rs
  - pkg/hades/src/project/canvas/check.rs
  - pkg/hades/src/project/scripts.rs
  - pkg/hades/src/ticket/record_levels.rs
  - pkg/hades/src/ticket/read_model.rs
  - pkg/hades/src/ticket/tags.rs
  - pkg/hermes/src/store/changes.rs
  - pkg/hermes/src/store/reads.rs
  - pkg/migrations/0111_ticket_tags.sql
---

Project **Now** and the four project flyover bodies are agent-authored Rhai scripts that produce a tree of themed Yach blocks. Ticket **Flows** and **Context**, the project's Changes, Machines, Network and Manage surfaces, and the flyover frame are native. Scripts cannot select colours, fonts or pixel sizes. The engine (`project/canvas/engine.rs`) is built with `Engine::new`, then limited: modules are disabled and script print and debug output is discarded. Callable functions are the registered builders, the functions the engine reports in its metadata at construction, and functions the script defines. Any other call, and any module-qualified call, is refused as `UnknownFunction` at upload. Operators are not checked by this allowlist.

## Script layers and versions

- Two layers: **global** (`UploadGlobalCanvasScripts`) and **project** (`UploadProjectCanvasScripts`). A project set overrides global. `UploadTicketCanvasScripts` checks against one ticket's slot values but writes the **project** layer; there is no per-ticket store.
- `CURRENT_CANVAS_VERSION = 4`. Archived 2 and 3 are accepted unchanged and never rewritten. A newer version is refused (`UnknownFutureVersion`).
- Native ticket tabs: `canvas_host.rs` returns no script for Flows. Context renders the native slot wall (`ticket/context_wall.rs`). The `Tab::Context` → `context.page` mapping at `canvas_host.rs:219` is unused on the page but still present.

## Inputs

- `CanvasBuiltins` carries typed facts as `Option<T>`; absent fields are omitted from the Rhai map. The `session` value is not projected; only `session_available` is.
- Raw and GitOnly display levels omit `fields`. Full uses captured scripts for historical stages, including a known no-layout (`scripts=None`); a missing capture is unknown, not no-layout. Raw falls back to the current project scripts only when no usable capture exists.
- Stage `gate` maps expose `policy`, `rules`, `votes`, `reviews`, `reconciliation`, `overridden`, `opening_basis` and `decisions`, alongside the display-only `history`.
- Commands: the UI boundary (`canvas/blocks.rs`) validates scope and availability with `registered_command`; the backend returns only `CommandCall`. The canvas emits `CanvasEvent::ExecuteCommand`, which the host forwards.
- `LiveSession` is rendered by the host; it is read-only for harness-driven sessions and writable for Yach-driven ones.

## Upload checks and bounds

`check_script_set` compiles each script, evaluates it against representative builtins, validates every returned block and every slot value against its schema, and refuses with the exact representative context. It is a bounded structural check; it does not prove later real inputs work.

Rhai bounds: source ≤ 65,536 bytes (checked before compilation); 10,000 operations; 32 call levels; expression depth 64/32; 1,024 array and map entries; 64 KiB strings; 256 variables; 128 functions; zero modules.

## Block types and validation

`CanvasBlock` variants: `SectionHeading`, `Text`, `Code`, `LabelValue`, `TickedList`, `StatusLine`, `Table`, `ProportionalBar`, `CommandButton`, `Avatar`, `CommitList`, `LiveSession`, `Row`, `Column`, `Accordion`, `Markdown`, `Graph`, `Drawing`, `CommitGraph`. Each decodes from a strict map. Graph and drawing decoding refuses, never trims: empty or duplicate node ids, duplicate edge pairs, unknown endpoints, an empty node set, an unknown direction, non-positive dimensions, non-finite coordinates, empty text.

## Diagram blocks

- `markdown(text)` renders theme Markdown. Links draw as plain text. Image sources are inert, including data URLs (`markdown.rs`).
- `graph(direction, nodes, edges)` (`diagram.rs`): Yach places nodes and routes edges. Layout, colours and sizes are Yach's; the author supplies content, direction and edges. Each node may carry one registered command.
- `drawing(width, height, elements)`: author-space primitives (text, line, box, circle) scaled to width; no styling, commands or layout call.
- Mixing is per block: one script may combine all three inside containers.

### Graph coverage

After placement, `diagram.rs::coverage` checks one placement per authored node (isolated nodes included) and every authored edge. A gap or duplicate is a named diagnostic in place of the graph, never a silent omission.

### Shared layout and the Task adapter

`components/diagram_layout.rs` holds the layered-DAG placement and edge routing, generalized over node sizes and edge pairs. `ticket/tasks.rs` keeps a private `place` adapter over it that filters to connected tasks before layout; isolated tasks stay outside the graph. The Task UI (progress, workbook choices, detail panel, legend) stays in `tasks.rs`. The canvas graph passes every node, so the Task connected-mask behaviour does not apply there.

### Mermaid pipeline

- Scope: `flowchart`/`graph` only, at most 256 nodes and 512 edges. Other types, `%%{…}%%` directives, YAML frontmatter, and `classDef`, `style`, `linkStyle`, `click`, links, tooltips, callbacks or images each produce a named diagnostic in place.
- Stages after the in-view config screen (`markdown.rs`): parse with the host site config (strict, `htmlLabels` false), vet (type, constructs, bounds), `layout_parsed` with vendored metrics, `render_layouted_svg`, then the SVG screen, then resvg rasterization. Parse, vet and layout run on the background executor; Rhai evaluation remains synchronous on render.
- SVG screen (load-bearing): roxmltree with DTD disabled and a node limit. It rejects `image`, `feImage`, `foreignObject`, and any `href` that is not a same-document fragment. Both usvg resolvers are denied (`resolve_data` and `resolve_string` return `None`) and `resources_dir` is `None`. Remove any of these and a filesystem read path opens.
- Fonts: rasterization uses an in-memory font database from the bundled font bytes. Measurement uses the renderer's vendored metrics. No system fonts are loaded.
- Cache (`render.rs`): per view, at most 32 entries (`MERMAID_MAX_ENTRIES`, counting queued, ready and failed entries) and 32 MiB of raster bytes (`MERMAID_MAX_BYTES`). One job runs at a time. A lookup while the slot is busy returns pending; a later lookup starts the next job, so completion order is not guaranteed. Eviction is least-recently-used over entries the current evaluation did not use, and never removes queued entries. If no entry is evictable, the block reports a budget failure rather than evicting visible content.
- Raster: at most 4096 pixels per side and 2,097,152 pixels total; an overflow is a named oversize or budget failure. The cache clears when the script changes.
- Environment and disk: the raster path reads no font files from disk, and Yach sets or clears no environment variables. The `merman` and `merman-render` 0.7.0 dependencies are a user-accepted exception: they read `MERMAN_PARSE_TIMING`, layout and render timing settings, and `MERMAN_DISABLE_ROOT_VIEWPORT_OVERRIDES`; `MERMAN_TRACE_FLOWCHART_EDGE` and `MERMAN_TRACE_FLOWCHART_EDGE_OUT` can write a trace when configured. Do not claim the Mermaid path reads no environment variables or writes no traces.

## Ticket tags and refresh

- `addTicketTag { ticket_id, tag }` (`ticket/tags.rs`) runs in one immediate transaction: archive guard, read, merge, then `queries/update_ticket_tags.sql`. Tags are stored in `tickets.tags_json` (migration `0111_ticket_tags.sql`; the plan's 0110 is not used).
- Rules: trimmed; 1–64 characters; no control characters; case-sensitive; at most 32 per ticket. An existing tag is a no-op. Archived or unknown tickets return not found. Tags never affect lifecycle, gates or landing.
- Only an actual change emits `TicketChanged`. Refresh chain: `pkg/hermes/src/store/changes.rs` re-reads the ticket on `TicketChanged` (`store_ticket` in `reads.rs`) and calls `mark_stale` for its project, which marks the project's canvas-context slot stale and announces `StoreChange::Project`. Zeus `project/canvas/host.rs` (`refresh`) reads the store's `canvas_context` and re-evaluates the script only when the stored context changed (by `Arc` identity).
- The snapshot carries tags as `project.tickets[i].ticket.tags`. `closedAt` is always present in the map and is `()` while the ticket is open.

## Command context

The project Now canvas carries project context. Global commands and project commands for that project resolve there; ticket-scoped commands are disabled with their reason. Read-only canvases disable actions.

## Related

- [Ticket initial setup](ticket-initial-setup.md)
- [Project domain](../architecture/project-domain.md)
- [Ticket domain](../architecture/ticket-domain.md)
- [Gate domain](../architecture/gate-domain.md)
- [Gate quorum policies](../guides/gate-quorum-policies.md)
