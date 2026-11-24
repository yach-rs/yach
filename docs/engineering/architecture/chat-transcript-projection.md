---
title: Chat Transcript Projection
description: How typed Corv stream events become bounded chat transcripts, tool details, and separately retained permission and elicitation requests.
type: architecture
updated: 2026-11-21
references:
  - pkg/zeus/src/chat/view_model.rs
  - pkg/zeus/src/chat/transcript.rs
  - pkg/zeus/src/chat/tool_rail.rs
  - pkg/zeus/src/chat/requests.rs
  - pkg/zeus/src/chat/composer.rs
  - pkg/hermes/src/discuss/state.rs
  - pkg/zeus/src/chat/turn_metrics.rs
  - pkg/zeus/src/chat/fullscreen.rs
  - pkg/zeus/src/chat/reading.rs
---

Typed consumer-boundary projection of Corv's serialized ACP session stream. Provider JSON is interpreted only in `view_model.rs`; rendering receives typed data and treats every provider-supplied string, path, and image source as data. Live events, persisted turns, and actionable requests are retained separately and merged into a bounded transcript.

## Ownership and boundaries

| Owner | File | Owns |
|---|---|---|
| Projection | `chat/view_model.rs` | Decode Corv `DiscussStreamEvent` → typed `TranscriptItem`, `MessagePart`, `ToolCall` |
| Transcript render | `chat/transcript.rs` | Bounded item iteration, tool/thought disclosure, Markdown rendering, fullscreen expansion |
| Tool detail | `chat/tool_rail.rs` | Read-only structured input/output/locations/errors panel |
| Requests | `chat/requests.rs` | Pending permission/elicitation cards separate from transcript history |
| Composer | `chat/composer.rs` | Retained per-session input, command picker, inspector surface lifecycle |
| Bridge state | `bridges/discuss/state.rs` | Session snapshots, event buffer, pending queue, connection generation and epoch |

## Data flow

1. Bridge receives `DiscussStreamEvent` from Corv into `State::stream` (`state.rs:163`).
2. `SessionSnapshot` retains a bounded `VecDeque<Arc<DiscussStreamEvent>>` with `truncated_events` absolute offset and `epoch_start_offset` for the current `connection_generation` (`state.rs:36-48`).
3. `TranscriptProjection::consume_snapshot` replays events using `offset` and `epoch_start_offset`, emitting `BoundaryReason::HistoryTruncated` or `BoundaryReason::Reconnected` fences when offsets jump (`view_model.rs:749-779`).
4. `decode_event` → `decode_dispatch` → `decode_session_update` produces typed `DispatchProjection` variants: `Parts`, `ConfigOptions`, `Commands`, `SessionTitle`, `Response`, `StopReason`, `Unknown`, `Malformed` (`view_model.rs:218-401`).
5. Live turns are keyed by `TurnIdentity::Live { session, generation, offset }`; persisted turns by `TurnIdentity::Persisted { session, position: i64 }` (`view_model.rs:148-158`).
6. Acknowledged outgoing user turns are inserted only after successful dispatch via `AcknowledgedUserTurn`, reconciled against the provider echo (`view_model.rs:119-145, 687-746`).
7. `refresh_persisted` replaces persisted turns by `(DiscussSessionId, i64)` key; duplicates are retained, not globally deduped (`view_model.rs:782-804`).
8. The bounded `items: VecDeque<TranscriptItem>` is trimmed to `TRANSCRIPT_LIMIT` (256), with a leading `ProjectionLimit` boundary recording the dropped count (`view_model.rs:15, 1000-1018`).
9. `render_transcript` iterates items; tool and thought visibility are independent per-turn disclosures (`transcript.rs:96-173, 175-190`).
10. `assistant_markdown` produces copy-Markdown from Markdown/Code/Table/Image parts only — excludes thoughts, tools, and plans (`view_model.rs:1173-1205`).
11. Tables and images carry a fullscreen expansion action; the tool rail is read-only structured data (`tool_rail.rs:12-101`, `transcript.rs:507-591`).

