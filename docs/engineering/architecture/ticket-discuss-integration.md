---
title: Ticket–Discuss Integration
description: How Yach's interactive chat sessions compose with Corv Discuss, the required execution root, the SessionReady relay, and the SessionFailed stream event.
type: architecture
updated: 2026-11-17
references:
  - pkg/src/ticket/interactive_node.rs
  - pkg/src/ticket/completion.rs
  - pkg/src/ticket/review.rs
  - pkg/src/bridges/discuss/manager.rs
  - pkg/src/chat_ui/page/lifecycle.rs
  - pkg/src/ticket_ui/sonya_bar.rs
  - ../aves/crates/corv/src/messages.rs
  - ../aves/crates/corv/src/actor.rs
  - ../aves/crates/corv/src/session.rs
  - ../aves/crates/corv/src/sessions.rs
  - ../aves/crates/corv/src/worker.rs
  - docs/engineering/architecture/chat-session-lifecycle.md
---

Interactive chat sessions are ordinary Corv Discuss sessions. Ticket does not mint a parallel session type; it drives the same `NewSession` bus operation the rest of Yach uses, passing the execution root through the optional `session_cwd` field. The public `NewSessionInput.session_cwd` is `Option<PathBuf>` with `#[serde(default)]` (`../aves/crates/corv/src/messages.rs:220-221`) — absent retains the provider workspace default. Ticket callers always pass `Some(execution_root)` for ticket-driven sessions.

## Ticket interactive requires execution root

`pkg/src/ticket/interactive_node.rs` shows `start_interactive_session` reads the persisted `execution_root` via `interactive_session_root` and passes `session_cwd: Some(execution_root)` to `NewSessionInput`. It is not optional — the execution root is required for ticket-driven interactive sessions. `INSERT_INTERACTIVE_SESSION` persists the execution root string so it can be retrieved on reconnect.

Other normal chat callers (not ticket-driven) pass `session_cwd: None` and let Discuss fall back to its configured `agents_workspace`.

## Corv auto-recovery doesn't save execution root

`../aves/crates/corv/src/sessions.rs:324` — inside `spawn_session` — uses `session_cwd.unwrap_or_else(|| self.agents_workspace.clone())` but does not persist the execution root durably. On process restart, Corv's recovery path re-spawns persisted sessions with `session_cwd: None`, so recovered sessions land on the configured agents workspace, not the original execution root.

## Ticket persists execution root for reconnect

`pkg/src/ticket/interactive_node.rs` shows Ticket persists the execution root in its own database via `INSERT_INTERACTIVE_SESSION` and retrieves it via `INTERACTIVE_SESSION_ROOT`. `pkg/src/bridges/discuss/manager.rs` shows `DiscussBridge::ticket_session_root` queries the ticket service for the execution root. This is the Yach seam — the bridge queries Ticket for the root, not Discuss.

There are two distinct recovery paths with different failure modes:

- **Corv automatic recovery** — re-spawns persisted sessions with `session_cwd: None`. The `spawn_session` fallback uses the configured `agents_workspace`. This is the gap: Corv has no durable record of the original execution root.
- **Yach explicit reconnect** — `chat_ui/page/lifecycle.rs` calls `bridge.ticket_session_root(id)`, which queries Ticket via `pkg/src/bridges/discuss/manager.rs`. A successful query returning `Ok(None)` (no Ticket record for this session) passes `None` through, and the ordinary Corv agents-workspace fallback is allowed. A Ticket service error propagates as `BridgeError`; a missing ticket service returns `BridgeError::ServiceUnavailable`. Reconnect fails closed and surfaces the error in `reconnect_errors` only on those error paths, not on `Ok(None)`.

This is not a promise of always-correct directory restoration — the two paths behave differently.

## Session ID vs ACP anchor

The persistent Discuss ACP anchor (the provider-side `acp_session_id`) is different from the Sluice session ID. The session ID is Yach-owned and persisted by Ticket. The ACP anchor is provider-owned and persisted by Discuss. The execution root (directory) is not part of either anchor — it is a separate piece of state persisted by Ticket.

## SessionReady relay path

