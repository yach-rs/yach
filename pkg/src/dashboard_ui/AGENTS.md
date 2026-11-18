# Delivery UI — Dashboard and Project Navigator

Owns the retained delivery overview and its on-demand project navigator. The surface reads the real Ticket and Project read models; there is no code-defined ticket inventory behind it.

## Data

- The dashboard reads `ListTicketViews` for the ticket list and `GetTicketDetail` per ticket, and `ListProjects` plus `ListProjectTasks` per project for the navigator. It keeps no independent copy of ticket state and re-reads on every domain-generation change.
- A failed project load is an error state with an explicit message, never an empty project list.
- A ticket is shown only when its project is loaded and matches the dashboard's current machine kind. Do not substitute a guessed location for a ticket whose detail cannot be resolved.
- The header's orbit is recomputed from the read views on every render; there is no stored progress value and no weighting algorithm.
- Do not reintroduce a fixture or phase catalogue into this folder. Illustrative data belongs in a test or a QA fixture, not in the shipped surface.

## Selection and reorder

- Selection is shared between dashboard and navigator through one shared cell. Either side can set it; the other reflects it on the next render. Do not introduce a second selection source or an Entity-based selection model.
- Reorder is in-memory and is not persisted across launches. Do not add persistence without explicit scope.
- Drag-and-drop and keyboard reorder (Up/Down on the grip button) both call the same reorder helpers and produce a single `cx.notify()`.
- The grip click explicitly focuses the grip's focus handle before any Up/Down keystroke can fire; the click target is the child button, not the focus handle.

## Events bubble up

- `DashboardEvent::OpenTicket` routes to the overlay manager, which creates or reuses the flyover entity and focuses it.
- `DashboardEvent::OpenProject` and `DashboardEvent::MoveHere` route to the shell, which opens the project workspace or dispatches the registered move-here command with the project as its context.
- `DashboardEvent::StartNewSessionRequested` routes to the shell for real session creation. The navigator has no Just do it; its **Add new project** asks for a folder, creates the project through Project's `createProject`, and reloads the list.
- `DashboardEvent::OpenCommandPalette` routes to the shell, which toggles the existing shared command palette (no dashboard-local palette or new command identity).
- The ticket flyover is retained by the overlay manager; the dashboard must not construct or dispose it.

## Labels

- Dashboard and navigator labels come from `crate::application_ui::labels::dashboard`; the shared UI labels used beside them come from their own catalogs. The dependency direction is feature → catalog, not the reverse: a label module never imports from this folder.
- Do not mix label catalogs within one surface.

## Gotchas

- **Rust 2024 empty `+ use<>` on opaque returns**: helpers that return `impl IntoElement + use<>` deliberately prevent the opaque return type from implicitly capturing borrowed `Context` or input lifetimes. Each such helper must own the values it returns. Do not add a universal `use<>` rule; legitimately-borrowed returns must declare appropriate captures in the list.
- **Native QA**: `debug_bounds` matches the string passed to `.debug_selector(...)`, not an element `id`. Give each hit-tested instance a unique selector.

## Engineering context lookup

For cross-cutting repository knowledge, see `docs/engineering/`. This AGENTS.md file remains the authority for local rules in this scope; the engineering docs are supporting context and must not override it.
