---
title: 1051 Harness Plugin UI in Yach
description: Show a harness plugin's sidebar, commands and notifications in Yach chats through a native version 1 wire, managed from the Harnesses page.
updated: 2026-12-17
---

## Status

- **Design:** 23 comps approved, beside this PRD in this folder. They are design references, not evidence of behavior.
- **Implementation:** source for the desktop and mobile paths is in the repository. Architecture: [chat harness plugins](../../../../engineering/architecture/chat-plugins.md).
- **Desktop gate:** Validation run `8fdf3a8a-04c6-4f95-ba56-660c4ee2362a` reports the repository desktop gate as successful. The gate's `check`, `lint` and `test` steps run with `--workspace`, so they include the Uranus crate (a workspace member, not a default member). The final `build` step covers desktop and default members, not Uranus as an Android or iOS target. The run is not an Android or iOS build or package, and no device QA ran. No build logs are cited here. This review did not re-run it.
- **Native desktop QA:** attempted; it timed out at startup, before any captures. Not runtime proof.
- **Mobile:** no Android or iOS build or package was run, and no device QA.
- **Lexomis:** the coder reports a separate adapted executable (manifest and four sources), self-certified only under a user exception. This review could not read that external source. The intended behavior below is unverified.
- **Stage:** `03.ready`; the PRD stays here until the Land gate opens.

## Problem and intent

Users have harness plugins whose sidebar, commands and notifications they want in Yach chats. Yach runs the executable the user registered and shows what it contributes. It does not reimplement plugin behavior, discover plugins, or require a Yach SDK.

## User workflow

**Workshop → App → Harnesses** (the Harnesses tab of the App lens) is the entry point.

- **Harnesses section:** Add harness from the catalog. The row toggle starts or stops the runtime, and stopping while chats are working asks for confirmation. Retry appears on a failed row. ⋮ → Remove asks for confirmation. The expanded panel holds defaults, managed config and MCP assignment.
- **MCP assignment** applies to the current harness only. Creating an MCP runs create and then assign; Retry repeats only the step that failed.
- **Plugins section:** + Add plugin chooses an executable file; the plugin starts **Off**. The row toggle enables it. ⋮ offers Move up and Move down, and rows can be dragged. Remove asks for confirmation; the file stays on disk. Retry appears on a failed row. The expanded panel holds the path (Save), supported harnesses, commands with claim state, sidebar availability and the number of open chats.

**Chat:** a rail beside the chat shows that chat's plugin spaces. A bare plugin slash command typed in the composer runs instead of queuing; a command that needs a choice opens its choice layers. The command palette lists the focused chat's plugin commands, and the slash menu shows a plugin command in place of the harness command it claims.

**Mobile:** one **Plugins** tab sits between Chat and Workbooks and appears only when a plugin has a space. Its rows stack in registration order. Actions take effect on the host, and choices open in one sheet. When the connection is stale, the tab shows disconnected and its actions are disabled.

**Multi-chat ticket canvases:** the palette and menus list no plugin commands. Slash capture still works in each chat's composer.

## Design references

Representative comps (design only):

- [Harness list](comp-harnesses-list.png)
- [Plugin add](comp-harnesses-plugin-add.png) and [plugin expanded](comp-harnesses-plugin-expanded.png)
- [Harness MCP](comp-harnesses-harness-mcp.png) and [harness failed](comp-harnesses-harness-failed.png)
- [Slash opens palette](comp-chat-slash-opens-palette.png) and [palette entries](comp-chat-palette-entries.png)
- [Mobile sheet entries](comp-mobile-sheet-entries.png) and [mobile pane disconnected](comp-mobile-pane-disconnected.png)

## Verification limits

Source reading established the behaviors in the architecture doc. Hermes has unit tests for some of them; they were not run in this review. Not verified:

- Palette revision handling and focused-chat selection have no tests found by name search in `zeus` or `uranus`.
- Mobile freshness after reconnect is gated by the next feed update; no test covers it.
- Native desktop QA timed out before any captures, and no mobile build has been run.

## Known gaps

- **No fix, desktop picker:** the slash picker reads harness command names from transcript metadata, so after transcript eviction harness commands can be missing until a new advertisement arrives. Plugin contributions do not repair this.
- Failed capture restores the draft on desktop but not on mobile, where the submission is accepted and the error shown.
- `invokeCommand` always sends `origin: palette`, including slash capture.
- A failed service Retry shows the save-failure message.
- Settings writes replace the whole `plugins` section without a revision check.

## Lexomis integration

Intended, not verified. As reported by the coder, the adapted executable exposes `/change-agents-priority` (Change Agents Priority) and reads and writes the existing global `agents/priority.yaml`, located through `OPENCODE_CONFIG_DIR` with an XDG or home fallback. It changes the configured priority, not the running model. Cancelling writes nothing. The choice is shown in the native layered choice UI. No live-file tests are recorded. The report is self-certified under a user exception.

## Superseded research

The earlier TUI-shim approach (hosting OpenTUI/Solid entrypoints, Bun or Wasm runtimes, frame capture, and the Magic Context and AFT TUI entrypoints) is superseded by the native wire design. It is not pursued.

## Source notes

- The Harnesses tab is `PROVIDERS_TAB` (`Harnesses`) in the Workshop's App-lens tab list (`pkg/zeus/src/workshop/mod.rs`). Its destination renders the provider-preferences page, which includes the Plugins section.
