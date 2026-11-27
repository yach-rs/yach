---
name: canvas-builder
description: Author and upload Yach ticket and project canvas layouts.
---

# Canvas builder

Use this skill to write Rhai canvas layouts for the project Now tab and the four project flyover bodies (readiness, changes, actors, tasks). Ticket Context is a native slot wall, not a canvas. During first touch, author the defaults at runtime and upload them; no default script files ship with Yach. When asked, author a complete project override. Report validation or upload failures honestly and retry only with the user's agreement.

## Native surfaces

These are native and not scriptable. Do not write scripts for them:

- ticket Changes and project Changes (stages, tickets, tasks and the change map)
- project Manage (Sonya's conversation); ticket Manage no longer exists
- project Machines and Network
- the six-section project flyover frame (Readiness, Changes, Machines, Actors, Network, Tasks)
- the ticket and project headers

Only the four flyover bodies (readiness, changes, actors, tasks) are script-supplied; the frame around them is native.

## Layout and inputs

Return `canvas([...])`. Scripts arrange themed blocks; never select colors, fonts or sizes. A `command_button` invokes a registered application command only; it is not a script action or a way to bypass user decisions. Use the current command identity and matching scope, and expect unavailable commands to remain unavailable.

Ticket scripts receive `ticket`: `title`, `project_id`, `project_name`, `stages`, `selected`, `surface`, `width`, `commits`, `display_level`, `fields`, `raw_files`, and `session_available` where supplied. Optional facts may be absent; `selected` can be unit. `fields` maps project-defined slot names to their schema-validated values. Do not assume every ticket has a session, slot, commit, or selected stage. `live_session()` requires an available session, including during upload validation.

Project scripts receive `project`, not `ticket`. Fields include `project_id`, `project_name`, `tickets`, `tasks`, `history`, `user_copy`, `dirty_count`, `fields`, `knowledge`, `ownership`, `ownership_status`, `readiness`, `actors`, `ticket_refs`, and `ticket_refs_truncated`. Each `tickets` entry carries its ticket under `ticket`, including `tags`: user-assigned labels in insertion order, possibly empty. `fields` contains project slot values. Check `knowledge.status` before using `documents`: `available` means a successful read; `unavailable` means the list could not be read and `error_kind` identifies `operation_unavailable`, `dispatch`, or `invalid_response`. An unavailable empty `documents` array is not an empty vault. Available results are bounded and vault-wide, not project-filtered; `possibly_truncated` warns that the limit was reached. Ownership status distinguishes missing, read failure, and present. Do not claim absent or truncated data is complete.

Machine facts include `machine_status`, `root_status`, `peers`, `stage_placements`, `delivery`, and `known_user_key`. Optional values serialize as `()` when unavailable. `peers` lists admitted machine keys and `liveness` is `unavailable`, not an online claim. A stage placement's `machine_key` is `()` for its local default; an unavailable placement list is `()`, not empty. `delivery.network` and `delivery.pusher` repeat readiness evidence, not configured ports. `known_user_key` is only the user's root public key when known. Inspect `root_status.state` to distinguish `rootless` from `locked`; an unavailable `root_status` is neither. Task placement, Sonya keys and peer working directories are not supplied.

The engine is built with `Engine::new` and then limited: modules are disabled, and script print and debug output is discarded. Callable functions are the registered builders below, the functions the engine reports in its metadata, and functions your script defines. Any other call, and any module-qualified call, is refused at upload. Do not assume a particular standard-library helper exists; the upload result states what is refused. Scripts are bounded by source, operation, nesting and collection limits.

## Registered constructors

- `canvas(children)`, `row(children)`, `column(children)`; rows and columns must not be empty.
- `section_heading(text)`, `text(text)`, `code(text)`, `label_value(label, value)`, `avatar(name, identity)`.
- `markdown(text)`: nonblank Markdown rendered with the theme. See [Diagrams](#diagrams) for fenced Mermaid.
- `graph(direction, nodes, edges)`: a connected diagram laid out by Yach. See [Diagrams](#diagrams).
- `drawing(width, height, elements)`: positioned primitives in author coordinates. See [Diagrams](#diagrams).
- `status_line(status, reason)`, with status `passed`, `failed`, `running`, or `waiting`.
- `ticked_list(items)`, where items are maps such as `#{ text: "Checked", ticked: true }`.
- `table(columns, rows)`, arrays of strings; each row must match the nonempty column list.
- `proportional_bar(passed, failed, running, waiting)`, nonnegative integers.
- `commit_list(commits)`, maps with string `id` and optional string `summary` and boolean `has_record`.
- `live_session()` uses the supplied ticket session; it takes no arguments.
- `accordion(sections)` and `accordion_section(title, children)`; sections and their children must be nonempty and titles nonblank. These build content inside a script body. They do not build the native flyover frame.
- `command_button(label, command, scope, scope_id)`: scope is `global`, `project`, or `ticket`; project and ticket scopes need nonempty target IDs. Global still takes a string scope ID.

Text, code and headings must be nonblank; label/value labels and command labels and identities must be nonblank. Use only values of the constructor's expected type.

## Diagrams

Pick the simplest block that shows the structure. Yach owns the rendering of all three block types: colours, fonts, and sizes are Yach's. Scripts supply content and structure: for `graph`, the nodes, edges and direction; for `drawing`, coordinates in the author's own space, which Yach scales to the available width. Type belongs to each block, so one script can mix Markdown, graph and drawing blocks freely inside `row`, `column`, `accordion_section` or `canvas`.

**`graph(direction, nodes, edges)`** draws components and their relationships.

- `direction` is `"left_to_right"` or `"top_to_bottom"`; anything else is refused.
- `nodes` is a nonempty array of maps `#{ id, label, command }`. `id` is nonblank and unique; `label` is a string. Long labels wrap and the card grows; nothing is trimmed.
- `command` is optional (omit it or use `()`). When present it is `#{ command, scope, scope_id }` (`identity` is accepted in place of `command`), following the rules of `command_button`. Selecting the node invokes that registered command; there is no other node interaction.
- `edges` is an array of maps `#{ from, to }` naming declared node ids. Edges are directed. An unknown endpoint, a duplicate node id, or a repeated `from`/`to` pair is refused at upload. Unconnected nodes are allowed and still placed.
- If a node or edge cannot be placed, the block shows a named diagnostic in its place instead of omitting it.

**`drawing(width, height, elements)`** places primitives in author coordinates. `width` and `height` are positive finite numbers that define the coordinate space; positions scale against them, and anything outside is clipped. Elements are maps with a `type`:

- `#{ type: "text", x, y, text }` with nonblank text
- `#{ type: "line", x1, y1, x2, y2 }`
- `#{ type: "box", x, y, width, height }`
- `#{ type: "circle", x, y, radius }`

All coordinates must be finite numbers; integers are accepted. Primitives carry no styling and no commands. Do not pass markup or code in a drawing; it is data only.

**`markdown(text)`** renders Markdown with the theme. Prose outside fences renders normally and is display-only.

- Links draw as plain text. Images are never loaded, including data URLs.
- A fenced code block tagged `mermaid` renders as a diagram under these limits:
  - only `flowchart` and `graph` diagrams are supported; other Mermaid types show a named diagnostic in place
  - at most 256 nodes and 512 edges
  - no `%%{…}%%` directives and no YAML frontmatter configuration; the host supplies all configuration
  - no `classDef`, `style`, `linkStyle`, `click`, links, tooltips, callbacks or images
- Mermaid is display-only: its nodes cannot invoke commands and there is no Mermaid-specific interaction.
- A Mermaid block that breaks a limit or fails to parse shows its named reason in place; the rest of the canvas still renders.

Use `graph` when a component must open related work. Relating components to work stays project-owned: keep the architecture and its links in project slot values or derive them from `project.tickets` (for example by `ticket.tags`). Do not drop tickets that do not fit: show them elsewhere or say how many are not shown.

## Ticket tags and live counts

Agents add a tag to an existing ticket with the Ticket domain's generated `addTicketTag` operation (`ticket_id` and `tag`). The rules are fixed:

- the tag is trimmed; it must be 1–64 characters after trimming, with no control characters
- matching is case-sensitive: `Pub` and `pub` are different tags
- a ticket holds at most 32 unique tags; adding a tag it already has succeeds without change
- archived or unknown tickets return not found
- tags never change ticket lifecycle, gates or landing; there is no tag UI and no automatic categorisation

A successful new tag reaches the project canvas through the normal refresh; you do not edit the script to see it. Counts are author logic: the script reads `project.tickets` from the snapshot and recomputes on each canvas evaluation.

### Accomplished-ticket example

This example maps the Publishing component to the `publishing` tag and counts tickets that are closed as `completed` or `published`, once per ticket. It shows the same count in a Mermaid label and a graph node. Adapt the tag and the definition of accomplished for your project; do not copy the count as a product metric.

```rhai
fn is_accomplished(ticket) {
    if ticket.closedAt == () {
        return false;
    }
    let reason = ticket.state.closed.reason;
    reason == "completed" || reason == "published"
}

let count = 0;
for entry in project.tickets {
    let ticket = entry.ticket;
    let tagged = false;
    for tag in ticket.tags {
        if tag == "publishing" {
            tagged = true;
        }
    }
    if tagged && is_accomplished(ticket) {
        count += 1;
    }
}

let label = "Publishing: " + count + " accomplished";
let fence = "```";
canvas([
    section_heading("Publishing"),
    markdown(fence + "mermaid\nflowchart LR\n  publishing[\"" + label + "\"]\n" + fence),
    graph("left_to_right", [
        #{ id: "publishing", label: label }
    ], [])
])
```

Why it is written this way:

- `ticket.closedAt` is always present in the map and is `()` while the ticket is open, so the `state.closed` lookup runs only for closed tickets.
- The inner loop over `ticket.tags` checks each tag explicitly; it is the membership test written out as a loop.
- The `tagged` flag makes the count at most one per ticket.
- The label is built once and used in both the Mermaid block and the graph node, so the two counts match.

Upload checks run this against representative data. They do not prove it works on every later project; confirm the upload result before saying the layout is ready.

## Upload

Upload a whole `ProjectCanvasScripts` set, version `4`:

- Ticket `context`: a `CanvasTabScripts` with a required nonempty `page` and optional `flyover` string. A missing flyover falls back to its page. This field is retained in the contract; the native Context wall does not render it.
- Optional `projectNow` and `projectContext`: project tab page strings. `projectNow` drives the live project Now tab. `projectContext` is retained in the contract; no native view renders it.
- Optional `projectFlyoverBodies`: an object with optional string `readiness`, `changes`, `actors`, and `tasks`. A missing body shows the existing no-layout state; do not write a replacement layout to fill it.

There is no ticket `flows`, `river` or `terrain` field, and no `projectRiver`, `projectFlyover` or `projectTerrain` field: those surfaces are native.

Versions 2 and 3 are retired. Do not upload them, and do not map their fields onto version 4. Uploads replace the whole set, not individual tabs; retain other desired scripts when changing one.

Use public Project `uploadGlobalCanvasScripts` with `scripts` and an explicit representative `project_context` whenever project scripts are included. Supply a real, appropriate `ProjectCanvasContext` with all its required fields; do not fabricate project facts. The global ticket check uses empty representative ticket facts. For a requested project override, use `uploadProjectCanvasScripts` with `project_id` and `scripts`; the complete project set overrides the global set. `uploadTicketCanvasScripts` takes `project_id`, `ticket_id`, and `scripts` to check against that ticket's actual slot values; it also writes the project override, not a separate ticket layer.

## Bounds and failures

Validation evaluates every supplied script against its representative input and validates slot schemas and block trees before storage. Structural failures refuse the upload with the exact representative context.

- Script source is limited to 65,536 bytes; the engine allows 10,000 operations, 32 call levels, 1,024 array or map entries, 64 KiB strings and 256 variables. Exceeding a limit is a defined failure, not a trim.
- Graph and drawing payloads are refused, not truncated, when they break a construction limit or a structural rule. A graph node or edge that cannot be placed shows a named diagnostic in place.
- Mermaid pipeline failures (configuration rejected, parse error, unsupported type, bound exceeded, raster budget) surface at render time, in place, with the block named. Upload checks cannot see them.
- Each Mermaid raster is capped at 4096 pixels per side and 2,097,152 pixels total. Each view keeps at most 32 cache entries and 32 MiB of raster bytes. An overflow shows a named oversize or budget failure. Entries used by the current evaluation are not evicted first, but a block that cannot be stored shows a budget failure rather than a guarantee that every visible entry is retained.
- Mermaid rendering runs in the background with one job at a time per view. A canvas with several fences shows pending placeholders until each raster lands; the order is not guaranteed.
- Rendering uses bundled fonts only. Glyphs outside the bundled set may not draw as expected.

## Command context

The project Now canvas carries project context. Global commands and project commands for that project can resolve there; ticket-scoped commands are disabled with their reason, whether on a button or a graph node. Read-only canvases disable actions as today.

## Related

- Concept: `docs/engineering/concepts/ticket-canvases.md`
- Canvas UI owner: `pkg/zeus/src/project/canvas/`
