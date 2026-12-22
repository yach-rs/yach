---
title: Terminal Workspace
type: architecture
updated: 2026-12-22
references:
  - pkg/zeus/src/terminal/mod.rs
  - pkg/zeus/src/terminal/mechanism.rs
  - pkg/zeus/src/terminal/headless.rs
  - pkg/zeus/src/terminal/page.rs
  - pkg/zeus/src/terminal/session.rs
  - pkg/zeus/src/terminal/view.rs
  - pkg/zeus/src/terminal/paint.rs
  - pkg/zeus/src/terminal/keys.rs
  - pkg/zeus/src/terminal/launch.rs
  - pkg/zeus/src/application/theme/terminal.rs
  - pkg/zeus/src/application/labels/terminal.rs
  - pkg/zeus/src/settings.rs
  - pkg/zeus/src/config/settings/terminal.rs
  - pkg/zeus/src/application/shell/view.rs
  - pkg/zeus/src/application/shell/workspace.rs
  - pkg/zeus/src/application/shell/last_view.rs
  - pkg/zeus/src/application/shell/presentation.rs
  - pkg/zeus/src/application/shell/interaction.rs
  - pkg/zeus/src/application/shell/services.rs
  - Cargo.toml
  - rust-toolchain.toml
  - AGENTS.md
---

# Terminal Workspace

The Terminal is one application-wide native workspace. It runs one shell as a PTY child, feeds its output into a Rio terminal grid, and paints that grid with GPUI. It is a regular shell workspace: it has no backend domain, no MCP surface, and no project-scoped working directory. The desktop shell's working directory is resolved by `resolve_launch` from settings and `SHELL`; the headless adapter receives the caller's working directory from the pipe host. A failed start or child exit has no implicit recovery — a new shell starts only when the user explicitly selects Terminal again or opens a new project terminal.

Usage and operator steps: [Terminal workspace guide](../guides/terminal-workspace.md).

## Ownership

| Module | Owns |
|---|---|
| `terminal/mechanism.rs` | Shared PTY and grid ownership: `TerminalMechanism` (PTY child + Rio machine), `SessionEvent`/`SessionReply`, and `ScreenSnapshot` conversion used by both desktop and headless |
| `terminal/session.rs` | Desktop wrapper around `TerminalMechanism`: `TerminalSession::spawn`, `SessionEvent` listener, and the `TerminalView` GPUI entity wiring |
| `terminal/page.rs` | Retained page: settings load, session start, Starting/Running/Ended/Failed |
| `terminal/view.rs` | GPUI entity: event loop, keys, mouse, selection, scroll, IME |
| `terminal/paint.rs` | Cell metrics, grid resize from bounds, cell painting, OSC-aware colors |
| `terminal/keys.rs` | Keystroke to PTY bytes |
| `terminal/launch.rs` | Shell and initial-command resolution (pure functions) |
| `terminal/headless.rs` | Headless adapter around `TerminalMechanism`: `headless_terminal_factory`, dedicated event thread, and screen snapshot conversion for pipe-bound terminals |
| `application/theme/terminal.rs` | Kit theme colors and mono font to terminal RGB |
| `zeus/src/settings.rs` | `TerminalSettings` and registration of the `terminal` section |
| `config/settings/terminal.rs` | Settings area that edits the `terminal` section |

The terminal stack is Yach-owned code. It depends on `rio-vt` `=0.5.32` from crates.io (pinned in the root `Cargo.toml`). Parts of `terminal/` are adapted from gpui-rio 0.1.0, Apache-2.0, with attribution headers in `session.rs`, `view.rs`, `paint.rs`, and `keys.rs`. gpui-rio is a reference only: there is no vendored copy and no dependency on it.

Both the desktop wrapper (`session.rs`) and the headless adapter (`headless.rs`) share `TerminalMechanism` from `mechanism.rs` for PTY and grid ownership. The desktop wrapper adds the GPUI view event loop and shell integration; the headless adapter adds a dedicated event thread and pipe-bound snapshot conversion.

## Page lifecycle

1. The user selects Terminal: `ShowTerminal` (Ctrl-3), the workspace switcher, or restore at launch.
2. `YachUserInterface::select_terminal` (`shell/view.rs`) refuses until first touch is finished. It creates the `TerminalPage` once and keeps it in `terminal`. It then calls `show()` and selects the Terminal workspace.
3. `TerminalPage::new` sets `Starting`. It loads the `terminal` section on the Tokio runtime and awaits the result on the GPUI foreground. The page renders a blank surface while it waits. It has no gutter of its own. It has no toolbar, tabs, title, or status line of its own.
4. `start_session` calls `resolve_launch` with `HostOs::current()` and the `SHELL` variable, then the home directory. A missing home directory becomes `HomeUnavailable`.
5. `TerminalSession::spawn` creates the PTY and the Rio machine with an 80×24 grid and 10,000 lines of scrollback. The child gets `TERM=xterm-256color` and `COLORTERM=truecolor`.
6. Success creates a `TerminalView`, subscribes to its `Exited` event, and sets `Running`. Failure sets `Failed(TerminalError)`.
7. `show()` starts a new session only from `Ended` or `Failed`. A running shell is never replaced.

