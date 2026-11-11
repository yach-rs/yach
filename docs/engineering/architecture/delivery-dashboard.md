---
title: Delivery Dashboard Architecture
description: Retained dashboard, project navigator, and ticket flyover over shared fixed fixtures, with selection, reorder, and shell event routing.
type: architecture
updated: 2026-11-03
references:
  - pkg/src/delivery_ui/mod.rs
  - pkg/src/delivery_ui/dashboard.rs
  - pkg/src/delivery_ui/navigator.rs
  - pkg/src/delivery_ui/flyover.rs
  - pkg/src/delivery_ui/fixtures.rs
  - pkg/src/application_ui/overlays/manager.rs
  - pkg/src/application_ui/overlays/coordinator.rs
  - pkg/src/application_ui/shell/view.rs
---

Owns the retained multi-project delivery overview, its on-demand project navigator, and the per-ticket summary flyover. All data is code-defined fixture; no live provider, scheduling, or gate automation backs this surface.

## Ownership and boundaries

- `delivery_ui/dashboard.rs` owns the retained `DeliveryDashboard` entity: in-memory reorder, selection, header with progress orbit and stage legend, and per-ticket rows. It emits `DashboardEvent::{OpenTicket(TicketId), StartNewSessionRequested, OpenCommandPalette}` and handles none of these actions itself.
- `delivery_ui/navigator.rs` owns the on-demand `ProjectNavigator`, a separate entity that reads the shared selection cell and emits `NavigatorEvent::{TicketSelected(TicketId), StartNewSessionRequested}`. It groups the shared fixture inventory into three projects without duplicating it.
- `delivery_ui/flyover.rs` owns `TicketFlyover`, retained by the overlay manager, not by the dashboard. It renders the full-height (viewport-flush) three-section panel — documents, summary with activity and phase middle, and Quick steer anchored at the bottom — and emits `TicketFlyoverEvent::DismissRequested`.
- `application_ui/overlays/manager.rs` holds `Option<Entity<TicketFlyover>>` with its own subscription. The dashboard never constructs or disposes the flyover; the shell bridges `DashboardEvent::OpenTicket` to the overlay manager.
- `application_ui/shell/view.rs` retains `Entity<DeliveryDashboard>` on the workspace view. The dashboard is a permanent child, not a transient overlay.

## Data flow

1. `YachUserInterface::new` creates `DeliveryDashboard` and holds it on the retained workspace.
2. The dashboard and its navigator share `Rc<Cell<Option<TicketId>>>`. Either side can set the selection; the other reflects it on the next render.
3. Selection emits `DashboardEvent::OpenTicket(ticket_id)`; the shell routes this to the overlay manager, which creates or reuses the flyover entity and calls `select_ticket` + `focus`.
4. The navigator's `StartNewSessionRequested` and the dashboard's own `StartNewSessionRequested` both propagate as the same `DashboardEvent` variant — a single shared event route to the shell.
5. The flyover's dismiss request bubbles through `TicketFlyoverEvent::DismissRequested` to the overlay manager, which runs the coordinated exit transition.

## Reorder and selection

- Order is an in-memory `Vec<TicketId>`; it is not persisted across launches.
- Drag-and-drop uses `TicketDrag` with `on_drop` calling `move_ticket_before`. Keyboard reorder binds `up`/`down` on the focused grip button only; there are no separate up/down buttons. Both drag and grip-keyboard paths share the same `order` mutation and produce a single `cx.notify()`.
- Selected ticket identity is resolved from the shared fixture inventory by `TicketId`. Static ticket data (title, phase, activity, destinations, summary) resolves from `fixtures.rs`; runtime state such as the dashboard `order`, the shared `selected_ticket` cell, the per-ticket reorder focus handles, the flyover's `ticket_id`, `reader_unavailable` flag, and the quick-steer draft live outside the fixtures.

## Header and progress

