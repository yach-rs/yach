---
title: Overlay Lifecycle
description: Shared overlay coordination, retained surfaces, transition phases, generations, and focus return in the native shell.
type: architecture
updated: 2026-12-29
references:
  - pkg/zeus/src/application/overlays/coordinator.rs
  - pkg/zeus/src/application/overlays/manager.rs
  - pkg/zeus/src/application/overlays/application_settings.rs
  - pkg/zeus/src/application/overlays/keyboard_shortcuts.rs
  - pkg/zeus/src/application/overlays/topbar_menu.rs
  - pkg/zeus/src/application/overlays/command_palette.rs
  - pkg/zeus/src/ticket/flyover.rs
  - pkg/zeus/src/project/flyover.rs
  - pkg/zeus/src/ticket/task_flyover.rs
  - pkg/zeus/src/profile/sticky_notes.rs
  - pkg/zeus/src/profile/myself.rs
  - pkg/zeus/src/profile/celebration.rs
  - pkg/zeus/src/application/shell/view.rs
---

This is inherited shell behavior, not a Yach coding-workspace specification. The overlay variants have been extended with a new delivery-ticket surface.

Two layers: `OverlayCoordinator` is pure state (selection, phase, generation, focus-return); `OverlayManager` owns retained entities, subscriptions, event dispatch, and transition timers.

## Identities and phase

Ten `Overlay` variants: `ApplicationSettings`, `CommandPalette`, `KeyboardShortcuts`, `TopbarMenu`, `TicketFlyover`, `TaskFlyover`, `ProjectFlyover`, `StickyNotes`, `Myself`, `Celebration`. The phase is **`Some(Entering)`, `Some(Exiting)`, or `None`** (stable). `TopbarMenu` and `Celebration` do **not** animate — `animates_lifecycle` returns false for them. `TopbarMenu` is never returned from `active_surface`. The four undocked flyovers (`TicketFlyover`, `ProjectFlyover`, `TaskFlyover`, `StickyNotes`) share one right-sliding transition and the shared rail backdrop/anchor/panel components in `components/rail.rs`. `ApplicationSettings`, `KeyboardShortcuts`, and `Myself` slide from the top. `Celebration` has no transition.

## Coordinator state

`current: Option<Overlay>`, `pending: Option<Overlay>`, `phase`, `generation: u64`, `return_focus: Option<WeakFocusHandle>`, `focus_restore_pending`. `open_initial` (used only for the first-launch Settings open) captures `return_focus` from its `focused` argument on the same `return_focus.is_none()` guard as normal opens, then sets `current` and `phase` directly — it reuses the existing focus-return machinery rather than a second focus system. Normal `open_with_focus` captures focus only on the **first empty-coordinator open**; subsequent opens while an overlay is active leave `return_focus` alone so the original workspace focus is preserved.

## Dismiss semantics

`coordinator.dismiss()` always **clears `pending`**. So Escape during an exit transition discards any queued replacement rather than no-oping; the exit completes, `current` becomes `None`, and `focus_restore_pending` is set.

## Manager render

The manager's `render` creates the menu entity if absent (`get_or_insert_with`) and mounts it as a **permanent child** on every render via `configure_menu`; the entity itself is retained, not reconstructed. `ApplicationSettings`, `KeyboardShortcuts`, `CommandPalette`, `TicketFlyover`, `ProjectFlyover`, `TaskFlyover`, `StickyNotes`, `Myself`, and `Celebration` flow through `active_surface`.

## TicketFlyover, ProjectFlyover, TaskFlyover, StickyNotes — retained entities

Each of the four undocked flyovers is a retained entity (`Option<Entity<_>>`) with its own event subscription, managed alongside the palette and menu. The manager creates each lazily via `get_or_insert_with` and subscribes to its `DismissRequested` event.

`TicketFlyover::new` builds a `TicketPage` for the selected ticket id over the live domain services, bridge and reading settings. When the selected ticket changes, the manager drops the retained flyover and its subscription so the next open builds a page for the new ticket.

