---
title: Native UI Lifecycle
description: How one Tokio backend runtime integrates with GPUI's main-thread window lifecycle, shared configuration watches, and retained workspaces.
type: architecture
updated: 2026-10-31
references:
  - pkg/src/frontend.rs
  - pkg/src/application.rs
  - pkg/src/application_runtime/config.rs
  - pkg/src/application_ui/shell/view.rs
  - pkg/src/application_ui/shell/services.rs
  - pkg/src/application_ui/shell/presentation.rs
  - pkg/src/application_ui/overlays/coordinator.rs
---

One Tokio runtime owns backend work. GPUI owns the main thread. `frontend.rs::run_yach_window` bridges them through a single `WindowRunOptions` bundle; no second runtime or frontend RPC layer exists. The shell hosts exactly **two workspaces**: `Delivery` and `Chat`.

## ConfigWatches — four receivers

`YachApplication::new` (application.rs) constructs the desktop notification watch **separately** from `ConfigWatches`:

```rust
let (enabled, notifications) = watch::channel(true);
```

`register_config(&app, enabled.clone())` wires the desktop section's `on_change` to push `notifications_enabled` into that sender. `ConfigWatches` carries **four** receivers:

- `appearance: watch::Receiver<AppearanceSettings>`
- `assistant_reading: watch::Receiver<AssistantReadingSettings>`
- `_keybinding_overrides: watch::Receiver<KeybindingOverridesSettings>`
- `_shell_state: watch::Receiver<ShellStateSettings>`

Notifications never flow through `ConfigWatches`. The `notifications: watch::Receiver<bool>` is threaded through `WindowRunOptions` into `UserInterfaceInputs`.

## UserInterfaceInputs

`UserInterfaceInputs::new` (shell/services.rs) destructures `ConfigWatches` and adds the `notifications` receiver, `shell_state_writer`, backend, discuss bridge, credentials, and config directory. The `assistant_reading` receiver feeds the chat page's reading-preferences watch. Each window gets a clone holding fresh `watch::Receiver`s over the same underlying senders.

## Startup inputs

`register_config` registers four config sections: `appearance`, `assistant_reading`, `keybinding_overrides`, `shell_state`. Each section's `on_change` callback updates its watch sender. The desktop section's callback updates the **separate** `notifications` sender, not a `ConfigWatches` field.

## Run loop

`run_yach_window` builds `UserInterfaceInputs` once then enters `gpui_platform::application().run`:

1. `Tray::new(actions, *enabled.borrow())` — failure quits with a stored `YachError`.
2. If `!headless`, `show_window` activates an existing window or constructs `YachUserInterface::new(inputs, cx)` and opens one 800×600 window.
3. `cx.on_window_closed` quits when the last window closes.
4. A `cx.spawn` async loop dispatches `DesktopAction::{Open, ToggleNotifications, Quit}` and shutdown.

`YachUserInterface::new` validates the command registry, then uses `EffectiveBindingProvider` as a process-level global guard: only the first call runs `theme_init` and `keyboard_init`. Subsequent windows reuse the globals.

## Shell composition

The shell hosts two workspaces: `Delivery` (dashboard with project navigator and ticket flyovers) and `Chat` (phase-independent chat session). `ShellState` tracks `last_workspace: Workspace` for session restoration. The `Delivery` workspace is the default; the `Chat` workspace is entered via `StartNewSession` command or delivery action.

## Daemon mode

`headless: true` skips `show_window` entirely — no window, no onboarding. The tray and the action loop still run, so the process stays alive as a tray-only daemon.

## Notification persistence

The action loop keeps **one save in flight** plus a **coalesced `Option<desired>`**, not a FIFO queue:

```rust
Some(DesktopAction::ToggleNotifications) => {
    desired = !desired;
    if saves.is_empty() { save_notifications(&app, desired, &mut saves); }
    else { queued = Some(desired); }
    tray.set_notifications(*enabled.borrow());
}
```

After a save resolves, the tray is reset to the **persisted** value. The queued desire is flushed only if it differs from that persisted value; otherwise it is discarded.

## Shell-state writer

`UserInterfaceStateWriter::new` (coordinator.rs) spawns **one** worker on the existing Tokio runtime over an `mpsc::unbounded_channel`. `save` is fire-and-forget (sender is cloned, no new worker). `save_onboarding` attaches a oneshot to await persistence. The writer persists `ShellStateSettings { first_launch_complete, last_workspace }`.

## Onboarding

`complete_onboarding_after_presentation` guards with both `shell_state.first_launch_complete` and `onboarding_commit_attempted`. It spawns one async save; if the save returns `false`, the in-memory flag is left unchanged. `onboarding_commit_attempted` persists for the lifetime of this `YachUserInterface`, so Settings re-presented on the same view will not re-attempt.

## Failure handling

| Failure | Effect |
|---|---|
| Tray creation | stored in `Rc<RefCell<Option<YachError>>>`, `cx.quit()` |
| `show_window` | same path, quit with error |
| Notification save | `tracing::error!`; tray reflects persisted value; queued desire flushed if different |
| Shell-state save | `tracing::error!`; onboarding flag unchanged |

For the surfaces the window hosts, see [Overlay Lifecycle](overlay-lifecycle.md) and [Delivery Dashboard](delivery-dashboard.md). For chat session startup, see [Chat Session Lifecycle](chat-session-lifecycle.md). For appearance initialization, see [Appearance Runtime](appearance-runtime.md).
