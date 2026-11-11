---
title: Command Adapters
description: How the native command registry feeds effective keyboard bindings, menu entries, and retained command-palette results.
type: architecture
updated: 2026-10-31
references:
  - pkg/src/application_ui/adapters/keyboard.rs
  - pkg/src/application_ui/adapters/menu.rs
  - pkg/src/application_ui/adapters/command_palette.rs
  - pkg/src/application_ui/labels/menubar.rs
  - pkg/src/application_ui/commands/mod.rs
  - pkg/src/application_ui/shell/view.rs
  - pkg/src/application_runtime/config.rs
  - pkg/src/utils/host_os.rs
---

These are inherited desktop-command adapters, not Lexomis command injection.

Adapters project the compiled command registry into three runtime views. They are **not all pure**: the keyboard adapter mutates GPUI's keymap and global state and refreshes windows; the menu adapter is a pure projection over commands plus a caller-supplied shortcut resolver; the palette adapter retains a `PaletteModel` whose `query`, `results`, and `selected_index` are owned state, not a pass-through projection.

## Effective binding provider

`EffectiveBindingProvider` is a GPUI global rebuilt whenever `KeybindingOverridesSettings` changes. Construction iterates `commands::COMMANDS` and emits **one row per (command, workspace-in-scope)**:

- For `CommandScope::Global`: one row at `Workspace::Global`.
- For `CommandScope::Workspaces(&[...])`: one row per listed workspace.

Each row consults the override list **in reverse** so the last override for a `(command_id, workspace)` pair wins, and records `BindingSource::SavedOverride` or `BindingSource::Default` accordingly. A default shortcut that the user has explicitly cleared (`binding: None`) is kept as "no keystrokes" — the fallback is **not** reinstated.

## Resolution

`for_command(id, workspace)` returns the explicit workspace row first, falling back to `Workspace::Global`. It returns `None` when the command is not available in that scope at all.

## Overlap detection

`overlapping(id, workspace, keystrokes)` finds other commands whose keystroke **sequence** is a prefix of — or has as a prefix — the target sequence, **and** whose scope overlaps. `scopes_overlap` returns true if either side is `Global` or both are equal. Used by the Shortcuts editor to surface conflicts before save.

## Keyboard init — mutates global state

`init(cx, updates: watch::Receiver<KeybindingOverridesSettings>)`:

1. Builds the initial provider, calls `install_bindings`, then `cx.set_global(provider.clone())`.
2. Spawns an async watcher that, on each change, rebuilds the provider and, if it differs, calls `install_bindings`, **`cx.set_global(next)`**, and **`cx.refresh_windows()`**.

`install_bindings` is a full keymap rewrite:

- Snapshot the current keymap, keep every binding whose action is **not** a registered command action and **not** an `Unbind` of a registered command action.
- `cx.clear_key_bindings()` then re-bind the preserved set.
- Bind the freshly computed command set.

`is_command_binding` therefore strips both command-named bindings **and** command-named `Unbind` actions on every reinstall — the new binding set is rebuilt from scratch against the current overrides each time.

`runtime_bindings` emits, per command row: an `Unbind` of the **default** keystroke if the override changes it (so the old default stops firing), then the override keystroke itself if parseable. `valid_keystrokes` rejects any sequence whose `Keystroke::parse_with_os` fails; invalid overrides are silently skipped.

## `host_os` utility

`utils/host_os.rs` provides `host_os() -> OperatingSystem`, which returns the current platform's `gpui::OperatingSystem` value. This is used by `Keystroke::parse_with_os(stroke, host_os())` and `stroke.display(host_os())` throughout the keyboard and menu adapters. The utility is a thin wrapper over `gpui::platform::current_platform().os()` and exists to keep platform queries at one call site.

## `KeyBinding::load`

`adapters/keyboard.rs` uses `KeyBinding::load(sequence, command.action(), Some(context), false, None, cx)` to construct GPUI key bindings from validated keystroke sequences. The `load` method parses the sequence, validates it against the host OS, and returns `Result<KeyBinding, _>`; invalid sequences are silently skipped via `.ok()`. This is the single point where override sequences become live GPUI bindings.

## Workspace key contexts

`workspace_key_context` maps `Workspace::{Global, Delivery, Chat}` to GPUI context strings `YachWorkspace*`. The shell root div sets the Global context; the inner workspace div sets the per-workspace context. When an overlay is active, the inner context is switched to `Global` so overlay keystrokes do not trigger workspace-scoped commands.

## Recording intercept

`intercept_recording(cx, editor_window, record)` installs a global keystroke intercept that fires only when `window.window_handle() == editor_window`, calls `cx.stop_propagation()`, and forwards the keystroke to the `record` callback. This is how the Shortcuts editor captures bindings without letting them dismiss the page or trigger other commands.

## Menu adapter

`adapters/menu.rs` defines `Category { File, View, Tools }` and `Section { Preferences, Shortcuts, Commands }`. `available_categories(workspace)` keeps only categories that have at least one command available in the workspace. `category_commands` walks `ordered_menu_commands`, filters by scope, and calls a caller-supplied `shortcut_for_command` closure to obtain the formatted string.

The label formatting lives in `labels::menubar::format_keystrokes`: it splits the stored sequence on whitespace, parses each stroke via `Keystroke::parse_with_os(stroke, host_os())`, and joins `stroke.display(host_os()).to_string()` with spaces. It is **not** a glyph-conversion routine; it is whatever display string `Keystroke::display` formats for the host platform.

## Palette adapter

`PaletteModel` (adapters/command_palette.rs) is retained on the overlay. On construction and on every query/workspace change it calls `commands::available_in(workspace)` to get the catalog for the current scope, then runs `matching_commands_from`: trim + lowercase the query, keep commands whose label **contains** the query (case-insensitive). Results and `selected_index` are cached on the model; `move_selection` clamps to the current results length. The model does **not** consult `EffectiveBindingProvider` for its catalog; the palette calls `provider.for_command(id, workspace)` only to project the **shortcut string** next to each row.

## Failure handling

- Config watch closed: async task exits; keymap frozen at last value, global stale.
- Invalid keystroke sequence: binding skipped, no error surfaced.
- Overlap query with unparseable sequence: returns empty list.
- Menu row with no placement: filtered out by `filter_map`.
- `format_keystrokes` returns `None` on empty/invalid sequence: menu row rendered without shortcut label.

For the underlying trait, see [Command Registration](command-registration.md). For the overlays that host palette and menu, see [Overlay Lifecycle](overlay-lifecycle.md). For the Shortcuts editor that drives override writes, see [Configuration UI](configuration-ui.md).
