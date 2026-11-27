---
title: Chat Session Lifecycle
description: |
  Ownership and lifecycle of real chat sessions: tabs, agent memory and restoration, sends and queue, provider inventory, reconnect guards, and bridge state.
type: architecture
updated: 2026-11-27
references:
  - pkg/zeus/src/chat/page.rs
  - pkg/zeus/src/chat/page/lifecycle.rs
  - pkg/zeus/src/chat/page/tabs.rs
  - pkg/zeus/src/chat/page/header.rs
  - pkg/zeus/src/chat/page/input_area.rs
  - pkg/zeus/src/chat/composer.rs
  - pkg/zeus/src/chat/composer/queue.rs
  - pkg/zeus/src/chat/composer/queue_view.rs
  - pkg/zeus/src/chat/mod.rs
  - pkg/zeus/src/settings.rs
  - pkg/zeus/src/application/commands/mod.rs
  - pkg/zeus/src/application/shell/navigation.rs
  - pkg/hades/src/labels/chat.rs
  - pkg/zeus/src/application/shell/view.rs
  - pkg/hermes/src/discuss/manager.rs
  - pkg/hermes/src/discuss/state.rs
  - pkg/poseidon/src/desktop/bridges/mod.rs
  - ../aves/docs/architecture/corv/discuss-domain.md
  - ../aves/crates/corv/src/discuss/session.rs
  - ../aves/crates/corv/src/discuss/types.rs
  - ../aves/crates/corv/src/discuss/worker.rs
  - ../aves/crates/corv/src/discuss/sessions.rs
  - ../aves/crates/corv/src/discuss/provider.rs
  - ../aves/crates/corv/migrations/0009_session_launch_limitations.sql
---

The chat surface is a phase-independent view over real Corv Discuss sessions. A displayed phase is ticket context, not the provider's mode or the bridge's connection lifecycle. The dashboard's fixed tickets are fixture values, not live sessions.

Verification: established by source reading only. The canonical gate was not rerun for this document, and native QA of the latest restore, admission and background-work changes has not been run. Historic no-provider Chat entry was observed; provider-backed native acceptance is not verified.

## Ownership and boundaries

- `chat/` owns the page, tabs, per-session composers, queue, transcript projection, reading view, tool rail and fullscreen. Local rules: [chat UI owner](../../../pkg/zeus/src/chat/AGENTS.md).
- `bridges/discuss/` holds the `Mutex<State>` snapshot, watches generation changes and exposes typed controls. Local rules: [bridge rules](../../../pkg/poseidon/src/desktop/bridges/AGENTS.md).
- The bridge is runtime-owned. Its stream receiver outlives windows and stops after backend shutdown.
- The page calls Corv dispatch directly for list, load, save, rename and remove. The bridge owns live turn, decision and inspector controls.

## Tabs and conversation removal

