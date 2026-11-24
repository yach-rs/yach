---
title: Delivery Dashboard Architecture
description: The delivery dashboard and on-demand project navigator over real Ticket read views and Project records, with in-memory reorder and shell event routing.
type: architecture
updated: 2026-11-17
references:
  - pkg/zeus/src/dashboard/mod.rs
  - pkg/zeus/src/dashboard/dashboard.rs
  - pkg/zeus/src/dashboard/navigator.rs
  - pkg/zeus/src/application/overlays/manager.rs
  - pkg/zeus/src/application/overlays/coordinator.rs
  - pkg/zeus/src/application/shell/view.rs
  - pkg/zeus/src/ticket/flyover.rs
  - pkg/zeus/src/ticket/continue_in.rs
  - pkg/zeus/src/ticket/strip.rs
---

Owns the multi-project delivery overview and its on-demand project navigator. The dashboard reads the **real** Ticket and Project read models; there is no code-defined ticket inventory behind it.

## Ownership and boundaries

- `dashboard/dashboard.rs` owns the retained `DeliveryDashboard` entity: in-memory reorder, selection, header with progress orbit and stage legend, and per-ticket rows. It emits `DashboardEvent::{OpenTicket, OpenProject, MoveHere, StartNewSessionRequested, OpenCommandPalette}` and handles none of these actions itself.
- `dashboard/navigator.rs` owns the on-demand `ProjectNavigator`, a separate entity that reads the shared selection cell and emits `NavigatorEvent::{OpenTicket, OpenProject, MoveHere, Start}`. It groups real projects and their tickets and tasks.
- `ticket/flyover.rs` owns `TicketFlyover`, retained by the overlay manager, not by the dashboard. It renders the ticket page in a viewport-flush panel and emits `TicketFlyoverEvent::{DismissRequested, OpenTicket, Page}`.
- `application/overlays/manager.rs` holds the flyover entity with its own subscription. The dashboard never constructs or disposes the flyover; the shell bridges `DashboardEvent::OpenTicket` to the overlay manager.
- `application/shell/view.rs` retains the dashboard entity on the workspace view. The dashboard is a permanent child, not a transient overlay.

## Data flow

1. The shell creates `DeliveryDashboard::with_domains` and holds it on the retained workspace.
2. `refresh` loads two independent sets and keeps them apart:
   - **Projects and tasks** — `ListProjects`, then `ListProjectTasks` per project. A project list that fails is an error state, not an empty list.
   - **Tickets** — `ListTicketViews` for every ticket, then `GetTicketDetail` per ticket to resolve the stage's work location.
3. The two sets are reconciled by project: a ticket is shown only when its project is in the loaded set and matches the current machine kind.
4. The dashboard and its navigator share one selection cell. Either side can set the selection; the other reflects it on the next render.
5. Selection emits `DashboardEvent::OpenTicket(ticket_id)`; the shell routes this to the overlay manager, which creates or reuses the flyover entity and focuses it.
6. The navigator's `Start` and the dashboard's own `StartNewSessionRequested` propagate as the same `DashboardEvent` variant — a single shared event route to the shell.
7. The flyover's dismiss request bubbles through `TicketFlyoverEvent::DismissRequested` to the overlay manager, which runs the coordinated exit transition.

## Reorder and selection

- Order is an in-memory `Vec<TicketId>`; it is not persisted across launches. A reload keeps the order of tickets that still exist and appends new ones.
- Drag-and-drop uses `TicketDrag` with `on_drop` calling `move_ticket_before`. Keyboard reorder binds `up`/`down` on the focused grip button only; there are no separate up/down buttons. Both drag and grip-keyboard paths share the same `order` mutation and produce a single `cx.notify()`.
- Static ticket data (title, project name, stage strip, current fact) comes from the Ticket read view; the dashboard's `order`, the shared `selected_ticket` cell, the per-ticket reorder focus handles, and the per-ticket Continue-in control live outside it.

## Header and progress

- The header holds the page title (`page_heading`, 26px Lora), the weighted-work orbit, the stage legend, the Just do it action, and the Commands button.
- The orbit is computed from the tickets in flight: completed stages against total stages across the tickets of the shown projects, counting only stages whose outcome is `Completed` or `OverrideSettled`. It is not a fixed value.
- The stage legend names four states: completed stage, current stage, upcoming stage, and human decision.
- The page title and each ticket's title use shared helpers from `application/theme/fonts.rs`: `page_heading` at 26px and `ticket_heading` at 16px, both rendered in the active pairing's heading family.
- The Commands button emits `DashboardEvent::OpenCommandPalette`, routed by the shell to the shared command palette. Its shortcut label is read from the `EffectiveBindingProvider` via `cx.try_global::<EffectiveBindingProvider>()`; when no binding is registered, the button renders without a shortcut suffix.

## Row content

Each row shows the project's name, the ticket title, the stage strip, and the ticket's current fact. A ticket whose current fact is a decision due gets an explicit inspect action. When a ticket's detail cannot be resolved but its stage claims a session, the row states that the location is unavailable rather than showing a wrong one. When the stage's work location is known, the row carries the shared Continue-in control.

## Navigator composition

- `ProjectNavigator` is a separate entity from the dashboard, mounted as a child of the dashboard's root div. Its panel width is `280px`, capped at `92%` of the viewport width, and its height spans the full viewport. The panel uses `window.bounds().size` directly; it does not measure an unsized parent.
- Selection is shared through one selection cell owned by the dashboard and passed into the navigator at construction. Either side can write; the other reflects on the next render. Do not introduce a second selection source.
- Each project lists its tickets and its tasks, with a task's schedule, last result, and next run time. A project without a local root offers **Move here** instead.

## Usage

- **Open Commands**: the Commands button in the dashboard header (or its keyboard shortcut from the `EffectiveBindingProvider`) emits `DashboardEvent::OpenCommandPalette`; the shell routes it to the shared command palette.
- **Reorder via keyboard**: click the grip on any row to focus it, then press Up/Down to swap with the adjacent ticket. The focused grip keeps focus across moves; focus does not land on the row or trigger ticket selection.

## Related

- [Overlay lifecycle](overlay-lifecycle.md) — transition timing, focus return, and the coordinator that the flyover flows through.
- [Configuration UI](configuration-ui.md) — the other overlay surface retained by the same manager.
- [Ticket domain](ticket-domain.md) — the read views this dashboard presents.
- [Bridge rules](../../../pkg/poseidon/src/desktop/bridges/AGENTS.md) — typed delivery from backend to UI; the dashboard does not consume bridges directly.
- [Dashboard UI local rules](../../../pkg/zeus/src/dashboard/AGENTS.md) — module-level ownership and gotchas.
