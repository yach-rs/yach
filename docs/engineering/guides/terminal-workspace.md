---
title: Terminal Workspace Guide
type: guide
updated: 2026-11-20
references:
  - pkg/zeus/src/terminal/launch.rs
  - pkg/zeus/src/terminal/page.rs
  - pkg/zeus/src/terminal/keys.rs
  - pkg/zeus/src/terminal/view.rs
  - pkg/zeus/src/config/settings/terminal.rs
  - pkg/zeus/src/config/settings/types.rs
  - pkg/zeus/src/config/settings/overlay.rs
  - pkg/zeus/src/config/shortcuts/editor.rs
  - pkg/zeus/src/application/labels/terminal.rs
  - pkg/zeus/src/application/labels/settings.rs
  - pkg/zeus/src/application/labels/switcher.rs
  - pkg/zeus/src/application/labels/palette.rs
  - pkg/zeus/src/application/labels/shortcuts.rs
  - pkg/zeus/src/application/theme/terminal.rs
  - pkg/zeus/src/application/shell/interaction.rs
  - pkg/zeus/src/application/shell/last_view.rs
  - pkg/zeus/src/application/shell/view.rs
  - pkg/zeus/src/application/adapters/keyboard.rs
---

# Terminal Workspace Guide

Terminal runs one interactive shell inside Yach. This guide covers opening it, configuring the shell, keys, and troubleshooting. Internals are in [the architecture note](../architecture/terminal-workspace.md).

## Open the Terminal

| Workspace | Shortcut | Notes |
|---|---|---|
| Machine | `ctrl-1` | Projects on this machine |
| Agents | `ctrl-2` | Agent projects |
| Terminal | `ctrl-3` | Shell workspace |
| Workshop | none | "Workshop is not available yet"; disabled |

The switcher has no Dashboard entry; `ctrl-` is the literal modifier on every platform. The shell is created the first time you select Terminal. Switching to another workspace keeps the shell running; selecting Terminal again returns to it.

## Configure the shell

Open **Settings → Terminal**:

| Field (visible label) | Key | Meaning |
|---|---|---|
| Shell interpreter (empty uses your default shell) | `shell` | Executable name or path, not a command line |
| Initial command (optional; runs inside the shell when Terminal starts) | `initial_command` | Executed by the selected shell at startup |

Both fields save when they lose focus. Saving shows "Saving…", then "Saved.". A failed save shows **Retry**. Changes apply the next time Terminal starts ("Changes apply the next time Terminal starts."); a running shell is not restarted.

### Shell resolution

Values are trimmed first.

- **Shell set:** that executable is launched. Arguments in this field are not parsed.
- **Shell empty, Unix:** `$SHELL` if set and non-empty, otherwise `/bin/sh`.
- **Shell empty, Windows:** `powershell.exe`.
- **Working directory:** your home directory, not the current project.

### Initial command

- **Unix:** runs `shell -i -c "<command>"`, then `exec`s the shell, so you get a prompt when the command exits. Process state is not kept.
- **Windows, `powershell` or `pwsh`:** `-NoExit -Command "<command>"`; the session stays open.
- **Windows, `cmd`:** `/K "<command>"`; the session stays open.
- **Windows, any other shell:** `-c "<command>"` with inner quotes escaped. Yach adds no keep-open behavior: the shell runs the command, and when that shell exits, the ended message appears.

| Shell | Initial command | Result |
|---|---|---|
| `fish` | `tmux` | fish starts and runs tmux; exiting tmux returns to fish |
| `/bin/zsh` | `zellij` | zsh starts and runs zellij; exiting zellij returns to zsh |
| `/bin/bash` | (empty) | Plain bash |
| (empty) | (empty) | `$SHELL`, or `/bin/sh` |
| `powershell` | `Get-Process` | PowerShell runs the command and stays open |

## Lifecycle

- **Retained:** the page and its shell survive workspace switches.
- **Ended:** "The shell ended. Select Terminal again to start a new shell." Selecting Terminal starts a new shell.
- **Failed:** the error text replaces the terminal. Selecting Terminal again starts a new attempt with the current settings.
- **Restore on launch:** if the last saved view was Terminal and the app opens on the Dashboard, Terminal opens. Switching to Terminal saves it as the last view.

## Keys and clipboard

Keys go to the shell, except:

