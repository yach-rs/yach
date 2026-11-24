---
title: Native UI Lifecycle
description: How one Tokio backend runtime integrates with GPUI's main-thread lifecycle, config watches, the tray, and retained shell workspaces.
type: architecture
updated: 2026-11-19
references:
  - pkg/zeus/src/app.rs
  - pkg/poseidon/src/desktop/application.rs
  - pkg/zeus/src/settings.rs
  - pkg/poseidon/src/desktop/tray.rs
  - pkg/poseidon/src/desktop/mod.rs
  - pkg/zeus/src/application/shell/view.rs
  - pkg/zeus/src/application/shell/services.rs
  - pkg/zeus/src/application/shell/workspace.rs
  - pkg/zeus/src/application/shell/last_view.rs
  - pkg/zeus/src/application/shell/presentation.rs
  - pkg/zeus/src/application/overlays/coordinator.rs
---

One Tokio runtime owns backend work. GPUI owns the main thread. `frontend.rs::run_yach_window` runs the GPUI loop from a single `WindowRunOptions` bundle. There is no second runtime and no frontend RPC layer.

## Startup

`main.rs` calls `application.rs::run_yach`, which calls `run_application`. `run_application` performs:

1. Builds the Tokio runtime and `Shutdown`, installs tracing, and resolves the config directory.
2. Claims the instance (`YachInstance::claim`) and recovers pending adoption.
3. Calls `YachApplication::new`. That creates the `notifications` watch (default `true`) and the `peer_connectivity` watch (default `false`). `YachBackend::new` constructs the backend without starting it. Then one shutdown-aware block runs `register_config(&app, enabled, peer_connectivity)`, `app.start()`, credential supply, and `load_config`, which loads stored values into the watches.
4. Runs the operation through `with_shutdown`.

## Config watches

`ConfigWatches` (`zeus/src/settings.rs`) carries five receivers: `appearance`, `assistant_reading`, `peer_connectivity`, `_keybinding_overrides`, and `_shell_state`.

Notifications are not in `ConfigWatches`. `YachApplication` keeps the `notifications` receiver and passes it to `Bridges`, `UserInterfaceInputs`, and `WindowRunOptions`.

`register` registers these sections: `desktop`, `capabilities`, `continue_in`, `terminal`, `record_retention`, `chat_provider`, then `appearance`, `assistant_reading`, `keybinding_overrides`, and `shell_state`.

- The `desktop` section holds `notifications_enabled` and `peer_connectivity_enabled`. Its `before_write` sends a changed peer-connectivity value to the owner before the save completes. Its `on_change` updates both watches.
- `appearance`, `assistant_reading`, `keybinding_overrides`, and `shell_state` update their own watch in `on_change`. `terminal`, `continue_in`, `chat_provider`, `capabilities`, and `record_retention` have no watch and are read through Config on demand.

## UserInterfaceInputs

`UserInterfaceInputs::new` (`shell/services.rs`) takes the runtime handle, the notifications receiver, the `ConfigWatches`, the credential owner and supply, and the config directory. It creates one `UserInterfaceStateWriter` and builds `DomainServices` from the bus requests and sudo services. Each window receives a clone of these inputs from `YachApplication::ui_inputs`.

## Run loop

`run_yach_window` enters `gpui_platform::application().run`:

1. `Tray::new(actions, notifications, peer_connectivity)`. A failure stores the `YachError` and quits.
2. Unless `headless`, `show_window` activates the first window or opens an 800×600 window through `YachUserInterface::new`. Command registry validation runs on every construction. Theme and keyboard initialization run once per process.
3. `on_window_closed` quits when no windows remain. Closing a non-last window leaves the app running. There is no close-to-tray and no hidden window.
4. A `cx.spawn` loop uses `tokio::select!` with `biased`. It handles shutdown, notification and peer watch changes, the two preference saves, Agents Connections status and saves, and `DesktopAction` requests. On exit it aborts its tasks and calls `cx.quit()`.

## Tray

`poseidon/src/desktop/tray.rs` owns the icon and menu. The menu has these items in order: **Main Window**, a separator, **Agents Connections** (check, disabled until status is known), **Peer Connectivity** (check), **Desktop Alerts** (check, id `yach.notifications`), a separator, and **Quit**. A left click sends `Open`. Tray callbacks only queue `DesktopAction` values with `try_send`. The frontend applies the state changes.

## Preference and toggle behavior

- **Desktop alerts (notifications).** One save runs at a time. A toggle during a save is kept as a coalesced `queued` value. When the save finishes, the tray shows the persisted value. A queued value is saved only if it differs from the persisted one.
- **Peer connectivity.** Its item is disabled while a save runs. A toggle during a save resets the checkbox and is ignored. When the save finishes, the tray shows the persisted value and enables the item.
- **Agents Connections.** It is enabled only when status is known and no save is pending. Toggling starts or stops the Discuss server through its bus dispatch. `track_agent_server` observes Discuss start and stop broadcasts and resyncs after a lag.

## Shell composition

`Workspace` (`shell/workspace.rs`) has six cases: `Welcome`, `Dashboard`, `Chat`, `Project`, `Ticket`, and `Terminal`. Until first touch is finished, `select_workspace` refuses all but `Welcome`, and `open_overlay` refuses everything. While first touch is unfinished, the shell renders the launch splash or the current first-touch screen.

The shell retains its pages: the Dashboard always, Chat when provided, and Project, Ticket, and Terminal pages after first use. A Project page is reused for the same project. A Ticket page is created each time a ticket opens. The Terminal page is described in the [Terminal workspace architecture](terminal-workspace.md).

Saved views (`LastView`) restore at launch:

- Chat reopens its saved session.
- Project and Ticket open the Dashboard with `restore_view` pending. `restore_last_view` then opens the record. A missing record saves `Dashboard`. Another lookup failure keeps the saved view.
- Terminal opens the Terminal only if the shell is still on the Dashboard.

## Daemon mode

`LaunchKind::Daemon` sets `headless`. No window is opened. The tray and the action loop still run. `daemon --unlock` runs `unlock_daemon` before the loop.

## Shell-state writer

`UserInterfaceStateWriter::new` (`overlays/coordinator.rs`) starts one task on the Tokio runtime. It reads an unbounded channel of `ShellStateSettings`. `save` is fire-and-forget. `save_last_view` skips the write when the view is unchanged.

## Failure handling

| Failure | Effect |
|---|---|
| Tray creation | Error stored, `cx.quit()` |
| Window open | Error stored, loop breaks, quit |
| Notification or peer save | `tracing::error!`; tray shows the persisted value |
| Agents Connections request | `tracing::error!`; tray shows the last confirmed state |

## Related

- [Terminal workspace](terminal-workspace.md) and its [guide](../guides/terminal-workspace.md)
- [Overlay Lifecycle](overlay-lifecycle.md)
- [Delivery Dashboard](delivery-dashboard.md)
- [Chat Session Lifecycle](chat-session-lifecycle.md)
- [Appearance Runtime](appearance-runtime.md)