`pkg/src/ticket/completion.rs` shows the independent completion listener catches `DiscussBroadcast::SessionReady { discuss_session_id }` and sends `SequenceEvent::SessionReady(discuss_session_id)` into the Ticket actor. The Ticket actor then updates its retained state and broadcasts `TicketBroadcast::SessionChanged { session_id }` and `TicketBroadcast::TicketChanged { ticket_id }`. The relay is one-way: Discuss broadcasts SessionReady, the listener forwards it to Ticket, Ticket updates state and broadcasts its own changed events.

## SessionFailed is a stream event, not a broadcast

`pkg/src/bridges/discuss/manager.rs` shows `DiscussStreamEvent::SessionFailed { discuss_session_id, error, .. }` is caught by the bridge's stream loop and forwarded to Ticket via `relay_session_failure`, which calls `TicketSudoService::record_interactive_failure`. It is not a broadcast — it is a typed stream event forwarded by the bridge router.

## The interactive stage ends on the user's approval

An interactive child Flow's session is ticked by the `YachInteractiveSession` node. The tick reads the stage's durable gate decisions and looks for a **user** approval whose basis matches the current ticket, stage, and execution, or an override. A "no" vote and a historical decline are ignored — a decline never ends a live session.

This is the stage's existing approval button, and it is **independent of the aggregate quorum**: the user's yes releases the interactive work even when a quorum policy's counts are not satisfied. Conversely, an agent's vote can never release user work — agent decisions are recorded as votes, and only a user-signed approval (or an override) ends the interactive session.

## Sonya reconciliation is one reserved session

When a stage's gate becomes blocked, Ticket reserves **exactly one** Sonya reconciliation session for that ticket, stage, and execution, in the ticket's own local store, and launches it in the stage's borrowed review workspace. The reservation is inserted with `INSERT OR IGNORE` on that key and the session id is unique, so a second reservation cannot produce a second session. A session that is already launched is not started again.

Before the stage's workspace is disposed — accepted or discarded — the writers are quiesced: reviewer flows are aborted, and the reconciliation session is cancelled through `CancelSession` and marked closed in the durable record. The Discuss bridge refuses a user turn into a **closed** reconciliation session; ordinary chats are unaffected.

## Bridge is a relay, not an owner

`pkg/src/bridges/discuss/manager.rs` shows `DiscussBridge` holds `Arc<Mutex<State>>` for retained state and optional service references. It does not own the Discuss controller. `send_user_turn` (`pkg/src/bridges/discuss/manager.rs`) queries `dispatch_get_session_driver` to check if the session is harness-driven; if so, it rejects the send with `BridgeError::HarnessDrivenSession`. The bridge is a relay that queries the Ticket driver and gates the send path — it does not claim ownership of the session or the worker.

There are no generic user guarantees about harness join takeover or worker stop. The bridge relays failures and queries drivers; it does not promise to observe a harness join when no producer is present.

## Native MCP selection

`select_mcp_transport` is defined in `../aves/crates/corv/src/session.rs:555-564`. The logic is:

- If `!enabled` → `McpTransportSelection::None`
- Else if `native_acp` → `McpTransportSelection::NativeAcp`
- Else if `http` → `McpTransportSelection::Http`
- Else → `McpTransportSelection::None`

Native ACP is checked first. HTTP is only selected if enabled AND the provider advertises HTTP capability AND native ACP was not selected. `flow_mcp_endpoints` (`../aves/crates/corv/src/worker.rs:708-721`) only add descriptors inside the already-selected HTTP branch — they are not an alternative HTTP enabler. They extend the HTTP transport's MCP server list when HTTP is already the selected transport.

AllBus JWT and native pub tools are available for sessions that get native ACP MCP. HTTP lease is a separate path for sessions that get HTTP MCP.

## Related

- [Chat session lifecycle](chat-session-lifecycle.md)
- [Chat transcript projection](chat-transcript-projection.md)
- [Ticket–Flow integration](ticket-flow-integration.md)
- [Ticket domain](ticket-domain.md)
- [Project domain](project-domain.md)
- [Gate domain](gate-domain.md)
- [Ticket initial setup](../concepts/ticket-initial-setup.md)
- [Ticket canvases](../concepts/ticket-canvases.md)
