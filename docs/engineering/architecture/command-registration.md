---
title: Command Registration
description: Decentralized compile-time registration of native desktop commands, their stable identities, scopes, shortcuts, and execution entry points.
type: architecture
updated: 2026-10-31
references:
  - pkg/zeus/src/application/commands/mod.rs
  - pkg/zeus/src/application/shell/interaction.rs
  - pkg/zeus/src/application/overlays/application_settings.rs
  - pkg/zeus/src/application/overlays/keyboard_shortcuts.rs
  - pkg/zeus/src/application/overlays/topbar_menu.rs
  - pkg/zeus/src/application/overlays/command_palette.rs
  - pkg/zeus/src/application/shell/view.rs
---

The inherited native shell uses `linkme::distributed_slice` for decentralized, compile-time command registration. Each command is a static `&'static dyn Command` placed into the `COMMANDS` slice from the file that owns it; no runtime registration call exists. These desktop commands are not the Lexomis harness commands described in [Product](../../../PRODUCT.md).

## Compiled catalog — six commands

The current compiled catalog contains exactly **six unique stable IDs**, verified by `validate_registry()` test:

| Command | File | Purpose |
|---|---|---|
| `yach.start-new-session` | `shell/interaction.rs` | Start a new Lexomis session (shared across menu, palette, delivery) |
| `yach.open-settings` | `overlays/application_settings.rs` | Toggle Settings overlay |
| `yach.open-keyboard-shortcuts` | `overlays/keyboard_shortcuts.rs` | Toggle Keyboard Shortcuts overlay |
| `yach.open-command-palette` | `overlays/command_palette.rs` | Toggle Command Palette overlay |
| `yach.toggle-bird-menu` | `overlays/topbar_menu.rs` | Toggle Topbar Menu (bird click) |
| `yach.quit` | `shell/interaction.rs` | Quit application |

Each file that owns an overlay contributes its own `#[distributed_slice]` static. The `StartNewSession` command is defined in `shell/interaction.rs` alongside `QuitApplication`; it is the only command that bridges the delivery workspace's session-start flow with the shared command registry.

## Command trait

```rust
pub(crate) trait Command: Action + Sync {
    fn id(&self) -> &'static str;                       // stable machine identity
    fn label(&self) -> &'static str;                    // localized display text
    fn scope(&self) -> CommandScope;                    // Global | Workspaces(&[..])
    fn default_shortcut(&self) -> Option<&'static str>;
    fn menu(&self) -> Option<MenuPlacement>;
    fn execute(&self, shell: &mut YachUserInterface, window: &mut Window, cx: &mut Context<YachUserInterface>);
    fn install_handler(&'static self, root: Div, cx: &mut Context<YachUserInterface>) -> Div;
}
```

Commands extend GPUI `Action`, so `dispatch_action` routes through the normal action system. They take no return value; side effects happen inside `execute`.

## Registration site

```rust
#[distributed_slice(COMMANDS)]
static OPEN_SETTINGS: &dyn Command = &OpenSettings;
```

The attribute places the static reference into the compiled slice.

## Validation

`validate_registry()` runs inside `YachUserInterface::new`, **before** any window is shown. It rejects duplicate IDs with `YachError::DuplicateCommandId`, aborting startup. The guarantee is "every compiled command has a unique stable ID at the moment the first window opens" — not a runtime-invariant across dynamic loads, because no dynamic loads exist.

## Scope and availability

`CommandScope::Global` commands appear in every workspace. `CommandScope::Workspaces(&[...])` restricts to the listed workspaces. `available_in(workspace)` returns the filtered view used by the palette and menu adapters. All six current commands are `CommandScope::Global`.

## Menu placement and ordering

`MenuPlacement { section, subsection, order }` places a command in the application menu. `ordered_menu_commands` sorts placed commands by the tuple `(section, subsection, order, label, id)`. The sort is deterministic; there is **no slice-order tie guarantee** — commands with equal `(section, subsection, order, label)` are ordered by stable `id`, not by registration order.

## Handler installation — mandatory wiring

`YachUserInterface::render` finishes by folding every command's `install_handler` onto the root div:

```rust
COMMANDS.iter().fold(root, |root, command| command.install_handler(root, cx))
```

This is the contract that makes handler wiring mandatory: the `Command` trait provides no default implementation of `install_handler`, so each command must supply one, and `YachUserInterface::render` invokes every registered command's installer via the root fold. There is no central handler catalog that runs commands automatically — if a command's `install_handler` were mis-implemented, dispatch from the root would not reach it.

## `no_json` semantics

All command actions are declared `#[action(namespace = yach, no_json)]`. This is a GPUI marker meaning the action is not JSON-serializable for IPC; it does **not** imply any runtime serialization, remote dispatch, or network capability exists. The inherited application has no frontend RPC layer.

## Execution flow

When a user triggers a command (keystroke, menu click, palette enter), GPUI dispatches the action; the root listener calls `execute` with the shell entity. The command typically calls `shell.toggle_overlay(...)`, `shell.start_new_session(...)`, or `shell.dismiss_overlay(...)`. The shell then drives `OverlayManager` or workspace selection.

For how bindings and menu/palette projections are derived, see [Command Adapters](command-adapters.md). For what `execute` typically invokes, see [Overlay Lifecycle](overlay-lifecycle.md).