- Open tabs and the selected tab persist in `ChatProviderSettings` (`hades/src/utils/config.rs`). `save_chat_tabs` writes only the tab working set, keeps only sessions the live Corv list still reports, and runs under the `CHAT_PROVIDER_WRITE` lock.
- There is no tab pinning; a saved `pinned_tabs` value from older settings is read and dropped on the next write.
- Switching tabs rebinds retained per-session controls and reuses history, composer and scroll state. First-load and option callbacks update their owning session even when hidden; switching away and back does not restart those requests or discard pending defaults.
- **Close tab** (`page/tabs.rs`) hides the tab and saves settings. It sends no cancel and deletes nothing.
- **Remove** (conversation menu or All conversations row) opens a confirmation. Confirming runs `remove_session`: Corv remove first, then local `bridge.dismiss`, then `remove_chat_session_settings` (drops the session's agent memory and tab entries under the same write lock). A Corv failure changes nothing locally. A settings-cleanup failure is shown as a visible action error.
- **Accepted limitation (F7):** Recent sorts by the `last_interaction_at` loaded with the session list. Ordinary turn activity does not refresh that cached value until the list reloads.

## Ctrl+Tab and focus

- `NextChatTab` (`ctrl-tab`) and `PreviousChatTab` (`ctrl-shift-tab`) are registered in `application/commands/mod.rs`.
- They act only in the Chat workspace with no overlay open (`application/shell/navigation.rs`). They cycle `open_tabs` and then call `focus_selected_composer`, which focuses the input only for an attached, non-read-only session.

## Agent and model memory

- Memory is written only after the provider accepts the change. `set_config_option` saves `provider_agents`, `provider_model_efforts` and `session_agents` when the Corv set succeeds and the change is not a restore-defaults step.
- **Why replay exists:** when a Team's primary Agent is selected through a provider option, Corv applies that value after open, then drops the same stored preference (`open_configured_session`, `session.rs`; see [Corv Discuss domain](../../../../aves/docs/architecture/corv/discuss-domain.md)). Yach's stored per-session agent alone therefore returns to the Team primary on reopen. Yach replays its own saved agent after open and holds sends until that replay is admitted. Yach does not implement Corv's precedence rule.
- Restoring an existing conversation holds its composer until the saved agent is applied. `pending_session_agent` names the session; `finish_session_agent` records the connection generation in `restored_session_agents` and admits the composer for that generation (`page/lifecycle.rs`).
- Restore failure leaves the input area on a Reconnect action (`page/input_area.rs`). Sends stay blocked until restore completes.
- New sessions restore a remembered agent, then an effort value keyed by provider and model. Each applies only when the option exists and differs from the current value.

## Admission, sends and reconnect

- `DiscussBridge::send_user_turn_inner` takes a per-session `send_lock`. Reconnect takes the same lock (`reconnect_saved_session`).
- Under that lock a send checks generation admission (`turn_admitted`), then the session driver (`BridgeError::HarnessDrivenSession` for harness-driven sessions), then the Sonya association, which runs only when the session is not live. A pending directory move returns `BridgeError::SonyaMovePending`.
- A generation mismatch returns `Ok(None)`: the content is kept in the queue, not sent or dropped.
- **Ensure acknowledgement:** when reconnect ensures a Sonya-associated session, `acknowledge_sonya_reconnect` moves a `Starting` session to `Ready` at the same generation. No `SessionReady` broadcast is invented, so `ready_broadcast` stays false.

## Queue and cancel

- `PendingTextQueue` (`composer/queue.rs`) holds draft and standalone entries. Busy turns defer; the batch stays claimed and its content is kept.
- Claimed rows are immutable: `edit` and `delete` refuse them. Unclaimed rows offer **Send now**, **Edit** and **Delete** (`composer/queue_view.rs`).
- **Send now** claims one row and starts a cancel boundary. Dispatch resumes only after the old generation shows a terminal `StopReason`. A cancel call that returns is not evidence of a stop. A cancel error, including the bridge's 15-second call timeout (`DiscussBridge::call`), sets `cancel_failed` and the queue keeps waiting; the queue sets no timer of its own. A session failure, or a generation change, leaves the queue failed with a retry action.
- A cancel failure sets `cancel_failed` and keeps `awaiting_turn`. A non-busy send failure restores text only when the input is empty or matches the previously restored text.
- **F9 accepted limitation:** inactive composers are not pruned; projection caches are not evicted.

## Footer layout

Left: Agent, Model, then Subagents when present. Stage tasks are not in the footer; they open from the stage overview's Tasks action. Right: dispatch or retry status, Attach, Command, Respond, Send, and Cancel only while a turn is busy (`composer.rs` `render`). Command and Respond are picker buttons; Enter inside the input submits, Shift+Enter inserts a newline, and the input grows to 7 lines.

## Inspectors and background work

- Inspectors run `reserve → admit → start → dispose` through the bridge. Inspectors are read-only: there is no child-send path, and disposal is the only child lifecycle operation Yach issues.
- Persisted subagent captures merge without replacing live records (`merge_retained_subagents`).
- The parent's active turn comes from Corv's `turn_active` record (`bridges/discuss/state.rs`). Background-work utility items are stored separately and reported in the header; they do not set the parent's active turn.

## Provider inventory and session start

- Provider list loads through `dispatch_list_providers` with `providers_generation`. A later refresh invalidates earlier replies.
- Starting a session refreshes inventory first (`refresh_providers_for_start`). Zero providers opens settings; one auto-starts; many opens the picker.
- `provider_action_generation` is distinct from `providers_generation`. A stale in-flight refresh whose action generation no longer matches is dropped.
- New-session launch reserves a bridge slot (`prepare_reconnect`) before dispatching `send_new_session`.
- **F22 accepted limitation:** no per-turn polling. Controls load once when the session is ready and reread after a local set. Incoming `ConfigOptions` metadata does not become header controls automatically.

## Session restore and generation

- First opening a saved session loads it, then calls `reconnect_saved_session`; ordinary tab switches reuse retained state. A changed connection generation or explicit retry requires fresh restoration. If no live stream exists, `prepare_reconnect` advances `connection_generation` and resets `epoch_start_offset`. It clears `command_error` only for terminal or failed-start sessions.
- Active sessions and disposed inspector identities are never revived by reconnect.
- Options load only after `is_ready()`. A reply whose session or generation no longer matches is discarded.
- The session list reloads on an explicit `ready_broadcast` at a new `connection_generation`, not on `phase == Ready` alone. `bridges/discuss/state.rs` sets `phase` on any stream event.
- Retried restore resets `session_id` and re-selects the session (`retry_restore`).

## Launch limitation disclosure

When a harness cannot apply a launch setting exactly, Corv records typed `LaunchLimitation { subject, reason }` facts (`../aves/crates/corv/src/discuss/types.rs`). The worker persists them to `discuss_sessions.launch_limitations_json` before reporting ready (`worker.rs`; migration `0009_session_launch_limitations.sql`). A transient connectivity probe does not write them (`provider.rs`). List and load return them as `DiscussSessionInfo.launch_limitations` (`sessions.rs`).

Yach renders these facts only. `ChatPage::render_launch_limitations` returns nothing for an empty set; otherwise one warning-coloured Kit button whose tooltip comes from `labels::launch_limitations` (`application/labels/chat.rs`).

- Standalone chat places the icon beside the session title. Embedded chat places it in the row above the transcript; a read-only embedded session shows the icon without mutable controls.
- The disclosure is not an OS sandbox, permission gateway or enforcement surface. The catalog text says it describes launch settings only.

To inspect stored facts, open the Discuss store in the profile's data directory (default `<OS data dir>/me.yach`, or the `--data-dir` the profile was launched with). `--data-dir` has no environment variable, so substitute the path directly:

```bash
sqlite3 "<data-dir>/discuss.db" \
  "select discuss_session_id, launch_limitations_json from discuss_sessions
   where launch_limitations_json is not null;"
```

## Discuss storage

- `<data>/discuss.db` is Discuss's own database. It stores session metadata and launch-limitation facts (see above), not the built-in agent repositories. The `<data>/discuss` directory holds workspace launch settings and projections.
- `<data>/discuss_cache` holds imported definitions beside `discuss.db`. These are durable inputs for Discuss, not regenerable cache, so cache purge must not target them.

## Pending decisions

- Permission and elicitation requests are retained per session in the bridge's `pending` vector and surface through `RequestsView`. The composer never swallows them.

## Related

- [Chat conversations guide](../guides/chat-conversations.md)
- [Chat transcript projection](chat-transcript-projection.md)
- [Bounded chat images](../concepts/bounded-chat-images.md)
- [Assistant reading preferences](../concepts/assistant-reading-preferences.md)
- [Session driver tracking](../concepts/session-driver-tracking.md)
- [Ticket–Discuss integration](ticket-discuss-integration.md)
- [Bridge rules](../../../pkg/poseidon/src/desktop/bridges/AGENTS.md)
- [Chat UI owner](../../../pkg/zeus/src/chat/AGENTS.md)
