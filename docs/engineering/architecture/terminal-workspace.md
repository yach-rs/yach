---
title: Terminal Workspace
type: architecture
updated: 2026-12-29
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
| `terminal/mechanism.rs` | PTY/grid/snapshot data |
| `terminal/session.rs` | Desktop wrapper (grid, errors, forwards, re-exports) |
| `terminal/page.rs` | Retained page (settings, session, state) |
| `terminal/view.rs` | GPUI entity (event loop, input, scroll, IME) |
| `terminal/paint.rs` | Cell metrics, resize, painting, colors |
| `terminal/keys.rs` | Keystroke to PTY bytes |
| `terminal/launch.rs` | Shell and initial-command resolution |
| `terminal/headless.rs` | Headless adapter (factory, thread, pipe snapshot) |
| `application/theme/terminal.rs` | Kit theme to terminal RGB |
| `zeus/src/settings.rs` | `TerminalSettings` and section registration |
| `config/settings/terminal.rs` | Settings area editing section |

The terminal stack is Yach-owned code. It depends on `rio-vt` `=0.5.32` from crates.io (pinned in the root `Cargo.toml`). Parts adapted from gpui-rio 0.1.0, Apache-2.0, with attribution headers in `session.rs`, `view.rs`, `paint.rs`, and `keys.rs`. gpui-rio is a reference only; no vendored copy. Both desktop (`session.rs`) and headless (`headless.rs`) share `TerminalMechanism` from `mechanism.rs`. Desktop adds shell integration; headless adds a dedicated event thread and pipe-bound snapshot conversion.

## Page lifecycle

1. User selects Terminal: `ShowTerminal` (Ctrl-3), workspace switcher, or restore at launch.
2. `YachUserInterface::select_terminal` refuses until first touch finishes. Creates `TerminalPage` once, keeps it in `terminal`, calls `show()`, selects Terminal workspace.
3. `TerminalPage::new` sets `Starting`. Loads `terminal` section on Tokio, awaits on GPUI foreground. Renders blank while waiting. No gutter, toolbar, tabs, title, or status line.
4. `start_session` calls `resolve_launch` with `HostOs::current()` and `SHELL`, then home directory. Missing home → `HomeUnavailable`.
5. `TerminalSession::spawn` creates PTY and Rio machine (80×24 grid, 10,000 scrollback). Child gets `TERM=xterm-256color`, `COLORTERM=truecolor`.
6. Success creates `TerminalView`, subscribes to `Exited`, sets `Running`. Failure sets `Failed(TerminalError)`. `show()` starts new session only from `Ended` or `Failed`. Running shell never replaced.

Child exit: `SessionEvent::Exited` → view emits `Exited` → page moves to `Ended`, drops subscription, shows ENDED label. Selecting Terminal again starts new shell. Screen and scrollback not persisted.

## Event flow

No polling. Events pushed from Rio and PTY child to view.

- `Listener` receives Rio events. `notify_dirty` swaps `AtomicBool`, sends `Wake` only on false-to-true transition; repeated redraws coalesce until view clears flag. Replies forwarded as `SessionEvent::Reply`: `PtyWrite` → text, `ColorRequest` → color query, `TextAreaSizeRequest` → size query. `ChildExited` → `Exited`. Every event marks grid dirty.
- View loop handles `Wake` by clearing flag, calling `cx.notify()`. Answers `Reply` by writing to PTY, stops on `Exited` or entity gone. Replies answered from current theme/palette. Text-area-size reply uses last painted bounds.
- While another workspace shown, page retained. Session consumes PTY events, listener runs. Nothing painted until Terminal renders again.

## Paint and resize

`paint` runs each frame:

- Reads style, measures `M` for cell width. Cell height = font size × 1.35, rounded up. Font size clamped 1–256 (13 for non-finite). Columns/rows from bounds / cell size. Grid resized only when counts change via `session.resize`. Paints background, then every visible cell. Cell paints background only if differs from default. Text shaped per cell, no run merging. Bold, italic, underline, strikeout, inverse, dim (× 0.66) applied. Selection and block cursor invert colors. Beam/underline cursors drawn as bars. Cursor appears only when focused, not scrolled into history. Marked (IME) text drawn at cursor while focused. `reset_damage` called after painting, but painting doesn't skip undamaged cells.

## Input, selection, scroll, IME

- **Keys.** Copy/paste use Ctrl+Shift on Linux/Windows, platform modifier on macOS, with `c`/`v`. Copy works only with selection. Other platform-modified keys not consumed. `key_bytes` encodes cursor, numbered, function, basic, Ctrl/Alt keys. Plain Ctrl+C → shell byte 0x03. Unhandled keys fall through to text input handler. Typed text and paste: input scrolls to bottom, clears selection. Paste removes ESC, converts newlines to CR, wraps in bracketed-paste markers when mode set. Mouse: left press focuses view, starts simple selection. Dragging extends it. Scroll wheel accumulates pixel deltas into whole lines. IME: `EntityInputHandler` supports marked text, replacement, cursor bounds.

Not present: mouse reporting, alternate-screen scroll, hyperlink activation, in-terminal search, tabs/splits, clipboard shortcuts other than copy/paste.

## Settings and launch

`TerminalSettings { shell, initial_command }` stored in `terminal` config section (rejects unknown fields). Settings edits apply on blur. Changes take effect on next shell start.

