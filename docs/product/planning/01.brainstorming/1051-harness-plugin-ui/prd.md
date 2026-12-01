---
title: 1051 Harness Plugin UI in Yach
description: Explore presenting existing harness plugins' sidebar, commands, and notifications in Yach.
updated: 2026-12-01
---

## Status

Brainstorming only. No design or implementation decisions have been made; the approaches below are research and possibilities for discussion, not approved requirements.

## Problem and intent

Users have existing harness plugins whose controls, reports and notifications they want in Yach's chat sidebar, menus and command palette. Explore reusing those plugins rather than reimplementing their behavior or requiring a separate Yach plugin for every integration.

The plugin continues to operate against the real harness. The proposed investigation is to host its TUI-facing entrypoint with a compatibility shim that routes its UI contributions into Yach, without starting a second copy of its server-side behavior. Sandboxing is explicitly not the goal.

## Prototype candidates

1. OpenCode Priority: show agents, their models and profiles; invoke its existing switching actions.
2. Magic Context: show session context and memory reports; expose its commands and notifications.
3. AFT: show session and project status, including index and compression reports.

## Research so far

- OpenCode's documented TUI context provides a client, reactive data, event subscriptions, keymap commands, slots, dialogs and notifications. A shim could route these contributions into Yach, but executing JavaScript alone does not supply the expected host APIs.
- In the public [Magic Context TUI entrypoint](https://github.com/cortexkit/magic-context/blob/master/packages/plugin/src/v2/tui/index.ts), the plugin obtains the session and directory from the host and uses its existing RPC client to discover the appropriate local server. It supplies a plain-text fallback when its OpenTUI component cannot mount. Its current source says the server command registry owns the `/ctx-*` commands; the TUI handles notifications.
- In the public [AFT TUI entrypoint](https://github.com/cortexkit/aft/blob/main/packages/opencode-plugin/src/tui/v2.tsx), the plugin obtains AFT RPC through `context.client.rpc`, requests session-scoped status and subscribes to updates. Its command registration relies on Solid ownership and a provider context.
- These two data paths are already cross-process; sharing memory with OpenCode is not inherently required. The correct real service, session, location and authentication remain to be established for Yach's ACP-managed sessions.
- The public [Lexomis agent switcher TUI entrypoint](https://github.com/lexomis/opencode-agent-switcher/blob/main/src/agent-priority-tui.ts) registers a keymap command and `sidebar.content` slot. Its [sidebar](https://github.com/lexomis/opencode-agent-switcher/blob/main/src/tui/priority-sidebar.tsx) is reactive Solid/OpenTUI `box` and `text` content. Its [build](https://github.com/lexomis/opencode-agent-switcher/blob/main/scripts/build.mjs) compiles reactive JSX with Solid and bundles the TUI entrypoint, keeping runtime packages external. Its TUI reads and watches the existing priority configuration, and its command uses host select dialogs, changes priority in that configuration, and shows a toast; this data path does not use Magic Context's RPC mechanism.
- These public sources have not been verified against the user's installed versions. No compatibility or runtime behavior has been proven in Yach.
- Bun executes JavaScript/TypeScript; Oxc provides language tooling rather than a standalone runtime. External versus embedded hosting and the required shim remain open.
- A survey of other OpenCode plugins found server hooks, provider extensions, TUI slots, commands and notifications. Claude Code plugins can package commands, agents, skills, hooks and MCP servers, and need not be JavaScript. This research does not establish universal plugin compatibility or require Yach to reproduce harness-side behavior.

### Rendering trace

In the public Magic Context source, the V2 TUI entrypoint registers a `sidebar.content` slot and mounts a precompiled Solid sidebar via [sidebar-mount.ts](https://github.com/cortexkit/magic-context/blob/master/packages/plugin/src/v2/tui/sidebar-mount.ts). The component uses OpenTUI `box` and `text` elements, reactive Solid state and the existing RPC data layer. Its compiled virtual runtime imports bind to the host's single Solid/OpenTUI runtime; separate Solid instances do not share reactive ownership.

Current upstream OpenTUI lays the component out and paints it into `CliRenderer.currentRenderBuffer` before terminal output. The buffer's [`getSpanLines()`](https://github.com/anomalyco/opentui/blob/main/packages/core/src/buffer.ts) returns lines of text spans with foreground, background, attributes and cell widths. OpenTUI's [test renderer](https://github.com/anomalyco/opentui/blob/main/packages/core/src/testing/test-renderer.ts) demonstrates capturing these lines with dimensions and cursor state; the current renderer also exposes a frame event. This suggests feeding a rendered grid directly to a GPUI canvas, potentially reusing Yach's existing terminal cell-painting work, without a PTY or Rio VT parsing. An external JS host could send the grid across a process boundary.

The alternative is to have a real OpenTUI renderer write terminal output to a PTY and use Yach's existing Rio-backed terminal pipeline. Neither path has been proven with an installed plugin. Confirm the installed OpenTUI version, production suitability of frame capture, Solid runtime and virtual module setup, input, resize, frame lifecycle, and how to mount only the sidebar. Commands, dialogs and notifications remain host-context integration concerns, separate from painting.

## Open for design and planning

- How should the host capture or translate a TUI's output, input and updates into the chat sidebar?
- How does Yach find and connect to the correct existing harness service and session, including reconnects?
- Which TUI context, module and lifecycle seams do the three prototypes actually use, and what can be reused unchanged?
- How do existing harness commands and notifications reach Yach without duplicate registrations or duplicate server logic?
- Which runtime and compatibility boundary best support the prototypes and other harnesses?