- The header holds the page title (`page_heading`, 26px Lora), subtitle, fixed-data note, the weighted-work orbit (a fixed `58%` value and a `ProgressCircle`), the stage legend, and the Commands button.
- The page title and each ticket's title use shared helpers from `application_ui/theme/fonts.rs`: `page_heading` at 26px and `ticket_heading` at 16px, both rendered in the active pairing's heading family.
- The stage legend uses four entries: completed stage, current stage (a 12px outer circle with a 4px inner dot), upcoming stage, and human decision. Each row's phase track derives positions from the ticket's phase index against the fixed `PHASES` array — there is no runtime weight algorithm.
- The Commands button emits `DashboardEvent::OpenCommandPalette`, routed by the shell to the shared command palette. Its shortcut label is read from the `EffectiveBindingProvider` via `cx.try_global::<EffectiveBindingProvider>()` against the `OPEN_COMMAND_PALETTE_ID` and the `Delivery` workspace scope; when no binding is registered, the button renders without a shortcut suffix.

## Flyover composition

- Panel width is responsive: `min(clamp(0.4 * window_width, 540, 800), 0.92 * window_width)`, implemented in `flyover_panel_width`. At 1920px this yields 768px, at 3000px it caps at 800px, and at 500px it falls to 460px. The panel is flush to the top, right, and bottom of the viewport.
- Three sections, top to bottom: `document_section` (requirements/plan/context buttons with typed `DocumentState::Draft | Approved | NotCreated`; Draft and Approved activate a reader-unavailable notice on click, NotCreated is disabled and does not), `summary_section` (title, Open Chat button disabled when no session is associated, activity block, phase middle with destinations), and `quick_steer_section` (input plus a disabled Send button; draft stays local).
- The middle `summary_section` is an independent scroll container: `flex_1`, `min_h_0`, `overflow_y_scroll`. The document section and Quick steer are `flex_shrink_0` and pinned. The `ScrollEvent` test verifies that content actually moves inside the pinned bounds, not just that the container has scroll overflow.
- Progress composition is phase-specific and chosen by `bar_placement`: smooth 4px summary bar in Explore (60% primary fill over a border track), no bar in Plan/Document, destination-row bar in Architect, engineer task segments in Engineer, effective review bar in Verify.
- Open Chat and Quick steer Send are visibly disabled with explicit "unavailable" labels. They do not fake navigation or message delivery.

## Navigator composition

- `ProjectNavigator` is a separate entity from the dashboard, mounted as a child of the dashboard's root div. Its panel width is `280px`, capped at `92%` of the viewport width, and its height spans the full viewport. The panel uses `window.bounds().size` directly; it does not measure an unsized parent.
- Selection is shared through one `Rc<Cell<Option<TicketId>>>` owned by the dashboard and passed into the navigator at construction. Either side can write; the other reflects on the next render. Do not introduce a second selection source.

## Usage

- **Open Commands**: the Commands button in the dashboard header (or its keyboard shortcut from the `EffectiveBindingProvider`) emits `DashboardEvent::OpenCommandPalette`; the shell routes it to the shared command palette. The button label is the `COMMANDS` dashboard label and the shortcut suffix is derived from the binding, or omitted when no binding exists.
- **Reorder via keyboard**: click the grip on any row to focus it, then press Up/Down to swap with the adjacent ticket. The focused grip keeps focus across moves; focus does not land on the row or trigger ticket selection.

## Related

- [Overlay lifecycle](overlay-lifecycle.md) — transition timing, focus return, and the coordinator that the flyover flows through.
- [Configuration UI](configuration-ui.md) — the other overlay surface retained by the same manager.
- [Bridge rules](../../../pkg/src/bridges/AGENTS.md) — typed delivery from backend to UI; the dashboard does not consume bridges directly.
- [Delivery UI local rules](../../../pkg/src/delivery_ui/AGENTS.md) — module-level ownership and gotchas.
- [Fixed delivery fixtures](../concepts/fixed-delivery-fixtures.md) — the shared inventory this dashboard presents.