When the child exits, `SessionEvent::Exited` makes the view emit `Exited`, and the page moves to `Ended` and drops its subscription. The page then shows the ENDED label. Selecting Terminal again starts a new shell with a new grid. Screen contents and scrollback are not persisted. Dropping a `TerminalSession` sends `Msg::Shutdown` to the machine.

## Event flow

No polling. Events are pushed from Rio and the PTY child to the view.

- `Listener` (session.rs) receives every Rio event. `notify_dirty` swaps an `AtomicBool` and sends `Wake` only on the false-to-true transition, so repeated redraws coalesce until the view clears the flag.
- Replies are forwarded as `SessionEvent::Reply`: `PtyWrite` as text, `ColorRequest` as a color query, `TextAreaSizeRequest` as a size query. `ChildExited` becomes `Exited`. Every event also marks the grid dirty.
- The view loop (`TerminalView::new`) handles `Wake` by clearing the flag and calling `cx.notify()`. It answers `Reply` by writing to the PTY, and it stops on `Exited`. The loop also stops when the entity is gone.
- Replies are answered from the current theme and palette. A text-area-size reply uses the last painted bounds.
- While another workspace is shown, the page stays retained. The session keeps consuming PTY events and the listener keeps running. Nothing is painted until the Terminal workspace renders again. This is not zero cost: the shell still runs and its output is still processed.

## Paint and resize

`paint` runs on each frame of the Terminal canvas:

- It reads the style and measures `M` for the cell width. The cell height is the font size × 1.35, rounded up. The font size is clamped to 1–256, with 13 used for non-finite values.
- Columns and rows come from the bounds divided by the cell size. The grid is resized only when those counts change, through `session.resize`.
- It paints the background, then every visible cell. Each cell paints a background only if it differs from the default. Text is shaped per cell with no run merging. Bold, italic, underline, strikeout, inverse, and dim (× 0.66) are applied. Selection and the block cursor invert colors. Beam and underline cursors are drawn as bars. The cursor appears only when focused and not scrolled into history.
- Marked (IME) text is drawn at the cursor while focused.
- `reset_damage` is called after painting, but painting does not skip undamaged cells. Every visible cell is painted on each frame.

## Input, selection, scroll, IME

- **Keys.** Copy and paste use Ctrl+Shift on Linux and Windows, and the platform modifier on macOS, with `c` and `v`. Copy works only when a selection exists. Other platform-modified keys are not consumed. `key_bytes` encodes cursor, numbered, function, basic, and Ctrl/Alt keys. Plain Ctrl+C reaches the shell as byte 0x03. Unhandled keys fall through to the text input handler.
- **Typed text and paste.** Input scrolls to the bottom and clears the selection. Paste removes ESC, converts newlines to CR, and wraps the text in bracketed-paste markers when the mode is set.
- **Mouse.** A left press focuses the view and starts a simple selection. Dragging extends it. The scroll wheel accumulates pixel deltas into whole lines.
- **IME.** `EntityInputHandler` supports marked text, replacement, and the cursor bounds. `character_index_for_point` returns `None`.

Not present in this module: mouse reporting to applications, alternate-screen scroll, hyperlink activation, in-terminal search, tabs or splits, and clipboard shortcuts other than copy and paste.

## Settings and launch

`TerminalSettings { shell, initial_command }` is stored in the `terminal` config section, which rejects unknown fields. Settings edits apply on blur to the stored section. The settings page states that changes take effect when the next shell starts.

- An empty shell means `$SHELL` on Unix when set and non-empty, otherwise `/bin/sh`. On Windows it means `powershell.exe`.
- **Unix with a command.** The child is `/bin/sh -c '"$0" -i -c "$1"; exec "$0"' <shell> <command>`. The command runs in an interactive shell. When it finishes, the wrapper `exec`s a fresh shell. The prompt is a new process. Shell state set by the command does not carry into that prompt.
- **Windows with a command.** PowerShell and `pwsh` use `-NoExit -Command <command>`, and `cmd` uses `/K <command>`; both keep the shell open. Other shells get `-c` with the command wrapped in double quotes and inner quotes escaped. The code adds no keep-open for them, so the shell exits when the command finishes. Per-shell quoting behavior is not verified.
- A Windows program path containing whitespace is quoted. A command that is empty or only whitespace is treated as no command.

## Shell integration

- `Workspace::Terminal` uses the Global keybinding scope (`shell/workspace.rs`).
- Entry points: `yach.show-terminal` (Ctrl-3), the workspace switcher choice `WorkspaceChoice::Terminal`, and restore at launch. Ctrl-1 selects Machine and Ctrl-2 selects Agents, both through `select_project_collection`. Workshop has no workspace.
- `select_workspace` clears the command context for Terminal and sets `refocus_workspace`. In `render`, the workspace handle is focused first. The terminal page is then focused only when Terminal is shown, no overlay is open, and the window has no focus or focus is on the workspace handle. The page itself does not schedule focus.
- `select_terminal` subscribes `cx.observe(page)` so the shell re-renders when the page changes, for example when an async start reaches Running. The page stores no deferred focus request; focus comes only from the `render` guard above.
- The terminal does not change overlay state. It sends only the selector choice to the overlay host.