## Persistence and reconciliation

- `persisted: HashMap<(DiscussSessionId, i64), Turn>` is a separate bounded map (cap 256) rebuilt into `items` on refresh (`view_model.rs:661, 782-804, 924-971`).
- `pending_echoes: VecDeque<(u64, u64, String)>` tracks dispatched-but-not-yet-echoed user turns; matched against incoming `Speaker::User` parts to suppress duplicates (`view_model.rs:663, 709-718, 824-838`).
- `pending: Vec<Arc<DiscussStreamEvent>>` in bridge state holds unanswered permission and elicitation requests, cleared on `close` or answered (`state.rs:37, 251-262, 272`).

## Turn metrics

- `UsageStore` (`turn_metrics.rs`) keys provider usage by `(DiscussSessionId, turn ordinal)` and binds each live turn identity to one key the first time it is bound. Re-recording an already-bound key keeps its measured `end_to_end_ms`, so metadata-only late usage does not change elapsed time.
- `TimingProbe` is owned by the composer. Its start slot is set when the bridge send begins, excluding queued wait. It resolves once both the bridge acknowledgement and the first assistant text or thought observed after the start have arrived, in either order. Tool and permission events do not count as first output; time spent after send still contributes until actual assistant output. A resolved result is immutable.
- `TimingResult` carries session, generation, event offset, and dispatch ID; `turn_ttft` (`view_model.rs`) returns it for the matching turn. A turn keeps its TTFT when real first output was measured before cancellation. A turn with no measured first output has none. Tokens per second needs `end_to_end_ms` and is unavailable without it (`TurnUsage::tokens_per_second`).
- Late provider usage: `UsageStore::record` replaces the snapshot for `(session, ordinal)`, but keeps the previous `end_to_end_ms` when that key is already bound to a turn. Bindings come from terminal usage and persisted assistant rows. `turn_ended_after_dispatch` scans only the matching generation after the dispatch baseline: `StopReason` or `SessionFailed` ends the turn, while later metadata-only events are skipped and cannot reopen it. Nonempty user or assistant parts supersede the older boundary.
- `LiveElapsed` entities (`transcript.rs`) are retained per `TurnIdentity`, so the elapsed timer re-renders only its own entity and does not rebuild the reply's Markdown.
- Formatting goes through `labels::reply_terminal_metrics` (`application/labels/chat.rs`).

## Permission and elicitation

- A single-field question shows its title above the question only when the title differs from the question. The question is the description, else the message, else the title (`requests.rs` around lines 1005-1031).
- A `StopReason` clears pending `ElicitationRequested` events only; pending permission requests are not changed (`bridges/discuss/state.rs` around lines 291-299).

- `PendingRequestCard` retains cards by `RequestKey` (session + request ID), independent of transcript history (`requests.rs:33-44, 180-190`).
- Permission answers reject unoffered option IDs (`requests.rs:106-122, 166-177`).
- Elicitation validates restricted form schemas, rejects unsupported field types, supports explicit cancel and decline (`requests.rs:350-609, 803-880`).
- Answered requests are removed only after bridge acknowledgement emits `RequestsEvent::Acknowledged` (`requests.rs:914-929`).

## Child inspector

- `InspectorSurface` opens a read-only viewer session via `bridge.open_inspector`; the viewer session ID is independent and does not cancel the parent (`composer.rs:77-84, 713-796`).
- Disposal uses a separate generation counter and retries on composer release (`composer.rs:150-156, 871-934`).

## Links

- `open_web_link` (`fullscreen.rs`) is the `on_link_click` handler for standard, assistant, and fullscreen table Markdown (`transcript.rs`, `fullscreen.rs`). It opens only `http` and `https` URLs through the system browser. Other schemes and image decoding are outside this handler.

## Related

- [Chat Session Lifecycle](chat-session-lifecycle.md)
- [Bounded Chat Images](../concepts/bounded-chat-images.md)
- [Assistant Reading Preferences](../concepts/assistant-reading-preferences.md)
