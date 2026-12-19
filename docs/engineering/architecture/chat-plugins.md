---
title: Chat Harness Plugins
description: Config registrations, supervised processes, the version 1 JSON-lines wire, claims, capture, lifecycle and native projections.
type: architecture
updated: 2026-12-19
references:
  - pkg/hades/src/utils/config.rs
  - pkg/hermes/src/plugins/service.rs
  - pkg/hermes/src/plugins/supervisor.rs
  - pkg/hermes/src/plugins/wire.rs
  - pkg/hermes/src/plugins/sessions.rs
  - pkg/hermes/src/plugins/contributions.rs
  - pkg/hermes/src/plugins/ingress.rs
  - pkg/hermes/src/discuss/manager.rs
  - pkg/hermes/src/pipe/host_calls.rs
  - pkg/poseidon/src/desktop/bridges/mod.rs
  - pkg/zeus/src/workshop/mod.rs
  - pkg/zeus/src/settings/pages/plugins.rs
  - pkg/zeus/src/settings/pages/plugin_panel.rs
  - pkg/zeus/src/chat/composer/queue.rs
  - pkg/zeus/src/chat/page_session_state.rs
  - pkg/zeus/src/chat/plugin_rail.rs
  - pkg/zeus/src/chat/plugin_space.rs
  - pkg/zeus/src/application/overlays/manager.rs
  - pkg/uranus/src/chat_actions.rs
  - pkg/uranus/src/chat_plugins.rs
  - pkg/uranus/ui/views/chat.slint
---

Harness plugins are executables the user registers on one machine. Yach runs each one, exchanges JSON lines with it over stdio, and shows what it contributes in chats of the harnesses it declares. Yach does not discover, install, sandbox or wrap plugins, and the repository has no plugin SDK. The author-facing copy of the wire contract and the example plugins live in the sibling `../yach-plugins` repository (`docs/plugin-protocol.md`); change both together. Chat session mechanics are in [chat session lifecycle](chat-session-lifecycle.md); the mobile pipe is in [peer pipe](peer-pipe.md).

## Ownership

| Concern | Owner |
|---|---|
| Ordered registrations `{id, path, enabled}` | Config section `plugins`: `PluginSettings`, `PluginRegistration`, `load_plugin_settings`, `save_plugin_settings` |
| Processes, wire, applicability, claims, capture, projections | Hermes `PluginService` (`pkg/hermes/src/plugins/`) |
| Start and stop, desktop notifications | Poseidon `desktop/bridges/` |
| Management | Mount: Workshop → App → Harnesses (`zeus/src/workshop/mod.rs`). Logic: `settings/pages/plugins.rs`; per-plugin panel: `plugin_panel.rs` |
| Sidebar, palette, slash menu, choices | Zeus `chat/plugin_rail.rs`, `chat/plugin_space.rs`, `chat/commands.rs`, `chat/composer.rs`, `chat/page_session_state.rs`, `application/overlays/manager.rs`, `application/overlays/palette.rs` |
| Mobile rail and sheet | Uranus `chat_plugins.rs`, fed through the Hermes pipe |

Runtime state (processes, attachments, advertisement latches, contributions) is in memory in `PluginService`, not the Hermes `Store`; consumers read it through the service's revision counter. The durable inputs are Config and the session inventory's `available_commands_json`.

## Process model

- Config list order is precedence. Startup loads the section, falling back to the Config watch's snapshot on failure; each Config change reconciles.
- One process per enabled registration, keyed by id. A changed path relaunches; a disabled or removed registration stops.
- Spawn is `Command::new(path)` with no arguments and no environment change, so it inherits Yach's environment and directory. stdio is piped and `kill_on_drop` is set. stderr is debug-logged and is never protocol.
- Permissions are the Yach user's. Paths come from typed input or the file picker.

## Wire, version 1

Each message is one UTF-8 JSON object on one line ending in `\n`. A line, newline included, is at most 262144 bytes. An unterminated line at EOF fails the process. Objects reject unknown fields, and an unknown `type` fails the process. The host writes `initialize` first, and the plugin's first message must be `ready`.