`ProjectFlyover::new` takes `data_dir: Option<PathBuf>`. The shell's manager passes `roots.data_dir()` from the `ProfileRoots` it receives through `set_ticket_roots` (`application/shell/view.rs`, `overlays/manager.rs`). The standalone chat page passes `None` (`chat/page.rs`), so `None` is valid and does not describe every caller. The page loads the ticket's real read model through `GetTicketDetail`.

`StickyNotesFlyover::new` takes `DomainServices`. It watches `UserUnit::StickyNotes` through the Hermes store and syncs on each store publication. `reopen` (called by the overlay manager when the flyover is shown again) re-syncs from the store.

## Retained wrappers

`ApplicationSettingsOverlay` and `KeyboardShortcutsOverlay` are `#[derive(Default)]` structs holding `Option<Entity<_>>`. `surface(|| factory.build(...))` materializes the real `config` view on first open and retains it thereafter. `CommandPalette`, `TicketFlyover`, `ProjectFlyover`, `TaskFlyover`, and `StickyNotes` entities are also created lazily via `get_or_insert_with`.

## Focus

- **Settings / Shortcuts / Palette / TicketFlyover / ProjectFlyover / TaskFlyover / StickyNotes**: `focus_current` dispatches to their surface.
- **TopbarMenu**: focused when it becomes the current overlay.
- **Myself**: the Myself page owns its own focus handle.

`schedule_focus` gates on `(overlay, generation)` via `cx.on_next_frame` so a stale schedule from an earlier open is skipped when a newer transition is underway.

## TopbarMenu

`MenuEvent::OpenRequested` (menubar click) calls `host.open_unfocused(Overlay::TopbarMenu)`. `MenuEvent::DismissRequested` clears the menu. `on_hover` sets `active_category` on the menubar entity for submenu switching within the open menu.

## Escape handling

The shell root div installs an `on_key_down` that forwards to `manager.handle_key_down`. When `has_overlay()` and the keystroke is `escape`, the manager calls `request_dismiss` and **stops propagation** so the workspace never sees it. The manager's own `render` also attaches `on_key_down(Self::handle_key_down)` on its absolute layer. The Shortcuts editor's keystroke **recording** intercept is **window-specific** and `stop_propagation`s only on the editor window, so its Escape cancels the recording rather than dismissing the page — the surrounding manager Escape still dismisses the page when recording is not active.

## Transition timer

When a transition starts, the manager spawns a timer task keyed on the current `generation`. On fire, if `host.coordinator.generation() == generation`, it calls `complete_transition`. On each render, if the coordinator's generation no longer matches `transition_generation`, the manager drops the old task (cancelling it) and spawns a fresh one — so an Escape during Entering cancels the entry timer and starts an exit timer. `cx.reduce_motion()` short-circuits to an immediate `complete_transition`.

## Failure modes

- Stale timer: generation mismatch, no state change.
- Disposed focus handle: `WeakFocusHandle::upgrade` returns `None`; focus stays wherever it is.
- Escape during exit: clears `pending`, does not double-dismiss.
- Surface factory panic: propagates out of `cx.new`; overlay not shown.

## Testing note

Tests that verify focus callbacks scheduled via `cx.on_next_frame` must use `simulate_next_frame` to deliver the callback — `run_until_parked` alone does not tick the frame. For overlay lifecycle testing patterns and API testing conventions, see [Tests](../standards/tests.md).

For the window that owns the manager, see [Native UI Lifecycle](native-ui-lifecycle.md). For the commands that toggle overlays, see [Command Registration](command-registration.md). For the Settings/Shortcuts surfaces the manager retains, see [Configuration UI](configuration-ui.md). For the delivery dashboard and its data provenance, see [Delivery Dashboard](delivery-dashboard.md) and [Dashboard data provenance](../concepts/fixed-delivery-fixtures.md).
