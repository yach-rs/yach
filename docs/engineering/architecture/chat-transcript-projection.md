---
title: Chat Transcript Projection
description: How typed Corv stream events become bounded chat transcripts, tool details, and separately retained permission and elicitation requests.
type: architecture
updated: 2026-10-31
references:
  - pkg/src/chat_ui/view_model.rs
  - pkg/src/chat_ui/transcript.rs
  - pkg/src/chat_ui/tool_rail.rs
  - pkg/src/chat_ui/requests.rs
  - pkg/src/chat_ui/composer.rs
  - pkg/src/bridges/discuss/state.rs
---

Typed consumer-boundary projection of Corv's serialized ACP session stream. Provider JSON is interpreted only in `view_model.rs`; rendering receives typed data and treats every provider-supplied string, path, and image source as data. Live events, persisted turns, and actionable requests are retained separately and merged into a bounded transcript.

## Ownership and boundaries

| Owner | File | Owns |
|---|---|---|
| Projection | `chat_ui/view_model.rs` | Decode Corv `DiscussStreamEvent` → typed `TranscriptItem`, `MessagePart`, `ToolCall` |
| Transcript render | `chat_ui/transcript.rs` | Bounded item iteration, tool/thought disclosure, Markdown rendering, fullscreen expansion |
| Tool detail | `chat_ui/tool_rail.rs` | Read-only structured input/output/locations/errors panel |
| Requests | `chat_ui/requests.rs` | Pending permission/elicitation cards separate from transcript history |
| Composer | `chat_ui/composer.rs` | Retained per-session input, command picker, inspector surface lifecycle |
| Bridge state | `bridges/discuss/state.rs` | Session snapshots, event buffer, pending queue, connection generation and epoch |

## Data flow

1. Bridge receives `DiscussStreamEvent` from Corv into `State::stream` (`state.rs:163`).
2. `SessionSnapshot` retains a bounded `VecDeque<Arc<DiscussStreamEvent>>` with `truncated_events` absolute offset and `epoch_start_offset` for the current `connection_generation` (`state.rs:36-48`).
3. `TranscriptProjection::consume_snapshot` replays events using `offset` and `epoch_start_offset`, emitting `BoundaryReason::HistoryTruncated` or `BoundaryReason::Reconnected` fences when offsets jump (`view_model.rs:749-779`).
4. `decode_event` → `decode_dispatch` → `decode_session_update` produces typed `DispatchProjection` variants: `Parts`, `ConfigOptions`, `Commands`, `SessionTitle`, `Response`, `StopReason`, `Unknown`, `Malformed` (`view_model.rs:218-401`).
5. Live turns are keyed by `TurnIdentity::Live { session, generation, offset }`; persisted turns by `TurnIdentity::Persisted { session, position: i64 }` (`view_model.rs:148-158`).
6. Acknowledged outgoing user turns are inserted only after successful dispatch via `AcknowledgedUserTurn`, reconciled against the provider echo (`view_model.rs:119-145, 687-746`).
7. `refresh_persisted` replaces persisted turns by `(SluiceSessionId, i64)` key; duplicates are retained, not globally deduped (`view_model.rs:782-804`).
8. The bounded `items: VecDeque<TranscriptItem>` is trimmed to `TRANSCRIPT_LIMIT` (256), with a leading `ProjectionLimit` boundary recording the dropped count (`view_model.rs:15, 1000-1018`).
9. `render_transcript` iterates items; tool and thought visibility are independent per-turn disclosures (`transcript.rs:96-173, 175-190`).
10. `assistant_markdown` produces copy-Markdown from Markdown/Code/Table/Image parts only — excludes thoughts, tools, and plans (`view_model.rs:1173-1205`).
11. Tables and images carry a fullscreen expansion action; the tool rail is read-only structured data (`tool_rail.rs:12-101`, `transcript.rs:507-591`).

## Persistence and reconciliation

- `persisted: HashMap<(SluiceSessionId, i64), Turn>` is a separate bounded map (cap 256) rebuilt into `items` on refresh (`view_model.rs:661, 782-804, 924-971`).
- `pending_echoes: VecDeque<(u64, u64, String)>` tracks dispatched-but-not-yet-echoed user turns; matched against incoming `Speaker::User` parts to suppress duplicates (`view_model.rs:663, 709-718, 824-838`).
- `pending: Vec<Arc<DiscussStreamEvent>>` in bridge state holds unanswered permission and elicitation requests, cleared on `close` or answered (`state.rs:37, 251-262, 272`).

## Permission and elicitation

- `PendingRequestCard` retains cards by `RequestKey` (session + request ID), independent of transcript history (`requests.rs:33-44, 180-190`).
- Permission answers reject unoffered option IDs (`requests.rs:106-122, 166-177`).
- Elicitation validates restricted form schemas, rejects unsupported field types, supports explicit cancel and decline (`requests.rs:350-609, 803-880`).
- Answered requests are removed only after bridge acknowledgement emits `RequestsEvent::Acknowledged` (`requests.rs:914-929`).

## Child inspector

- `InspectorSurface` opens a read-only viewer session via `bridge.open_inspector`; the viewer session ID is independent and does not cancel the parent (`composer.rs:77-84, 713-796`).
- Disposal uses a separate generation counter and retries on composer release (`composer.rs:150-156, 871-934`).

## Related

- [Chat Session Lifecycle](chat-session-lifecycle.md)
- [Bounded Chat Images](../concepts/bounded-chat-images.md)
- [Assistant Reading Preferences](../concepts/assistant-reading-preferences.md)
