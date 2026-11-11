---
title: Chat Session Lifecycle
description: Ownership and lifecycle of real chat sessions, including provider inventory, session controls, reconnect guards, and bridge state.
type: architecture
updated: 2026-10-31
references:
  - pkg/src/chat_ui/page.rs
  - pkg/src/chat_ui/page/lifecycle.rs
  - pkg/src/chat_ui/composer.rs
  - pkg/src/chat_ui/mod.rs
  - pkg/src/bridges/discuss/manager.rs
  - pkg/src/bridges/discuss/state.rs
  - pkg/src/bridges/mod.rs
---

The chat surface is a phase-independent real session view driven by Corv's existing ACP contracts. It serves all six Lexomis phases from a single design; a displayed phase is ticket context, not the provider's mode or the bridge's connection lifecycle. The dashboard's nine fixed tickets are fixture values that drive the presentation shell; they are not live sessions and do not require chat to use fixed messages or fake transcripts. Historic no-provider Chat entry and Back were observed; full provider-backed and post-fix native acceptance have not been verified.

## Ownership and boundaries

- `chat_ui/` owns the retained chat page, per-session composers, transcript projection, assistant reading view, tool rail, and fullscreen expansion.
- `bridges/discuss/` owns the bridge that routes the Corv Discuss stream into retained foreground state. It holds the `Mutex<State>` snapshot, watches generation changes, and exposes typed controls (`send_user_turn`, `cancel_turn`, `open_inspector`, `dispose_inspector`, `prepare_reconnect`, `record_command_failure`).
- The bridge is runtime-owned and independent of any window. Its stream receiver stays alive through backend shutdown; the bridge task stops afterward.
- The page calls Corv dispatch directly for list/load/save/rename/remove operations; the bridge owns live turn/decision/inspector controls and stream state.

## Provider inventory and session start

- Provider list loads through `dispatch_list_providers` with a `providers_generation` counter. A later refresh invalidates earlier replies by comparing generations.
- Starting a session refreshes the provider inventory first (`refresh_providers_for_start`) so that a provider configured in Settings mid-session appears without a stale list. The refreshed list drives selection: zero providers → settings prompt; one → auto-start; many → provider picker; stale selection → cancelled start.
- `provider_action_generation` is distinct from `providers_generation`. Selection and return-to-chat bump the action generation; a stale in-flight refresh whose action generation no longer matches is silently dropped, preventing a cancelled start from launching a session the user has navigated away from.
- New-session launch reserves a bridge slot (`prepare_reconnect`) before dispatching `send_new_session`. Reservation failure sets a launch error without dispatching.
- **F22 accepted limitation:** no per-turn polling reconciles live provider options into the session header. Controls load once when the session reaches `is_ready()` and reread after a local set; incoming `ConfigOptions` transcript metadata does not automatically become header controls.

## Session restore and generation

- Selecting a saved session dispatches `dispatch_load_session` and then `reconnect_saved_session`. Reconnect checks the bridge snapshot for an already-streaming session; if absent, it calls `prepare_reconnect`, which advances `connection_generation`, resets `epoch_start_offset`, and clears `command_error` only for terminal or failed-start sessions.
- `prepare_reconnect` deliberately leaves active sessions and disposed inspector identities untouched. Inspector identities cannot be revived through reconnect.
- Options load only after the session reaches `is_ready()` (`load_options_if_ready`). An in-flight options reply whose session or generation no longer matches is discarded; setting a config option bumps the generation and refreshes atomically.
- Rename dispatches `dispatch_rename_session` then re-lists sessions; removal dispatches `dispatch_remove_session` then calls `bridge.dismiss` only after the typed Corv service call succeeds. A service failure does not dismiss local bridge state; a local dismiss failure after service success is preserved as an action error.
- Retried restore resets `session_id` and re-selects, clearing reconnect errors for the attempt.

## Composer queue and failure

- Each `Composer` owns a `PendingTextQueue`. Enter is owned by the composer: it submits the draft or chooses a command when a picker is open. The queue holds messages while the turn is busy and drains one batch at a time when the turn becomes available.
- A busy rejection (`"user turn received while the prior turn is active"`) defers rather than fails, preserving queued text exactly. A non-busy failure restores the failed text into the input only when the current input is empty or matches the previously restored text, preventing duplicate restoration.
- `cancel_turn` goes through the bridge's typed control; cancel failure sets `cancel_failed` without clearing `awaiting_turn`.
- **F9 accepted limitation:** inactive composers are not pruned and projection caches are not evicted; the composer for a session persists for the page's lifetime.

## Footer and utility layout

- The composer footer sits below the message input. Utilities (Commands, Subagents, Todos) render on the left; active-chat actions (Cancel, Send) render on the right. This order holds in all interaction states.
- The command picker and slash-completion query share the composer's Enter handler; Enter dispatches the selected command or falls through to draft submission.

## Inspector lifecycle

- Inspector operations go through `reserve → admit → start → dispose`, all via the bridge. The composer calls `open_inspector` which reserves, admits into state, and starts the viewer only after acknowledgement.
- The inspector is read-only. There is no child-send API; the composer never sends into a child session.
- Yach does not send a child Cancel to inspectors; disposal is the only child lifecycle operation from the parent. Corv worker execution independence is not guaranteed by this boundary.
- A late binding whose generation is stale on arrival is disposed immediately. Disposal failure retries once and, if still failing, installs the inspector with a disposal-failed marker rather than leaking the viewer.
- Navigation away and back-to-dashboard bump `inspector_generation` and dispose the current inspector; retire-after-disposal emits the retire event only after disposal completes.

## Pending decisions

- Retained permission and elicitation requests live in the bridge's `pending` vector per session. They surface through `RequestsView`, which the page constructs lazily and updates only when the snapshot changes.
- Each pending request has its own surface; the composer never swallows or bypasses them.

## Related

- [Chat transcript projection](chat-transcript-projection.md)
- [Bounded chat images](../concepts/bounded-chat-images.md)
- [Assistant reading preferences](../concepts/assistant-reading-preferences.md)
- [Bridge rules](../../../pkg/src/bridges/AGENTS.md)
- [Chat UI owner](../../../pkg/src/chat_ui/AGENTS.md)