- Empty shell: `$SHELL` on Unix (if set/non-empty), else `/bin/sh`. Windows: `powershell.exe`. Unix with command: child is `/bin/sh -c '"$0" -i -c "$1"; exec "$0"' <shell> <command>`. Command runs in interactive shell. When finishes, wrapper `exec`s fresh shell. Shell state from command doesn't carry. Windows with command: PowerShell/`pwsh` use `-NoExit -Command <command>`, `cmd` uses `/K <command>`; both keep shell open. Other shells get `-c` with command wrapped in double quotes (inner quotes escaped). Code adds no keep-open; shell exits when command finishes. Windows program path with whitespace quoted. Empty/whitespace-only command treated as no command.

## Shell integration

- `Workspace::Terminal` uses Global keybinding scope (`shell/workspace.rs`). Entry points: `yach.show-terminal` (Ctrl-3), workspace switcher `WorkspaceChoice::Terminal`, restore at launch. Ctrl-1/2 select Machine/Agents via `select_project_collection`. Workshop has no workspace. `select_workspace` clears command context for Terminal, sets `refocus_workspace`. Terminal page focused only when Terminal shown, no overlay open, and (window has no focus or focus on workspace handle). `select_terminal` subscribes `cx.observe(page)` so shell re-renders on page change (e.g., async start → Running). Terminal doesn't change overlay state.

## Window chrome

Two `terminal` settings control chrome (both default `true`): `show_status_bar`, `allow_menu_flyover` (`zeus/src/settings.rs`, edited in Settings → Terminal). `allow_my_day_flyover` is retired: accepted on load (deserialization-only, `#[serde(skip_serializing)]`), never written back, and no code reads it.

Terminal workspace: shell frame (`shell/presentation.rs`) draws top/side strips only while `allow_menu_flyover` on, status bar only while `show_status_bar` on. Other finished workspaces always get full frame. Both off → Terminal shows zero chrome. Palette, workspace switcher and the Sticky Notes flyover are never blocked. `allow_menu_flyover` gates topbar menu overlay (`shell/view.rs::overlay_allowed`). Grid placement (`paint.rs`): bottom-anchored when menu flyover off, centred otherwise. Both off → remainder stays at bottom by user decision.

## Persistence and restore

`ShellStateSettings.last_view` stores `LastView::Terminal` while the Terminal is shown. At launch the shell opens on the Dashboard with that view pending. `restore_last_view` starts the terminal only if the shell is still on the Dashboard. An unreadable saved view becomes `Dashboard`.

## Theme

`application/theme/terminal.rs` builds `TerminalStyle` on each paint from live Kit theme: background, foreground, 16 ANSI slots, mono font family/size. Colors blended over background into opaque RGB. `terminal_paint` is only raw GPUI color boundary. Indexes 16–231 = derived 6×6×6 cube, 232–255 = gray ramp. OSC color overrides take precedence for indexes < 269. Theme change applies on next frame without restarting shell.

## Errors

`TerminalError` has five typed variants (each with source chained where exists):

| Variant | Source | Cause |
|---|---|---|
| `Settings(ConfigError)` | config read | `terminal` section unreadable |
| `HomeUnavailable` | none | No home directory |
| `WorkingDirectoryNotUtf8` | none | Home path not UTF-8 |
| `Pty(io::Error)` | PTY creation | Shell couldn't start |
| `Machine(Box<dyn Error>)` | Rio machine/settings task join | Reader couldn't start |

Display text from `application/labels/terminal.rs`. Page shows error text in place of terminal.

## Verification boundary

Unit tests cover shell resolution (including Windows branches in `launch.rs`, pure functions compiling on any host) and key encoding (`keys.rs`). Windows intentionally not compiled; no native Windows check run. Terminal not exercised in live GPUI QA run. No measured performance or idle-cost claims made.

## Display limitations

Wide glyphs may not align with cell-positioned cursor; the mobile styled runs carry no cell spans.

## Related

- [Terminal workspace guide](../guides/terminal-workspace.md)
- [Native UI Lifecycle](native-ui-lifecycle.md)
- [Overlay Lifecycle](overlay-lifecycle.md)
- [Appearance Runtime](appearance-runtime.md)
- [Root AGENTS.md](../../../AGENTS.md): native frontend rules

## Zeus headless terminal

`pkg/zeus/src/terminal/headless.rs` provides `headless_terminal_factory`, creating `TerminalFactory` for host's pipe-bound terminals. Unlike interactive `TerminalPage`:

- Reads terminal settings on each `start` via `load_terminal_settings` (blocking on runtime), clears `initial_command` before resolving shell.
- Spawns shell in caller-supplied `working_directory`, not user's home.
- Holds `TerminalMechanism` in `Arc<Mutex<Option<...>>>`; dedicated thread processes `SessionEvent`s from Rio, forwards to broadcast channel.
- Converts `ScreenSnapshot` to `TerminalSnapshot` by merging adjacent cells with identical style into `TerminalRun`s, preserving cursor position/shape.

Headless session implements `TerminalSession`: `write` encodes named keys via `named_key_bytes`; `resize` updates grid size; `screen` reads current snapshot; `subscribe` returns broadcast receiver; `close` drops mechanism.

Pipe host uses this to serve remote terminal calls (`OpenTerminal`, `TerminalInput`, etc.) from mobile clients.
