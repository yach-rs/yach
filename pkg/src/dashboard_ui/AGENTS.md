# Delivery UI — Fixed Dashboard and Flyover

Owns the retained delivery overview, its on-demand project navigator, and the per-ticket summary flyover. All data is code-defined fixture; no live provider, chat session, or scheduling backs this surface.

## Module ownership

**1002 approved target, not yet implemented:** rename this owner to `dashboard_ui/`, remove fixtures, and show real tickets with project, stage strip and current fact. Reorder remains in memory; the orbit counts completed stages against all stages across tickets in flight. Ticket flyover ownership moves to `tickets_ui/`, retained by the shared overlay manager. Its tab bodies use `canvas_ui/`. The fixed-data restrictions below describe current implementation and do not prohibit this explicitly approved replacement; preserve unrelated dashboard interaction behavior.

- `mod.rs` declares the four modules and re-exports `DeliveryDashboard`, `DashboardEvent`, and `TicketId`.
- `dashboard.rs` owns `DeliveryDashboard`: in-memory reorder, selection, header with progress orbit and stage legend, and per-ticket rows. It emits `DashboardEvent::{OpenTicket(TicketId), StartNewSessionRequested, OpenCommandPalette}`.
- `navigator.rs` owns `ProjectNavigator`: on-demand disclosure of the shared fixture inventory grouped by project. It reads the shared selection cell and emits `NavigatorEvent::{TicketSelected(TicketId), StartNewSessionRequested}`.
- `flyover.rs` owns `TicketFlyover`: the full-height three-section panel (documents, summary with activity and phase middle, Quick steer). It emits `TicketFlyoverEvent::DismissRequested`. The overlay manager retains this entity, not the dashboard.
- `fixtures.rs` owns the shared `FIXTURES` array, all ticket/phase/activity types, and the data model. The dashboard, navigator, and flyover all resolve identity from this inventory.

## Selection and reorder

- Selection is shared between dashboard and navigator via `Rc<Cell<Option<TicketId>>>`. Either side can set it; the other reflects it on the next render.
- Reorder is in-memory `Vec<TicketId>`; it is not persisted across launches.
- Drag-and-drop and keyboard reorder (Up/Down on the grip button) both call the same `move_ticket_before` / `move_ticket_by` helpers and produce a single `cx.notify()`.

## Events bubble up

- `DashboardEvent::OpenTicket(ticket_id)` routes to the overlay manager, which creates or reuses the flyover entity and calls `select_ticket` + `focus`.
- `DashboardEvent::StartNewSessionRequested` routes to the shell for real session creation.
- `DashboardEvent::OpenCommandPalette` routes to the shell, which toggles the existing shared command palette (no dashboard-local palette or new command identity).
- `NavigatorEvent::StartNewSessionRequested` propagates as the same `DashboardEvent` variant — a single shared event route.
- `TicketFlyoverEvent::DismissRequested` routes to the overlay manager for coordinated exit.

## Labels

- Dashboard and navigator labels come from `crate::application_ui::labels::dashboard`.
- Flyover labels come from `crate::application_ui::labels::flyover`.
- The dependency direction is feature → catalog, not the reverse: `labels/dashboard.rs` defines phase names, agent roles, and session-activity constants; `labels/flyover.rs` reuses three activity constants from its sibling via alias constants (e.g. `pub const WORKING: &str = dashboard::WORKING`). Neither label module imports from `dashboard_ui` — the feature (`fixtures.rs`, `dashboard.rs`, `flyover.rs`) consumes the catalog. Do not claim these are Rust `pub use` re-exports; they are plain `const` aliases pointing at the sibling's constants.

## Gotchas

- **No live data**: fixtures are code-defined; do not add provider integration, chat session association, or scheduling to `fixtures.rs` without explicit scope.
- **Selection is Rc<Cell<>>**: the navigator reads the dashboard's selection cell directly; do not introduce a second selection source or an Entity-based selection model.
- **Flyover is retained externally**: the overlay manager owns `Option<Entity<TicketFlyover>>`; the dashboard must not construct or dispose it.
- **Open Chat and Quick steer are disabled**: `chat_session_id` is always `None`; the flyover renders them as visibly unavailable with explicit labels. Do not fake navigation or message delivery.
- **Activity promotion**: `Ticket::displayed_activity()` calls `has_active_worker()`, which returns true when the supervisor is `Working` OR any subagent is `Working`. When either is true, `displayed_activity()` returns `SessionActivity::Working` regardless of what the recorded `self.activity` field says. Example: a supervisor marked `Idle` with a working subagent still displays as `Working` at the session level, and the dashboard row shows "Supervisor idle; subagent working" in this case.
- **Reorder is not persisted**: the in-memory order resets on each launch; do not add persistence without explicit scope.
- **Labels are split**: dashboard/navigator use `labels::dashboard`, flyover uses `labels::flyover`; do not mix them.
- **Grip click explicitly focuses**: the grip button's `on_click` calls `window.focus(focus, cx)` before any Up/Down keystroke can fire; `track_focus` alone is insufficient because the click target is the child button, not the focus handle. The test `clicking_grip_then_down_reorders_without_selecting_ticket` verifies this.
- **Rust 2024 empty `+ use<>` on opaque returns**: helpers like `ticket_reorder_controls`, `ticket_identity`, `status_column`, `phase_track`, `document_section`, `destination_row`, and `segmented_bar` return `impl IntoElement + use<>` — the empty capture list deliberately prevents the opaque return type from implicitly capturing any borrowed `Context` or input lifetimes. Each helper must own the values it returns. Do not add a universal `use<>` rule; legitimately-borrowed returns must declare appropriate captures in the list. Link to these helpers when explaining why a local gotcha exists.
- **Reader feedback and steer draft clear together on ticket change**: `TicketFlyover::select_ticket` resets `reader_unavailable = false` and clears the quick-steer input value when the ticket actually changes. A same-id call early-returns and preserves both the reader-unavailable flag and any steer draft.
- **Human-action buttons only open the flyover**: the phase-named human-action button on each dashboard row calls `select_ticket` — it does not send messages or navigate to a chat. Open Chat and Quick steer Send remain visibly disabled because `chat_session_id` is always `None`.

## Engineering context lookup

For cross-cutting repository knowledge, see `docs/engineering/`. This AGENTS.md file remains the authority for local rules in this scope; the engineering docs are supporting context and must not override it.
