# Delivery UI — Dashboard

Owns the delivery dashboard: a project-led page over the Ticket and Project read models. One page serves both the Machine and Agents collections; the shell selects the collection.

## Collections and layout

- The Machine (`UserRepository`) and Agents (`YachAgent`) collections share one implementation. Branch only where the collection changes behaviour.
- The build box renders only for the Machine collection. The Agents collection has no add-project or add-agent action.
- The project navigator and its hamburger route are retired. The selector row is the only project switcher. Do not reintroduce a navigator or a second selection source.
- Split sections by concern into sibling modules (page, ticket rows, Recently landed, masthead, build box). Share helpers through `pub(super)`.

## Data

- Ticket groups and row marks come from `ListTicketViews`. Needs you holds `DecisionDue` tickets only. In flight holds every other `Active` or `Cancelling` ticket, failures included: a failed flow is not by itself a human move.
- Masthead figures come from `readProjectChecks`, `listProjectTasks` and `compareProjectUserCopy`. The path and name come from the already-loaded project list.
- The masthead never calls `getProjectCanvasContext`. That read re-reads ticket views, slot values, knowledge and ref comparisons the dashboard does not need.
- Recently landed comes from `listExecutionRecords`. Landing times are epoch milliseconds from the job record. A completed or published ticket with no accepted landing row shows a "landing time unavailable" label, never a guessed time.
- A failed read leaves the affected figure at its unavailable label. Never show a stale value as fresh.
- A failed project load is an explicit error state, never an empty list.

## Ticket order

- Order is persisted per group and project: `setTicketOrder` writes a group, `listTicketOrder` reads both. Ordering survives restart and is per machine.
- Read merges on read, never as a read-modify-write: stored ids first in stored position, then group members absent from the store in view order. Stored ids no longer in the group are ignored.
- Drag-and-drop and keyboard reorder (Up/Down on the grip) call the same move helpers, then write the group's new order. A failed write shows an inline label and re-reads, so the order returns to the last durable state.

## Masthead and logo

- The logo tile loads through `confined_logo` in `masthead.rs`: imported images are read from the configuration directory, and existing project-local images remain confined to the project root. A missing, refused, or undecodable image shows the monogram.
- The choice is stored through the privileged `setProjectLogo` operation.
- Pusher "no publisher" appears only when no publishing profile is linked. A failed publishing read renders the unavailable label.

## Build box and work instruction

- Both build-box actions store the full entered text as the work instruction and derive a short title from the first non-blank line. A title is never the instruction, and an empty instruction never launches.
- Choose a flow lists only linked flows that pass instruction eligibility. Other flows keep their existing launch paths.
- Just do it keeps its one-session, one-gate behaviour.

## Marks and labels

- Upcoming is purple (`theme.magenta`) on the dashboard only, through a dashboard-local state mapping. `ticket_ui/strip.rs` and every other ticket or project surface keep their current tones. Do not change those surfaces from here.
- Every mark is solid. Each state is also named in text: tooltip, keyboard focus and accessible name. Known gap: masthead check marks and Recently-landed marks have no tooltip or accessible name yet.
- Unavailable and waiting marks use the muted theme role, which Tokyo Night resolves to `#a9b1d6`. Do not hard-code the design file's hex values. Raw colours stay behind the appearance owner.
- All display text and formatting live in `application_ui/labels/dashboard.rs`. Status bar text lives in `application_ui/labels/status_bar.rs`. Do not add feature-local catalogs.

## Gotchas

- **Rust 2024 empty `+ use<>` on opaque returns**: helpers that return `impl IntoElement + use<>` deliberately prevent the opaque return type from implicitly capturing borrowed `Context` or input lifetimes. Each such helper must own the values it returns. Do not add a universal `use<>` rule.
- **Native QA**: `debug_bounds` matches the string passed to `.debug_selector(...)`, not an element `id`. Give each hit-tested instance a unique selector.

## Engineering context lookup

For cross-cutting repository knowledge, see `docs/engineering/`. This AGENTS.md file remains the authority for local rules in this scope; the engineering docs are supporting context and must not override it.