## Window chrome

Three `terminal` settings control chrome. All default to `true`: `show_status_bar`, `allow_menu_flyover`, and `allow_my_day_flyover` (`zeus/src/settings.rs`, edited in Settings → Terminal).

- On the Terminal workspace, the shell frame (`shell/presentation.rs`) draws its top and side strips only while `allow_menu_flyover` is on, and the status bar only while `show_status_bar` is on. Other finished workspaces always get the full frame.
- With both of those off, the Terminal shows zero chrome.
- The palette and the workspace switcher are never blocked. `allow_menu_flyover` gates the topbar menu overlay; `allow_my_day_flyover` gates the My Day overlay (`shell/view.rs`).
- Grid placement (`paint.rs`): the grid is bottom-anchored when the menu flyover is off and centred otherwise. With both first settings off, the remainder stays at the bottom by user decision.

## Persistence and restore

`ShellStateSettings.last_view` stores `LastView::Terminal` while the Terminal is shown. At launch the shell opens on the Dashboard with that view pending. `restore_last_view` starts the terminal only if the shell is still on the Dashboard. An unreadable saved view becomes `Dashboard`.

## Theme

`application/theme/terminal.rs` builds a `TerminalStyle` on each paint from the live Kit theme: background, foreground, the 16 ANSI slots, and the mono font family and size. Colors are blended over the background into opaque RGB. `terminal_paint` is the only raw GPUI color boundary. Indexes 16–231 are a derived 6×6×6 cube and 232–255 a gray ramp. OSC color overrides take precedence over the theme for indexes below 269. A theme change applies on the next frame without restarting the shell.

## Errors

`TerminalError` has five typed variants, each with its source chained where one exists:

| Variant | Source | Cause |
|---|---|---|
| `Settings(ConfigError)` | config read | The `terminal` section could not be read |
| `HomeUnavailable` | none | No home directory |
| `WorkingDirectoryNotUtf8` | none | The home path is not UTF-8 |
| `Pty(io::Error)` | PTY creation | The shell could not be started |
| `Machine(Box<dyn Error>)` | Rio machine or settings task join | The reader could not be started |

Display text comes from `application/labels/terminal.rs`. The page shows the error text in place of the terminal.

## Verification boundary

- Unit tests cover shell resolution, including the Windows branches (`launch.rs`, pure functions that compile on any host), and key encoding (`keys.rs`).
- Windows was intentionally not compiled for this work. No native Windows check was run.
- The terminal has not been exercised in a live GPUI QA run. No measured performance or idle-cost claims are made.

## Display limitations

Wide glyphs (characters exceeding one cell width) are displayed but may overlap adjacent cells; the grid does not reflow to accommodate them. This is distinct from the per-cell byte cap (`MAX_TERMINAL_CELL_BYTES = 16`), which limits how many UTF-8 bytes fit in one cell. Oversize glyphs are a display artefact, not a data truncation.

## Related

- [Terminal workspace guide](../guides/terminal-workspace.md)
- [Native UI Lifecycle](native-ui-lifecycle.md)
- [Overlay Lifecycle](overlay-lifecycle.md)
- [Appearance Runtime](appearance-runtime.md)
- [Root AGENTS.md](../../../AGENTS.md): native frontend rules

## Zeus headless terminal

`pkg/zeus/src/terminal/headless.rs` provides `headless_terminal_factory`, which creates a `TerminalFactory` for the host's pipe-bound terminals. Unlike the interactive `TerminalPage`, the headless factory:

- Reads terminal settings on each `start` call via `load_terminal_settings` (blocking on the runtime), then clears `initial_command` before resolving the shell.
- Spawns the shell in the caller-supplied `working_directory`, not the user's home.
- Holds the `TerminalMechanism` in an `Arc<Mutex<Option<...>>>`; a dedicated thread processes `SessionEvent`s from Rio and forwards them to a broadcast channel.
- Converts `ScreenSnapshot` to `TerminalSnapshot` by merging adjacent cells with identical style into `TerminalRun`s, preserving cursor position and shape.

The headless session implements `TerminalSession` with bounded operations: `write` encodes named keys via `named_key_bytes` using the current grid mode; `resize` updates the grid size; `screen` reads the current snapshot; `subscribe` returns the broadcast receiver; `close` drops the mechanism.

This is the mechanism the pipe host uses to serve remote terminal calls (`OpenTerminal`, `TerminalInput`, etc.) from mobile clients. The interactive Terminal workspace (`terminal/page.rs`) uses a different lifecycle (retained page, GPUI view, shell in home directory).