| Action | Linux/Windows | macOS |
|---|---|---|
| Copy selection | `Ctrl+Shift+C` | `Cmd+C` |
| Paste | `Ctrl+Shift+V` | `Cmd+V` |

- Plain `Ctrl+letter` is sent as a control byte, so `Ctrl+C` interrupts the program.
- Other `Cmd` keys are not sent to the shell.
- Paste uses bracketed paste when the shell requests it.
- Mouse drag selects text; Shift+left double-click selects the word under the pointer; the wheel scrolls the scrollback.
- Terminal adds no keybindings. `ctrl-1` to `ctrl-3` are global commands; remap them in the Keyboard Shortcuts editor (below).

**Keyboard Shortcuts path:** open the command palette and choose "Toggle Keyboard Shortcuts", or use the Shortcuts menu section. Labels: "Keyboard Shortcuts" (title), "Shortcuts" (menu). The editor is `pkg/zeus/src/config/shortcuts/editor.rs`.

## Window chrome

Three checkboxes in **Settings → Terminal** control the window chrome on Terminal. All are on by default.

| Setting | Key | When off |
|---|---|---|
| Show status bar | `show_status_bar` | The bottom status bar is hidden on Terminal |
| Allow menu flyover | `allow_menu_flyover` | The window's top and side frame strips are hidden on Terminal, and the topbar menu cannot open |
| Allow My Day flyover | `allow_my_day_flyover` | My Day cannot open |

With the first two off, Terminal shows no chrome. The command palette and the workspace switcher still open. The shell grid sits at the bottom of the page when the menu flyover is off, and is centred otherwise. With both of those off, the leftover space stays at the bottom by design.

## Colors and font

The terminal reads the Kit theme on every paint, including background, foreground, the ANSI palette, and the monospace family and size. Change them in **Settings → Appearance** ("Appearance"); the terminal has no color setting of its own. Programs can set palette entries with OSC; those overrides take precedence over the theme for that entry.

## Not included

Tabs, splits, scrollback search, mouse reporting to applications, graphics protocols, and extra launch files.

## Troubleshooting

Texts shown in the Terminal page, with cause and fix:

| Text | Cause | Fix |
|---|---|---|
| Terminal settings could not be read: `<detail>` | The `terminal` settings failed to load when the page started | Select Terminal again; it retries the start |
| The terminal could not start because your home directory could not be determined. | No home directory for the process | Make the home directory available to the process environment |
| The terminal could not start because your home directory path is not valid UTF-8. | Home path is not UTF-8 | Use a UTF-8 home path |
| The shell could not be started. Check the configured shell path: `<detail>` | Shell path cannot be started | Correct the Shell interpreter field, then select Terminal |
| The terminal could not start its reader: `<detail>` | Terminal machine failed to start | No settings fix; report the detail |
| Terminal settings could not be loaded. | The Terminal settings area read failed when Settings was built | The source has no retry for this state; no supported recovery is documented |

If the shell exits immediately, clear the initial command, select Terminal, and check whether the plain shell stays open.

## Validation

```bash
direnv exec . make zedy
```

Tests cover command resolution (`pkg/zeus/src/terminal/launch.rs`) and key encoding (`pkg/zeus/src/terminal/keys.rs`). They do not exercise native windowing, focus, paint, or Windows process launch.

## Manual checks

Not run by the author; these need a person at the desktop.

1. Open Terminal with `ctrl-3`, then open the command palette before the shell appears. Type; confirm input goes to the palette, not the shell.
2. Dismiss the palette; confirm focus returns to Terminal and typing reaches the shell.
3. Change the theme in Appearance; confirm the terminal colors update without restart.
4. Switch to Machine and back; confirm the same shell continues.
5. Exit the shell; confirm the ended message, then select Terminal for a new shell.
6. Set an invalid shell path; confirm the error text, correct it, and reselect Terminal.
7. Quit and relaunch with Terminal as the last view; confirm Terminal opens.
8. On Windows, confirm `powershell.exe` and `cmd` launch with the initial command. Windows compile and launch are not verified.

## Related

- [Terminal workspace architecture](../architecture/terminal-workspace.md)
- [Native UI lifecycle](../architecture/native-ui-lifecycle.md)
- [Application UI rules](../../../pkg/zeus/src/application/AGENTS.md)
- [Application runtime rules](../../../pkg/poseidon/AGENTS.md)
- [Root rules](../../../AGENTS.md)