Host to plugin:

| `type` | Fields |
|---|---|
| `initialize` | `protocol` (`1`), `host` (`"yach"`) |
| `attachSession` | `session`, `harness`, optional `acpSessionId` (the harness's native session ID) |
| `detachSession` | `session` |
| `invokeCommand` | `session`, `command`, `origin` (`menu`, `palette`, `slash`, `mobile`), `request` |
| `invokeAction` | `session`, `action`, `path` (string array), `request` |

Plugin to host:

| `type` | Fields |
|---|---|
| `ready` | `protocol`, `id`, `name`, `harnesses` (string array) |
| `space` | `session`, `nodes` |
| `commands` | `session`, `commands` |
| `claims` | `session`, `claims` (array of `{command, harnessCommand}`) |
| `notify` | `session` (string or `null`), `title`, `body` |
| `result` | `request`, `ok`, `message` (string or `null`), `forward` (`{harnessCommand}` or `null`) |

Nested shapes:

- Command: `{id, label, slash, choice, iconColor?}`; `choice` is a Layer or `null`. `iconColor` tints the command's sidebar icon when one is shown.
- Layer: `{title, options}`, where options are Option objects.
- Option: `{id, label, detail, marked, next}`; `detail` is string or `null`, `next` is a Layer or `null`.
- SpaceNode: `{type:"section", title, collapsible, collapsed, children, color?, iconColor?}`, `{type:"text", text, tone, color?}`, `{type:"row", label, detail, color?, detailColor?}`, or `{type:"action", id, label, color?}`.
- Optional colors are `cyan`, `violet`, `yellow`, `blue`, `orange`, `magenta`, `red`, `sky`, `text`, `muted`, or `green`. Clients resolve these against their active theme, never as hex values; mobile draws `sky` as cyan and both `violet` and `magenta` as purple. Omit a color to keep native defaults; for text, `color` overrides the existing `normal`, `muted`, or `error` tone. Older hosts reject the new fields, so omit them when targeting those hosts.

Hello and ready, one line each:

```json
{"type":"initialize","protocol":1,"host":"yach"}
{"type":"ready","protocol":1,"id":"example.sidebar","name":"Example","harnesses":["example-harness"]}
```

- `ready` with another protocol is `Incompatible`. Any other message before `ready`, a second `ready`, a bad or oversized line, or a write error is `Failed`.
- The host uses the Config id, not the plugin's `id`. `notify` is not checked against attachment; an unparsable `session` is dropped.

## Applicability and advertisements

- Inventory is the Store session list minus inspectors and sessions in `Cancelled`, `Disposed` or `Stopped`. A session applies only when its `agent_name` exactly equals a declared harness; empty never matches.
- On `ready`, and on inventory or Config changes, the host sends `attachSession` for newly applicable sessions and `detachSession` for those that no longer apply. Only attached sessions contribute. A repeated `attachSession` for the same `session` updates its metadata when the native ID becomes available or changes. `session` remains the routing key; `acpSessionId` is omitted if unavailable.
- The advertisement latch stores each session's ACP `available_commands_update` names. `connection_changed` clears it. On first attach without a latch, the host seeds it from the inventory's persisted `available_commands_json`. Invalid or absent JSON means **unknown**, which yields no winners; an empty list is known and empty.

## Commands, claims and winners

- A claim `{command, harnessCommand}` asks that `command` take over the harness command `harnessCommand`, written without a slash.
- Winners are `{harnessCommand, pluginId, commandId}`. Usable plugins are scanned in Config order, and the first claim for each advertised name wins. Claims are not checked against the plugin's commands. A winner whose command is absent cannot capture and is skipped in the slash menu.

## Capture and forwarding

Capture runs only on a freshly typed submission and on a pipe `enqueue` with no restored count. Restored queue rows are never captured.

| Result | Effect |
|---|---|
| `NoMatch` | Enters the ordinary queue |
| `Captured` | Not queued. A `null` layer means it ran; a layer opens choices |
| `Failed` | Not queued; the error is shown |

`match_capture` takes a `/name` with no leading whitespace, no attachments and no whitespace in the name; only trailing whitespace is trimmed. If the name equals a winner's `harnessCommand`, that winner's command is used, and if the command is absent the result is `NoMatch`. Otherwise the first command whose `slash` equals the text is used.

A pipe submission carries a submission id, and the host caches the first non-`NoMatch` result for that exact session and id. At 256 entries, one idle entry is evicted per insertion; if none is idle, the cache grows past 256.

Forwarding, as implemented: a `result` matches a pending request only when it belongs to the same plugin and epoch. A matched request is removed. If `ok` is false, or the plugin is no longer `Running` and attached to that session, it completes as an error. A successful `result` with `forward` is forwarded only if the same plugin currently wins that `harnessCommand` in the session. The host then sends `/<harnessCommand>` as a direct user turn, not through capture or the queue. The originating command and the revision are not checked, and `invokeCommand` always sends `origin: palette`.

On a `Failed` capture, desktop restores the draft. Mobile does not: it accepts the submission, which clears the draft and staged images if they are unchanged, and then shows the error.

## Lifecycle, timeouts and revisions

| State | Entered when |
|---|---|
| `Off` | Disabled, or no process |
| `Starting` | Spawned, awaiting `ready` |
| `Running` | Valid protocol 1 `ready` |
| `Failed(reason)` | Spawn error, bad frame, ready timeout, write error, unexpected exit |
| `Incompatible{host, plugin}` | `ready` with another protocol |

Source constants, not measured: ready timeout 10 seconds; invocation timeout 30 seconds for `invokeCommand`, `invokeAction` and `choose`. On timeout the pending entry is removed and the caller gets `Failed`.

- `retry` relaunches only an enabled `Failed` or `Incompatible` registration, without changing Config. Each launch has an epoch; older events are dropped.
- `SessionPlugins.revision` increases when contributions or build inputs change. `choose` returns `Stale` when the revision has moved; other calls do not check it.

## Native projections

- **Sidebar:** desktop has one **Plugins** rail, a peer of Workbooks and Builds, opened by the button before Workbooks or the `yach.chat.plugins` command; both exist only while the chat has a space, and open state is per chat. Each plugin is one collapsible section: a space that is not a single collapsible section is wrapped in one titled with the plugin's `name`. `SpaceNode` maps to native sections, text, rows and actions. Each of the plugin's commands is an icon beside its heading; a failed command turns that icon into a warning with the error as its tooltip.
- **Palette and slash:** entries are `plugin:<plugin>:<command>` for the focused chat only; multi-chat canvases get none, though slash capture still runs in each composer. The slash menu replaces a harness entry with its winner and adds unclaimed plugin slashes.
- **Choices:** desktop keeps a layer stack with its generation in the palette picker: ↑/↓ move while search has focus, Enter selects, Escape goes back one layer or closes the first. Mobile keeps one sheet with Back, disabled while pending.
- **Mobile:** one plugins tab between Chat and Workbooks, shown only when a space exists. Rows stack in registration order and actions are host calls with no local effect. The last projection survives a disconnect but is marked fresh only after a feed update; stale rows show disconnected and their actions are disabled.

## Management

Workshop → App → Harnesses, Plugins section. Each action reads the whole `plugins` section, changes it and saves it; the service reconciles from the Config change. **Add** appends an entry with `enabled: false`; toggle, path, move and remove (after confirmation) work the same way. The write has no revision check, so the last writer wins. **Retry** on a failed row calls `retry` and does not write Config; a failed save keeps the change for Retry to repeat.

**Known gaps.** *No fix, desktop picker:* the slash picker reads harness command names from the transcript's last `Commands` metadata, so after eviction they can be missing until a new advertisement arrives; plugin merges do not repair this. Mobile reconnect freshness waits for the next feed update. Palette revision handling and focused-chat selection have no test found by name search in `zeus` or `uranus`.
