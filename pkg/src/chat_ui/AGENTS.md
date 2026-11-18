# Chat UI — Phase-Independent Session Surface

Owns the retained chat page, per-session composers, transcript projection, assistant reading view, tool rail, and fullscreen expansion. The chat surface works regardless of Lexomis phase; a displayed phase is ticket context, not the provider's mode or the bridge's connection lifecycle.

## Ownership

- `page.rs` composes `ChatPage` and `SessionSurface`; `page/lifecycle.rs` owns session start, restore, reconnect, options, rename, and removal flows.
- `composer.rs` owns per-session input, command picker, draft queue, inspector lifecycle, and the utility footer (Commands, Subagents, Todos under the input; Cancel/Send on the right).
- `transcript.rs` owns transcript rendering, history load, expansion, and controls.
- `view_model.rs` owns the projection from Corv stream events into display items.
- `reading.rs` owns the assistant reading preferences view; `tool_rail.rs` and `fullscreen.rs` own their surfaces.
- `mod.rs` holds module declarations and the `ChatPage`/`ChatPageEvent` re-export only.

## Boundaries

- The page calls Corv dispatch directly for list/load/save/rename/remove operations; the bridge owns live turn/decision/inspector controls and stream state.
- The inspector is read-only. There is no child-send API; the composer reserves, admits, starts, and disposes via the bridge, never sending into a child session.
- Yach does not send a child Cancel to inspectors; disposal is the only child lifecycle operation from the parent. Corv worker execution independence is not guaranteed by this boundary.
- The nine dashboard tickets are fixed fixture values. Chat does not require fixed messages or fake transcripts to drive them.
- Launch-limitation disclosure is presentation only. Corv supplies the typed persisted facts; the page renders one icon when the fact set is nonempty — beside the title in standalone chat, beside the session title in the row above the transcript in embedded chat. A read-only embedded session shows the icon without the mutable session controls, and shows no row when there are no limitations. The page adds no permission policy, fallback or enforcement.

## Provider and session guards

- Provider inventory refreshes before start; `provider_action_generation` is distinct from `providers_generation` and guards stale in-flight launches.
- Options load only after the session reaches `is_ready()`; responses whose session or generation no longer matches are discarded.
- **F22 accepted limitation:** incoming `ConfigOptions` transcript metadata is not reconciled into the session header. Current option fetch happens on session ready and new session start, with reread after local set; no per-turn polling.
- Reconnect advances `connection_generation` only for terminal or failed-start sessions; active sessions and disposed inspector identities are not revived.
- The session list reloads when a session reports an explicit ready broadcast at a new connection generation, not on `phase == Ready` alone; the launch-limitation facts reach the UI through that reload.
- Rename and removal dispatch to the typed Corv service first; local dismiss happens only after typed service success.

## Queue and failure

- Enter is owned by the composer. The queue holds messages while the turn is busy and drains one batch at a time when the turn becomes available. A busy rejection defers; a non-busy failure restores the exact text only when the input is empty or matches the previously restored text.
- Pending permission and elicitation requests have their own surfaces in `RequestsView`; the composer never swallows them.
- **F9 accepted limitation:** inactive composers are not pruned; projection caches are not evicted.

## Related

- [Assistant reading preferences](../../../docs/engineering/concepts/assistant-reading-preferences.md)
- [Bounded chat images](../../../docs/engineering/concepts/bounded-chat-images.md)
- [Chat session lifecycle](../../../docs/engineering/architecture/chat-session-lifecycle.md)

## Engineering context lookup

For cross-cutting repository knowledge, see `docs/engineering/`. This AGENTS.md file remains the authority for local rules in this scope; the engineering docs are supporting context and must not override it.
